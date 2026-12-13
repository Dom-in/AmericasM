//! Comprehensive integration tests for F06 Persistent Player Blocking (client-side).
//!
//! Covers:
//! - Disconnects & reconnects with atomic `<data-mp>\player_blocks.json` persistence
//! - Player name changes (mid-session and across reconnects)
//! - Numeric `PlayerId` reuse by an unrelated player (zero collateral blocking)
//! - Voice-only vs text-only vs both enforcement with real `LiveAudioEngine::headless()`
//! - Essential system / admin / broadcast announcements never blocked
//! - Privacy-preserving server-scoped opaque IDs (no raw Ed25519 or global `cta:` leakage)
//! - Scoreboard actions, Pause Menu Settings tab, and F8 console commands
//! - Corrupted, deeply nested, mixed-garbage, and oversized block stores bounded safely

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use americasm::player_blocks::{
    BLOCKED_PLAYERS_SETTINGS_PAGE_ID, BlockConsoleCommand, BlockStoreLoadStatus,
    ClientBlockManager, ClientBlockStore, SETTINGS_ROW_CLEAR_ALL, SETTINGS_ROW_ENTRY_PREFIX,
    ScoreboardBlockAction, parse_block_console_command,
};
use americasm::settings_tabs::pages::Kind;
use americasm_proto::{
    BlockChannels, BlockError, BlockRosterPeer, MAX_BLOCK_STORE_BYTES,
    MAX_BLOCKED_PLAYERS_PER_SERVER, MessageOrigin, OpaqueBlockId, PlayerId, PlayerIdentity,
    ServerBlockScope, ServerBlockSecret, VoiceFrame, VoiceRange, classify_chat_origin,
    encode_block_roster_chunks,
};
use americasm_voice::codec::{CODEC_PCM16, VOICE_SAMPLE_RATE_HZ};
use americasm_voice::engine::LiveAudioEngine;
use americasm_voice::spatial::ListenerPose;

static TEMP_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

fn fresh_temp_dir(tag: &str) -> PathBuf {
    let n = TEMP_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "americasm-f06-client-{tag}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn synthetic_voice_frames(speaker_id: PlayerId, first_seq: u32, radio_freq: u32) -> Vec<VoiceFrame> {
    (first_seq..first_seq + 3)
        .map(|seq| VoiceFrame {
            speaker_id,
            seq,
            codec_id: CODEC_PCM16,
            sample_rate: VOICE_SAMPLE_RATE_HZ,
            channels: 1,
            range: VoiceRange::Normal,
            radio_freq,
            data: vec![0x30; 640],
        })
        .collect()
}

fn make_identity(seed_byte: u8) -> PlayerIdentity {
    PlayerIdentity::from_secret_bytes([seed_byte; 32])
}

#[test]
fn voice_only_vs_text_only_vs_both_with_live_audio_engine() {
    let srv_secret = ServerBlockSecret::from_secret_bytes([0xa1; 32]);
    let srv_scope = ServerBlockScope::from_server_pubkey(&[0xb1; 32]);

    let local_id = make_identity(0x01);
    let voice_target = make_identity(0x02);
    let text_target = make_identity(0x03);
    let both_target = make_identity(0x04);

    let mut mgr = ClientBlockManager::new();
    mgr.on_connected(srv_scope, PlayerId(1));
    mgr.on_peer_joined(
        PlayerId(1),
        srv_secret.derive_opaque_id(local_id.id()),
        "LocalMe",
        100,
    );
    mgr.on_peer_joined(
        PlayerId(2),
        srv_secret.derive_opaque_id(voice_target.id()),
        "LoudMic",
        100,
    );
    mgr.on_peer_joined(
        PlayerId(3),
        srv_secret.derive_opaque_id(text_target.id()),
        "ChatSpammer",
        100,
    );
    mgr.on_peer_joined(
        PlayerId(4),
        srv_secret.derive_opaque_id(both_target.id()),
        "FullGriefer",
        100,
    );

    mgr.set_block_for_player(PlayerId(2), BlockChannels::VOICE, 101)
        .unwrap();
    mgr.set_block_for_player(PlayerId(3), BlockChannels::TEXT, 101)
        .unwrap();
    mgr.set_block_for_player(PlayerId(4), BlockChannels::BOTH, 101)
        .unwrap();

    // Voice-only: blocks voice, allows text.
    assert!(mgr.should_block_voice(PlayerId(2)));
    assert!(!mgr.should_block_text(MessageOrigin::Player(PlayerId(2))));

    // Text-only: allows voice, blocks text.
    assert!(!mgr.should_block_voice(PlayerId(3)));
    assert!(mgr.should_block_text(MessageOrigin::Player(PlayerId(3))));

    // Both: blocks voice AND text.
    assert!(mgr.should_block_voice(PlayerId(4)));
    assert!(mgr.should_block_text(MessageOrigin::Player(PlayerId(4))));

    // Verify real LiveAudioEngine enforcement (both pre-ingest filter and mixer mute).
    let mut voice = LiveAudioEngine::headless();
    mgr.sync_voice_engine_all(&mut voice);
    assert_eq!(voice.player_effective_gain(PlayerId(2)), 0.0);
    assert!(voice.player_effective_gain(PlayerId(3)) > 0.0);
    assert_eq!(voice.player_effective_gain(PlayerId(4)), 0.0);

    let now = Instant::now();
    let listener = ListenerPose::from_pos_heading([0.0; 3], 0.0);
    let positions = HashMap::from([
        (PlayerId(2), [1.0, 0.0, 0.0]),
        (PlayerId(3), [1.0, 0.0, 0.0]),
        (PlayerId(4), [1.0, 0.0, 0.0]),
    ]);

    // Blocked speakers (2, 4) produce zero mixed audio even if frames bypass pre-filter.
    voice.ingest_rx_frames(synthetic_voice_frames(PlayerId(2), 1, 0), now);
    voice.ingest_rx_frames(synthetic_voice_frames(PlayerId(4), 1, 0), now);
    assert!(
        !voice.step_rx_mix(listener, &positions, now),
        "voice-blocked speakers must contribute zero audio to playback"
    );

    // Pre-ingest filter strips speakers 2 and 4 while keeping text-only speaker 3.
    let mut batch = synthetic_voice_frames(PlayerId(2), 10, 0);
    batch.extend(synthetic_voice_frames(PlayerId(3), 1, 0));
    batch.extend(synthetic_voice_frames(PlayerId(4), 10, 0));
    let filtered = mgr.filter_incoming_voice_frames(batch);
    assert!(filtered.iter().all(|f| f.speaker_id == PlayerId(3)));
    assert_eq!(filtered.len(), 3);

    // Text-only blocked speaker 3's voice plays cleanly!
    voice.ingest_rx_frames(filtered, now);
    assert!(
        voice.step_rx_mix(listener, &positions, now),
        "text-only blocked speaker must remain audible"
    );
}

