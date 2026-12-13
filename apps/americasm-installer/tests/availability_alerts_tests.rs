//! Integration tests for F05 — Server Availability Alerts.
//!
//! Covers favorite watching, offline-to-online recovery, full-to-open slot availability,
//! fluctuating server populations, two-confirmation debounce, cooldown suppression, dismissal
//! disarm & re-arm, stale directory/heartbeat rejection, configurable preferences & quiet hours,
//! optional Windows desktop notification sanitization/gating, explicit two-step join confirmation,
//! bounded history, and SP isolation persistence guards.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use americasm_browser::LanDiscoveryEntry;
use americasm_installer::hub::{HubPingResult, HubServerEntry};
use americasm_installer::hub::alerts::{
    AVAILABILITY_ALERTS_FILENAME, AlertBannerViewModel, AlertConfigSnapshot, AlertError,
    AlertPreferences, AlertStatus, AvailabilityAlertKind, AvailabilityAlertTracker,
    DEFAULT_COOLDOWN_SECS, DEFAULT_STALE_HEARTBEAT_SECS, DesktopNotificationPayload,
    DesktopNotifier, JoinConfirmationViewModel, MAX_ALERT_HISTORY, MAX_ALERTS_FILE_BYTES,
    MAX_FUTURE_SKEW_SECS, MAX_WATCHED_SERVERS, MIN_CONFIRMATION_SAMPLES, NoopDesktopNotifier,
    ObservationFreshness, ObservationOutcome, ObservationSource, ServerBaselineState,
    ServerObservation, TOKEN_ACCENT_BLUE, TOKEN_ACCENT_PLAY, TOKEN_BG_SURFACE, TOKEN_BORDER,
    TOKEN_STATUS_OK, WatchedServerRule, WindowsDesktopNotifier,
    availability_alerts_path_for_target, load_alert_config, parse_alert_config_json,
    save_alert_config,
};
use americasm_installer::hub::refresh::Update;
use americasm_proto::{ServerListing, ServerProfile};

struct RecordingNotifier {
    sent: RefCell<Vec<DesktopNotificationPayload>>,
}

impl RecordingNotifier {
    fn new() -> Self {
        Self {
            sent: RefCell::new(Vec::new()),
        }
    }

    fn take(&self) -> Vec<DesktopNotificationPayload> {
        std::mem::take(&mut *self.sent.borrow_mut())
    }
}

impl DesktopNotifier for RecordingNotifier {
    fn send(&self, payload: &DesktopNotificationPayload) -> Result<(), String> {
        self.sent.borrow_mut().push(payload.clone());
        Ok(())
    }
}

fn direct_obs(endpoint: &str, online: bool, players: Option<(u16, u16)>, now: u64) -> ServerObservation {
    ServerObservation {
        endpoint: endpoint.to_owned(),
        server_name: Some("Liberty RP".to_owned()),
        online: Some(online),
        players,
        observed_at_unix: now,
        source: ObservationSource::DirectUdpProbe,
    }
}

fn directory_obs(
    endpoint: &str,
    players: u16,
    max_players: u16,
    last_seen_unix: u64,
    observed_at_unix: u64,
) -> ServerObservation {
    let listing = ServerListing {
        server_id: "srv-1".to_owned(),
        name: "Liberty RP".to_owned(),
        endpoint: endpoint.to_owned(),
        profile: ServerProfile::High,
        players,
        max_players,
        tags: vec!["rp".to_owned()],
        last_seen_unix,
        ..ServerListing::default()
    };
    ServerObservation::from_listing(&listing, observed_at_unix)
}

fn unique_temp_dir(name: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!(
        "americasm-f05-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&base).unwrap();
    base
}

#[test]
fn offline_server_requires_two_confirmations_before_notifying_online() {
    let mut tracker = AvailabilityAlertTracker::default();
    let ep = "play.liberty.example:30120";
    tracker
        .set_watch(WatchedServerRule::new(ep, "Liberty RP").unwrap())
        .unwrap();

    // Baseline established as Offline silently.
    assert_eq!(
        tracker.ingest_observation(&ServerObservation::offline(ep, 1_000)),
        ObservationOutcome::BaselineEstablished(ServerBaselineState::Offline)
    );

    // 1st online confirmation -> pending, no alert.
    assert_eq!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((12, 64)), 1_030)),
        ObservationOutcome::PendingConfirmation {
            kind: AvailabilityAlertKind::ServerCameOnline,
            count: 1,
            required: 2,
        }
    );
    assert!(tracker.active_alerts().is_empty());

    // Fluctuation back to offline resets streak!
    assert_eq!(
        tracker.ingest_observation(&ServerObservation::offline(ep, 1_060)),
        ObservationOutcome::NoTransition
    );

    // 1st online confirmation again -> count restarts at 1.
    assert_eq!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((15, 64)), 1_090)),
        ObservationOutcome::PendingConfirmation {
            kind: AvailabilityAlertKind::ServerCameOnline,
            count: 1,
            required: 2,
        }
    );

    // 2nd consecutive online confirmation -> fires ONE ServerCameOnline alert (no duplicate SlotAvailable).
    let outcome = tracker.ingest_observation(&direct_obs(ep, true, Some((16, 64)), 1_120));
    match outcome {
        ObservationOutcome::AlertFired(alert) => {
            assert_eq!(alert.kind, AvailabilityAlertKind::ServerCameOnline);
            assert_eq!(alert.status, AlertStatus::Active);
            assert!(alert.title.contains("Liberty RP"));
            assert!(alert.body.contains("Confirm in AmericasM Hub to join"));
        }
        other => panic!("expected AlertFired(ServerCameOnline), got {other:?}"),
    }
    assert_eq!(tracker.active_alerts().len(), 1);
}

