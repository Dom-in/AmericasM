use super::*;

fn state(dpi: u32) -> HubWindowState {
    let mut state = HubWindowState {
        hwnd: null_mut(),
        search_edit: null_mut(),
        direct_edit: null_mut(),
        edit_bg_brush: null_mut(),
        icon_small: null_mut(),
        dpi,
        fonts: FontSet::create(dpi),
        target_dir: Some(PathBuf::from("Quick Play test profile")),
        known_servers_path: None,
        all_entries: vec![],
        filtered_entries: vec![],
        selected_endpoint: None,
        tab: HubTab::All,
        search_query: String::new(),
        direct_addr: String::new(),
        series_s_mode: false,
        status_line: "Pick a server and press Connect, or double-click it.".into(),
        status_is_error: false,
        hits: vec![],
        hovered: None,
        pressed: None,
        focus: None,
        focus_visible: false,
        tracking_mouse: false,
        suppress_edit_change: false,
        scroll: 0,
        updates: None,
        tab_counts: [0; 5],
        launched: None,
        alerts_config_path: None,
        alert_tracker: AvailabilityAlertTracker::default(),
        pending_alert_join: None,
        nav: HubNav::Servers,
        news_cache_path: None,
        news_feed: NewsFeed::builtin_fallback(),
        selected_news: 0,
        news_scroll_px: 0,
        news_max_scroll_px: 0,
        news_updates: None,
        preflight: preflight::evaluate_preflight(None, None),
        preflight_updates: None,
        direct_recents_scroll: 0,
        detail_endpoint: None,
        media_cache_dir: None,
        decoded_media: HashMap::new(),
        media_in_flight: HashMap::new(),
        media_updates: None,
        media_tx: None,
        anim: theme::HubAnimator::new(false),
        anim_timer_running: false,
        last_anim_tick: None,
        watched_endpoints: Vec::new(),
        cached_hero_bmp: None,
    };
    for (name, mode, n, ping) in [
        ("Harbor City", "Roleplay", 27, 38),
        ("Coastline", "Freeroam", 8, 24),
        ("Open Grid", "Race", 12, 72),
        ("Studio", "Sandbox", 2, 4),
        ("Sunset Circuit", "Drift", 11, 55),
    ] {
        state.all_entries.push(HubServerEntry {
            name: name.into(),
            gamemode: mode.into(),
            tags: if n == 27 {
                vec!["Whitelist".into(), "Proximity Voice".into()]
            } else {
                vec![mode.into()]
            },
            endpoint: format!("play{n}.example:30120"),
            listed: n != 2,
            lan: n == 2,
            favorite: n == 27,
            last_connected_unix: if n == 27 { 1 } else { 0 },
            online: Some(true),
            players: Some((n, 64)),
            ping_ms: Some(ping),
            description: (n == 27).then(|| {
                "Flagship coastal roleplay community with custom jobs and built-in voice.".into()
            }),
            website: (n == 27).then(|| "https://harborcity.example".into()),
            discord: (n == 27).then(|| "https://discord.gg/harborcity".into()),
            ..Default::default()
        });
    }
    state.refresh_filtered();
    state
}

#[test]
fn hub_tabs_fit_before_search_and_route_clicks_at_each_scale() {
    for dpi in [96, 120, 144, 192] {
        let mut st = state(dpi);
        let (w, h) = (st.s(HUB_CLIENT_W), st.s(HUB_CLIENT_H));
        // SAFETY: offscreen memory DC. No window, install or network access.
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            assert!(!dc.is_null());
            st.paint(dc, w, h);
            DeleteDC(dc);
        }
        let search = st.layout(w, h).search;
        let mut right = 0;
        for id in [
            HubControlId::TabAll,
            HubControlId::TabInternet,
            HubControlId::TabLan,
            HubControlId::TabFavorites,
            HubControlId::TabRecents,
        ] {
            let rect = st.hits.iter().find(|r| r.id == id).unwrap().rect;
            assert!(
                rect.left >= right && rect.right <= search.left,
                "overlap at {dpi} DPI"
            );
            right = rect.right;
            assert_eq!(
                st.hit_test((rect.left + rect.right) / 2, rect.top + 1),
                Some(id)
            );
        }
        st.handle_click(HubControlId::TabInternet);
        assert_eq!(st.filtered_entries.len(), 4);
        st.handle_click(HubControlId::TabLan);
        assert_eq!(st.filtered_entries.len(), 1);
        st.select_row(0);
        assert_eq!(st.direct_addr, "play2.example:30120");
        st.handle_click(HubControlId::TabFavorites);
        assert_eq!(st.filtered_entries[0].name, "Harbor City");
    }
}

