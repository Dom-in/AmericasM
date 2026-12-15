use std::fs;
use std::path::Path;

use americasm_installer::host::HOST_APPDATA_SUBDIR;
use americasm_installer::{
    AMERICASM_APPDATA_DIR_ENV, AppDataLayout, GameLaunchSpec, build_game_launch_spec_with_appdata,
    parse_americasm_deep_link, prepare_isolated_launch_dirs_with_appdata,
};

/// The AppData folder a portable launch falls back to for a host cache that must sit outside
/// the runtime (VODKA, Hyperport). Points `AMERICASM_APPDATA_DIR` at a folder of this test
/// process, so no test reads or fills the player's real `%LOCALAPPDATA%\AmericasM`.
fn default_appdata() -> &'static AppDataLayout {
    static LAYOUT: std::sync::OnceLock<AppDataLayout> = std::sync::OnceLock::new();
    LAYOUT.get_or_init(|| {
        let root =
            std::env::temp_dir().join(format!("americasm_default_appdata_{}", std::process::id()));
        // SAFETY: the standard library serializes its environment access, and nothing in this
        // test process reads the environment outside it.
        unsafe { std::env::set_var(AMERICASM_APPDATA_DIR_ENV, &root) };
        AppDataLayout::from_root(root)
    })
}

fn assert_path(spec: &GameLaunchSpec, key: &str, path: &Path) {
    assert_eq!(
        spec.env.get(key).map(Path::new),
        Some(path),
        "wrong path for {key}"
    );
}