#[test]
fn fluctuating_server_populations_do_not_spam_slot_alerts() {
    let mut tracker = AvailabilityAlertTracker::default();
    let ep = "198.51.100.10:30120";
    tracker
        .set_watch(WatchedServerRule::new(ep, "Full City RP").unwrap())
        .unwrap();

    // Establish baseline as Full (64/64).
    assert_eq!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((64, 64)), 2_000)),
        ObservationOutcome::BaselineEstablished(ServerBaselineState::OnlineFull { max_players: 64 })
    );

    // Rapid population oscillation: 63 -> 64 -> 63 -> 64 -> 63 -> 64 -> ZERO alerts.
    for cycle in 0..6u64 {
        let t_open = 2_030 + cycle * 60;
        let t_full = t_open + 30;
        let open_out = tracker.ingest_observation(&direct_obs(ep, true, Some((63, 64)), t_open));
        assert_eq!(
            open_out,
            ObservationOutcome::PendingConfirmation {
                kind: AvailabilityAlertKind::SlotAvailable {
                    players: 63,
                    max_players: 64,
                    free_slots: 1,
                },
                count: 1,
                required: 2,
            }
        );
        let full_out = tracker.ingest_observation(&direct_obs(ep, true, Some((64, 64)), t_full));
        assert_eq!(full_out, ObservationOutcome::NoTransition);
    }
    assert!(tracker.active_alerts().is_empty());

    // Now two consecutive fresh samples have open slots (63/64 then 62/64) -> fires SlotAvailable.
    assert!(matches!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((63, 64)), 2_500)),
        ObservationOutcome::PendingConfirmation { count: 1, .. }
    ));
    let fired = tracker.ingest_observation(&direct_obs(ep, true, Some((62, 64)), 2_530));
    match fired {
        ObservationOutcome::AlertFired(alert) => {
            assert_eq!(
                alert.kind,
                AvailabilityAlertKind::SlotAvailable {
                    players: 62,
                    max_players: 64,
                    free_slots: 2,
                }
            );
            assert!(alert.body.contains("2 open slots"));
        }
        other => panic!("expected SlotAvailable alert, got {other:?}"),
    }
}

#[test]
fn single_dropped_udp_probe_does_not_trigger_false_came_online_alert() {
    let mut tracker = AvailabilityAlertTracker::default();
    let ep = "198.51.100.11:30120";
    tracker
        .set_watch(WatchedServerRule::new(ep, "Steady Server").unwrap())
        .unwrap();

    // Baseline online.
    tracker.ingest_observation(&direct_obs(ep, true, Some((20, 64)), 3_000));
    // Single transient timeout does NOT flip baseline to Offline.
    assert_eq!(
        tracker.ingest_observation(&ServerObservation::offline(ep, 3_030)),
        ObservationOutcome::NoTransition
    );
    // Subsequent online probes produce NO bogus ServerCameOnline alert.
    assert_eq!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((21, 64)), 3_060)),
        ObservationOutcome::NoTransition
    );
    assert_eq!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((22, 64)), 3_090)),
        ObservationOutcome::NoTransition
    );
    assert!(tracker.active_alerts().is_empty());

    // Two consecutive offline probes DO transition baseline to Offline; then 2 online probes alert.
    tracker.ingest_observation(&ServerObservation::offline(ep, 3_120));
    tracker.ingest_observation(&ServerObservation::offline(ep, 3_150));
    assert_eq!(
        tracker.watch_runtime(ep).unwrap().baseline,
        ServerBaselineState::Offline
    );
    tracker.ingest_observation(&direct_obs(ep, true, Some((5, 64)), 3_180));
    assert!(matches!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((6, 64)), 3_210)),
        ObservationOutcome::AlertFired(a) if a.kind == AvailabilityAlertKind::ServerCameOnline
    ));
}

#[test]
fn cooldown_suppresses_repeat_alerts_until_window_expires() {
    let prefs = AlertPreferences {
        cooldown_secs: DEFAULT_COOLDOWN_SECS,
        ..Default::default()
    };
    let mut tracker = AvailabilityAlertTracker::new(prefs);
    let ep = "198.51.100.12:30120";
    tracker
        .set_watch(WatchedServerRule::new(ep, "Busy RP").unwrap())
        .unwrap();

    // Baseline Full -> 2 open polls -> fires at t = 4_060.
    tracker.ingest_observation(&direct_obs(ep, true, Some((64, 64)), 4_000));
    tracker.ingest_observation(&direct_obs(ep, true, Some((63, 64)), 4_030));
    assert!(matches!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((63, 64)), 4_060)),
        ObservationOutcome::AlertFired(_)
    ));

    // Server fills back up and opens again 90s later (< 300s cooldown) -> suppressed!
    tracker.ingest_observation(&direct_obs(ep, true, Some((64, 64)), 4_090));
    tracker.ingest_observation(&direct_obs(ep, true, Some((63, 64)), 4_120));
    assert!(matches!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((63, 64)), 4_150)),
        ObservationOutcome::SuppressedCooldown { remaining_secs } if remaining_secs == 210
    ));
    assert_eq!(tracker.watch_runtime(ep).unwrap().cooldown_suppressions, 1);

    // After cooldown expires (t >= 4_360), full -> 2 open samples fires again!
    tracker.ingest_observation(&direct_obs(ep, true, Some((64, 64)), 4_360));
    tracker.ingest_observation(&direct_obs(ep, true, Some((63, 64)), 4_390));
    assert!(matches!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((62, 64)), 4_420)),
        ObservationOutcome::AlertFired(_)
    ));
}

#[test]
fn dismissal_disarms_watch_until_user_rearms() {
    let mut tracker = AvailabilityAlertTracker::default();
    let ep = "198.51.100.13:30120";
    tracker
        .set_watch(WatchedServerRule::new(ep, "Dismiss Test").unwrap())
        .unwrap();

    // Trigger initial alert.
    tracker.ingest_observation(&direct_obs(ep, true, Some((64, 64)), 5_000));
    tracker.ingest_observation(&direct_obs(ep, true, Some((63, 64)), 5_030));
    let alert_id = match tracker.ingest_observation(&direct_obs(ep, true, Some((62, 64)), 5_060)) {
        ObservationOutcome::AlertFired(a) => a.alert_id,
        other => panic!("expected alert, got {other:?}"),
    };

    // Dismissing disarms the server rule!
    tracker.dismiss_alert(alert_id).unwrap();
    assert!(!tracker.watch_rule(ep).unwrap().armed);
    assert!(tracker.active_alerts().is_empty());

    // Even well past cooldown, transitions are ignored while disarmed.
    assert_eq!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((64, 64)), 6_000)),
        ObservationOutcome::IgnoredDisarmed
    );
    assert_eq!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((60, 64)), 6_030)),
        ObservationOutcome::IgnoredDisarmed
    );
    assert_eq!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((60, 64)), 6_060)),
        ObservationOutcome::IgnoredDisarmed
    );
    assert!(tracker.active_alerts().is_empty());

    // User explicitly re-arms -> alerts work again!
    assert!(tracker.rearm_watch(ep));
    assert!(tracker.watch_rule(ep).unwrap().armed);
    tracker.ingest_observation(&direct_obs(ep, true, Some((64, 64)), 6_100));
    tracker.ingest_observation(&direct_obs(ep, true, Some((61, 64)), 6_130));
    assert!(matches!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((60, 64)), 6_160)),
        ObservationOutcome::AlertFired(_)
    ));
}

