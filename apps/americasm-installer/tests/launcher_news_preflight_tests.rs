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
    builtin_americasm_3_0_notes, load_cached_news, load_initial_news, parse_news_json,
    sanitize_news_text, save_cached_news_bytes,
};
use americasm_installer::hub::preflight::{
    PreflightKind, PreflightReport, PreflightTone, evaluate_preflight,
};
use americasm_installer::{
    ASI_FILENAME, AppDataLayout, DATA_MP_SUBDIR, LauncherConfig, MODS_SUBDIR,
    SIGNATURES_TOML_FILENAME, StagedUpdatePayload, apply_verified_staged_update,
    sanitize_direct_connect_addr, write_launcher_config,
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
    assert!(
        parse_news_json(
            br#"{"schema":2,"items":[{"title":"Future"}]}"#,
            NewsSource::Live
        )
        .is_err()
    );
    assert!(parse_news_json(br#"{"schema":1,"items":[]}"#, NewsSource::Live).is_err());
    assert!(
        parse_news_json(
            br#"{"schema":1,"items":[{"title":"   "}]}"#,
            NewsSource::Live
        )
        .is_err()
    );
    assert!(
        parse_news_json(
            br#"{"schema":1,"items":[{"title":"Ok"}]} trailing"#,
            NewsSource::Live
        )
        .is_err()
    );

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

    // Missing cache falls back cleanly to built-in AmericasM 3.0 notes.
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

    // A cache older than this launcher's own notes gets them on top, once.
    let reloaded = load_initial_news(Some(&cache_path));
    assert_eq!(reloaded.source, NewsSource::Cached);
    assert_eq!(reloaded.items[0].id, "americasm-3-0");
    assert_eq!(reloaded.items[1].version, "2.0.1");
    assert_eq!(
        reloaded.items.iter().filter(|i| i.id == "americasm-3-0").count(),
        1
    );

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
    let notes = builtin_americasm_3_0_notes();
    assert!(notes.len() >= 2, "expected rich built-in patch notes feed");
    assert_eq!(notes[0].version, "AmericasM 3.0");
    assert!(
        notes[0].sections.len() >= 3,
        "AmericasM 3.0 notes should include What's New, Improvements, and Fixes"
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
// Direct Connect `americasm://connect/...` sanitization & injection guards
// -----------------------------------------------------------------------------

#[test]
fn direct_connect_accepts_connect_uri_deduplicates_and_blocks_injection() {
    let target = sanitize_direct_connect_addr("americasm://connect/play.americasm.tech:30125")
        .expect("americasm://connect/ must parse");
    assert_eq!(target.host, "play.americasm.tech");
    assert_eq!(target.port, 30125);

    // Double-pasted connect URI also deduplicates cleanly.
    let dup = sanitize_direct_connect_addr(
        "americasm://connect/127.0.0.1:30120americasm://connect/127.0.0.1:30120",
    )
    .expect("double-pasted connect URI must deduplicate");
    assert_eq!(dup.to_server_addr(), "127.0.0.1:30120");

    // Command injection via URI scheme is strictly rejected.
    assert!(sanitize_direct_connect_addr("americasm://connect/127.0.0.1:30120;calc").is_err());
}

// -----------------------------------------------------------------------------
// Server media URL validation, sanitization, caching & monogram fallback
// -----------------------------------------------------------------------------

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
        assert!(
            validate_media_url(bad).is_none(),
            "must reject media URL: {bad}"
        );
        assert!(
            validate_website_url(bad).is_none(),
            "must reject website URL: {bad}"
        );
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
    assert_eq!(
        load_cached_media_bytes(&dir, url).as_deref(),
        Some(&fake_png[..])
    );
    assert!(save_cached_media_bytes(&dir.join("data"), url, fake_png).is_err());
    let _ = fs::remove_dir_all(&dir);

    // Monogram fallback determinism
    let b1 = monogram_for_server("Harbor City RP", "harbor.americasm.tech:30120");
    let b2 = monogram_for_server("Harbor City RP", "HARBOR.AMERICASM.TECH:30120");
    assert_eq!(b1.initials, "HC");
    assert_eq!(b1, b2);
}