#[test]
fn persists_across_disconnects_reconnects_and_name_changes() {
    let dir = fresh_temp_dir("persist-rename");
    let srv_secret = ServerBlockSecret::from_secret_bytes([0xc2; 32]);
    let srv_scope = ServerBlockScope::from_server_pubkey(&[0xd2; 32]);

    let alice = make_identity(0x10);
    let griefer = make_identity(0x20);
    let griefer_opaque = srv_secret.derive_opaque_id(griefer.id());

    // Session 1: block Griefer at PlayerId(5) for BOTH, then rename Griefer mid-session.
    {
        let (mut mgr, report) = ClientBlockManager::load_or_default(&dir);
        assert_eq!(report.status, BlockStoreLoadStatus::NotFound);
        mgr.on_connected(srv_scope, PlayerId(1));
        mgr.on_peer_joined(
            PlayerId(1),
            srv_secret.derive_opaque_id(alice.id()),
            "Alice",
            1000,
        );
        mgr.on_peer_joined(PlayerId(5), griefer_opaque, "GrieferOriginal", 1000);
        mgr.set_block_for_player(PlayerId(5), BlockChannels::BOTH, 1005)
            .unwrap();

        // Mid-session name change must NOT break the block and MUST update stored label.
        assert!(mgr.on_peer_renamed(PlayerId(5), "DisguisedName", 1010));
        assert!(mgr.should_block_voice(PlayerId(5)));
        assert!(mgr.should_block_text(MessageOrigin::Player(PlayerId(5))));
        assert_eq!(
            mgr.active_server_entries()[0].last_known_name,
            "DisguisedName"
        );

        mgr.on_disconnected();
        // After disconnect, transient numeric PlayerId(5) is cleared from active map.
        assert!(!mgr.should_block_voice(PlayerId(5)));
        assert!(!mgr.should_block_text(MessageOrigin::Player(PlayerId(5))));
    }

    // Verify on-disk file NEVER leaks raw Ed25519 or global `cta:` identity.
    let saved_json = fs::read_to_string(dir.join("player_blocks.json")).unwrap();
    assert!(!saved_json.contains(griefer.id().as_str()));
    assert!(!saved_json.contains("cta:"));
    assert!(saved_json.contains(&griefer_opaque.to_prefixed_string()));
    assert!(saved_json.contains("DisguisedName"));

    // Session 2: cold restart from disk, reconnect to same server; Griefer joins with NEW
    // PlayerId(42) AND a third name "BrandNewAlias".
    {
        let (mut mgr, report) = ClientBlockManager::load_or_default(&dir);
        assert_eq!(report.status, BlockStoreLoadStatus::Clean);
        assert_eq!(report.loaded_servers, 1);
        assert_eq!(report.loaded_entries, 1);

        mgr.on_connected(srv_scope, PlayerId(9));
        let roster = encode_block_roster_chunks(
            true,
            srv_scope,
            &[
                BlockRosterPeer {
                    player_id: PlayerId(9),
                    opaque_id: srv_secret.derive_opaque_id(alice.id()),
                    display_name: "Alice".to_owned(),
                },
                BlockRosterPeer {
                    player_id: PlayerId(42),
                    opaque_id: griefer_opaque,
                    display_name: "BrandNewAlias".to_owned(),
                },
            ],
        );
        for chunk in roster {
            mgr.apply_roster_payload(&chunk, 2000).unwrap();
        }

        // Immediately blocked at new numeric PlayerId(42) with updated display name!
        assert!(mgr.should_block_voice(PlayerId(42)));
        assert!(mgr.should_block_text(MessageOrigin::Player(PlayerId(42))));
        assert_eq!(
            mgr.active_server_entries()[0].last_known_name,
            "BrandNewAlias"
        );

        let mut voice = LiveAudioEngine::headless();
        mgr.sync_voice_engine_all(&mut voice);
        assert_eq!(voice.player_effective_gain(PlayerId(42)), 0.0);
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn network_id_reuse_by_unrelated_player_is_never_blocked() {
    let srv_secret = ServerBlockSecret::from_secret_bytes([0xe3; 32]);
    let srv_scope = ServerBlockScope::from_server_pubkey(&[0xf3; 32]);

    let local = make_identity(0x31);
    let griefer = make_identity(0x32);
    let innocent = make_identity(0x33);

    let griefer_opaque = srv_secret.derive_opaque_id(griefer.id());
    let innocent_opaque = srv_secret.derive_opaque_id(innocent.id());
    assert_ne!(griefer_opaque, innocent_opaque);

    let mut mgr = ClientBlockManager::new();
    let mut voice = LiveAudioEngine::headless();

    mgr.on_connected(srv_scope, PlayerId(1));
    mgr.on_peer_joined(
        PlayerId(1),
        srv_secret.derive_opaque_id(local.id()),
        "Local",
        500,
    );
    mgr.on_peer_joined(PlayerId(5), griefer_opaque, "Griefer", 500);
    mgr.set_block_for_player(PlayerId(5), BlockChannels::BOTH, 501)
        .unwrap();
    mgr.sync_voice_engine_peer(&mut voice, PlayerId(5));
    assert!(mgr.should_block_voice(PlayerId(5)));
    assert!(mgr.should_block_text(MessageOrigin::Player(PlayerId(5))));
    assert_eq!(voice.player_effective_gain(PlayerId(5)), 0.0);

    // Griefer disconnects!
    mgr.on_peer_left_with_voice(PlayerId(5), false, &mut voice);
    assert!(!mgr.should_block_voice(PlayerId(5)));
    assert!(!mgr.should_block_text(MessageOrigin::Player(PlayerId(5))));

    // Unrelated player InnocentBob inherits the exact same numeric network ID: PlayerId(5)!
    let inherited_channels = mgr.on_peer_joined(PlayerId(5), innocent_opaque, "InnocentBob", 520);
    assert_eq!(inherited_channels, BlockChannels::NONE);
    mgr.sync_voice_engine_peer(&mut voice, PlayerId(5));

    assert!(
        !mgr.should_block_voice(PlayerId(5)),
        "unrelated player inheriting old PlayerId must NOT be voice-blocked"
    );
    assert!(
        !mgr.should_block_text(MessageOrigin::Player(PlayerId(5))),
        "unrelated player inheriting old PlayerId must NOT be text-blocked"
    );
    assert!(
        voice.player_effective_gain(PlayerId(5)) > 0.0,
        "unrelated player inheriting old PlayerId must remain audible in LiveAudioEngine"
    );

    let now = Instant::now();
    let listener = ListenerPose::from_pos_heading([0.0; 3], 0.0);
    let pos = HashMap::from([(PlayerId(5), [2.0, 0.0, 0.0])]);
    let frames = mgr.filter_incoming_voice_frames(synthetic_voice_frames(PlayerId(5), 1, 0));
    assert_eq!(frames.len(), 3);
    voice.ingest_rx_frames(frames, now);
    assert!(voice.step_rx_mix(listener, &pos, now));

    // Griefer later reconnects on PlayerId(17) -> immediately re-blocked!
    let rearmed = mgr.on_peer_joined(PlayerId(17), griefer_opaque, "GrieferReturned", 540);
    assert_eq!(rearmed, BlockChannels::BOTH);
    mgr.sync_voice_engine_peer(&mut voice, PlayerId(17));
    assert!(mgr.should_block_voice(PlayerId(17)));
    assert!(mgr.should_block_text(MessageOrigin::Player(PlayerId(17))));
    assert_eq!(voice.player_effective_gain(PlayerId(17)), 0.0);

    // Defensive check: even if PlayerId(17) is reused without a prior `on_peer_left`,
    // `on_peer_joined` must scrub the stale block cleanly.
    let another_innocent = make_identity(0x34);
    let clean = mgr.on_peer_joined(
        PlayerId(17),
        srv_secret.derive_opaque_id(another_innocent.id()),
        "CleanJoin",
        560,
    );
    assert_eq!(clean, BlockChannels::NONE);
    assert!(!mgr.should_block_voice(PlayerId(17)));
    assert!(!mgr.should_block_text(MessageOrigin::Player(PlayerId(17))));
}

#[test]
fn essential_system_and_admin_announcements_are_never_blocked() {
    let srv_secret = ServerBlockSecret::from_secret_bytes([0x44; 32]);
    let srv_scope = ServerBlockScope::from_server_pubkey(&[0x45; 32]);

    let local = make_identity(0x41);
    let admin = make_identity(0x42);

    let mut mgr = ClientBlockManager::new();
    mgr.on_connected(srv_scope, PlayerId(1));
    mgr.on_peer_joined(
        PlayerId(1),
        srv_secret.derive_opaque_id(local.id()),
        "PlayerOne",
        100,
    );
    mgr.on_peer_joined(
        PlayerId(7),
        srv_secret.derive_opaque_id(admin.id()),
        "StaffMember",
        100,
    );

    // Player blocks StaffMember's personal account for BOTH voice & text.
    mgr.set_block_for_player(PlayerId(7), BlockChannels::BOTH, 105)
        .unwrap();

    // Personal chat & proximity RP chat from StaffMember ARE blocked.
    assert!(mgr.should_block_text(MessageOrigin::Player(PlayerId(7))));
    let prox = classify_chat_origin(
        PlayerId::SERVER,
        "cta:chat:proximity",
        Some("me"),
        Some(PlayerId(7)),
    );
    assert!(mgr.should_block_text(prox));

    // Essential system, admin, and broadcast notices MUST NEVER be blocked!
    assert!(!mgr.should_block_text(MessageOrigin::System));
    assert!(!mgr.should_block_text(MessageOrigin::AdminAnnouncement));
    assert!(!mgr.should_block_text(MessageOrigin::EssentialBroadcast));
    assert!(!mgr.should_block_text(MessageOrigin::Player(PlayerId::SERVER)));

    for channel in ["System", "ANNOUNCEMENT", "Admin", "Server", "Broadcast", "Maintenance"] {
        // Genuine server-originated notice (wire_sender = SERVER, explicit_player_sender = None)
        // must NEVER be blocked.
        let genuine_origin = classify_chat_origin(
            PlayerId::SERVER,
            "cta:ui:chatMessage",
            Some(channel),
            None,
        );
        assert!(
            !mgr.should_block_text(genuine_origin),
            "genuine server channel '{channel}' must never be blocked"
        );

        // Regression [BLOCKING-1]: a blocked griefer naming their character "Admin", "System",
        // "ANNOUNCEMENT", "Notice", "Broadcast", "Server", etc. MUST STILL BE BLOCKED when
        // `explicit_player_sender = Some(PlayerId(7))`!
        let spoofed_origin = classify_chat_origin(
            PlayerId::SERVER,
            "cta:ui:chatMessage",
            Some(channel),
            Some(PlayerId(7)),
        );
        assert!(
            mgr.should_block_text(spoofed_origin),
            "spoofed character name '{channel}' from blocked player #7 must NOT bypass text block"
        );
    }
}

#[test]
fn server_scoped_isolation_and_self_block_prevention() {
    let secret_a = ServerBlockSecret::from_secret_bytes([0xaa; 32]);
    let scope_a = ServerBlockScope::from_server_pubkey(&[0xa0; 32]);
    let secret_b = ServerBlockSecret::from_secret_bytes([0xbb; 32]);
    let scope_b = ServerBlockScope::from_server_pubkey(&[0xb0; 32]);

    let local = make_identity(0x51);
    let peer = make_identity(0x52);

    let peer_a = secret_a.derive_opaque_id(peer.id());
    let peer_b = secret_b.derive_opaque_id(peer.id());
    assert_ne!(peer_a, peer_b, "opaque IDs must be server-scoped");

    let mut mgr = ClientBlockManager::new();
    mgr.on_connected(scope_a, PlayerId(1));
    mgr.on_peer_joined(
        PlayerId(1),
        secret_a.derive_opaque_id(local.id()),
        "Local",
        10,
    );
    mgr.on_peer_joined(PlayerId(2), peer_a, "Peer", 10);

    // Cannot block self (by PlayerId or by OpaqueBlockId).
    assert_eq!(
        mgr.set_block_for_player(PlayerId(1), BlockChannels::BOTH, 11),
        Err(BlockError::CannotBlockSelf)
    );
    assert_eq!(
        mgr.set_block_for_opaque(
            secret_a.derive_opaque_id(local.id()),
            "Local",
            BlockChannels::BOTH,
            11
        ),
        Err(BlockError::CannotBlockSelf)
    );
    // Cannot block unknown / offline numeric PlayerId.
    assert_eq!(
        mgr.set_block_for_player(PlayerId(99), BlockChannels::BOTH, 11),
        Err(BlockError::UnknownPlayer(PlayerId(99)))
    );

    // Block peer on Server A.
    mgr.set_block_for_player(PlayerId(2), BlockChannels::BOTH, 12)
        .unwrap();
    assert!(mgr.should_block_voice(PlayerId(2)));

    // Switch to Server B: peer is NOT blocked on Server B.
    mgr.on_disconnected();
    mgr.on_connected(scope_b, PlayerId(1));
    mgr.on_peer_joined(
        PlayerId(1),
        secret_b.derive_opaque_id(local.id()),
        "Local",
        20,
    );
    mgr.on_peer_joined(PlayerId(2), peer_b, "Peer", 20);
    assert!(!mgr.should_block_voice(PlayerId(2)));
    assert!(!mgr.should_block_text(MessageOrigin::Player(PlayerId(2))));
    assert!(mgr.active_server_entries().is_empty());
}

#[test]
fn scoreboard_actions_settings_page_and_console_commands() {
    let secret = ServerBlockSecret::from_secret_bytes([0x66; 32]);
    let scope = ServerBlockScope::from_server_pubkey(&[0x67; 32]);

    let local = make_identity(0x61);
    let target = make_identity(0x62);
    let target_opaque = secret.derive_opaque_id(target.id());

    let mut mgr = ClientBlockManager::new();
    mgr.on_connected(scope, PlayerId(1));
    mgr.on_peer_joined(
        PlayerId(1),
        secret.derive_opaque_id(local.id()),
        "Me",
        100,
    );
    mgr.on_peer_joined(PlayerId(8), target_opaque, "TargetPlayer", 100);

    // Scoreboard view marks local player non-blockable, target blockable.
    let sb = mgr.scoreboard_entries(&[
        (PlayerId(1), "Me".to_owned()),
        (PlayerId(8), "TargetPlayer".to_owned()),
    ]);
    assert!(!sb[0].can_block);
    assert!(sb[1].can_block);
    assert_eq!(sb[1].badge, "");

    // Scoreboard ToggleVoice -> Voice Only -> ToggleText -> Both.
    let m1 = mgr
        .apply_scoreboard_action(ScoreboardBlockAction::ToggleVoice(PlayerId(8)), 101)
        .unwrap();
    assert_eq!(m1.channels, BlockChannels::VOICE);
    let m2 = mgr
        .apply_scoreboard_action(ScoreboardBlockAction::ToggleText(PlayerId(8)), 102)
        .unwrap();
    assert_eq!(m2.channels, BlockChannels::BOTH);

    let sb2 = mgr.scoreboard_entries(&[(PlayerId(8), "TargetPlayer".to_owned())]);
    assert_eq!(sb2[0].badge, "BLOCKED");

    // Settings tab lists TargetPlayer [Online #8] with current value = 3 (Voice & Text).
    let page = mgr.build_settings_page();
    assert_eq!(page.id, BLOCKED_PLAYERS_SETTINGS_PAGE_ID);
    assert_eq!(page.label, "Blocked Players");
    let rows = &page.sections[0].rows;
    assert_eq!(rows.len(), 2); // 1 entry + Clear All button
    assert!(rows[0].label.contains("TargetPlayer"));
    assert!(rows[0].label.contains("#8"));
    assert_eq!(rows[0].value, BlockChannels::BOTH.to_settings_index());
    assert!(matches!(rows[0].kind, Kind::List(ref opts) if opts.len() == 4));
    assert_eq!(rows[1].id, SETTINGS_ROW_CLEAR_ALL);

    // NUI JSON contains opaqueId and displayName, never raw cta: identity.
    let nui_json = mgr.build_settings_nui_json();
    assert!(nui_json.contains(&target_opaque.to_prefixed_string()));
    assert!(nui_json.contains("TargetPlayer"));
    assert!(!nui_json.contains("cta:"));

    // Settings change: switch TargetPlayer from Both (3) -> Text Only (2).
    let row_id = format!("{SETTINGS_ROW_ENTRY_PREFIX}{target_opaque}");
    let res = mgr.apply_settings_page_changes(&[(row_id.clone(), 2)], 110);
    assert_eq!(res.mutations.len(), 1);
    assert_eq!(res.mutations[0].channels, BlockChannels::TEXT);
    assert_eq!(res.changed_voice_pids, vec![PlayerId(8)]);
    assert!(!mgr.should_block_voice(PlayerId(8)));
    assert!(mgr.should_block_text(MessageOrigin::Player(PlayerId(8))));

    // Settings change: Unblock (0).
    let res2 = mgr.apply_settings_page_changes(&[(row_id, 0)], 120);
    assert_eq!(res2.mutations.len(), 1);
    assert_eq!(res2.mutations[0].channels, BlockChannels::NONE);
    assert!(mgr.active_server_entries().is_empty());

    // Console command parser coverage.
    assert_eq!(
        parse_block_console_command("block", "8 voice"),
        Ok(BlockConsoleCommand::SetByPid {
            player_id: PlayerId(8),
            channels: BlockChannels::VOICE
        })
    );
    assert_eq!(
        parse_block_console_command("block", "8"),
        Ok(BlockConsoleCommand::SetByPid {
            player_id: PlayerId(8),
            channels: BlockChannels::BOTH
        })
    );
    assert_eq!(
        parse_block_console_command("unblock", &target_opaque.to_prefixed_string()),
        Ok(BlockConsoleCommand::UnblockByOpaque(target_opaque))
    );
    assert_eq!(
        parse_block_console_command("blocks", "clear"),
        Ok(BlockConsoleCommand::ClearAll)
    );
}

#[test]
fn corrupted_oversized_and_over_cap_block_stores_are_bounded_safely() {
    let dir = fresh_temp_dir("corrupt-bounds");
    let store_path = dir.join("player_blocks.json");

    // 1. Oversized file (> MAX_BLOCK_STORE_BYTES = 512 KiB) rejected safely without panic.
    let huge = vec![b' '; MAX_BLOCK_STORE_BYTES + 16_384];
    fs::write(&store_path, &huge).unwrap();
    let (store, report) = ClientBlockStore::load_from_path(&store_path);
    assert_eq!(
        report.status,
        BlockStoreLoadStatus::OversizedRejected {
            max_bytes: MAX_BLOCK_STORE_BYTES
        }
    );
    assert_eq!(store.server_count(), 0);

    // 2. Binary garbage / invalid UTF-8 -> clean CorruptedFallback.
    fs::write(&store_path, [0xff, 0xfe, 0x00, 0x80, 0x99]).unwrap();
    let (store, report) = ClientBlockStore::load_from_path(&store_path);
    assert!(matches!(
        report.status,
        BlockStoreLoadStatus::CorruptedFallback { .. }
    ));
    assert_eq!(store.server_count(), 0);

    // 3. Truncated / deeply nested JSON -> clean CorruptedFallback.
    let deep = "{".repeat(40) + &"}".repeat(40);
    let (_, report) = ClientBlockStore::parse_json_bounded(&deep);
    assert!(matches!(
        report.status,
        BlockStoreLoadStatus::CorruptedFallback { .. }
    ));

    let (_, report) = ClientBlockStore::parse_json_bounded("{\"version\": 1, \"servers\": {");
    assert!(matches!(
        report.status,
        BlockStoreLoadStatus::CorruptedFallback { .. }
    ));

    // 4. Mixed valid + corrupted + duplicate + over-cap (310 entries > 256 cap).
    let scope = ServerBlockScope::from_server_pubkey(&[0x99; 32]);
    let mut json = format!("{{\"version\": 1, \"servers\": {{\"{scope}\": [\n");
    // Corrupt entries: zero opaque ID, invalid channels, empty channel ("none"), bad key.
    json.push_str(
        "  {\"opaque_id\": \"blk:00000000000000000000000000000000\", \"channels\": \"both\"},\n",
    );
    json.push_str(
        "  {\"opaque_id\": \"blk:11111111111111111111111111111111\", \"channels\": \"invalid\"},\n",
    );
    json.push_str(
        "  {\"opaque_id\": \"blk:22222222222222222222222222222222\", \"channels\": \"none\"},\n",
    );
    json.push_str("  \"not-an-object\",\n");
    for i in 1u16..=310 {
        let mut bytes = [0u8; 16];
        bytes[0..2].copy_from_slice(&i.to_le_bytes());
        let oid = OpaqueBlockId::from_bytes_checked(bytes).unwrap();
        json.push_str(&format!(
            "  {{\"opaque_id\": \"{oid}\", \"channels\": \"voice\", \"last_known_name\": \"User{i}\", \"blocked_at\": 1, \"updated_at\": 2}}{}\n",
            if i < 310 { "," } else { "" }
        ));
    }
    json.push_str("], \"not-a-scope\": []}}}");
    // Fix trailing brace so JSON is syntactically valid.
    json.pop();

    let (recovered, report) = ClientBlockStore::parse_json_bounded(&json);
    assert_eq!(report.loaded_servers, 1);
    assert_eq!(report.loaded_entries, MAX_BLOCKED_PLAYERS_PER_SERVER);
    match report.status {
        BlockStoreLoadStatus::Recovered {
            dropped_entries,
            truncated_entries,
            ..
        } => {
            assert!(truncated_entries);
            assert!(dropped_entries >= 50);
        }
        other => panic!("expected Recovered, got {other:?}"),
    }
    assert_eq!(
        recovered.entries_for_server(scope).unwrap().len(),
        MAX_BLOCKED_PLAYERS_PER_SERVER
    );

    // 5. Live manager enforces per-server cap while still allowing updates to existing entries.
    let mut mgr = ClientBlockManager::new();
    mgr.set_max_blocks_per_server(4);
    mgr.on_connected(scope, PlayerId(1));
    for i in 1u16..=4 {
        let mut bytes = [0u8; 16];
        bytes[0..2].copy_from_slice(&i.to_le_bytes());
        let oid = OpaqueBlockId::from_bytes_checked(bytes).unwrap();
        mgr.set_block_for_opaque(oid, &format!("P{i}"), BlockChannels::VOICE, 10)
            .unwrap();
    }
    let fifth = OpaqueBlockId::from_bytes_checked([0x77; 16]).unwrap();
    assert_eq!(
        mgr.set_block_for_opaque(fifth, "P5", BlockChannels::BOTH, 11),
        Err(BlockError::BlockListFull { cap: 4 })
    );
    // Updating an existing blocked player at cap still works!
    let mut first_bytes = [0u8; 16];
    first_bytes[0..2].copy_from_slice(&1u16.to_le_bytes());
    let first = OpaqueBlockId::from_bytes_checked(first_bytes).unwrap();
    assert!(
        mgr.set_block_for_opaque(first, "P1", BlockChannels::BOTH, 12)
            .is_ok()
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn offline_unblock_via_settings_special_chars_and_self_entry_scrub() {
    let dir = fresh_temp_dir("offline-special-self");
    let srv_secret = ServerBlockSecret::from_secret_bytes([0x71; 32]);
    let srv_scope = ServerBlockScope::from_server_pubkey(&[0x72; 32]);
    let local = make_identity(0x73);
    let target = make_identity(0x74);
    let local_opaque = srv_secret.derive_opaque_id(local.id());
    let target_opaque = srv_secret.derive_opaque_id(target.id());

    // Pre-populate store with both a special-character target AND a hand-edited self-block entry.
    let raw_json = format!(
        "{{\"version\": 1, \"servers\": {{\"{srv_scope}\": [\
          {{\"opaque_id\": \"{local_opaque}\", \"channels\": \"both\", \"last_known_name\": \"Self\", \"blocked_at\": 1, \"updated_at\": 1}},\
          {{\"opaque_id\": \"{target_opaque}\", \"channels\": \"both\", \"last_known_name\": \"Alex \\\"Ace\\\" \\\\ O'Brien\", \"blocked_at\": 10, \"updated_at\": 20}}\
        ]}}}}"
    );
    fs::write(dir.join("player_blocks.json"), raw_json).unwrap();

    let (mut mgr, report) = ClientBlockManager::load_or_default(&dir);
    assert_eq!(report.status, BlockStoreLoadStatus::Clean);
    mgr.on_connected(srv_scope, PlayerId(1));

    // Receiving local player's own roster entry automatically scrubs the hand-edited self-block!
    mgr.on_peer_joined(PlayerId(1), local_opaque, "Self", 30);
    let entries = mgr.active_server_entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].opaque_id, target_opaque);
    assert_eq!(entries[0].last_known_name, "Alex \"Ace\" \\ O'Brien");

    // Target is currently OFFLINE, yet Settings page still lists them and allows changing/unblocking!
    let page = mgr.build_settings_page();
    assert!(page.sections[0].rows[0].label.contains("Alex \"Ace\" \\ O'Brien"));
    assert!(!page.sections[0].rows[0].label.contains("[Online"));

    let row_id = format!("{SETTINGS_ROW_ENTRY_PREFIX}{target_opaque}");
    let res = mgr.apply_settings_page_changes(&[(row_id, 0)], 40);
    assert_eq!(res.mutations.len(), 1);
    assert_eq!(res.mutations[0].channels, BlockChannels::NONE);
    assert_eq!(res.mutations[0].affected_player_id, None);
    assert!(mgr.active_server_entries().is_empty());

    // Reload from disk and verify unblock persisted!
    let (mgr2, _) = ClientBlockManager::load_or_default(&dir);
    assert_eq!(mgr2.store().server_count(), 0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn bidirectional_connect_sync_reconciles_without_wiping_either_side() {
    use americasm_proto::{BlockSyncEntry, decode_block_sync, encode_block_sync_chunks};

    let dir_fresh = fresh_temp_dir("sync-fresh");
    let dir_local = fresh_temp_dir("sync-local");
    let srv_secret = ServerBlockSecret::from_secret_bytes([0x81; 32]);
    let srv_scope = ServerBlockScope::from_server_pubkey(&[0x82; 32]);

    let alice = make_identity(0x83);
    let target_server_only = make_identity(0x84);
    let target_local_only = make_identity(0x85);

    let alice_oid = srv_secret.derive_opaque_id(alice.id());
    let server_target_oid = srv_secret.derive_opaque_id(target_server_only.id());
    let local_target_oid = srv_secret.derive_opaque_id(target_local_only.id());

    let roster_chunks = encode_block_roster_chunks(
        true,
        srv_scope,
        &[
            BlockRosterPeer {
                player_id: PlayerId(1),
                opaque_id: alice_oid,
                display_name: "Alice".to_owned(),
            },
            BlockRosterPeer {
                player_id: PlayerId(2),
                opaque_id: server_target_oid,
                display_name: "ServerBlocked".to_owned(),
            },
            BlockRosterPeer {
                player_id: PlayerId(3),
                opaque_id: local_target_oid,
                display_name: "LocalBlocked".to_owned(),
            },
        ],
    );

    // 1. Fresh client (empty local store) connects: `take_initial_sync_chunks()` MUST emit zero
    //    packets so it never wipes server SQLite, and receiving server's merge sync activates the
    //    server-persisted block immediately.
    {
        let (mut fresh_mgr, _) = ClientBlockManager::load_or_default(&dir_fresh);
        fresh_mgr.on_connected(srv_scope, PlayerId(1));
        for chunk in &roster_chunks {
            fresh_mgr.apply_roster_payload(chunk, 100).unwrap();
        }
        assert!(
            fresh_mgr.take_initial_sync_chunks().is_empty(),
            "fresh client must NOT send an empty full_replace that would wipe server SQLite"
        );

        let srv_push = encode_block_sync_chunks(
            false,
            &[BlockSyncEntry {
                opaque_id: server_target_oid,
                channels: BlockChannels::BOTH,
            }],
        );
        for chunk in srv_push {
            fresh_mgr.apply_server_sync_payload(&chunk, 101).unwrap();
        }
        assert!(fresh_mgr.should_block_voice(PlayerId(2)));
        assert!(fresh_mgr.should_block_text(MessageOrigin::Player(PlayerId(2))));
    }

    // 2. Client with pre-existing local block connects (even after `on_connected(scope, ...)`!):
    //    `take_initial_sync_chunks()` MUST fire ONCE with `full_replace = false`, and receiving
    //    server's merge sync with a second target MUST produce the union of both targets!
    {
        let (mut local_mgr, _) = ClientBlockManager::load_or_default(&dir_local);
        local_mgr.on_connected(srv_scope, PlayerId(1));
        local_mgr
            .set_block_for_opaque(local_target_oid, "LocalBlocked", BlockChannels::VOICE, 50)
            .unwrap();
        local_mgr.on_disconnected();

        // Reconnect: `on_connected` already sets `active_server = Some(srv_scope)`!
        local_mgr.on_connected(srv_scope, PlayerId(1));
        for chunk in &roster_chunks {
            local_mgr.apply_roster_payload(chunk, 200).unwrap();
        }
        let initial_chunks = local_mgr.take_initial_sync_chunks();
        assert_eq!(initial_chunks.len(), 1);
        let decoded = decode_block_sync(&initial_chunks[0]).unwrap();
        assert!(
            !decoded.full_replace,
            "initial connect sync must be non-destructive (full_replace = false)"
        );
        assert_eq!(decoded.entries.len(), 1);
        assert_eq!(decoded.entries[0].opaque_id, local_target_oid);
        assert_eq!(decoded.entries[0].channels, BlockChannels::VOICE);

        // One-shot guarantee: subsequent calls during the same session emit nothing.
        assert!(local_mgr.take_initial_sync_chunks().is_empty());

        // Server pushes its SQLite block (`server_target_oid`) with `full_replace = false`:
        // client merges it without wiping `local_target_oid`!
        let srv_push = encode_block_sync_chunks(
            false,
            &[BlockSyncEntry {
                opaque_id: server_target_oid,
                channels: BlockChannels::TEXT,
            }],
        );
        for chunk in srv_push {
            local_mgr.apply_server_sync_payload(&chunk, 201).unwrap();
        }
        assert!(local_mgr.should_block_text(MessageOrigin::Player(PlayerId(2))));
        assert!(!local_mgr.should_block_voice(PlayerId(2)));
        assert!(local_mgr.should_block_voice(PlayerId(3)));
        assert!(!local_mgr.should_block_text(MessageOrigin::Player(PlayerId(3))));
        assert_eq!(local_mgr.active_server_entries().len(), 2);
    }

    let _ = fs::remove_dir_all(&dir_fresh);
    let _ = fs::remove_dir_all(&dir_local);
}

#[test]
fn m2_f06_03_04_scoreboard_nui_callbacks_and_f8_name_console_commands() {
    let server_pk = [0x66; 32];
    let scope = ServerBlockScope::from_server_pubkey(&server_pk);
    let secret = ServerBlockSecret::generate().expect("csprng secret");
    let alice_id = PlayerIdentity::generate().unwrap();
    let bob_id = PlayerIdentity::generate().unwrap();
    let alice_oid = secret.derive_opaque_id(alice_id.id());
    let bob_oid = secret.derive_opaque_id(bob_id.id());

    let mut mgr = ClientBlockManager::new();
    let mut voice = LiveAudioEngine::headless();
    mgr.on_connected(scope, PlayerId(1));
    mgr.on_peer_joined(PlayerId(1), alice_oid, "Alice", 10);
    mgr.on_peer_joined(PlayerId(2), bob_oid, "Bob Vance", 10);

    // Scoreboard flags: self cannot be blocked; remote peer can be blocked.
    assert_eq!(mgr.scoreboard_player_block_flags(PlayerId(1)), (false, false, false));
    assert_eq!(mgr.scoreboard_player_block_flags(PlayerId(2)), (true, false, false));

    // NUI callback `blocks:toggleVoice` blocks voice and immediately syncs LiveAudioEngine.
    let m1 = mgr
        .handle_scoreboard_nui_callback("blocks:toggleVoice", PlayerId(2), Some(&mut voice), 20)
        .unwrap()
        .expect("handled toggleVoice");
    assert_eq!(m1.channels, BlockChannels::VOICE);
    assert_eq!(mgr.scoreboard_player_block_flags(PlayerId(2)), (true, true, false));
    assert_eq!(voice.player_effective_gain(PlayerId(2)), 0.0);

    // NUI callback `blocks:toggleText` adds text block -> BOTH.
    let m2 = mgr
        .handle_scoreboard_nui_callback("blocks:toggleText", PlayerId(2), Some(&mut voice), 21)
        .unwrap()
        .expect("handled toggleText");
    assert_eq!(m2.channels, BlockChannels::BOTH);
    assert_eq!(mgr.scoreboard_player_block_flags(PlayerId(2)), (true, true, true));

    // F8 console `unblock Bob` resolves by name and unblocks + unmutes voice.
    let res_unblock = mgr.execute_console_command("unblock", "Bob", Some(&mut voice), 22);
    assert!(res_unblock.wire_update.is_some());
    assert!(res_unblock.refresh_settings_page);
    assert!(!mgr.should_block_voice(PlayerId(2)));
    assert!(!mgr.should_block_text(MessageOrigin::Player(PlayerId(2))));
    assert!(voice.player_effective_gain(PlayerId(2)) > 0.0);

    // F8 console `block Bob Vance text` resolves multi-word display name + channel!
    let res_block = mgr.execute_console_command("block", "Bob Vance text", Some(&mut voice), 23);
    assert!(res_block.wire_update.is_some());
    assert!(!mgr.should_block_voice(PlayerId(2)));
    assert!(mgr.should_block_text(MessageOrigin::Player(PlayerId(2))));

    // F8 console `blocks` lists the entry without exposing raw `cta:` keys.
    let res_list = mgr.execute_console_command("blocks", "", None, 24);
    assert!(res_list.lines.iter().any(|l| l.contains("Bob Vance")));
    assert!(!res_list.lines.iter().any(|l| l.contains("cta:")));
}