#[test]
fn stale_and_skewed_directory_heartbeats_never_trigger_or_confirm_alerts() {
    let mut tracker = AvailabilityAlertTracker::default();
    let ep = "198.51.100.14:30120";
    tracker
        .set_watch(WatchedServerRule::new(ep, "Directory RP").unwrap())
        .unwrap();

    // Establish baseline as Offline via direct probe.
    tracker.ingest_observation(&ServerObservation::offline(ep, 10_000));

    // 1. Stale directory heartbeat (age 120s > 90s default) -> rejected.
    let stale_old = directory_obs(ep, 12, 64, 10_000 - DEFAULT_STALE_HEARTBEAT_SECS - 30, 10_000);
    assert_eq!(
        tracker.ingest_observation(&stale_old),
        ObservationOutcome::IgnoredStale(ObservationFreshness::StaleHeartbeat {
            age_secs: 120,
            max_age_secs: DEFAULT_STALE_HEARTBEAT_SECS,
        })
    );

    // 2. Missing heartbeat timestamp (0) -> rejected.
    let missing_ts = directory_obs(ep, 12, 64, 0, 10_010);
    assert_eq!(
        tracker.ingest_observation(&missing_ts),
        ObservationOutcome::IgnoredStale(ObservationFreshness::MissingHeartbeatTimestamp)
    );

    // 3. Far-future skewed heartbeat timestamp -> rejected.
    let future_ts = directory_obs(ep, 12, 64, 10_020 + MAX_FUTURE_SKEW_SECS + 50, 10_020);
    assert_eq!(
        tracker.ingest_observation(&future_ts),
        ObservationOutcome::IgnoredStale(ObservationFreshness::FutureHeartbeatSkew {
            ahead_secs: MAX_FUTURE_SKEW_SECS + 50,
        })
    );

    // 4. Invalid capacity (players > max_players) -> rejected.
    let bad_cap = directory_obs(ep, 70, 64, 10_025, 10_030);
    assert_eq!(
        tracker.ingest_observation(&bad_cap),
        ObservationOutcome::IgnoredStale(ObservationFreshness::InvalidCapacity {
            players: 70,
            max_players: 64,
        })
    );

    // 5. One fresh sample + one stale sample MUST NOT fire an alert!
    let fresh_1 = directory_obs(ep, 12, 64, 10_035, 10_040);
    assert!(matches!(
        tracker.ingest_observation(&fresh_1),
        ObservationOutcome::PendingConfirmation { count: 1, .. }
    ));
    let stale_mid = directory_obs(ep, 12, 64, 9_800, 10_050);
    assert!(matches!(
        tracker.ingest_observation(&stale_mid),
        ObservationOutcome::IgnoredStale(ObservationFreshness::StaleHeartbeat { .. })
    ));
    assert!(tracker.active_alerts().is_empty());

    // 6. If the gap after confirmation #1 exceeds stale_heartbeat_secs, confirmation #1 expires
    //    so a much later fresh sample only reaches count 1 (does not fire prematurely).
    let much_later_fresh = directory_obs(ep, 14, 64, 10_200, 10_210);
    assert_eq!(
        tracker.ingest_observation(&much_later_fresh),
        ObservationOutcome::PendingConfirmation {
            kind: AvailabilityAlertKind::ServerCameOnline,
            count: 1,
            required: 2,
        }
    );

    // 7. A second timely fresh directory heartbeat completes confirmation -> fires!
    let timely_second = directory_obs(ep, 15, 64, 10_235, 10_240);
    assert!(matches!(
        tracker.ingest_observation(&timely_second),
        ObservationOutcome::AlertFired(a) if a.kind == AvailabilityAlertKind::ServerCameOnline
    ));
    assert_eq!(tracker.watch_runtime(ep).unwrap().stale_samples_ignored, 5);
}

#[test]
fn join_from_notification_requires_explicit_two_step_confirmation() {
    let mut tracker = AvailabilityAlertTracker::default();
    let ep = "198.51.100.15:30120";
    tracker
        .set_watch(WatchedServerRule::new(ep, "Confirm City").unwrap())
        .unwrap();

    tracker.ingest_observation(&ServerObservation::offline(ep, 20_000));
    tracker.ingest_observation(&direct_obs(ep, true, Some((10, 64)), 20_030));
    let alert = match tracker.ingest_observation(&direct_obs(ep, true, Some((11, 64)), 20_060)) {
        ObservationOutcome::AlertFired(a) => a,
        other => panic!("expected alert, got {other:?}"),
    };

    // Attempting to confirm join without first requesting confirmation fails!
    assert_eq!(
        tracker.confirm_join_from_alert(alert.alert_id, "any-token", 20_061),
        Err(AlertError::ConfirmationNotRequested(alert.alert_id))
    );

    // Step 1: user clicks notification -> receives explicit confirmation prompt (no ConnectTarget yet).
    let challenge = tracker
        .request_join_from_alert(alert.alert_id, 20_065)
        .unwrap();
    assert!(challenge.prompt.contains("Confirm City"));
    assert!(challenge.prompt.contains(ep));
    assert_eq!(challenge.confirmation_token.len(), 32);

    // Wrong token fails.
    assert_eq!(
        tracker.confirm_join_from_alert(alert.alert_id, "00000000000000000000000000000000", 20_070),
        Err(AlertError::InvalidConfirmationToken(alert.alert_id))
    );

    // Cancel restores Active state and invalidates token.
    assert!(tracker.cancel_join_confirmation(alert.alert_id));
    assert_eq!(
        tracker.confirm_join_from_alert(alert.alert_id, &challenge.confirmation_token, 20_071),
        Err(AlertError::ConfirmationNotRequested(alert.alert_id))
    );

    // Request again and test expiration.
    let expiring = tracker
        .request_join_from_alert(alert.alert_id, 20_100)
        .unwrap();
    assert_eq!(
        tracker.confirm_join_from_alert(
            alert.alert_id,
            &expiring.confirmation_token,
            expiring.expires_at_unix + 1
        ),
        Err(AlertError::ConfirmationExpired(alert.alert_id))
    );

    // Request fresh confirmation and complete explicit confirmation -> returns validated ConnectTarget.
    let valid = tracker
        .request_join_from_alert(alert.alert_id, 20_200)
        .unwrap();
    let confirmed = tracker
        .confirm_join_from_alert(alert.alert_id, &valid.confirmation_token, 20_210)
        .unwrap();
    assert_eq!(confirmed.endpoint, ep);
    assert_eq!(confirmed.connect_target.to_server_addr(), ep);

    // Token replay after join fails.
    assert_eq!(
        tracker.confirm_join_from_alert(alert.alert_id, &valid.confirmation_token, 20_211),
        Err(AlertError::ConfirmationNotRequested(alert.alert_id))
    );
    // Requesting join again on an already-joined alert fails.
    assert_eq!(
        tracker.request_join_from_alert(alert.alert_id, 20_212),
        Err(AlertError::AlertInactive(alert.alert_id))
    );
}