fn offscreen(name: &str, w: i32, h: i32, paint: impl FnOnce(*mut core::ffi::c_void)) -> Vec<u8> {
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, GdiFlush,
    };
    // SAFETY: the display-compatible DC and its selected bitmap are local to this fixture.
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        assert!(!dc.is_null());
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let mut bits = null_mut();
        let dib = CreateDIBSection(
            dc,
            &raw const bmi,
            DIB_RGB_COLORS,
            &raw mut bits,
            null_mut(),
            0,
        );
        assert!(!dib.is_null() && !bits.is_null());
        let old = SelectObject(dc, dib);
        paint(dc);
        GdiFlush();
        let buf =
            std::slice::from_raw_parts(bits.cast::<u8>(), usize::try_from(w * h * 4).unwrap());
        if let Some(dir) = std::env::var_os("AMERICASM_UI_CAPTURE") {
            let frame = PathBuf::from(dir).join(format!("{name}-{w}x{h}.bgra"));
            std::fs::write(frame, buf).expect("save offscreen fixture");
        }
        let painted = buf.chunks_exact(4).any(|pixel| pixel[..3] != buf[..3]);
        let pixels = buf.to_vec();
        SelectObject(dc, old);
        DeleteObject(dib);
        DeleteDC(dc);
        assert!(painted, "empty offscreen frame");
        pixels
    }
}

#[test]
fn capture_offscreen_fixture() {
    let mut st = state(144);
    let (w, h) = (st.s(HUB_CLIENT_W), st.s(HUB_CLIENT_H));
    offscreen("quick-play", w, h, |dc| unsafe {
        st.paint(dc, w, h);
    });
    offscreen("quick-scroll", w, h, |dc| unsafe {
        use windows_sys::Win32::Graphics::Gdi::GdiFlush;
        // Exercise the same five visible rows near the end of a large directory.
        let sample = st.filtered_entries.clone();
        let count = if std::env::var_os("AMERICASM_UI_BENCH").is_some() {
            120
        } else {
            1
        };
        let vis = st.visible_server_rows_for_list(st.layout(w, h).list);
        for size in [vis, 5000] {
            st.filtered_entries = sample.iter().cycle().take(size).cloned().collect();
            st.scroll = size.saturating_sub(vis);
            let mut times = Vec::new();
            for frame in 0..count + 4 {
                let start = std::time::Instant::now();
                st.paint(dc, w, h);
                GdiFlush();
                if frame >= 4 {
                    times.push(start.elapsed().as_nanos());
                }
            }
            times.sort_unstable();
            println!(
                "quick_play size={size} p50_ns={} p95_ns={}",
                times[count / 2],
                times[count * 95 / 100]
            );
            let rows: Vec<_> = st
                .hits
                .iter()
                .filter_map(|hit| match hit.id {
                    HubControlId::RowSelect(idx) => Some(idx),
                    _ => None,
                })
                .collect();
            assert_eq!(rows, (size.saturating_sub(vis)..size).collect::<Vec<_>>());
        }
    });
}

#[test]
fn setup_pages_are_visible_offscreen() {
    for dpi in [96, 120, 144, 192] {
        check_setup(dpi);
    }
}

