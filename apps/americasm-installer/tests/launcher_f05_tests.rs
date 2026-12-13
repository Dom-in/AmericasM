//! Focused F05 availability-alert lifecycle regression tests mirroring the Direct2D
//! launcher's `State::toggle_favorite`, `State::apply_updates`, two-step join confirmation,
//! and dismissal-disarm persistence flows (pure offline, zero UI/window dependency).

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use americasm_installer::hub::alerts::{
    AlertBannerViewModel, AvailabilityAlertKind, AvailabilityAlertTracker,
    JoinConfirmationViewModel, availability_alerts_path_for_target, load_alert_config,
    save_alert_config,
};
use americasm_installer::hub::refresh::Update;
use americasm_installer::{
    HubPingResult, HubServerEntry, known_servers_path_for_target, load_hub_servers,
    set_hub_server_favorite,
};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "americasm_launcher_f05_{label}_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn launcher_favorite_toggle_arms_disarms_and_persists_f05_watch() {
    let dir = temp_dir("fav_toggle");
    let ks_path = known_servers_path_for_target(&dir).expect("known_servers path");
    let alerts_path = availability_alerts_path_for_target(&dir).expect("alerts path");

    let mut tracker = AvailabilityAlertTracker::default();
    let endpoint = "coastline.example:30120";

    // Favoriting persists known_servers.json and arms an auto-watched favorite rule.
    set_hub_server_favorite(&ks_path, endpoint, true, Some("Coastline Drift")).unwrap();
    tracker
        .on_favorite_toggled(endpoint, "Coastline Drift", true)
        .expect("arm auto-watch");
    save_alert_config(&alerts_path, &tracker.to_snapshot()).expect("persist alerts config");

    let reloaded_servers = load_hub_servers(&ks_path).expect("reload known_servers");
    assert!(
        reloaded_servers
            .iter()
            .any(|e| e.endpoint == endpoint && e.favorite)
    );
    let snap = load_alert_config(&alerts_path).expect("reload alerts config");
    assert!(
        snap.watched_servers
            .iter()
            .any(|w| w.endpoint == endpoint && w.auto_watched_favorite && w.armed),
        "favorite toggle must arm and persist auto-watched server rule"
    );

    // Unfavoriting removes the auto-watch rule and persists cleanly.
    set_hub_server_favorite(&ks_path, endpoint, false, Some("Coastline Drift")).unwrap();
    tracker
        .on_favorite_toggled(endpoint, "Coastline Drift", false)
        .expect("remove auto-watch");
    save_alert_config(&alerts_path, &tracker.to_snapshot()).expect("persist removal");

    let snap_after = load_alert_config(&alerts_path).expect("reload after unfavorite");
    assert!(
        !snap_after
            .watched_servers
            .iter()
            .any(|w| w.endpoint == endpoint),
        "unfavoriting an auto-watched server must remove its auto-watch rule"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn launcher_refresh_triggers_f05_alert_and_dismiss_disarms_watch_until_rearmed() {
    let dir = temp_dir("refresh_dismiss");
    let alerts_path = availability_alerts_path_for_target(&dir).expect("alerts path");
    let endpoint = "harbor.example:30120";

    let mut tracker = AvailabilityAlertTracker::default();
    let entries = vec![HubServerEntry {
        endpoint: endpoint.into(),
        name: "Harbor City RP".into(),
        favorite: true,
        ..Default::default()
    }];
    assert_eq!(tracker.sync_favorites_from_hub_entries(&entries), 1);

    // 1. Offline baseline -> silent (no alert).
    let fired0 = tracker.ingest_refresh_update(
        &Update::Status(vec![Err(endpoint.into())]),
        1_700_000_000,
    );
    tracker.ingest_refresh_update(&Update::Finished, 1_700_000_000);
    assert!(fired0.is_empty());

    // 2. First online confirmation -> debounced (requires 2 confirmations).
    let ping = HubPingResult {
        endpoint: endpoint.into(),
        rtt_ms: 24,
        server_name: Some("Harbor City RP".into()),
        player_count: 18,
        max_players: 64,
    };
    let fired1 = tracker.ingest_refresh_update(
        &Update::Status(vec![Ok(ping.clone())]),
        1_700_000_015,
    );
    tracker.ingest_refresh_update(&Update::Finished, 1_700_000_015);
    assert!(fired1.is_empty());

    // 3. Second online confirmation -> fires ServerCameOnline alert with Flat Industrial view model.
    let fired2 = tracker.ingest_refresh_update(
        &Update::Status(vec![Ok(ping.clone())]),
        1_700_000_030,
    );
    tracker.ingest_refresh_update(&Update::Finished, 1_700_000_030);
    assert_eq!(fired2.len(), 1);
    assert!(matches!(
        fired2[0].kind,
        AvailabilityAlertKind::ServerCameOnline
    ));
    let alert_id = fired2[0].alert_id;
    let banner = AlertBannerViewModel::from_alert(&fired2[0]);
    assert_eq!(banner.badge_label, "ONLINE");
    assert_eq!(banner.secondary_action_label, "Dismiss");

    // 4. Explicit two-step join confirmation: request -> cancel leaves alert dismissible, no direct launch.
    let pending = tracker
        .request_join_from_alert(alert_id, 1_700_000_035)
        .expect("request two-step join confirmation");
    let confirm_vm = JoinConfirmationViewModel::from_pending(&pending);
    assert_eq!(confirm_vm.confirm_label, "Confirm Join");
    assert!(tracker.cancel_join_confirmation(alert_id));

    // 5. Dismissal disarms the watch, persists disarmed state across reload, and suppresses re-alerts.
    tracker.dismiss_alert(alert_id).expect("dismiss alert");
    save_alert_config(&alerts_path, &tracker.to_snapshot()).expect("persist disarmed state");
    assert!(tracker.active_alerts().is_empty());
    assert!(
        !tracker
            .watch_rule(endpoint)
            .expect("rule retained")
            .armed
    );

    let mut reloaded = AvailabilityAlertTracker::from_snapshot(
        load_alert_config(&alerts_path).expect("reload disarmed config"),
    );
    assert!(!reloaded.watch_rule(endpoint).unwrap().armed);

    // Offline -> 2x online while disarmed must produce zero alerts.
    for (ts, online) in [
        (1_700_000_500, false),
        (1_700_000_520, false),
        (1_700_000_540, true),
        (1_700_000_560, true),
    ] {
        let upd = if online {
            Update::Status(vec![Ok(ping.clone())])
        } else {
            Update::Status(vec![Err(endpoint.into())])
        };
        let fired = reloaded.ingest_refresh_update(&upd, ts);
        reloaded.ingest_refresh_update(&Update::Finished, ts);
        assert!(
            fired.is_empty(),
            "disarmed watch must not fire again at ts={ts}"
        );
    }

    // Re-arming restores alert detection cleanly.
    assert!(reloaded.rearm_watch(endpoint));
    assert!(reloaded.watch_rule(endpoint).unwrap().armed);

    let _ = fs::remove_dir_all(&dir);
}