#[test]
fn preferences_quiet_hours_min_free_slots_and_desktop_notifier_gating() {
    // Confirmation samples cannot be configured below 2.
    let clamped = AlertPreferences {
        confirmation_samples: 0,
        cooldown_secs: 1,
        stale_heartbeat_secs: 1,
        min_free_slots: 0,
        quiet_hours_enabled: true,
        quiet_hours_start_utc: 23,
        quiet_hours_end_utc: 7,
        desktop_notifications: true,
        ..Default::default()
    }
    .sanitized();
    assert_eq!(clamped.confirmation_samples, MIN_CONFIRMATION_SAMPLES);
    assert_eq!(clamped.cooldown_secs, 30);
    assert_eq!(clamped.stale_heartbeat_secs, 15);
    assert_eq!(clamped.min_free_slots, 1);

    // Quiet hours wrap-around (23:00..07:00 UTC).
    assert!(clamped.is_quiet_hour(23 * 3600 + 10)); // 23:00 UTC
    assert!(clamped.is_quiet_hour(3 * 3600 + 10)); // 03:00 UTC
    assert!(!clamped.is_quiet_hour(7 * 3600 + 10)); // 07:00 UTC (end exclusive)
    assert!(!clamped.is_quiet_hour(14 * 3600)); // 14:00 UTC

    let mut tracker = AvailabilityAlertTracker::new(AlertPreferences {
        desktop_notifications: false,
        quiet_hours_enabled: true,
        quiet_hours_start_utc: 23,
        quiet_hours_end_utc: 7,
        ..Default::default()
    });
    let ep = "198.51.100.16:30120";
    let mut rule = WatchedServerRule::new(ep, "Squad\r\nServer\t01").unwrap();
    rule.min_free_slots_override = Some(3);
    tracker.set_watch(rule).unwrap();

    // Baseline full at 12:00 UTC (outside quiet hours).
    let noon = 12 * 3600;
    tracker.ingest_observation(&direct_obs(ep, true, Some((64, 64)), noon));

    // Only 2 free slots (62/64) does NOT trigger because override requires 3 free slots!
    assert_eq!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((62, 64)), noon + 30)),
        ObservationOutcome::NoTransition
    );
    assert_eq!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((62, 64)), noon + 60)),
        ObservationOutcome::NoTransition
    );

    // During quiet hours (02:00 UTC), 3 free slots are suppressed.
    let quiet_time = 26 * 3600; // day 1 02:00 UTC
    assert_eq!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((60, 64)), quiet_time)),
        ObservationOutcome::IgnoredDisabledOrQuiet
    );

    // Outside quiet hours (10:00 UTC next day), 2 samples with >=3 free slots fire!
    let morning = 34 * 3600; // day 1 10:00 UTC
    tracker.ingest_observation(&direct_obs(ep, true, Some((61, 64)), morning));
    let alert = match tracker.ingest_observation(&direct_obs(ep, true, Some((60, 64)), morning + 30)) {
        ObservationOutcome::AlertFired(a) => a,
        other => panic!("expected alert, got {other:?}"),
    };

    // Desktop notifier is NOT called when desktop_notifications = false.
    let recorder = RecordingNotifier::new();
    assert_eq!(
        tracker.dispatch_desktop_notifications(std::slice::from_ref(&alert), morning + 30, &recorder),
        0
    );
    assert!(recorder.take().is_empty());

    // Enable desktop notifications -> dispatches sanitized payload with zero control chars.
    let mut prefs = tracker.preferences().clone();
    prefs.desktop_notifications = true;
    tracker.set_preferences(prefs);
    assert_eq!(
        tracker.dispatch_desktop_notifications(std::slice::from_ref(&alert), morning + 30, &recorder),
        1
    );
    let sent = recorder.take();
    assert_eq!(sent.len(), 1);
    assert!(!sent[0].title.chars().any(|c| c.is_control()));
    assert!(!sent[0].body.chars().any(|c| c.is_control()));

    // Verify WindowsDesktopNotifier uses env vars (never string interpolation) and Noop works.
    assert!(WindowsDesktopNotifier::windows_script().contains("$env:AMERICASM_NOTIFY_TITLE"));
    assert!(WindowsDesktopNotifier::windows_script().contains("$env:AMERICASM_NOTIFY_BODY"));
    assert!(NoopDesktopNotifier.send(&sent[0]).is_ok());
}

