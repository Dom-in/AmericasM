//! Game-folder discovery and `game-dir.txt`: a VODKA folder (no `configure.cmd`, no
//! `game-dir.txt`) must install and start like a larp folder.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use americasm_installer::game_dir::{GAME_DIR_FILENAME, GameDirHeal, heal_game_dir_file};
use americasm_installer::wizard::{build_game_launch_spec, build_game_launch_spec_with_appdata};
use americasm_installer::{
    ASI_FILENAME, ASI_SIDECAR_FILENAME, AppDataLayout, InstallRequest, SIGNATURES_TOML_FILENAME,
    StagedUpdatePayload, apply_verified_staged_update, install_verified,
};
use americasm_proto::{PlayerIdentity, encode_ed25519_pubkey_hex, sign_asi_bytes};

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "americasm_game_dir_it_{label}_{}_{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn game(root: &Path, name: &str) -> PathBuf {
    let dir = root.join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("game_scarlett_master.exe"), b"MZ").unwrap();
    dir
}

/// The folder VODKA's zip unpacks to: `vodka.exe` and `vodka-launcher.exe` at the root, and the
/// launcher's own `launcher-config.json` once it has been set up. No `game-dir.txt`.
fn vodka_root(root: &Path, game_dir: Option<&Path>) -> PathBuf {
    let dir = root.join("VODKA");
    fs::create_dir_all(dir.join("mods")).unwrap();
    fs::write(dir.join("vodka.exe"), b"MZ").unwrap();
    fs::write(dir.join("vodka-launcher.exe"), b"MZ").unwrap();
    if let Some(g) = game_dir {
        let escaped = g.to_string_lossy().replace('\\', "\\\\");
        fs::write(
            dir.join("launcher-config.json"),
            format!("{{\"paths\":{{\"gameDir\":\"{escaped}\"}}}}"),
        )
        .unwrap();
    }
    dir
}

struct Release {
    asi: PathBuf,
    sig: PathBuf,
    pubkey: String,
    signer: PlayerIdentity,
}

fn release(root: &Path, version: &str) -> Release {
    let staging = root.join("release");
    fs::create_dir_all(&staging).unwrap();
    let signer = PlayerIdentity::generate().unwrap();
    let asi_bytes = b"MZ\x90\x00GAMEDIR-TEST-MODULE";
    let asi = staging.join(ASI_FILENAME);
    let sig = staging.join(ASI_SIDECAR_FILENAME);
    fs::write(&asi, asi_bytes).unwrap();
    sign_asi_bytes(asi_bytes, ASI_FILENAME, version, &signer)
        .unwrap()
        .save_json(&sig)
        .unwrap();
    let toml = format!("[signatures]\nversion = \"{version}\"\n");
    fs::write(staging.join(SIGNATURES_TOML_FILENAME), &toml).unwrap();
    sign_asi_bytes(toml.as_bytes(), SIGNATURES_TOML_FILENAME, version, &signer)
        .unwrap()
        .save_json(&staging.join("americasm-signatures.toml.sig.json"))
        .unwrap();
    Release {
        asi,
        sig,
        pubkey: encode_ed25519_pubkey_hex(&signer.verifying_key_bytes()),
        signer,
    }
}

fn install(rel: &Release, target: &Path) {
    install_verified(&InstallRequest {
        target_dir: target.to_path_buf(),
        asi_path: rel.asi.clone(),
        sig_path: rel.sig.clone(),
        expected_pubkey_hex: rel.pubkey.clone(),
        expected_version: None,
    })
    .expect("install");
}

fn game_dir_line(target: &Path) -> Option<String> {
    let text = fs::read_to_string(target.join(GAME_DIR_FILENAME)).ok()?;
    text.lines().next().map(|l| l.trim().to_owned())
}