fn check_layout(label: &str, exe: &[u8], profile: Option<&str>, aliases: &[&str]) {
    let root = std::env::temp_dir().join(format!(
        "americasm_host_layout_{label}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let runtime = root.join("Runtime");
    let game = root.join("GameFiles");
    let layout = AppDataLayout::from_root(root.join("Local AppData").join("AmericasM"));
    fs::create_dir_all(runtime.join("data")).unwrap();
    fs::create_dir_all(&game).unwrap();
    fs::write(game.join("game_scarlett_master.exe"), b"MZ").unwrap();
    fs::write(
        runtime.join("game-dir.txt"),
        game.to_string_lossy().as_bytes(),
    )
    .unwrap();
    fs::write(runtime.join("nova.exe"), exe).unwrap();
    fs::write(runtime.join("data/save"), b"singleplayer").unwrap();
    if let Some(text) = profile {
        fs::write(runtime.join("americasm-hosts.toml"), text).unwrap();
    }

    let target = parse_americasm_deep_link("americasm://connect/127.0.0.1:30120").unwrap();
    let portable = runtime.join("data-mp");
    for (mode, data) in [(None, &portable), (Some(&layout), &layout.data_mp_dir)] {
        let spec =
            build_game_launch_spec_with_appdata(&runtime, Some(&target), true, mode).unwrap();
        assert_path(&spec, "AMERICASM_DATA_DIR", data);
        assert_path(&spec, "LARP_DATA_DIR", data);
        assert_path(&spec, "LARP_CACHE_DIR", &runtime.join("cache"));
        assert_eq!(spec.env["AMERICASM_SERVER"], "127.0.0.1:30120");
        assert_eq!(spec.env["LARP_SERIES_S"], "1");
        if aliases.is_empty() {
            let folders = data.join(HOST_APPDATA_SUBDIR);
            assert_path(&spec, "LOCALAPPDATA", &folders.join("Local"));
            assert_path(&spec, "APPDATA", &folders.join("Roaming"));
        } else {
            for alias in aliases {
                assert_path(&spec, alias, data);
            }
            assert_path(&spec, "NOVA_CACHE_DIR", &runtime.join("cache"));
            assert_eq!(spec.env["NOVA_OPTION"], "1");
            assert!(!spec.env.contains_key("nova_save"));
            assert!(!spec.env.contains_key("LOCALAPPDATA"));
            assert!(!spec.env.contains_key("APPDATA"));
        }
    }

    prepare_isolated_launch_dirs_with_appdata(&runtime, Some(&layout)).unwrap();
    assert!(layout.data_mp_dir.is_dir());
    assert!(runtime.join("cache").is_dir());
    assert!(!portable.exists());
    assert_eq!(
        fs::read(runtime.join("data/save")).unwrap(),
        b"singleplayer"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn profile_save_aliases_follow_the_selected_layout() {
    check_layout(
        "aliases",
        b"MZ",
        Some(
            r#"[[host]]
exe = "nova.exe"
env_prefix = "NOVA"
data_env = ["NOVA_SAVE", "Other_Path"]
extra_env = ["nova_save=elsewhere", "NOVA_OPTION=1"]"#,
        ),
        &["NOVA_SAVE", "Other_Path", "NOVA_DATA_DIR"],
    );
}

#[test]
fn bare_profile_uses_per_user_folders_in_the_selected_layout() {
    check_layout("bare", b"MZ", Some("[[host]]\nexe = \"nova.exe\"\n"), &[]);
}

#[test]
fn guessed_host_uses_per_user_folders_in_the_selected_layout() {
    // Minimal PE32+ import table for the DXGI fallback. No executable code.
    let mut image = [0u8; 1024];
    image[..2].copy_from_slice(b"MZ");
    image[0x3c] = 0x80;
    image[0x80..0x84].copy_from_slice(b"PE\0\0");
    image[0x86] = 1; // One section.
    image[0x94] = 240; // Optional header size.
    image[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes());
    image[0x110..0x114].copy_from_slice(&0x1000u32.to_le_bytes()); // Import directory RVA.
    image[0x194..0x198].copy_from_slice(&0x1000u32.to_le_bytes()); // Section RVA.
    image[0x198..0x19c].copy_from_slice(&0x200u32.to_le_bytes()); // Raw size.
    image[0x19c..0x1a0].copy_from_slice(&0x200u32.to_le_bytes()); // Raw offset.
    image[0x20c..0x210].copy_from_slice(&0x1040u32.to_le_bytes()); // DLL name RVA.
    image[0x240..0x249].copy_from_slice(b"dxgi.dll\0");
    check_layout("guessed", &image, None, &[]);
}

#[test]
fn ravana_saves_follow_the_selected_layout_without_moving_appdata() {
    let root = std::env::temp_dir().join(format!(
        "americasm_host_layout_ravana_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let runtime = root.join("Runtime");
    let game = root.join("GameFiles");
    let layout = AppDataLayout::from_root(root.join("Local AppData").join("AmericasM"));
    fs::create_dir_all(runtime.join("data")).unwrap();
    fs::create_dir_all(&game).unwrap();
    fs::write(game.join("game_scarlett_master.exe"), b"MZ").unwrap();
    fs::write(
        runtime.join("game-dir.txt"),
        game.to_string_lossy().as_bytes(),
    )
    .unwrap();
    fs::write(runtime.join("ravana.exe"), b"MZ RAVANA_SAVES RAVANA_HOME").unwrap();
    fs::write(runtime.join("data/save"), b"singleplayer").unwrap();

    let target = parse_americasm_deep_link("americasm://connect/127.0.0.1:30120").unwrap();
    let portable = runtime.join("data-mp");
    for (mode, data) in [(None, &portable), (Some(&layout), &layout.data_mp_dir)] {
        let spec =
            build_game_launch_spec_with_appdata(&runtime, Some(&target), false, mode).unwrap();
        assert_path(&spec, "AMERICASM_DATA_DIR", data);
        assert_path(&spec, "RAVANA_SAVES", data);
        assert_eq!(spec.env["AMERICASM_SERVER"], "127.0.0.1:30120");
        assert!(!spec.env.contains_key("LOCALAPPDATA"));
        assert!(!spec.env.contains_key("APPDATA"));
        assert_eq!(
            spec.args,
            vec![
                "run".to_owned(),
                "--plain".to_owned(),
                "--game-dir".to_owned(),
                game.to_string_lossy().into_owned(),
            ]
        );
    }

    prepare_isolated_launch_dirs_with_appdata(&runtime, Some(&layout)).unwrap();
    assert!(layout.data_mp_dir.is_dir());
    assert!(runtime.join("cache").is_dir());
    assert!(!portable.exists());
    assert_eq!(
        fs::read(runtime.join("data/save")).unwrap(),
        b"singleplayer"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn hyperport_dual_prefix_follows_the_selected_layout_and_shares_cache() {
    let root = std::env::temp_dir().join(format!(
        "americasm_host_layout_hyperport_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let runtime = root.join("Runtime");
    let game = root.join("GameFiles");
    let layout = AppDataLayout::from_root(root.join("Local AppData").join("AmericasM"));
    fs::create_dir_all(runtime.join("data")).unwrap();
    fs::create_dir_all(&game).unwrap();
    fs::write(game.join("game_scarlett_master.exe"), b"MZ").unwrap();
    fs::write(
        runtime.join("game-dir.txt"),
        game.to_string_lossy().as_bytes(),
    )
    .unwrap();
    fs::write(
        runtime.join("Hyperport.exe"),
        b"MZ run execute console series-s series-x stream-budget HYPERPORT_DATA_DIR HYPERPORT_CACHE_DIR",
    )
    .unwrap();
    fs::write(runtime.join("data/save"), b"singleplayer").unwrap();

    let portable = runtime.join("data-mp");
    // Hyperport refuses a cache inside its own folder: it goes to the selected AppData layout,
    // and a portable launch uses the default one.
    let cache_in = |l: &AppDataLayout| l.data_mp_dir.join("host-cache").join("hyperport");
    let default_cache = cache_in(default_appdata());
    let layout_cache = cache_in(&layout);
    for (mode, data, cache) in [
        (None, &portable, &default_cache),
        (Some(&layout), &layout.data_mp_dir, &layout_cache),
    ] {
        let spec = build_game_launch_spec_with_appdata(&runtime, None, true, mode).unwrap();
        assert_path(&spec, "AMERICASM_DATA_DIR", data);
        assert_path(&spec, "HYPERPORT_DATA_DIR", data);
        assert_path(&spec, "LARP_DATA_DIR", data);
        assert_path(&spec, "HYPERPORT_CACHE_DIR", cache);
        assert_path(&spec, "LARP_CACHE_DIR", cache);
        assert_eq!(spec.env["LARP_MOUSE_RAW_THREAD"], "0");
        assert!(!spec.env.contains_key("LOCALAPPDATA"));
        assert!(!spec.env.contains_key("APPDATA"));
    }

    prepare_isolated_launch_dirs_with_appdata(&runtime, Some(&layout)).unwrap();
    assert!(layout.data_mp_dir.is_dir());
    assert!(layout_cache.is_dir());
    assert!(!runtime.join("cache").exists());
    assert!(!default_cache.exists());
    assert!(!portable.exists());
    assert_eq!(
        fs::read(runtime.join("data/save")).unwrap(),
        b"singleplayer"
    );
    fs::remove_dir_all(root).unwrap();
}