#[test]
fn favorite_sync_bounds_persistence_and_sp_isolation_guard() {
    let mut tracker = AvailabilityAlertTracker::default();
    let entries = vec![
        HubServerEntry {
            endpoint: "198.51.100.20:30120".to_owned(),
            name: "Fav Alpha".to_owned(),
            favorite: true,
            online: Some(false),
            ..Default::default()
        },
        HubServerEntry {
            endpoint: "198.51.100.21:30120".to_owned(),
            name: "Not Fav".to_owned(),
            favorite: false,
            online: Some(false),
            ..Default::default()
        },
    ];

    let mut heartbeats = BTreeMap::new();
    heartbeats.insert("198.51.100.20:30120".to_owned(), 30_000);
    let fired = tracker.ingest_hub_snapshot(&entries, 30_000, &heartbeats);
    assert!(fired.is_empty());
    assert_eq!(tracker.watched_servers().len(), 1);
    assert_eq!(tracker.watched_servers()[0].endpoint, "198.51.100.20:30120");

    // Persistence round-trip under isolated `<target>/data-mp/availability_alerts.json`.
    let temp = unique_temp_dir("persist");
    let save_path = availability_alerts_path_for_target(&temp).unwrap();
    assert!(save_path.ends_with(Path::new("data-mp").join(AVAILABILITY_ALERTS_FILENAME)));

    let prefs = AlertPreferences {
        desktop_notifications: true,
        cooldown_secs: 420,
        quiet_hours_enabled: true,
        quiet_hours_start_utc: 22,
        quiet_hours_end_utc: 6,
        ..Default::default()
    };
    tracker.set_preferences(prefs);

    let mut custom = WatchedServerRule::new("198.51.100.22:30120", "Quoted \"RP\" \\ West").unwrap();
    custom.min_free_slots_override = Some(4);
    custom.armed = false;
    tracker.set_watch(custom.clone()).unwrap();

    let snapshot = tracker.to_snapshot();
    save_alert_config(&save_path, &snapshot).unwrap();
    let loaded = load_alert_config(&save_path).unwrap();
    assert_eq!(loaded, snapshot);

    // SP isolation guard rejects writing inside SP data\ or outside data-mp\.
    let forbidden = temp.join("data").join(AVAILABILITY_ALERTS_FILENAME);
    assert!(save_alert_config(&forbidden, &AlertConfigSnapshot::default()).is_err());

    let _ = std::fs::remove_dir_all(&temp);

    // Watchlist hard cap enforcement.
    let mut cap_tracker = AvailabilityAlertTracker::default();
    for i in 0..MAX_WATCHED_SERVERS {
        let ep = format!("198.51.100.{}:{}", 1 + (i % 200), 30120 + i);
        cap_tracker
            .set_watch(WatchedServerRule::new(&ep, &format!("Server {i}")).unwrap())
            .unwrap();
    }
    let overflow = WatchedServerRule::new("198.51.100.250:39999", "Overflow").unwrap();
    assert_eq!(cap_tracker.set_watch(overflow), Err(AlertError::WatchLimitReached));

    // Bounded history cap enforcement.
    let mut hist_tracker = AvailabilityAlertTracker::new(AlertPreferences {
        cooldown_secs: 30,
        ..Default::default()
    });
    let ep = "198.51.100.99:30120";
    hist_tracker
        .set_watch(WatchedServerRule::new(ep, "History Cap").unwrap())
        .unwrap();
    let mut t = 40_000u64;
    hist_tracker.ingest_observation(&direct_obs(ep, true, Some((64, 64)), t));
    for _ in 0..(MAX_ALERT_HISTORY + 10) {
        t += 40;
        hist_tracker.ingest_observation(&direct_obs(ep, true, Some((63, 64)), t));
        t += 20;
        hist_tracker.ingest_observation(&direct_obs(ep, true, Some((63, 64)), t));
        t += 40;
        hist_tracker.ingest_observation(&direct_obs(ep, true, Some((64, 64)), t));
    }
    assert_eq!(hist_tracker.alert_history().len(), MAX_ALERT_HISTORY);
}

#[test]
fn refresh_update_wan_ping_disabled_server_does_not_false_flap_offline() {
    let mut tracker = AvailabilityAlertTracker::default();
    let ep = "198.51.100.30:30120";
    tracker
        .set_watch(WatchedServerRule::new(ep, "WAN-Closed Public RP").unwrap())
        .unwrap();

    let make_listing = |players: u16, last_seen: u64| ServerListing {
        server_id: "wan-closed".to_owned(),
        name: "WAN-Closed Public RP".to_owned(),
        endpoint: ep.to_owned(),
        profile: ServerProfile::High,
        players,
        max_players: 64,
        tags: vec!["rp".to_owned()],
        last_seen_unix: last_seen,
        ..ServerListing::default()
    };

    // Fresh directory heartbeat establishes OnlineOpen baseline.
    let discovered = Update::Discovered {
        generation: 1,
        scope: americasm_installer::hub::refresh::DiscoveryScope::Both,
        listings: vec![make_listing(20, 50_000)],
        local: vec![],
        directory_failed: false,
        lan_failed: false,
    };
    assert!(tracker.ingest_refresh_update(&discovered, 50_005).is_empty());
    assert_eq!(
        tracker.watch_runtime(ep).unwrap().baseline,
        ServerBaselineState::OnlineOpen {
            players: 20,
            max_players: 64,
        }
    );

    // Unanswered WAN UDP probes while directory heartbeat is still fresh MUST NOT mark offline!
    let status_err = Update::Status(vec![Err(ep.to_owned())]);
    assert!(tracker.ingest_refresh_update(&status_err, 50_010).is_empty());
    assert!(tracker.ingest_refresh_update(&status_err, 50_040).is_empty());
    assert_eq!(
        tracker.watch_runtime(ep).unwrap().baseline,
        ServerBaselineState::OnlineOpen {
            players: 20,
            max_players: 64,
        }
    );

    // Next fresh directory listing does NOT produce a bogus ServerCameOnline alert.
    let discovered_2 = Update::Discovered {
        generation: 2,
        scope: americasm_installer::hub::refresh::DiscoveryScope::Both,
        listings: vec![make_listing(22, 50_060)],
        local: vec![],
        directory_failed: false,
        lan_failed: false,
    };
    assert!(tracker.ingest_refresh_update(&discovered_2, 50_065).is_empty());
    assert!(tracker.active_alerts().is_empty());

    // Once directory heartbeat expires (> stale_heartbeat_secs), 2 unanswered UDP probes DO mark Offline.
    let expired_t = 50_060 + DEFAULT_STALE_HEARTBEAT_SECS + 10;
    tracker.ingest_refresh_update(&status_err, expired_t);
    tracker.ingest_refresh_update(&status_err, expired_t + 30);
    assert_eq!(
        tracker.watch_runtime(ep).unwrap().baseline,
        ServerBaselineState::Offline
    );
}