#[test]
fn install_and_repair_keep_the_runtime_shader_cache_in_one_place() {
    let root = temp_dir("cache");
    let g = game(&root, "GTA");
    let target = vodka_root(&root, Some(&g));
    let rel = release(&root, "1.0.0");
    // A layout of this test: the default one is the player's real folder, shared by every
    // test process, and the launch moves the old cache into it.
    let layout = AppDataLayout::from_root(root.join("AppData").join("AmericasM"));
    let cache = target.join("cache");
    let legacy = target.join("data-mp/cache");
    fs::create_dir_all(cache.join("pipelines")).unwrap();
    fs::write(cache.join("pipelines/warm"), b"compiled").unwrap();

    install(&rel, &target);
    assert_eq!(fs::read(cache.join("pipelines/warm")).unwrap(), b"compiled");
    let spec = build_game_launch_spec_with_appdata(&target, None, false, Some(&layout)).unwrap();
    // VODKA refuses a cache inside its own folder, so the launch cache lives outside it, and
    // the cache built in the old place moves there instead of being built again.
    let host_cache = layout.data_mp_dir.join("host-cache").join("vodka");
    assert_eq!(Path::new(&spec.env["LARP_CACHE_DIR"]), host_cache);
    let warm = host_cache.join("pipelines/warm");
    assert_eq!(fs::read(&warm).unwrap(), b"compiled");
    assert!(!cache.exists());
    assert!(!legacy.exists(), "setup created an unused shader cache");

    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("existing"), b"keep").unwrap();
    install(&rel, &target);
    assert_eq!(fs::read(warm).unwrap(), b"compiled");
    assert_eq!(fs::read(legacy.join("existing")).unwrap(), b"keep");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn installing_into_a_vodka_folder_writes_game_dir_txt() {
    let root = temp_dir("install_vodka");
    let g = game(&root, "GTA");
    let target = vodka_root(&root, Some(&g));
    let rel = release(&root, "1.0.0");
    assert!(!target.join(GAME_DIR_FILENAME).exists());

    install(&rel, &target);

    assert_eq!(
        game_dir_line(&target),
        Some(g.to_string_lossy().into_owned())
    );
    // Play can now build its command line: this is the failure of the issue.
    let spec = build_game_launch_spec(&target).expect("launch spec");
    assert_eq!(spec.game_exe, g.join("game_scarlett_master.exe"));
    // Nothing else was left in the folder by the write.
    assert!(
        fs::read_dir(&target).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".stage."))
    );
}

#[test]
fn installing_never_overwrites_a_game_dir_txt_that_points_to_a_game() {
    let root = temp_dir("install_keeps");
    let configured = game(&root, "configured");
    let other = game(&root, "other");
    let target = vodka_root(&root, Some(&other));
    let original = format!("{}\r\n", configured.display());
    fs::write(target.join(GAME_DIR_FILENAME), &original).unwrap();
    let rel = release(&root, "1.0.0");

    install(&rel, &target);
    assert_eq!(
        fs::read_to_string(target.join(GAME_DIR_FILENAME)).unwrap(),
        original
    );
    // A repair over it changes nothing either.
    install(&rel, &target);
    assert_eq!(
        fs::read_to_string(target.join(GAME_DIR_FILENAME)).unwrap(),
        original
    );
}

#[test]
fn an_update_or_repair_writes_the_missing_file_too() {
    let root = temp_dir("update_vodka");
    let g = game(&root, "GTA");
    let target = vodka_root(&root, None);
    let rel = release(&root, "1.0.0");
    install(&rel, &target);
    // An install from before this fix: the launcher was configured later.
    let _ = fs::remove_file(target.join(GAME_DIR_FILENAME));
    let escaped = g.to_string_lossy().replace('\\', "\\\\");
    fs::write(
        target.join("launcher-config.json"),
        format!("{{\"paths\":{{\"gameDir\":\"{escaped}\"}}}}"),
    )
    .unwrap();

    let new_asi = b"MZ\x90\x00GAMEDIR-TEST-MODULE-V2";
    let new_toml = b"[signatures]\nversion = \"1.0.1\"\n";
    apply_verified_staged_update(
        &target,
        &StagedUpdatePayload {
            version: "1.0.1".to_owned(),
            asi_asset_name: ASI_FILENAME.to_owned(),
            asi_bytes: new_asi.to_vec(),
            asi_sig_json: sign_asi_bytes(new_asi, ASI_FILENAME, "1.0.1", &rel.signer)
                .unwrap()
                .to_json(),
            signatures_toml: Some((
                new_toml.to_vec(),
                sign_asi_bytes(new_toml, SIGNATURES_TOML_FILENAME, "1.0.1", &rel.signer)
                    .unwrap()
                    .to_json(),
            )),
            setup_exe: None,
            load_proxy: None,
        },
        &rel.pubkey,
    )
    .expect("update");
    assert_eq!(
        game_dir_line(&target),
        Some(g.to_string_lossy().into_owned())
    );
}

