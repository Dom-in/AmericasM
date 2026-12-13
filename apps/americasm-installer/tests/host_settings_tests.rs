//! The host's own settings (`<data>\7952987A\settings.ini`) follow the player from
//! singleplayer into multiplayer (Vonsek/AmericasM#38): found where the host's launcher keeps
//! them, copied into `data-mp`, singleplayer's file never written.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use americasm_installer::host_settings::{
    BACKUP_FILE, MirrorAction, SpDataSources, TITLE_DIR, mirror, prepare_launch, settings_path,
    sp_data_dir,
};

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "americasm_host_settings_it_{label}_{}_{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_settings(data: &Path, text: &str) {
    fs::create_dir_all(data.join(TITLE_DIR)).unwrap();
    fs::write(settings_path(data), text).unwrap();
}

fn no_env(_: &str) -> Option<OsString> {
    None
}

const SP_TEXT: &str =
    "[picture]\n; Frame-rate cap.\nframe_rate = 60\nupscaler = dlss\nframe_generation = 2x\n";

#[test]
fn vodka_singleplayer_folder_comes_from_its_launcher_config() {
    let root = temp_dir("vodka_cfg");
    let vodka = root.join("VODKA");
    let chosen = root.join("My Saves").join("data");
    fs::create_dir_all(&chosen).unwrap();
    fs::create_dir_all(vodka.join("data")).unwrap();
    let json_path = chosen.to_string_lossy().replace('\\', "\\\\");
    fs::write(
        vodka.join("launcher-config.json"),
        format!("{{\"paths\":{{\"gameDir\":\"\",\"dataDir\":\"{json_path}\"}}}}"),
    )
    .unwrap();
    let src = SpDataSources {
        install_dir: &vodka,
        host_dir: Some(&vodka),
        host_name: "vodka",
        game_dir: None,
        app_data: None,
        env: &no_env,
    };
    assert_eq!(sp_data_dir(&src), Some(chosen));
}

#[test]
fn vodka_without_a_saved_folder_uses_data_beside_the_program() {
    let root = temp_dir("vodka_beside");
    let vodka = root.join("VODKA");
    fs::create_dir_all(vodka.join("data")).unwrap();
    let src = SpDataSources {
        install_dir: &vodka,
        host_dir: Some(&vodka),
        host_name: "vodka",
        game_dir: None,
        app_data: None,
        env: &no_env,
    };
    assert_eq!(sp_data_dir(&src), Some(vodka.join("data")));
}

#[test]
fn larp_singleplayer_folder_is_data_in_the_install_folder() {
    let root = temp_dir("larp");
    fs::create_dir_all(root.join("data")).unwrap();
    let src = SpDataSources {
        install_dir: &root,
        host_dir: Some(&root.join("bin")),
        host_name: "larp",
        game_dir: None,
        app_data: None,
        env: &no_env,
    };
    assert_eq!(sp_data_dir(&src), Some(root.join("data")));
}

#[test]
fn mirror_copies_singleplayer_keeps_a_backup_and_leaves_singleplayer_alone() {
    let root = temp_dir("mirror");
    let sp = root.join("data");
    let mp = root.join("data-mp");
    write_settings(&sp, SP_TEXT);
    write_settings(&mp, "[picture]\nupscaler = default\n");
    let sp_before = fs::read(settings_path(&sp)).unwrap();

    assert_eq!(mirror(&sp, &mp, false).unwrap(), MirrorAction::CopySp);
    assert_eq!(fs::read_to_string(settings_path(&mp)).unwrap(), SP_TEXT);
    assert!(mp.join(TITLE_DIR).join(BACKUP_FILE).is_file());
    assert_eq!(fs::read(settings_path(&sp)).unwrap(), sp_before);

    // A change made later in multiplayer (the F10 menu) stays until singleplayer changes.
    write_settings(&mp, "[picture]\nupscaler = fsr\n");
    assert_eq!(mirror(&sp, &mp, false).unwrap(), MirrorAction::Keep);
    assert!(
        fs::read_to_string(settings_path(&mp))
            .unwrap()
            .contains("fsr")
    );
    write_settings(&sp, "[picture]\nupscaler = xess\n");
    assert_eq!(mirror(&sp, &mp, false).unwrap(), MirrorAction::CopySp);
    assert!(
        fs::read_to_string(settings_path(&mp))
            .unwrap()
            .contains("xess")
    );
}

#[test]
fn the_launch_takes_the_frame_rate_cap_unless_options_ini_sets_one() {
    let root = temp_dir("launch");
    let sp = root.join("data");
    let mp = root.join("data-mp");
    write_settings(&sp, SP_TEXT.replace("60", "40").as_str());
    fs::create_dir_all(&mp).unwrap();
    let src = SpDataSources {
        install_dir: &root,
        host_dir: Some(&root.join("bin")),
        host_name: "larp",
        game_dir: None,
        app_data: None,
        env: &no_env,
    };
    let mut env = BTreeMap::from([
        (
            "AMERICASM_DATA_DIR".to_owned(),
            mp.to_string_lossy().into_owned(),
        ),
        ("LARP_FRAME_RATE".to_owned(), "60".to_owned()),
    ]);
    let note = prepare_launch(&root, &src, &mut env);
    assert!(note.contains("CopySp"), "{note}");
    assert_eq!(env["LARP_FRAME_RATE"], "40");

    fs::write(root.join("options.ini"), "frame_rate = 60\n").unwrap();
    env.insert("LARP_FRAME_RATE".to_owned(), "60".to_owned());
    let _ = prepare_launch(&root, &src, &mut env);
    assert_eq!(env["LARP_FRAME_RATE"], "60");
}