#[test]
fn refresh_update_directory_outage_keeps_baselines_and_processes_lan() {
    let mut tracker = AvailabilityAlertTracker::default();
    let wan_ep = "198.51.100.31:30120";
    let lan_ep = "127.0.0.1:30120";
    tracker
        .set_watch(WatchedServerRule::new(wan_ep, "WAN Server").unwrap())
        .unwrap();
    tracker
        .set_watch(WatchedServerRule::new(lan_ep, "LAN Server").unwrap())
        .unwrap();

    // Establish WAN as online and LAN as offline.
    tracker.ingest_observation(&direct_obs(wan_ep, true, Some((10, 64)), 60_000));
    tracker.ingest_observation(&ServerObservation::offline(lan_ep, 60_000));

    let lan_entry = LanDiscoveryEntry {
        addr: lan_ep.parse().unwrap(),
        profile: ServerProfile::High,
        players: 4,
        max_players: 32,
        name: "LAN Server".to_owned(),
        rtt_ms: 2,
    };

    // Directory outage with fresh LAN discovery (2 confirmations).
    let outage_1 = Update::Discovered {
        generation: 1,
        scope: americasm_installer::hub::refresh::DiscoveryScope::Both,
        listings: vec![],
        local: vec![lan_entry.clone()],
        directory_failed: true,
        lan_failed: false,
    };
    assert!(tracker.ingest_refresh_update(&outage_1, 60_030).is_empty());
    let outage_2 = Update::Discovered {
        generation: 2,
        scope: americasm_installer::hub::refresh::DiscoveryScope::Both,
        listings: vec![],
        local: vec![lan_entry],
        directory_failed: true,
        lan_failed: false,
    };
    let fired = tracker.ingest_refresh_update(&outage_2, 60_060);
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].endpoint, lan_ep);
    assert_eq!(fired[0].kind, AvailabilityAlertKind::ServerCameOnline);
    // WAN baseline remained untouched during directory outage.
    assert_eq!(
        tracker.watch_runtime(wan_ep).unwrap().baseline,
        ServerBaselineState::OnlineOpen {
            players: 10,
            max_players: 64,
        }
    );
}

#[test]
fn favorite_toggle_adds_and_removes_auto_watch_without_dropping_explicit_rules() {
    let mut tracker = AvailabilityAlertTracker::default();
    let auto_ep = "198.51.100.40:30120";
    let explicit_ep = "198.51.100.41:30120";

    // Favoriting auto-adds watch rule.
    assert!(
        tracker
            .on_favorite_toggled(auto_ep, "Auto Fav", true)
            .unwrap()
    );
    assert!(tracker.watch_rule(auto_ep).unwrap().auto_watched_favorite);

    // Unfavoriting removes auto-watched rule.
    assert!(
        tracker
            .on_favorite_toggled(auto_ep, "Auto Fav", false)
            .unwrap()
    );
    assert!(tracker.watch_rule(auto_ep).is_none());

    // Explicit watch rule is NOT removed when unfavorited.
    tracker
        .set_watch(WatchedServerRule::new(explicit_ep, "Explicit Watch").unwrap())
        .unwrap();
    assert!(!tracker.watch_rule(explicit_ep).unwrap().auto_watched_favorite);
    assert!(
        !tracker
            .on_favorite_toggled(explicit_ep, "Explicit Watch", false)
            .unwrap()
    );
    assert!(tracker.watch_rule(explicit_ep).is_some());
}

#[test]
fn dismissal_disarms_only_target_server_not_other_watched_servers() {
    let mut tracker = AvailabilityAlertTracker::default();
    let ep_a = "198.51.100.50:30120";
    let ep_b = "198.51.100.51:30120";
    tracker
        .set_watch(WatchedServerRule::new(ep_a, "Server A").unwrap())
        .unwrap();
    tracker
        .set_watch(WatchedServerRule::new(ep_b, "Server B").unwrap())
        .unwrap();

    tracker.ingest_observation(&ServerObservation::offline(ep_a, 70_000));
    tracker.ingest_observation(&ServerObservation::offline(ep_b, 70_000));

    tracker.ingest_observation(&direct_obs(ep_a, true, Some((5, 64)), 70_030));
    let alert_a = match tracker.ingest_observation(&direct_obs(ep_a, true, Some((6, 64)), 70_060)) {
        ObservationOutcome::AlertFired(a) => a,
        other => panic!("expected alert for A, got {other:?}"),
    };

    // Dismissing A disarms ONLY A.
    tracker.dismiss_alert(alert_a.alert_id).unwrap();
    assert!(!tracker.watch_rule(ep_a).unwrap().armed);
    assert!(tracker.watch_rule(ep_b).unwrap().armed);

    // Server B still fires normally!
    tracker.ingest_observation(&direct_obs(ep_b, true, Some((5, 64)), 70_090));
    assert!(matches!(
        tracker.ingest_observation(&direct_obs(ep_b, true, Some((6, 64)), 70_120)),
        ObservationOutcome::AlertFired(a) if a.endpoint == ep_b
    ));
}