#[test]
fn starting_the_game_heals_a_missing_game_dir_txt() {
    let root = temp_dir("launch_heal");
    let g = game(&root, "GTA");
    let target = vodka_root(&root, Some(&g));
    let rel = release(&root, "1.0.0");
    install(&rel, &target);
    // An install made before this fix has no file.
    fs::remove_file(target.join(GAME_DIR_FILENAME)).unwrap();
    let err = build_game_launch_spec(&target).unwrap_err().to_string();
    assert!(err.contains("game-dir.txt"), "{err}");

    let out = heal_game_dir_file(&target, || panic!("a config exists, nobody is asked")).unwrap();
    assert_eq!(out, GameDirHeal::Written(g.clone()));
    assert!(build_game_launch_spec(&target).is_ok());
}

#[test]
fn an_unusable_game_folder_path_has_its_own_message_not_configure_cmd() {
    let fe = americasm_installer::friendly_error(
        "record the game folder: unusable game folder path: it is not valid Unicode",
    );
    assert_eq!(fe.title, "That game files folder can't be used");
    assert!(!fe.hint.contains("configure.cmd") && fe.hint.len() <= 140);
}

#[test]
fn issue60_oceandrive_single_folder_installs_isolated_and_preserves_sp_blocks() {
    let root = temp_dir("issue60_oceandrive");
    let ocean = game(&root, "OceanDrive");
    fs::write(ocean.join("victory.exe"), b"MZ").unwrap();
    fs::create_dir_all(ocean.join("data")).unwrap();
    fs::write(ocean.join("data").join("sp_save.bin"), b"sp-untouched").unwrap();
    let rel = release(&root, "2.0.0");

    // Full verified install into single-folder OceanDrive root succeeds and auto-writes game-dir.txt.
    install(&rel, &ocean);
    assert_eq!(
        game_dir_line(&ocean),
        Some(ocean.to_string_lossy().into_owned())
    );
    assert!(ocean.join("data-mp").is_dir());
    assert!(americasm_installer::known_servers_path_for_target(&ocean).is_ok());
    americasm_installer::write_launcher_config(
        &ocean,
        &americasm_installer::LauncherConfig::default(),
    )
    .expect("write_launcher_config into data-mp");

    // Launch spec targets the same folder for game_scarlett_master.exe while isolating saves in data-mp\.
    let spec = build_game_launch_spec(&ocean).expect("launch spec");
    assert_eq!(spec.game_exe, ocean.join("game_scarlett_master.exe"));
    assert_eq!(
        spec.env["VICTORY_DATA_DIR"],
        ocean.join("data-mp").to_string_lossy()
    );
    assert_eq!(
        fs::read(ocean.join("data").join("sp_save.bin")).unwrap(),
        b"sp-untouched"
    );

    // Plain game dir without host, nested dir, Leonardo\game, and SP data\ are STILL refused.
    let plain_game = game(&root, "PlainXboxDump");
    let nested = ocean.join("sub");
    fs::create_dir_all(&nested).unwrap();
    let leonardo = root.join("Leonardo").join("game");
    fs::create_dir_all(&leonardo).unwrap();
    fs::write(leonardo.join("game_scarlett_master.exe"), b"MZ").unwrap();
    fs::write(leonardo.join("victory.exe"), b"MZ").unwrap();

    for forbidden in [plain_game, nested, leonardo, ocean.join("data")] {
        let res = install_verified(&InstallRequest {
            target_dir: forbidden.clone(),
            asi_path: rel.asi.clone(),
            sig_path: rel.sig.clone(),
            expected_pubkey_hex: rel.pubkey.clone(),
            expected_version: None,
        });
        assert!(
            res.is_err(),
            "forbidden target '{}' must be refused",
            forbidden.display()
        );
    }

    let _ = fs::remove_dir_all(&root);
}
