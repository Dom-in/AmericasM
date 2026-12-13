use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use americasm_installer::hub::media::{
    ImageKind, MAX_SERVER_MEDIA_BYTES, detect_image_kind, load_cached_media_bytes,
    monogram_for_server, sanitize_server_description, save_cached_media_bytes,
    validate_discord_invite_url, validate_media_url, validate_website_url,
};
use americasm_installer::hub::news::{
    MAX_NEWS_JSON_BYTES, NEWS_SCHEMA_VERSION, NewsSource, build_reader_lines,
    builtin_americasm_2_0_notes, load_cached_news, load_initial_news, parse_news_json,
    sanitize_news_text, save_cached_news_bytes,
};
use americasm_installer::hub::preflight::{
    PreflightKind, PreflightReport, PreflightTone, evaluate_preflight,
};
use americasm_installer::hub::theme::{
    self, COL_ACCENT_BLUE, COL_ACCENT_DANGER, COL_ACCENT_PLAY, COL_BG_CANVAS, COL_BG_INSET,
    COL_BG_SIDEBAR, COL_BG_SURFACE, COL_BG_SURFACE_HOVER, COL_BG_TOPBAR, COL_STATUS_DANGER,
    COL_STATUS_OK, COL_STATUS_WARN, COL_TEXT_MUTED, COL_TEXT_ON_ACCENT, COL_TEXT_PRIMARY,
    COL_TEXT_SECONDARY, HubAnimator, LAUNCHER_CLIENT_H, LAUNCHER_CLIENT_W, LAUNCHER_MIN_CLIENT_H,
    LAUNCHER_MIN_CLIENT_W, LayoutRect, clamp_min_track_to_work_area, clamp_outer_to_work_area,
    compute_direct_connect_layout, compute_home_layout, compute_server_detail_layout,
    compute_settings_layout, compute_shell_layout, contrast_ratio, lerp_colorref, rgb, scale_px,
};
use americasm_installer::{
    ASI_FILENAME, AppDataLayout, DATA_MP_SUBDIR, HubServerEntry, LauncherConfig, MODS_SUBDIR,
    SIGNATURES_TOML_FILENAME, StagedUpdatePayload, apply_verified_staged_update,
    most_recent_hub_server, sanitize_direct_connect_addr, summarize_hub_live,
    write_launcher_config,
};
use americasm_proto::{PlayerIdentity, encode_ed25519_pubkey_hex, sign_asi_bytes};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "americasm_launcher_news_preflight_{label}_{}_{}",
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

// -----------------------------------------------------------------------------
// News JSON parsing, validation, sanitization & caching
// -----------------------------------------------------------------------------

#[test]
fn parses_ops_v1_news_schema_and_ignores_unknown_forward_fields() {
    let payload = br#"{
        "schema": 1,
        "generated_at": "2026-12-13T18:00:00Z",
        "items": [
            {
                "id": "americasm-2-0",
                "version": "2.0",
                "date": "2026-12-13",
                "tag": "Major Update",
                "title": "AmericasM 2.0 Launch \u2014 Welcome Back",
                "summary": "Faster multiplayer and a brand-new launcher.",
                "extra_meta": { "nested": [true, false, null, 42.5] },
                "sections": [
                    {
                        "heading": "What's New",
                        "bullets": [
                            "Built-in proximity voice chat.",
                            "New Home screen with instant rejoin."
                        ]
                    },
                    {
                        "heading": "Fixes",
                        "bullets": [
                            "Smoother reconnects after a server restart."
                        ]
                    }
                ]
            }
        ]
    }"#;

    let feed = parse_news_json(payload, NewsSource::Live).expect("valid v1 news JSON");
    assert_eq!(feed.schema, NEWS_SCHEMA_VERSION);
    assert_eq!(feed.source, NewsSource::Live);
    assert_eq!(feed.items.len(), 1);
    let item = &feed.items[0];
    assert_eq!(item.id, "americasm-2-0");
    assert_eq!(item.version, "2.0");
    assert_eq!(item.date, "2026-12-13");
    assert_eq!(item.tag, "Major Update");
    assert_eq!(item.title, "AmericasM 2.0 Launch — Welcome Back");
    assert_eq!(item.sections.len(), 2);
    assert_eq!(item.sections[0].heading, "What's New");
    assert_eq!(item.sections[0].bullets.len(), 2);
    assert_eq!(item.sections[1].heading, "Fixes");

    let reader_lines = build_reader_lines(item);
    assert!(reader_lines.len() >= 5);
}