fn check_setup(dpi: u32) {
    let (w, h) = (scale(WIZARD_CLIENT_W, dpi), scale(WIZARD_CLIENT_H, dpi));
    let mut wizard = WizardState::new(None, vec![]);
    wizard.target_dir = PathBuf::from(r"C:\Games\Multiplayer");
    wizard.validation = FolderValidation::Valid {
        has_larp_exe: true,
        has_game_dir_txt: true,
        existing_version: None,
        summary: "Game folder found".into(),
    };
    wizard.detected_candidates = vec![wizard.target_dir.clone()];
    wizard.status_headline = "Installing client files".into();
    wizard.log_lines = vec![
        "Verifying download".into(),
        "Installing client files".into(),
    ];
    wizard.outcome = Some(WizardOutcome::Installed {
        version: env!("CARGO_PKG_VERSION").into(),
        blake3_short: "sample".into(),
        already_up_to_date: false,
        shortcuts_created: 1,
    });
    let mut setup = WizardWindowState {
        hwnd: null_mut(),
        edit_hwnd: null_mut(),
        edit_bg_brush: null_mut(),
        icon_small: null_mut(),
        dpi,
        fonts: FontSet::create(dpi),
        wizard,
        pubkey_override: None,
        force_install: false,
        display_progress: 62.0,
        hits: vec![],
        hovered: None,
        pressed: None,
        focus: None,
        focus_visible: false,
        tracking_mouse: false,
        suppress_edit_change: false,
        launch_after_close: false,
        launch_just_updated: false,
        open_hub_after_close: false,
        candidate_tags: vec!["Local"],
        details_copied: false,
        shortcut_summary: "Desktop".into(),
    };
    for page in [
        WizardPage::Welcome,
        WizardPage::InstallFolder,
        WizardPage::Progress,
        WizardPage::Complete,
    ] {
        setup.wizard.page = page;
        offscreen(&format!("setup-{page:?}"), w, h, |dc| {
            setup.paint(dc, mk_rect(0, 0, w, h))
        });
        for hit in &setup.hits {
            let r = hit.rect;
            assert!(
                r.left >= 0 && r.top >= 0 && r.right <= w && r.bottom <= h,
                "control outside {page:?}"
            );
        }
    }

    setup.wizard.page = WizardPage::Welcome;
    setup.wizard.mode = WizardMode::ExistingInstall {
        installed_version: Some(env!("CARGO_PKG_VERSION").into()),
        signature_valid: Some(true),
    };
    setup.wizard.action = WizardAction::Update;
    offscreen("maintenance", w, h, |dc| {
        setup.paint(dc, mk_rect(0, 0, w, h))
    });
    let (w, h) = (scale(SPLASH_CLIENT_W, dpi), scale(SPLASH_CLIENT_H, dpi));
    let mut splash = SplashState {
        hwnd: null_mut(),
        icon: null_mut(),
        dpi,
        fonts: FontSet::create(dpi),
        target_dir: PathBuf::new(),
        pubkey_override: None,
        connect_target: None,
        check_updates: false,
        target_pct: 65,
        display_pct: 65.0,
        status: "Starting the game".into(),
        note: None,
        watching: false,
        pending_watch: None,
        error_message: None,
        game_closed: false,
        details_copied: false,
        hits: vec![],
        hovered: None,
        pressed: None,
        focus: None,
        focus_visible: false,
        tracking_mouse: false,
    };
    offscreen("launch", w, h, |dc| unsafe {
        splash.paint(dc, w, h);
    });
    splash.error_message = Some("Launch failed".into());
    splash.game_closed = true;
    offscreen("launch-error", w, h, |dc| unsafe {
        splash.paint(dc, w, h);
    });
}

#[test]
fn status_refresh_does_not_cancel_a_click_on_an_unchanged_row() {
    let mut st = state(96);
    let id = HubControlId::RowSelect(1);
    st.pressed = Some(id);
    let (tx, rx) = std::sync::mpsc::channel();
    st.updates = Some(rx);
    tx.send(Update::Status(vec![Err(st.all_entries[0]
        .endpoint
        .clone())]))
        .unwrap();
    st.apply_updates();
    assert_eq!(st.pressed, Some(id));
    tx.send(Update::Discovered {
        generation: 1,
        scope: americasm_installer::hub::refresh::DiscoveryScope::Both,
        listings: vec![],
        local: vec![],
        directory_failed: false,
        lan_failed: false,
    })
    .unwrap();
    st.apply_updates();
    assert_eq!(st.pressed, None);
    assert_eq!(st.filtered_entries.len(), 1);
    assert_eq!(st.filtered_entries[0].name, "Harbor City");
}