#[test]
fn corrupted_deeply_nested_oversized_and_utf8_configs_handled_safely() {
    // Corrupted JSON rejected cleanly.
    assert!(parse_alert_config_json("not json").is_err());
    assert!(parse_alert_config_json("{\"preferences\": ").is_err());
    assert!(parse_alert_config_json("[]").is_err());
    assert!(parse_alert_config_json("{} trailing").is_err());

    // Deeply nested JSON bounded by MAX_DEPTH (no stack overflow).
    let deep = format!("{}{}", "[".repeat(64), "]".repeat(64));
    assert!(parse_alert_config_json(&deep).is_err());

    // Oversized file rejected before reading.
    let temp = unique_temp_dir("oversized");
    let path = availability_alerts_path_for_target(&temp).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, vec![b' '; MAX_ALERTS_FILE_BYTES + 1]).unwrap();
    assert!(load_alert_config(&path).is_err());

    // Multi-byte UTF-8 server name round-trips cleanly.
    let mut tracker = AvailabilityAlertTracker::default();
    tracker
        .set_watch(WatchedServerRule::new("198.51.100.60:30120", "Café — West Coast").unwrap())
        .unwrap();
    let snap = tracker.to_snapshot();
    save_alert_config(&path, &snap).unwrap();
    let reloaded = load_alert_config(&path).unwrap();
    assert_eq!(reloaded.watched_servers[0].display_name, "Café — West Coast");

    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn banner_view_model_uses_flat_industrial_design_tokens_and_english_copy() {
    let mut tracker = AvailabilityAlertTracker::default();
    let ep = "198.51.100.70:30120";
    tracker
        .set_watch(WatchedServerRule::new(ep, "Harbor RP").unwrap())
        .unwrap();

    // Online alert view model.
    tracker.ingest_observation(&ServerObservation::offline(ep, 80_000));
    tracker.ingest_observation(&direct_obs(ep, true, Some((64, 64)), 80_030));
    let online_alert = match tracker.ingest_observation(&direct_obs(ep, true, Some((64, 64)), 80_060))
    {
        ObservationOutcome::AlertFired(a) => a,
        other => panic!("expected ServerCameOnline alert, got {other:?}"),
    };
    let online_vm = AlertBannerViewModel::from_alert(&online_alert);
    assert_eq!(online_vm.badge_label, "ONLINE");
    assert_eq!(online_vm.accent_rgb, TOKEN_STATUS_OK);
    assert_eq!(online_vm.surface_rgb, TOKEN_BG_SURFACE);
    assert_eq!(online_vm.border_rgb, TOKEN_BORDER);
    assert_eq!(online_vm.cta_rgb, TOKEN_ACCENT_PLAY);
    assert_eq!(online_vm.primary_action_label, "Join Server");
    assert_eq!(online_vm.secondary_action_label, "Dismiss");

    // Explicit join confirmation view model.
    let pending = tracker
        .request_join_from_alert(online_alert.alert_id, 80_065)
        .unwrap();
    let confirm_vm = JoinConfirmationViewModel::from_pending(&pending);
    assert_eq!(confirm_vm.heading, "Confirm Server Join");
    assert_eq!(confirm_vm.confirm_label, "Confirm Join");
    assert_eq!(confirm_vm.cancel_label, "Cancel");
    assert_eq!(confirm_vm.confirm_cta_rgb, TOKEN_ACCENT_PLAY);
    tracker.cancel_join_confirmation(online_alert.alert_id);

    // Because server came online FULL (64/64), baseline is OnlineFull — after cooldown, opening
    // slots triggers SlotAvailable with TOKEN_ACCENT_BLUE!
    let after_cooldown = 80_060 + DEFAULT_COOLDOWN_SECS + 10;
    tracker.ingest_observation(&direct_obs(ep, true, Some((62, 64)), after_cooldown));
    let slot_alert =
        match tracker.ingest_observation(&direct_obs(ep, true, Some((61, 64)), after_cooldown + 30))
        {
            ObservationOutcome::AlertFired(a) => a,
            other => panic!("expected SlotAvailable alert, got {other:?}"),
        };
    let slot_vm = AlertBannerViewModel::from_alert(&slot_alert);
    assert_eq!(slot_vm.badge_label, "SLOT OPEN");
    assert_eq!(slot_vm.accent_rgb, TOKEN_ACCENT_BLUE);
}

#[test]
fn out_of_order_observation_and_per_alert_type_preferences_enforced() {
    let mut tracker = AvailabilityAlertTracker::new(AlertPreferences {
        notify_server_online: false,
        notify_slot_available: true,
        ..Default::default()
    });
    let ep = "198.51.100.80:30120";
    tracker
        .set_watch(WatchedServerRule::new(ep, "Selective RP").unwrap())
        .unwrap();

    // Offline -> Online is suppressed when notify_server_online = false, yet baseline updates cleanly.
    tracker.ingest_observation(&ServerObservation::offline(ep, 90_000));
    assert_eq!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((64, 64)), 90_030)),
        ObservationOutcome::NoTransition
    );
    assert!(tracker.active_alerts().is_empty());

    // Out-of-order older observation is rejected as stale.
    assert!(matches!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((10, 64)), 90_010)),
        ObservationOutcome::IgnoredStale(ObservationFreshness::StaleHeartbeat { .. })
    ));

    // SlotAvailable STILL fires because notify_slot_available = true!
    tracker.ingest_observation(&direct_obs(ep, true, Some((62, 64)), 90_060));
    assert!(matches!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((61, 64)), 90_090)),
        ObservationOutcome::AlertFired(a) if matches!(a.kind, AvailabilityAlertKind::SlotAvailable { .. })
    ));

    // Master switch disabled suppresses all alerts.
    let mut disabled = tracker.preferences().clone();
    disabled.enabled = false;
    tracker.set_preferences(disabled);
    assert_eq!(
        tracker.ingest_observation(&direct_obs(ep, true, Some((64, 64)), 90_120)),
        ObservationOutcome::IgnoredDisabledOrQuiet
    );
}

#[test]
fn single_refresh_cycle_discovered_plus_udp_status_counts_as_one_confirmation() {
    let mut tracker = AvailabilityAlertTracker::default();
    let ep = "198.51.100.85:30120";
    tracker
        .set_watch(WatchedServerRule::new(ep, "Dual Probe RP").unwrap())
        .unwrap();

    // Establish baseline as Full (64/64).
    tracker.ingest_observation(&direct_obs(ep, true, Some((64, 64)), 100_000));

    let listing_open = |last_seen: u64| ServerListing {
        server_id: "dual-probe".to_owned(),
        name: "Dual Probe RP".to_owned(),
        endpoint: ep.to_owned(),
        profile: ServerProfile::High,
        players: 63,
        max_players: 64,
        tags: vec!["rp".to_owned()],
        last_seen_unix: last_seen,
        ..ServerListing::default()
    };
    let ping = |players: u16| HubPingResult {
        endpoint: ep.to_owned(),
        rtt_ms: 28,
        server_name: Some("Dual Probe RP".to_owned()),
        player_count: players,
        max_players: 64,
    };

    // Refresh cycle #1: Discovered (63/64) + follow-up UDP Status(Ok(63/64)) + Finished.
    // MUST count as at most 1 confirmation and fire ZERO alerts!
    let discovered_1 = Update::Discovered {
        generation: 1,
        scope: americasm_installer::hub::refresh::DiscoveryScope::Both,
        listings: vec![listing_open(100_025)],
        local: vec![],
        directory_failed: false,
        lan_failed: false,
    };
    assert!(tracker.ingest_refresh_update(&discovered_1, 100_030).is_empty());
    assert_eq!(
        tracker.watch_runtime(ep).unwrap().pending_slot_confirmations,
        1
    );

    let status_agree_1 = Update::Status(vec![Ok(ping(63))]);
    assert!(tracker.ingest_refresh_update(&status_agree_1, 100_030).is_empty());
    assert_eq!(
        tracker.watch_runtime(ep).unwrap().pending_slot_confirmations,
        1
    );
    assert!(tracker.active_alerts().is_empty());
    assert!(tracker.ingest_refresh_update(&Update::Finished, 100_031).is_empty());

    // Refresh cycle #2 with a NEW heartbeat confirms -> fires SlotAvailable once.
    let discovered_2 = Update::Discovered {
        generation: 2,
        scope: americasm_installer::hub::refresh::DiscoveryScope::Both,
        listings: vec![listing_open(100_055)],
        local: vec![],
        directory_failed: false,
        lan_failed: false,
    };
    let fired = tracker.ingest_refresh_update(&discovered_2, 100_060);
    assert_eq!(fired.len(), 1);
    assert_eq!(
        fired[0].kind,
        AvailabilityAlertKind::SlotAvailable {
            players: 63,
            max_players: 64,
            free_slots: 1,
        }
    );
    assert!(tracker.ingest_refresh_update(&status_agree_1, 100_060).is_empty());
    assert!(tracker.ingest_refresh_update(&Update::Finished, 100_061).is_empty());
    assert_eq!(tracker.active_alerts().len(), 1);
}