#[test]
fn rejects_malformed_wrong_schema_oversized_and_deeply_nested_news() {
    assert!(parse_news_json(b"", NewsSource::Live).is_err());
    assert!(parse_news_json(b"not json", NewsSource::Live).is_err());
    assert!(parse_news_json(br#"{"schema":2,"items":[{"title":"Future"}]}"#, NewsSource::Live).is_err());
    assert!(parse_news_json(br#"{"schema":1,"items":[]}"#, NewsSource::Live).is_err());
    assert!(parse_news_json(br#"{"schema":1,"items":[{"title":"   "}]}"#, NewsSource::Live).is_err());
    assert!(parse_news_json(br#"{"schema":1,"items":[{"title":"Ok"}]} trailing"#, NewsSource::Live).is_err());

    // Oversized > 64 KiB rejected strictly before parsing.
    let mut oversized = vec![b' '; MAX_NEWS_JSON_BYTES + 1];
    oversized[0] = b'{';
    oversized[MAX_NEWS_JSON_BYTES] = b'}';
    let err = parse_news_json(&oversized, NewsSource::Live).unwrap_err();
    assert!(err.contains("maximum size"), "unexpected error: {err}");

    // Deeply nested JSON rejected cleanly without stack overflow.
    let mut deep = String::new();
    for _ in 0..32 {
        deep.push_str("{\"a\":");
    }
    deep.push('1');
    for _ in 0..32 {
        deep.push('}');
    }
    assert!(parse_news_json(deep.as_bytes(), NewsSource::Live).is_err());
}

#[test]
fn sanitizes_xss_html_tags_scripts_bidi_overrides_and_control_chars() {
    let dirty = "Hello <script>alert('xss')</script><b>Vice City</b>\u{202E}evil\u{2066}\x07\t\n  world <img src=x onerror=alert(1)>";
    let clean = sanitize_news_text(dirty, 200);
    assert!(!clean.contains('<'));
    assert!(!clean.contains('>'));
    assert!(!clean.contains("alert"));
    assert!(!clean.contains("script"));
    assert!(!clean.contains('\u{202E}'));
    assert!(!clean.contains('\u{2066}'));
    assert!(!clean.contains('\x07'));
    assert!(clean.contains("Hello"));
    assert!(clean.contains("Vice City"));
    assert!(clean.contains("world"));

    // Unclosed <script> tag drops the rest defensively.
    let unclosed = "Safe headline <script>steal()";
    assert_eq!(sanitize_news_text(unclosed, 100), "Safe headline");

    // End-to-end JSON sanitization check.
    let xss_json = br#"{
        "schema": 1,
        "items": [{
            "id": "x1",
            "version": "<b>2.0</b>",
            "date": "2026-12-13",
            "tag": "Update",
            "title": "Clean <script>evil()</script>Release",
            "summary": "Enjoy <em>smooth</em> play.",
            "sections": [{
                "heading": "What's New",
                "bullets": ["Fixed <a href='javascript:x'>link</a> display."]
            }]
        }]
    }"#;
    let feed = parse_news_json(xss_json, NewsSource::Live).unwrap();
    assert_eq!(feed.items[0].version, "2.0");
    assert_eq!(feed.items[0].title, "Clean Release");
    assert_eq!(feed.items[0].summary, "Enjoy smooth play.");
    assert_eq!(feed.items[0].sections[0].bullets[0], "Fixed link display.");
}

#[test]
fn local_news_cache_roundtrip_fallback_and_sp_path_guard() {
    let dir = temp_dir("cache");
    let cache_path = dir.join("news-cache.json");

    // Missing cache falls back cleanly to built-in AmericasM 2.0 notes.
    let initial = load_initial_news(Some(&cache_path));
    assert_eq!(initial.source, NewsSource::BuiltIn);
    assert!(!initial.items.is_empty());

    // Saving valid JSON creates cache and load_initial_news reads it as Cached.
    let valid_json = br#"{
        "schema": 1,
        "items": [{
            "id": "cached-2-0",
            "version": "2.0.1",
            "date": "2026-12-14",
            "tag": "Hotfix",
            "title": "Weekend Hotfix",
            "summary": "Quick matchmaking polish.",
            "sections": [{"heading": "Fixes", "bullets": ["Faster server list refresh."]}]
        }]
    }"#;
    save_cached_news_bytes(&cache_path, valid_json).expect("write valid cache");
    let cached = load_cached_news(&cache_path).expect("read cached news");
    assert_eq!(cached.source, NewsSource::Cached);
    assert_eq!(cached.items[0].title, "Weekend Hotfix");

    let reloaded = load_initial_news(Some(&cache_path));
    assert_eq!(reloaded.source, NewsSource::Cached);
    assert_eq!(reloaded.items[0].version, "2.0.1");

    // Corrupt cache automatically falls back to built-in notes.
    fs::write(&cache_path, b"{corrupt").unwrap();
    let recovered = load_initial_news(Some(&cache_path));
    assert_eq!(recovered.source, NewsSource::BuiltIn);

    // SP isolation guard refuses writing news cache into singleplayer `data\`.
    let sp_forbidden = dir.join("data").join("news-cache.json");
    assert!(save_cached_news_bytes(&sp_forbidden, valid_json).is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn builtin_fallback_patch_notes_are_player_friendly_with_zero_technical_jargon() {
    let notes = builtin_americasm_2_0_notes();
    assert!(notes.len() >= 2, "expected rich built-in patch notes feed");
    assert_eq!(notes[0].version, "AmericasM 2.0");
    assert!(
        notes[0].sections.len() >= 3,
        "AmericasM 2.0 notes should include What's New, Improvements, and Fixes"
    );

    let forbidden_jargon = [
        "americasm-proto",
        "americasm-server",
        "americasm-installer",
        "americasm-client-asi",
        "americasm-browser",
        "winhttp",
        "windows-sys",
        "tokio",
        "serde",
        "ed25519",
        "blake3",
        "lmp2",
        "quic",
        "udp",
        "gdi",
        "dwm",
        "kvp",
        "nui",
        "asi",
        "dll",
        "pr #",
        "f01",
        "f02",
        "f05",
        "m3-",
        "commit",
        "sha",
        "worktree",
        "crate",
        "refactor",
        "mutex",
        "panic",
    ];

    for item in &notes {
        let mut combined = format!(
            "{} {} {} {} ",
            item.version, item.tag, item.title, item.summary
        );
        for sec in &item.sections {
            combined.push_str(&sec.heading);
            combined.push(' ');
            for b in &sec.bullets {
                combined.push_str(b);
                combined.push(' ');
            }
        }
        let lower = combined.to_ascii_lowercase();
        for term in forbidden_jargon {
            // Check whole-word/token occurrence for short acronyms like "asi"/"dll"/"gdi"
            let found = if term.len() <= 4 && term.chars().all(|c| c.is_ascii_alphanumeric()) {
                lower
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .any(|word| word == term)
            } else {
                lower.contains(term)
            };
            assert!(
                !found,
                "built-in player patch notes '{}' must not contain internal jargon '{term}'",
                item.id
            );
        }
    }
}

// -----------------------------------------------------------------------------
// Preflight readiness evaluation
// -----------------------------------------------------------------------------

#[test]
fn preflight_reports_warnings_when_no_folder_is_selected_without_blocking() {
    let report = evaluate_preflight(None, None);
    assert!(!report.is_checking);
    assert_eq!(report.checks.len(), 4);
    assert_eq!(report.warning_count(), 2);
    assert!(!report.all_ready());
    assert!(report.summary_badge().contains("Attention"));

    // Sidebar status card MUST agree with Preflight (never claim "Host: Ready" when not selected!).
    let (sb_title, _sb_sub, sb_tone) = report.sidebar_summary("2.0.0");
    assert_eq!(sb_tone, PreflightTone::Warn);
    assert!(
        !sb_title.to_ascii_lowercase().contains("ready"),
        "sidebar must never claim Ready when preflight says Not selected: {sb_title}"
    );
    assert!(sb_title.contains("Not selected"), "got: {sb_title}");

    // Even when a folder exists without a detected host, sidebar must say "Not detected" + Warn.
    let empty_dir = temp_dir("preflight_no_host");
    let no_host = evaluate_preflight(Some(&empty_dir), None);
    let (nh_title, _, nh_tone) = no_host.sidebar_summary("2.0.0");
    assert_eq!(nh_tone, PreflightTone::Warn);
    assert!(nh_title.contains("Not detected"), "got: {nh_title}");
    let _ = fs::remove_dir_all(&empty_dir);

    let checking = PreflightReport::checking();
    assert!(checking.is_checking);
    assert_eq!(checking.checks.len(), 4);
}

#[test]
fn preflight_evaluates_ready_install_cache_and_update_modes() {
    let root = temp_dir("preflight_ready");
    let install_dir = root.join("LarpRuntime");
    let game_dir = root.join("GameTitle");
    let appdata_root = root.join("AppData");
    fs::create_dir_all(install_dir.join("bin")).unwrap();
    fs::create_dir_all(&game_dir).unwrap();

    // Fake host binary (`bin/larp.exe`) + game executable + `game-dir.txt`.
    fs::write(install_dir.join("bin").join("larp.exe"), b"MZ-FAKE-LARP").unwrap();
    fs::write(game_dir.join("game_scarlett_master.exe"), b"MZ-GAME").unwrap();
    fs::write(
        install_dir.join("game-dir.txt"),
        format!("{}\r\n", game_dir.display()),
    )
    .unwrap();

    // Install a verified signed release into `install_dir`.
    let signer = PlayerIdentity::generate().unwrap();
    let pubkey_hex = encode_ed25519_pubkey_hex(&signer.verifying_key_bytes());
    let asi = b"MZ-PREFLIGHT-TEST-ASI";
    let toml = b"[signatures]\nversion = \"2.0.0\"\n";
    let payload = StagedUpdatePayload {
        version: "2.0.0".to_owned(),
        asi_asset_name: ASI_FILENAME.to_owned(),
        asi_bytes: asi.to_vec(),
        asi_sig_json: sign_asi_bytes(asi, ASI_FILENAME, "2.0.0", &signer)
            .unwrap()
            .to_json(),
        signatures_toml: Some((
            toml.to_vec(),
            sign_asi_bytes(toml, SIGNATURES_TOML_FILENAME, "2.0.0", &signer)
                .unwrap()
                .to_json(),
        )),
        setup_exe: None,
        load_proxy: None,
    };
    apply_verified_staged_update(&install_dir, &payload, &pubkey_hex).unwrap();

    // Warm one stream-cache file inside AppData layout.
    let layout = AppDataLayout::from_root(&appdata_root);
    let stream_cache = layout.data_mp_dir.join("stream-cache");
    fs::create_dir_all(&stream_cache).unwrap();
    fs::write(stream_cache.join("world.bin"), b"cached").unwrap();

    // Auto-update enabled -> all 4 checks Ready!
    write_launcher_config(
        &install_dir,
        &LauncherConfig {
            auto_update_on_launch: true,
            series_s_mode: false,
        },
    )
    .unwrap();

    let report = evaluate_preflight(Some(&install_dir), Some(&layout));
    assert!(report.all_ready(), "expected all ready, got: {report:?}");
    assert_eq!(report.warning_count(), 0);
    assert_eq!(report.host_name.as_deref(), Some("larp"));
    assert_eq!(report.installed_version.as_deref(), Some("2.0.0"));
    assert!(report.auto_update_enabled);
    assert_eq!(
        report
            .checks
            .iter()
            .find(|c| c.kind == PreflightKind::PipelineCache)
            .unwrap()
            .tone,
        PreflightTone::Ready
    );

    // Turning off auto-update switches Updates pill to Info (not a scary warning).
    write_launcher_config(
        &install_dir,
        &LauncherConfig {
            auto_update_on_launch: false,
            series_s_mode: true,
        },
    )
    .unwrap();
    let manual = evaluate_preflight(Some(&install_dir), Some(&layout));
    assert!(manual.all_ready());
    let upd = manual
        .checks
        .iter()
        .find(|c| c.kind == PreflightKind::Updates)
        .unwrap();
    assert_eq!(upd.tone, PreflightTone::Info);
    assert!(upd.value.contains("Manual"));

    // Invalid game-dir.txt surfaces an amber warning on InstallFiles.
    fs::write(install_dir.join("game-dir.txt"), r"Z:\Missing\Game\Path").unwrap();
    let bad_game = evaluate_preflight(Some(&install_dir), Some(&layout));
    assert_eq!(bad_game.warning_count(), 1);
    let files = bad_game
        .checks
        .iter()
        .find(|c| c.kind == PreflightKind::InstallFiles)
        .unwrap();
    assert_eq!(files.tone, PreflightTone::Warn);

    // Ensure SP data/ directory was never created by preflight.
    assert!(!Path::new(&install_dir.join("data")).exists());
    assert!(install_dir.join(MODS_SUBDIR).join(ASI_FILENAME).is_file());
    assert!(install_dir.join(DATA_MP_SUBDIR).is_dir());

    let _ = fs::remove_dir_all(&root);
}

// -----------------------------------------------------------------------------
// Direct Connect `americasm://join/...` + Hub live summaries
// -----------------------------------------------------------------------------

#[test]
fn direct_connect_accepts_join_scheme_and_summarizes_live_servers() {
    let target = sanitize_direct_connect_addr("americasm://join/play.americasm.tech:30125")
        .expect("americasm://join/ must parse");
    assert_eq!(target.host, "play.americasm.tech");
    assert_eq!(target.port, 30125);

    // Double-pasted join URI also deduplicates cleanly.
    let dup = sanitize_direct_connect_addr(
        "americasm://join/127.0.0.1:30120americasm://join/127.0.0.1:30120",
    )
    .expect("double-pasted join URI must deduplicate");
    assert_eq!(dup.to_server_addr(), "127.0.0.1:30120");

    // Injection via join scheme is still strictly rejected.
    assert!(sanitize_direct_connect_addr("americasm://join/127.0.0.1:30120;calc").is_err());

    let entries = vec![
        HubServerEntry {
            endpoint: "10.0.0.1:30120".into(),
            name: "Vice RP".into(),
            listed: true,
            online: Some(true),
            players: Some((24, 64)),
            last_connected_unix: 200,
            ..Default::default()
        },
        HubServerEntry {
            endpoint: "10.0.0.2:30120".into(),
            name: "Coastline Drift".into(),
            listed: true,
            online: None,
            players: Some((11, 32)),
            last_connected_unix: 500,
            ..Default::default()
        },
        HubServerEntry {
            endpoint: "10.0.0.3:30120".into(),
            name: "Offline Dev".into(),
            listed: false,
            online: Some(false),
            players: None,
            last_connected_unix: 100,
            ..Default::default()
        },
    ];
    let live = summarize_hub_live(&entries);
    assert_eq!(live.online_servers, 2);
    assert_eq!(live.total_players, 35);
    assert_eq!(
        most_recent_hub_server(&entries).unwrap().name,
        "Coastline Drift"
    );
}

// -----------------------------------------------------------------------------
// Layout geometry across 100%/125%/150%/200% DPI & WCAG AA palette contrast
// -----------------------------------------------------------------------------

#[test]
fn launcher_layout_geometry_is_non_overlapping_across_dpi_and_window_sizes() {
    let sizes = [
        (LAUNCHER_MIN_CLIENT_W, LAUNCHER_MIN_CLIENT_H),
        (LAUNCHER_CLIENT_W, LAUNCHER_CLIENT_H),
        (1280, 720),
        (1366, 768),
        (1280, 800),
        (1920, 1080),
        (2560, 1440),
        (3840, 2160),
        (3440, 1440),
    ];
    for dpi in [96u32, 120, 144, 192] {
        for &(base_w, base_h) in &sizes {
            let w = scale_px(base_w, dpi);
            let h = scale_px(base_h, dpi);
            let shell = compute_shell_layout(w, h, dpi);

            assert!(shell.window.contains_rect(shell.sidebar));
            assert!(shell.window.contains_rect(shell.content_header));
            assert!(shell.window.contains_rect(shell.content_body));
            assert!(shell.window.contains_rect(shell.status_slot));
            assert!(shell.window.contains_rect(shell.content_footer));
            assert!(!shell.sidebar.intersects(shell.content_body));
            assert!(!shell.content_header.intersects(shell.content_body));
            assert!(!shell.content_body.intersects(shell.status_slot));
            assert!(!shell.status_slot.intersects(shell.content_footer));

            for pair in shell.nav_items.windows(2) {
                assert!(
                    pair[0].bottom < pair[1].top,
                    "nav items overlap at {dpi} DPI ({base_w}x{base_h})"
                );
            }
            assert!(shell.nav_items[3].bottom <= shell.sidebar_footer.top);

            // Mashup C Home layout: Full-bleed Breathing Hero + Unified Calm Patch Notes card
            let home = compute_home_layout(shell.content_body, dpi);
            assert!(shell.content_body.contains_rect(home.hero_card));
            assert!(home.hero_card.contains_rect(home.hero_artwork));
            assert!(home.hero_card.contains_rect(home.hero_pills));
            assert!(home.hero_card.contains_rect(home.hero_title));
            assert!(home.hero_card.contains_rect(home.hero_subtitle));
            assert!(home.hero_card.contains_rect(home.hero_actions));
            assert!(home.hero_pills.bottom < home.hero_title.top);
            assert!(home.hero_title.bottom < home.hero_subtitle.top);
            assert!(
                home.hero_actions.top - home.hero_subtitle.bottom >= scale_px(12, dpi),
                "hero subtitle must have >=12px breathing gap above CTA buttons at {dpi} DPI"
            );
            assert!(shell.content_body.contains_rect(home.news_card));
            assert!(home.news_card.contains_rect(home.news_header));
            assert!(home.news_card.contains_rect(home.news_reader));
            assert!(!home.hero_card.intersects(home.news_card));
            assert!(!home.news_header.intersects(home.news_reader));

            // Mashup C v2 Server Detail Page layout
            let detail = compute_server_detail_layout(shell.content_body, dpi);
            assert!(shell.content_body.contains_rect(detail.back_bar));
            assert!(shell.content_body.contains_rect(detail.banner));
            assert!(shell.content_body.contains_rect(detail.hero_row));
            assert!(shell.content_body.contains_rect(detail.about_col));
            assert!(shell.content_body.contains_rect(detail.info_col));
            assert!(!detail.back_bar.intersects(detail.banner));
            assert!(!detail.banner.intersects(detail.hero_row));
            assert!(!detail.hero_row.intersects(detail.about_col));
            assert!(!detail.about_col.intersects(detail.info_col));

            // Direct Connect layout
            let dc = compute_direct_connect_layout(shell.content_body, dpi);
            assert!(shell.content_body.contains_rect(dc.connect_card));
            assert!(shell.content_body.contains_rect(dc.recents_list));
            assert!(!dc.address_box.intersects(dc.connect_cta));
            assert!(!dc.validation_hint.intersects(dc.series_s_toggle));
            assert!(!dc.connect_card.intersects(dc.recents_list));

            // Settings layout (4-pill Preflight Strip + 3 clean groups)
            let settings = compute_settings_layout(shell.content_body, dpi);
            assert!(shell.content_body.contains_rect(settings.preflight_strip));
            assert!(shell.content_body.contains_rect(settings.install_card));
            assert!(shell.content_body.contains_rect(settings.options_card));
            assert!(shell.content_body.contains_rect(settings.diagnostics_card));
            assert!(!settings.preflight_strip.intersects(settings.install_card));
            assert!(!settings.install_card.intersects(settings.options_card));
            assert!(!settings.options_card.intersects(settings.diagnostics_card));
            for pair in settings.preflight_pills.windows(2) {
                assert!(
                    pair[0].right < pair[1].left,
                    "preflight pills overlap at {dpi} DPI"
                );
            }
        }
    }
}

#[test]
fn work_area_clamping_and_animator_converge_cleanly_to_zero_idle_cpu() {
    // Work-area clamping ensures small displays (720p/768p at 150%-200% DPI) never overflow.
    for (mw, mh) in [(1280, 680), (1366, 728), (1920, 1040), (3840, 2120), (3440, 1400)] {
        let work = LayoutRect::new(0, 0, mw, mh);
        for dpi in [96u32, 120, 144, 192] {
            let outer_w = scale_px(LAUNCHER_CLIENT_W + 16, dpi);
            let outer_h = scale_px(LAUNCHER_CLIENT_H + 39, dpi);
            let clamped = clamp_outer_to_work_area(outer_w, outer_h, work);
            assert!(
                work.contains_rect(clamped),
                "clamped window escaped work area {mw}x{mh} at {dpi} DPI: {clamped:?}"
            );
            let (min_w, min_h) = clamp_min_track_to_work_area(
                scale_px(LAUNCHER_MIN_CLIENT_W, dpi),
                scale_px(LAUNCHER_MIN_CLIENT_H, dpi),
                work,
            );
            assert!(min_w <= mw && min_h <= mh);
        }
    }

    // Animator converges cleanly in finite frames -> returns false so WM_TIMER stops (0% idle CPU).
    let mut anim = HubAnimator::new(true);
    anim.set_nav_indicator_target(80.0);
    anim.set_nav_indicator_target(160.0);
    anim.on_hover_changed(true);
    anim.trigger_tab_reveal(6.0);
    anim.set_scroll_target(180, false);
    assert!(anim.is_active());
    let mut frames = 0;
    while anim.step(0.016) && frames < 120 {
        frames += 1;
    }
    assert!(
        !anim.is_active(),
        "animator must converge to rest so timer stops at 0% idle CPU (frames={frames})"
    );
    assert_eq!(anim.nav_indicator_y(0), 160);
    assert_eq!(anim.tab_reveal_offset_px(), 0);
    assert_eq!(anim.scroll_px(), 180);

    // Reduced-motion mode (`enabled == false`) snaps immediately in 0 frames.
    let mut reduced = HubAnimator::new(false);
    reduced.set_nav_indicator_target(80.0);
    reduced.set_nav_indicator_target(200.0);
    reduced.on_hover_changed(true);
    reduced.trigger_tab_reveal(8.0);
    reduced.set_scroll_target(240, false);
    assert!(!reduced.is_active());
    assert_eq!(reduced.nav_indicator_y(0), 200);
    assert_eq!(reduced.scroll_px(), 240);

    // Color lerp sanity
    assert_eq!(lerp_colorref(COL_BG_SURFACE, COL_BG_SURFACE_HOVER, 0.0), COL_BG_SURFACE);
    assert_eq!(
        lerp_colorref(COL_BG_SURFACE, COL_BG_SURFACE_HOVER, 1.0),
        COL_BG_SURFACE_HOVER
    );
}

#[test]
fn server_media_validation_sanitization_cache_and_monogram_fallback() {
    // Public HTTPS accepted
    assert!(validate_media_url("https://cdn.americasm.tech/servers/harbor.png").is_some());
    assert!(validate_website_url("https://harborcity.example/rules").is_some());
    assert!(validate_discord_invite_url("https://discord.gg/HarborCity_20").is_some());
    assert!(validate_discord_invite_url("https://discord.com/invite/abc123-XYZ").is_some());

    // Unsafe schemes, SSRF / private / obfuscated hosts, userinfo, oversized rejected
    for bad in [
        "http://cdn.americasm.tech/icon.png",
        "javascript:alert(1)",
        "data:image/png;base64,AAAA",
        "https://user:pass@cdn.americasm.tech/icon.png",
        "https://localhost/icon.png",
        "https://127.0.0.1/icon.png",
        "https://10.0.0.5/icon.png",
        "https://192.168.1.42/icon.png",
        "https://169.254.169.254/latest/meta-data/",
        "https://100.64.0.1/icon.png",
        "https://[::1]/icon.png",
        "https://[::ffff:127.0.0.1]/icon.png",
        "https://2130706433/icon.png",
        "https://0x7f000001/icon.png",
        "https://printer.local/icon.png",
        "https://intranet.internal/icon.png",
        "https://singlelabel/icon.png",
    ] {
        assert!(validate_media_url(bad).is_none(), "must reject media URL: {bad}");
        assert!(validate_website_url(bad).is_none(), "must reject website URL: {bad}");
    }
    assert!(validate_discord_invite_url("https://evil.example/invite/abc").is_none());
    assert!(validate_discord_invite_url("https://discord.gg/a").is_none());
    assert!(validate_discord_invite_url("https://discord.gg/../../evil").is_none());

    // Description sanitization
    assert_eq!(
        sanitize_server_description("<b>Harbor</b> <script>x()</script>RP\u{202E} city").as_deref(),
        Some("Harbor RP city")
    );

    // Magic-byte & 512 KiB size guard + atomic local cache + SP data/ write guard
    let fake_png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
    let fake_jpg = b"\xFF\xD8\xFF\xE0\x00\x10JFIF";
    assert_eq!(detect_image_kind(fake_png), Some(ImageKind::Png));
    assert_eq!(detect_image_kind(fake_jpg), Some(ImageKind::Jpeg));
    assert_eq!(detect_image_kind(b"<html>not an image</html>"), None);
    let mut too_big = fake_png.to_vec();
    too_big.resize(MAX_SERVER_MEDIA_BYTES + 1, 0);
    assert_eq!(detect_image_kind(&too_big), None);

    let dir = temp_dir("media_cache");
    let url = "https://cdn.americasm.tech/harbor-icon.png";
    save_cached_media_bytes(&dir, url, fake_png).expect("cache valid PNG");
    assert_eq!(load_cached_media_bytes(&dir, url).as_deref(), Some(&fake_png[..]));
    assert!(save_cached_media_bytes(&dir.join("data"), url, fake_png).is_err());
    let _ = fs::remove_dir_all(&dir);

    // Monogram fallback determinism
    let b1 = monogram_for_server("Harbor City RP", "harbor.americasm.tech:30120");
    let b2 = monogram_for_server("Harbor City RP", "HARBOR.AMERICASM.TECH:30120");
    assert_eq!(b1.initials, "HC");
    assert_eq!(b1, b2);
}

#[test]
fn theme_palette_matches_official_design_2_and_maintains_wcag_aa_contrast() {
    // Exact official AmericasM Design #2 tokens from AmericasM-Ops/web/style.css.
    assert_eq!(COL_BG_TOPBAR, rgb(0x17, 0x1A, 0x21));
    assert_eq!(COL_BG_SIDEBAR, rgb(0x16, 0x1C, 0x24));
    assert_eq!(COL_BG_CANVAS, rgb(0x1B, 0x22, 0x2C));
    assert_eq!(COL_BG_SURFACE, rgb(0x23, 0x2C, 0x39));
    assert_eq!(COL_BG_SURFACE_HOVER, rgb(0x2A, 0x35, 0x45));
    assert_eq!(COL_BG_INSET, rgb(0x11, 0x16, 0x1E));
    assert_eq!(COL_ACCENT_PLAY, rgb(0x5B, 0x8E, 0x1C));
    assert_eq!(COL_ACCENT_BLUE, rgb(0x4C, 0xA3, 0xE8));
    assert_eq!(COL_STATUS_OK, rgb(0x38, 0xB2, 0x61));
    assert_eq!(COL_STATUS_WARN, rgb(0xE0, 0xA3, 0x26));
    assert_eq!(COL_ACCENT_DANGER, rgb(0xD9, 0x44, 0x44));
    assert_eq!(COL_TEXT_PRIMARY, rgb(0xF0, 0xF4, 0xF8));
    assert_eq!(COL_TEXT_SECONDARY, rgb(0x9A, 0xB0, 0xC4));
    assert_eq!(theme::COL_TEXT_SUBTLE, rgb(0x6B, 0x7E, 0x91));

    let backgrounds = [
        COL_BG_SIDEBAR,
        COL_BG_TOPBAR,
        COL_BG_CANVAS,
        COL_BG_SURFACE,
        COL_BG_SURFACE_HOVER,
        COL_BG_INSET,
    ];
    let foregrounds = [
        COL_TEXT_PRIMARY,
        COL_TEXT_SECONDARY,
        COL_TEXT_MUTED,
        COL_ACCENT_BLUE,
        COL_STATUS_OK,
        COL_STATUS_WARN,
        COL_STATUS_DANGER,
    ];
    for fg in foregrounds {
        for bg in backgrounds {
            let ratio = contrast_ratio(fg, bg);
            assert!(
                ratio >= 4.5,
                "contrast too low: fg={fg:06x} on bg={bg:06x} -> {ratio:.2}:1"
            );
        }
    }
    assert!(
        contrast_ratio(COL_TEXT_ON_ACCENT, COL_ACCENT_PLAY) >= 3.5,
        "bold white CTA ink contrast on Design #2 Play green #5B8E1C must be legible"
    );
    assert!(
        contrast_ratio(COL_TEXT_ON_ACCENT, COL_ACCENT_DANGER) >= 3.5,
        "bold white CTA ink contrast on Design #2 Danger red #D94444 must be legible"
    );
}