#[test]
fn directory_failure_retains_cached_internet_rows_without_stale_counts() {
    let mut st = state(96);
    let (tx, rx) = std::sync::mpsc::channel();
    st.updates = Some(rx);
    tx.send(Update::Discovered {
        generation: 1,
        scope: americasm_installer::hub::refresh::DiscoveryScope::Internet,
        listings: vec![],
        local: vec![],
        directory_failed: true,
        lan_failed: false,
    })
    .unwrap();
    st.apply_updates();
    // All 4 Internet rows + 1 LAN row stay visible, while stale Internet rows clear stale occupancy.
    assert_eq!(st.filtered_entries.len(), 5);
    let coastline = st
        .filtered_entries
        .iter()
        .find(|e| e.name == "Coastline")
        .expect("cached Internet row should remain on outage");
    assert_eq!(coastline.players, None);
    assert_eq!(coastline.online, None);
    let studio = st
        .filtered_entries
        .iter()
        .find(|e| e.name == "Studio")
        .expect("LAN row should remain untouched");
    assert_eq!(studio.players, Some((2, 64)));
}

#[test]
fn secondary_labels_and_error_text_stay_legible() {
    fn luminance(c: COLORREF) -> f64 {
        let channel = |shift: u32| {
            let code = f64::from((c >> shift) & 255) / 255.0;
            if code <= 0.04045 {
                code / 12.92
            } else {
                ((code + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(0) + 0.7152 * channel(8) + 0.0722 * channel(16)
    }
    for fg in [
        COL_TEXT_MUTED,
        COL_STATUS_DANGER,
        COL_ACCENT_BLUE,
        COL_TEXT_SECONDARY,
        COL_STATUS_OK,
        COL_STATUS_WARN,
    ] {
        for bg in [
            COL_BG_TOPBAR,
            COL_BG_CANVAS,
            COL_BG_SURFACE,
            COL_BG_INSET,
            COL_BG_SURFACE_HOVER,
        ] {
            let ratio = (luminance(fg) + 0.05) / (luminance(bg) + 0.05);
            assert!(
                ratio >= 4.5,
                "COLORREF {fg:06x} on {bg:06x} is {ratio:.2}:1"
            );
        }
    }
}

#[test]
fn scaled_cover_preserves_average_color() {
    let source = include_bytes!("../../../../assets/causeway.pal8");
    let (indices, palette) = source.split_at(880 * 400);
    let frame = offscreen("cover", 440, 200, |dc| unsafe {
        assert!(cover::draw(dc, mk_rect(0, 0, 440, 200)));
    });
    for channel in 0..3 {
        let expected = indices
            .iter()
            .map(|idx| u64::from(palette[usize::from(*idx) * 4 + channel]))
            .sum::<u64>()
            / indices.len() as u64;
        let actual = frame
            .chunks_exact(4)
            .map(|p| u64::from(p[channel]))
            .sum::<u64>()
            / (440 * 200);
        assert!(
            expected.abs_diff(actual) <= 3,
            "channel {channel}: {expected} became {actual}"
        );
    }
}

#[test]
fn server_table_has_room_for_headings_and_two_status_lines() {
    for dpi in [96, 120, 144, 168, 192] {
        let st = state(dpi);
        let layout = st.layout(st.s(HUB_CLIENT_W), st.s(HUB_CLIENT_H));
        assert!(
            layout.list.top - layout.search.bottom >= st.s(22),
            "no room for headers at {dpi} dpi"
        );
        assert!(
            layout.status.bottom <= layout.footer_top,
            "status touches footer at {dpi} dpi"
        );
        assert!(layout.list.bottom < layout.addr_label_y);
    }
}

#[test]
fn f05_favorite_toggle_persists_alert_watch() {
    use americasm_installer::hub::alerts::{
        availability_alerts_path_for_target, load_alert_config,
    };
    let dir = std::env::temp_dir().join(format!(
        "americasm_f05_gui_red_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ks_path = known_servers_path_for_target(&dir).unwrap();
    let alerts_path = availability_alerts_path_for_target(&dir).unwrap();

    let mut st = state(96);
    st.target_dir = Some(dir.clone());
    st.known_servers_path = Some(ks_path);

    // Toggle favorite on Coastline (index 1, currently not favorited).
    st.toggle_favorite(1);

    assert!(
        alerts_path.is_file(),
        "toggling a favorite in Quick Play Hub must persist availability alerts config at {}",
        alerts_path.display()
    );
    let snap = load_alert_config(&alerts_path).expect("load persisted alert config");
    assert!(
        snap.watched_servers
            .iter()
            .any(|w| w.endpoint == "play8.example:30120" && w.auto_watched_favorite),
        "favorite server must be auto-watched in persisted alert config"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn f05_refresh_processing_renders_visible_alert_and_dismiss_disarms_watch() {
    use americasm_installer::HubPingResult;
    use americasm_installer::hub::alerts::{
        availability_alerts_path_for_target, load_alert_config,
    };
    let dir = std::env::temp_dir().join(format!(
        "americasm_f05_gui_e2e_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ks_path = known_servers_path_for_target(&dir).unwrap();
    let alerts_path = availability_alerts_path_for_target(&dir).unwrap();

    let mut st = state(96);
    st.target_dir = Some(dir.clone());
    st.known_servers_path = Some(ks_path);
    st.alerts_config_path = Some(alerts_path.clone());

    // 1. Toggle Coastline (play8.example:30120) as favorite -> arms auto-watch & persists.
    st.toggle_favorite(1);
    assert!(st.alert_tracker.watch_rule("play8.example:30120").is_some());

    // 2. Baseline refresh: server offline (silent baseline, no alert yet).
    let (tx, rx) = std::sync::mpsc::channel();
    st.updates = Some(rx);
    tx.send(Update::Status(vec![Err("play8.example:30120".into())]))
        .unwrap();
    tx.send(Update::Finished).unwrap();
    st.apply_updates_at(1_700_000_000);
    assert!(st.alert_tracker.active_alerts().is_empty());

    // 3. First online confirmation sample (still needs 2nd confirmation).
    let (tx, rx) = std::sync::mpsc::channel();
    st.updates = Some(rx);
    tx.send(Update::Status(vec![Ok(HubPingResult {
        endpoint: "play8.example:30120".into(),
        rtt_ms: 28,
        server_name: Some("Coastline".into()),
        player_count: 10,
        max_players: 64,
    })]))
    .unwrap();
    tx.send(Update::Finished).unwrap();
    st.apply_updates_at(1_700_000_015);
    assert!(st.alert_tracker.active_alerts().is_empty());

    // 4. Second online confirmation sample -> fires visible local alert!
    let (tx, rx) = std::sync::mpsc::channel();
    st.updates = Some(rx);
    tx.send(Update::Status(vec![Ok(HubPingResult {
        endpoint: "play8.example:30120".into(),
        rtt_ms: 25,
        server_name: Some("Coastline".into()),
        player_count: 12,
        max_players: 64,
    })]))
    .unwrap();
    tx.send(Update::Finished).unwrap();
    st.apply_updates_at(1_700_000_030);

    let active = st.alert_tracker.active_alerts();
    assert_eq!(active.len(), 1);
    let alert_id = active[0].alert_id;

    // 5. Paint at multiple DPIs: verify Join & Dismiss buttons exist inside layout.status with zero overlap.
    for dpi in [96, 120, 144, 192] {
        st.set_dpi(dpi);
        let (w, h) = (st.s(HUB_CLIENT_W), st.s(HUB_CLIENT_H));
        let layout = st.layout(w, h);
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            assert!(!dc.is_null());
            st.paint(dc, w, h);
            DeleteDC(dc);
        }
        let join_r = st
            .hits
            .iter()
            .find(|hit| hit.id == HubControlId::BtnAlertJoin(alert_id))
            .expect("visible Join alert button must be painted")
            .rect;
        let dismiss_r = st
            .hits
            .iter()
            .find(|hit| hit.id == HubControlId::BtnAlertDismiss(alert_id))
            .expect("visible Dismiss alert button must be painted")
            .rect;
        assert!(join_r.right < dismiss_r.left, "Join and Dismiss overlapped at {dpi} DPI");
        assert!(
            join_r.left >= layout.status.left
                && dismiss_r.right <= layout.status.right
                && join_r.top >= layout.status.top
                && dismiss_r.bottom <= layout.status.bottom,
            "Alert buttons escaped status bar at {dpi} DPI"
        );
    }

    // 6. Click Join -> must NOT launch game; opens explicit two-step confirmation bar.
    st.handle_click(HubControlId::BtnAlertJoin(alert_id));
    assert!(st.launched.is_none());
    assert!(st.pending_alert_join.is_some());
    let (w, h) = (st.s(HUB_CLIENT_W), st.s(HUB_CLIENT_H));
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        st.paint(dc, w, h);
        DeleteDC(dc);
    }
    assert!(
        st.hits
            .iter()
            .any(|hit| hit.id == HubControlId::BtnAlertConfirmJoin(alert_id)),
        "Confirm Join button must be visible after clicking Join"
    );
    assert!(
        st.hits
            .iter()
            .any(|hit| hit.id == HubControlId::BtnAlertCancelJoin(alert_id)),
        "Cancel button must be visible after clicking Join"
    );

    // Cancel returns to active alert banner without launching.
    st.handle_click(HubControlId::BtnAlertCancelJoin(alert_id));
    assert!(st.pending_alert_join.is_none());
    assert!(st.launched.is_none());

    // 7. Click Dismiss -> clears banner, disarms watch, persists disarmed state, and suppresses future alerts.
    st.handle_click(HubControlId::BtnAlertDismiss(alert_id));
    assert!(st.alert_tracker.active_alerts().is_empty());
    assert!(
        !st.alert_tracker
            .watch_rule("play8.example:30120")
            .expect("watch rule still present")
            .armed,
        "dismissal must disarm watch for target server"
    );
    let persisted = load_alert_config(&alerts_path).expect("reload persisted alerts");
    assert!(
        persisted
            .watched_servers
            .iter()
            .any(|w| w.endpoint == "play8.example:30120" && !w.armed),
        "disarmed state must be persisted to disk"
    );

    // Subsequent offline -> 2x online refresh cycles must NOT re-fire while disarmed.
    for (t, online) in [
        (1_700_000_400, false),
        (1_700_000_420, false),
        (1_700_000_440, true),
        (1_700_000_460, true),
    ] {
        let (tx, rx) = std::sync::mpsc::channel();
        st.updates = Some(rx);
        if online {
            tx.send(Update::Status(vec![Ok(HubPingResult {
                endpoint: "play8.example:30120".into(),
                rtt_ms: 20,
                server_name: Some("Coastline".into()),
                player_count: 5,
                max_players: 64,
            })]))
            .unwrap();
        } else {
            tx.send(Update::Status(vec![Err("play8.example:30120".into())]))
                .unwrap();
        }
        tx.send(Update::Finished).unwrap();
        st.apply_updates_at(t);
    }
    assert!(
        st.alert_tracker.active_alerts().is_empty(),
        "disarmed watch must not re-fire until user re-arms"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn launcher_destinations_paint_cleanly_without_overflow_across_dpis() {
    for dpi in [96, 120, 144, 192] {
        let mut st = state(dpi);
        let (w, h) = (st.s(HUB_CLIENT_W), st.s(HUB_CLIENT_H));
        for nav in [
            HubNav::Home,
            HubNav::Servers,
            HubNav::DirectConnect,
            HubNav::Settings,
        ] {
            st.nav = nav;
            offscreen(&format!("launcher-{nav:?}-{dpi}"), w, h, |dc| unsafe {
                st.paint(dc, w, h);
            });
            for hit in &st.hits {
                let r = hit.rect;
                assert!(
                    r.left >= 0 && r.top >= 0 && r.right <= w && r.bottom <= h,
                    "control {:?} escaped client rect at {dpi} DPI on {nav:?}: {:?}",
                    hit.id,
                    (r.left, r.top, r.right, r.bottom, w, h)
                );
            }
        }
        // Verify sidebar nav clicks switch views cleanly and news cards select into reader pane.
        st.handle_click(HubControlId::NavHome);
        assert_eq!(st.nav, HubNav::Home);
        st.handle_click(HubControlId::NewsCard(1));
        assert_eq!(st.selected_news, 1);
        assert_eq!(st.news_scroll_px, 0);
        st.handle_click(HubControlId::NavDirectConnect);
        assert_eq!(st.nav, HubNav::DirectConnect);
        st.handle_click(HubControlId::NavSettings);
        assert_eq!(st.nav, HubNav::Settings);
        st.handle_click(HubControlId::NavServers);
        assert_eq!(st.nav, HubNav::Servers);
    }
}

#[test]
fn inter_fonts_register_in_memory_and_clean_up() {
    let fonts = FontSet::create(96);
    assert_eq!(
        fonts.ui_face(),
        "Inter",
        "embedded Inter TTF weights must register cleanly via AddFontMemResourceEx"
    );
    assert!(!fonts.hero.is_null());
    assert!(!fonts.title.is_null());
    assert!(!fonts.body.is_null());
    assert!(!fonts.body_bold.is_null());
    drop(fonts);
}

#[test]
fn responsive_resize_and_maximize_paint_cleanly_without_redundant_home_footer_buttons() {
    for (w, h) in [(980, 640), (1180, 740), (1280, 800), (1920, 1080)] {
        let mut st = state(96);
        for nav in [
            HubNav::Home,
            HubNav::Servers,
            HubNav::DirectConnect,
            HubNav::Settings,
        ] {
            st.nav = nav;
            offscreen(&format!("responsive-{nav:?}-{w}x{h}"), w, h, |dc| unsafe {
                st.paint(dc, w, h);
            });
            for hit in &st.hits {
                let r = hit.rect;
                assert!(
                    r.left >= 0 && r.top >= 0 && r.right <= w && r.bottom <= h,
                    "control {:?} escaped {w}x{h} on {nav:?}: {:?}",
                    hit.id,
                    (r.left, r.top, r.right, r.bottom)
                );
            }
            if nav == HubNav::Home {
                let shell = st.shell_layout(w, h);
                let footer_top = shell.content_footer.top;
                // Home footer must stay slim with ZERO redundant bottom-right Play/Servers buttons.
                let redundant_in_footer = st.hits.iter().any(|hit| {
                    hit.rect.top >= footer_top
                        && matches!(hit.id, HubControlId::BtnHomePlay | HubControlId::NavServers)
                });
                assert!(
                    !redundant_in_footer,
                    "Home footer must not duplicate Play/Servers buttons at {w}x{h}"
                );
            }
        }
    }
}

#[test]
fn tiny_client_rect_paints_without_panic_across_all_views() {
    for dpi in [96, 192] {
        let mut st = state(dpi);
        for (w, h) in [(1, 1), (16, 16), (64, 48)] {
            for (nav, detail) in [
                (HubNav::Home, None),
                (HubNav::Servers, None),
                (HubNav::Servers, Some("play27.example:30120")),
                (HubNav::DirectConnect, None),
                (HubNav::Settings, None),
            ] {
                st.nav = nav;
                st.detail_endpoint = detail.map(str::to_owned);
                unsafe {
                    let dc = CreateCompatibleDC(null_mut());
                    assert!(!dc.is_null());
                    st.paint(dc, w, h);
                    DeleteDC(dc);
                }
            }
        }
    }
}

#[test]
fn mashup_c_v2_layout_and_hit_test_matrix_across_all_resolutions_and_views() {
    let resolutions = [
        (1280, 720),
        (1366, 768),
        (1920, 1080),
        (2560, 1440),
        (3840, 2160),
        (3440, 1440),
    ];
    for &(w, h) in &resolutions {
        let mut st = state(96);
        for (nav, detail) in [
            (HubNav::Home, None),
            (HubNav::Servers, None),
            (HubNav::Servers, Some("play27.example:30120")),
            (HubNav::DirectConnect, None),
            (HubNav::Settings, None),
        ] {
            st.nav = nav;
            st.detail_endpoint = detail.map(str::to_owned);
            unsafe {
                let dc = CreateCompatibleDC(null_mut());
                assert!(!dc.is_null());
                st.paint(dc, w, h);
                DeleteDC(dc);
            }
            assert!(
                !st.hits.is_empty(),
                "expected interactive hit regions at {w}x{h} on {nav:?} detail={detail:?}"
            );
            for hit in &st.hits {
                let r = hit.rect;
                assert!(
                    r.left >= 0 && r.top >= 0 && r.right <= w && r.bottom <= h,
                    "control {:?} escaped {w}x{h} on {nav:?} detail={detail:?}: {:?}",
                    hit.id,
                    (r.left, r.top, r.right, r.bottom)
                );
                let cx = (r.left + r.right) / 2;
                let cy = (r.top + r.bottom) / 2;
                let resolved = st.hit_test(cx, cy);
                assert!(
                    resolved.is_some(),
                    "dead control {:?} at {w}x{h} on {nav:?}",
                    hit.id
                );
            }
        }

        // Verify live click routing across all 5 views: Servers -> Server Detail -> Back -> Settings
        st.nav = HubNav::Servers;
        st.detail_endpoint = None;
        st.handle_click(HubControlId::RowSelect(0));
        assert_eq!(st.detail_endpoint.as_deref(), Some("play27.example:30120"));
        st.handle_click(HubControlId::DetailWatch);
        assert_eq!(st.watched_endpoints.len(), 1);
        st.handle_click(HubControlId::DetailWatch);
        assert!(st.watched_endpoints.is_empty());
        st.handle_click(HubControlId::DetailBack);
        assert!(st.detail_endpoint.is_none());
        st.handle_click(HubControlId::SidebarStatusPill);
        assert_eq!(st.nav, HubNav::Settings);
    }
}

#[test]
fn hero_cover_jpg_decodes_and_scales_proportionally_when_maximized() {
    // 1. Verify WS_CLIPCHILDREN is set on Hub window style so child EDIT controls never flicker.
    assert_ne!(
        HUB_WINDOW_STYLE & WS_CLIPCHILDREN,
        0,
        "HUB_WINDOW_STYLE must include WS_CLIPCHILDREN to prevent child EDIT flicker"
    );

    // 2. Verify high-res 2000x624 banner.jpg decodes cleanly via GDI+.
    let img = hero_cover_image().expect("embedded docs/media/banner.jpg must decode");
    assert_eq!(
        (img.width, img.height),
        (2000, 624),
        "expected crisp 2000x624 docs/media/banner.jpg"
    );

    // 3. Verify proportional Hero height, 1380px centered column cap on wide monitors, and
    // cached HighQualityBicubic HBITMAP reuse across frames.
    for (w, h, min_hero_h) in [(1280, 800, 260), (1920, 1080, 340), (2560, 1440, 340)] {
        let mut st = state(96);
        st.nav = HubNav::Home;
        let shell = st.shell_layout(w, h);
        if w > 1440 {
            assert_eq!(
                shell.content_body.width(),
                1380,
                "wide monitor {w}x{h} must cap main content column at 1380px so 2000px art is never upscaled"
            );
        }
        let home = theme::compute_home_layout(shell.content_body, 96);
        assert!(
            home.hero_card.height() >= min_hero_h,
            "Hero card too skinny at {w}x{h}: {}px < {min_hero_h}px",
            home.hero_card.height()
        );
        offscreen(&format!("mashup-c-home-{w}x{h}"), w, h, |dc| unsafe {
            st.paint(dc, w, h);
            let first_bmp = st
                .cached_hero_bmp
                .as_ref()
                .map(|c| c.hbitmap)
                .expect("HighQualityBicubic Hero bitmap must be cached after first paint");
            st.paint(dc, w, h);
            assert_eq!(
                st.cached_hero_bmp.as_ref().map(|c| c.hbitmap),
                Some(first_bmp),
                "subsequent 60 FPS frames at identical size must reuse cached HBITMAP"
            );
        });
    }
}