#[test]
fn single_refresh_cycle_disagreeing_udp_probe_resets_pending_confirmation_streak() {
    let mut tracker = AvailabilityAlertTracker::default();
    let ep = "198.51.100.86:30120";
    tracker
        .set_watch(WatchedServerRule::new(ep, "Fast Refill RP").unwrap())
        .unwrap();

    // Baseline Full (64/64).
    tracker.ingest_observation(&direct_obs(ep, true, Some((64, 64)), 110_000));

    // Refresh cycle #1: Directory reports 63/64, but live UDP probe 50ms later sees 64/64 (full)!
    let discovered = Update::Discovered {
        generation: 1,
        scope: americasm_installer::hub::refresh::DiscoveryScope::Both,
        listings: vec![ServerListing {
            server_id: "fast-refill".to_owned(),
            name: "Fast Refill RP".to_owned(),
            endpoint: ep.to_owned(),
            profile: ServerProfile::High,
            players: 63,
            max_players: 64,
            tags: vec!["rp".to_owned()],
            last_seen_unix: 110_025,
            ..ServerListing::default()
        }],
        local: vec![],
        directory_failed: false,
        lan_failed: false,
    };
    assert!(tracker.ingest_refresh_update(&discovered, 110_030).is_empty());
    assert_eq!(
        tracker.watch_runtime(ep).unwrap().pending_slot_confirmations,
        1
    );

    let disagreeing_udp = Update::Status(vec![Ok(HubPingResult {
        endpoint: ep.to_owned(),
        rtt_ms: 19,
        server_name: Some("Fast Refill RP".to_owned()),
        player_count: 64,
        max_players: 64,
    })]);
    assert!(tracker.ingest_refresh_update(&disagreeing_udp, 110_030).is_empty());
    assert_eq!(
        tracker.watch_runtime(ep).unwrap().pending_slot_confirmations,
        0
    );
    assert!(tracker.ingest_refresh_update(&Update::Finished, 110_031).is_empty());
    assert!(tracker.active_alerts().is_empty());
}

#[test]
fn unchanged_or_regressed_directory_heartbeat_cannot_double_confirm_or_regress() {
    let mut tracker = AvailabilityAlertTracker::default();
    let ep = "198.51.100.87:30120";
    tracker
        .set_watch(WatchedServerRule::new(ep, "Cached Mirror RP").unwrap())
        .unwrap();

    // Baseline Offline via direct probe.
    tracker.ingest_observation(&ServerObservation::offline(ep, 120_000));

    // Poll #1: Fresh directory heartbeat (last_seen_unix = 120_005) -> pending count 1.
    assert_eq!(
        tracker.ingest_observation(&directory_obs(ep, 10, 64, 120_005, 120_010)),
        ObservationOutcome::PendingConfirmation {
            kind: AvailabilityAlertKind::ServerCameOnline,
            count: 1,
            required: 2,
        }
    );
    assert_eq!(
        tracker.watch_runtime(ep).unwrap().last_fresh_directory_unix,
        Some(120_005)
    );

    // Poll #2: 15s later, directory returns the EXACT SAME cached heartbeat (120_005).
    // MUST return NoTransition and MUST NOT advance confirmation count past 1 or fire an alert!
    assert_eq!(
        tracker.ingest_observation(&directory_obs(ep, 10, 64, 120_005, 120_025)),
        ObservationOutcome::NoTransition
    );
    assert_eq!(
        tracker.watch_runtime(ep).unwrap().pending_online_confirmations,
        1
    );
    assert!(tracker.active_alerts().is_empty());

    // Poll #3: Lagging mirror returns an OLDER heartbeat (119_990 < 120_005).
    // MUST be rejected as IgnoredStale and MUST NOT regress last_fresh_directory_unix!
    assert_eq!(
        tracker.ingest_observation(&directory_obs(ep, 10, 64, 119_990, 120_030)),
        ObservationOutcome::IgnoredStale(ObservationFreshness::StaleHeartbeat {
            age_secs: 15,
            max_age_secs: DEFAULT_STALE_HEARTBEAT_SECS,
        })
    );
    assert_eq!(
        tracker.watch_runtime(ep).unwrap().last_fresh_directory_unix,
        Some(120_005)
    );
    assert_eq!(tracker.watch_runtime(ep).unwrap().stale_samples_ignored, 1);
    assert!(tracker.active_alerts().is_empty());

    // Poll #4: Genuine NEW heartbeat (120_035 > 120_005) completes 2nd confirmation -> fires!
    let outcome = tracker.ingest_observation(&directory_obs(ep, 12, 64, 120_035, 120_040));
    assert!(matches!(
        outcome,
        ObservationOutcome::AlertFired(a) if a.kind == AvailabilityAlertKind::ServerCameOnline
    ));
    assert_eq!(
        tracker.watch_runtime(ep).unwrap().last_fresh_directory_unix,
        Some(120_035)
    );
}
