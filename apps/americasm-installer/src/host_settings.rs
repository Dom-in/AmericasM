//! The host's own settings in multiplayer (Vonsek/AmericasM#38).
//!
//! A host of the larp line (larp, VODKA) keeps its picture settings (upscaler, frame generation,
//! frame rate, texture detail, ...) in `<data folder>\7952987A\settings.ini`, and VODKA's
//! launcher passes a few more on the command line's environment (resolution, DLSS preset, XeSS
//! frame generation, ultrawide). Multiplayer runs with its own data folder (`data-mp\`) and
//! is started by AmericasM, not by that launcher, so it used to start from the defaults: no DLSS,
//! no frame generation, and the frame rate AmericasM set.
//!
//! Before each launch:
//! - The singleplayer data folder is found: for VODKA, where its launcher puts it (`paths.dataDir`
//!   in `launcher-config.json`, else the `data` folder beside that file); for the others,
//!   `<install>\data`.
//! - Its `settings.ini` is copied over multiplayer's when it changed since the last copy (the same
//!   rules as the game's own `settings.xml`, see the client's `settings_mirror`): singleplayer's
//!   file is only read; multiplayer's earlier file is kept once as `settings.ini.mp-own`; a change
//!   made in multiplayer stays until singleplayer's file changes again.
//!   `AMERICASM_KEEP_MP_SETTINGS=1` leaves multiplayer's file alone.
//! - When `settings.ini` names a frame rate and `options.ini` does not, AmericasM no longer
//!   forces one through the environment.
//! - VODKA's launch options are passed on as its launcher passes them.
//! - `AMERICASM_SP_DATA_DIR` names the singleplayer data folder for the client, so the game's
//!   own `settings.xml` is mirrored from the right place too.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::game_dir::{VODKA_APP_IDENTIFIER, VODKA_CONFIG_FILENAME, parse_vodka_field, read_text};
use crate::host::HostProfile;

/// The title's folder in a host data folder.
pub const TITLE_DIR: &str = "7952987A";
/// The host's settings file in [`TITLE_DIR`].
pub const SETTINGS_INI: &str = "settings.ini";
/// Multiplayer's own file, kept when it is first replaced.
pub const BACKUP_FILE: &str = "settings.ini.mp-own";
/// Remembers which singleplayer file was copied last (a BLAKE3 hash, or `none`).
pub const MARKER_FILE: &str = "americasm-sp-settings-ini.txt";
/// The singleplayer data folder, for the client's `settings.xml` mirror.
pub const SP_DATA_ENV: &str = "AMERICASM_SP_DATA_DIR";
/// Opt-out switch shared with the client's `settings.xml` mirror.
pub const KEEP_ENV: &str = "AMERICASM_KEEP_MP_SETTINGS";
/// A settings file is a few KB; anything larger is not one.
const MAX_BYTES: u64 = 256 * 1024;

/// What [`plan`] decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Keep,
    /// Copy singleplayer's file over multiplayer's.
    CopySp,
}

/// Marker text for singleplayer's file (or its absence).
pub fn marker_for(sp: Option<&[u8]>) -> String {
    match sp {
        Some(bytes) => format!("sp_blake3={}", blake3::hash(bytes).to_hex()),
        None => "sp=none".to_owned(),
    }
}

/// Whether to copy singleplayer's file: only when there is one, it differs from multiplayer's,
/// and it is not the one copied last (a change made since in multiplayer stays).
pub fn plan(sp: Option<&[u8]>, mp: Option<&[u8]>, marker: Option<&str>, keep_mp: bool) -> Action {
    let Some(sp) = sp else { return Action::Keep };
    let already = marker.map(str::trim) == Some(marker_for(Some(sp)).as_str());
    if keep_mp || mp == Some(sp) || already {
        Action::Keep
    } else {
        Action::CopySp
    }
}

fn read_small(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    (meta.is_file() && meta.len() <= MAX_BYTES)
        .then(|| fs::read(path).ok())
        .flatten()
}

/// Copies `<sp_data>\7952987A\settings.ini` over multiplayer's when [`plan`] says so. Never writes
/// into `sp_data`.
pub fn mirror(sp_data: &Path, mp_data: &Path, keep_mp: bool) -> io::Result<Action> {
    let sp_file = sp_data.join(TITLE_DIR).join(SETTINGS_INI);
    let mp_dir = mp_data.join(TITLE_DIR);
    let mp_file = mp_dir.join(SETTINGS_INI);
    if same_place(sp_data, mp_data) {
        return Ok(Action::Keep);
    }
    let marker_path = mp_dir.join(MARKER_FILE);
    let sp = read_small(&sp_file);
    let mp = read_small(&mp_file);
    let marker = fs::read_to_string(&marker_path).ok();
    let action = plan(sp.as_deref(), mp.as_deref(), marker.as_deref(), keep_mp);
    if action == Action::CopySp
        && let Some(bytes) = &sp
    {
        fs::create_dir_all(&mp_dir)?;
        let backup = mp_dir.join(BACKUP_FILE);
        if mp.is_some() && !backup.exists() {
            fs::copy(&mp_file, &backup)?;
        }
        let tmp = mp_dir.join("settings.ini.americasm-tmp");
        fs::write(&tmp, bytes)?;
        fs::rename(&tmp, &mp_file)?;
        fs::write(&marker_path, marker_for(Some(bytes)))?;
    }
    Ok(action)
}

fn same_place(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// VODKA's `launcher-config.json` (its folder and text): in the install folder, beside the host
/// program (portable), then `%APPDATA%\app.skuza.vodka\`, as [`crate::game_dir`] looks for it.
pub fn find_vodka_config(
    install_dir: &Path,
    host_dir: Option<&Path>,
    app_data: Option<&Path>,
) -> Option<(PathBuf, String)> {
    let app = app_data.map(|a| a.join(VODKA_APP_IDENTIFIER));
    [Some(install_dir), host_dir, app.as_deref()]
        .into_iter()
        .flatten()
        .find_map(|dir| {
            read_text(&dir.join(VODKA_CONFIG_FILENAME)).map(|text| (dir.to_path_buf(), text))
        })
}

/// The singleplayer data folder: for VODKA (`config` from [`find_vodka_config`]), its
/// `paths.dataDir`, else the `data` folder beside its config; else `<install>\data`. Only a folder
/// that exists counts.
pub fn sp_data_dir(install_dir: &Path, config: Option<&(PathBuf, String)>) -> Option<PathBuf> {
    let from_config = config.and_then(|(dir, text)| {
        parse_vodka_field(text, "paths", "dataDir")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_dir())
            .or_else(|| Some(dir.join("data")).filter(|p| p.is_dir()))
    });
    from_config.or_else(|| Some(install_dir.join("data")).filter(|p| p.is_dir()))
}

/// The value of `key` in a `settings.ini` text, unless it is missing or `default`.
pub fn ini_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with([';', '#', '[']))
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| k.trim().eq_ignore_ascii_case(key))
        .filter_map(|(_, v)| v.split([';', '#']).next().map(str::trim))
        .rfind(|_| true)
        .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("default"))
}

/// The variables VODKA's launcher sets from its launch options and `settings.ini`, for the ones
/// that change the picture.
pub fn vodka_launch_env(config: &str, settings_ini: Option<&str>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let field = |k: &str| parse_vodka_field(config, "launch", k);
    let set = |v: &Option<String>| {
        v.as_deref()
            .is_some_and(|v| !v.eq_ignore_ascii_case("default"))
    };
    let resolution = field("resolution");
    if set(&resolution) {
        out.push(("LARP_RESOLUTION".to_owned(), resolution.unwrap_or_default()));
    }
    let preset = field("dlssPreset");
    if set(&preset) {
        out.push(("LARP_DLSS_PRESET".to_owned(), preset.unwrap_or_default()));
    }
    if field("ultrawide").as_deref() == Some("true") {
        out.push(("LARP_ULTRAWIDE".to_owned(), "1".to_owned()));
    }
    if let Some(ini) = settings_ini
        && ini_value(ini, "frame_generator") == Some("xess")
        && let Some(mult) = match ini_value(ini, "frame_generation") {
            Some("2x") => Some("2"),
            Some("3x") => Some("3"),
            Some("4x") => Some("4"),
            _ => None,
        }
    {
        out.push(("LARP_XESS_FG".to_owned(), mult.to_owned()));
    }
    out
}

/// Whether `options.ini` in the install folder sets a frame rate itself.
fn options_set_frame_rate(install_dir: &Path) -> bool {
    read_text(&install_dir.join("options.ini")).is_some_and(|t| {
        t.lines()
            .map(|l| l.split(['#', ';']).next().unwrap_or("").trim())
            .filter_map(|l| l.split_once('='))
            .any(|(k, _)| k.trim().eq_ignore_ascii_case("frame_rate"))
    })
}

/// Brings the host's settings into the launch about to start (`env` is its environment,
/// `mp_data` its data folder): mirrors `settings.ini`, passes VODKA's launch options on, and stops
/// forcing the frame rate when the settings name one. Returns a line for the launch log.
pub fn apply(
    install_dir: &Path,
    host: &HostProfile,
    mp_data: &Path,
    app_data: Option<&Path>,
    env: &mut BTreeMap<String, String>,
) -> String {
    let vodka = host.name == "vodka";
    let config = vodka
        .then(|| find_vodka_config(install_dir, host.exe.parent(), app_data))
        .flatten();
    let Some(sp) = sp_data_dir(install_dir, config.as_ref()) else {
        return "host_settings: no singleplayer data folder".to_owned();
    };
    let keep = std::env::var(KEEP_ENV).is_ok_and(|v| v.trim() == "1");
    let action = mirror(&sp, mp_data, keep);
    env.insert(SP_DATA_ENV.to_owned(), sp.to_string_lossy().into_owned());
    let mp_ini = read_text(&mp_data.join(TITLE_DIR).join(SETTINGS_INI));
    let frame_rate_from_ini = mp_ini
        .as_deref()
        .and_then(|t| ini_value(t, "frame_rate"))
        .is_some();
    if frame_rate_from_ini && !options_set_frame_rate(install_dir) {
        let own = format!("{}_FRAME_RATE", host.env_prefix);
        env.retain(|k, _| {
            !k.eq_ignore_ascii_case("LARP_FRAME_RATE") && !k.eq_ignore_ascii_case(&own)
        });
    }
    let mut passed = Vec::new();
    if let Some((_, text)) = &config {
        for (k, v) in vodka_launch_env(text, mp_ini.as_deref()) {
            if !env.keys().any(|e| e.eq_ignore_ascii_case(&k)) {
                passed.push(k.clone());
                env.insert(k, v);
            }
        }
    }
    format!(
        "host_settings: sp={} mirror={action:?} frame_rate_from_ini={frame_rate_from_ini} passed={passed:?}",
        sp.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "americasm-host-settings-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn put(data: &Path, text: &str) {
        fs::create_dir_all(data.join(TITLE_DIR)).unwrap();
        fs::write(data.join(TITLE_DIR).join(SETTINGS_INI), text).unwrap();
    }

    fn mp_text(mp: &Path) -> String {
        fs::read_to_string(mp.join(TITLE_DIR).join(SETTINGS_INI)).unwrap()
    }

    #[test]
    fn singleplayer_settings_reach_multiplayer_and_a_multiplayer_change_stays() {
        let root = temp("mirror");
        let (sp, mp) = (root.join("sp"), root.join("mp"));
        put(&sp, "upscaler = dlss\n");
        put(&mp, "upscaler = fsr\n");
        assert_eq!(mirror(&sp, &mp, false).unwrap(), Action::CopySp);
        assert_eq!(mp_text(&mp), "upscaler = dlss\n");
        let backup = mp.join(TITLE_DIR).join(BACKUP_FILE);
        assert_eq!(fs::read_to_string(&backup).unwrap(), "upscaler = fsr\n");
        // Changed in multiplayer: kept until singleplayer's file changes.
        put(&mp, "upscaler = xess\n");
        assert_eq!(mirror(&sp, &mp, false).unwrap(), Action::Keep);
        assert_eq!(mp_text(&mp), "upscaler = xess\n");
        put(&sp, "upscaler = dlss\nframe_generation = 2x\n");
        assert_eq!(mirror(&sp, &mp, false).unwrap(), Action::CopySp);
        assert!(mp_text(&mp).contains("2x"));
        // The first backup is the one kept.
        assert_eq!(fs::read_to_string(&backup).unwrap(), "upscaler = fsr\n");
        // Opted out, or nothing in singleplayer: left alone.
        put(&sp, "upscaler = fsr\n");
        assert_eq!(mirror(&sp, &mp, true).unwrap(), Action::Keep);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn nothing_in_singleplayer_leaves_multiplayer_alone() {
        let root = temp("none");
        let (sp, mp) = (root.join("sp"), root.join("mp"));
        fs::create_dir_all(&sp).unwrap();
        put(&mp, "upscaler = fsr\n");
        assert_eq!(mirror(&sp, &mp, false).unwrap(), Action::Keep);
        assert_eq!(mp_text(&mp), "upscaler = fsr\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_vodka_data_folder_comes_from_its_config() {
        let root = temp("sp-dir");
        let install = root.join("install");
        let custom = root.join("custom-data");
        let appdir = root.join("appdata").join(VODKA_APP_IDENTIFIER);
        fs::create_dir_all(&install).unwrap();
        fs::create_dir_all(&custom).unwrap();
        fs::create_dir_all(appdir.join("data")).unwrap();
        let json = |d: &Path| {
            format!(
                "{{\"paths\":{{\"gameDir\":\"x\",\"dataDir\":{:?}}},\"launch\":{{}}}}",
                d.to_string_lossy()
            )
        };
        let cfg = (appdir.clone(), json(&custom));
        assert_eq!(sp_data_dir(&install, Some(&cfg)), Some(custom.clone()));
        // A data folder that is not there: the one beside the config.
        let cfg = (appdir.clone(), json(&root.join("gone")));
        assert_eq!(sp_data_dir(&install, Some(&cfg)), Some(appdir.join("data")));
        // No config: `<install>\data`, when there is one.
        assert_eq!(sp_data_dir(&install, None), None);
        fs::create_dir_all(install.join("data")).unwrap();
        assert_eq!(sp_data_dir(&install, None), Some(install.join("data")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ini_values_skip_comments_and_defaults() {
        let t = "\u{feff}; comment\n[section]\nframe_rate = 120 ; set by me\nupscaler = default\n";
        assert_eq!(ini_value(t, "frame_rate"), Some("120"));
        assert_eq!(ini_value(t, "upscaler"), None);
        assert_eq!(ini_value(t, "texture_detail"), None);
    }

    #[test]
    fn vodka_launch_options_become_its_variables() {
        let config = r#"{"paths":{},"launch":{"resolution":"2560x1440","dlssPreset":"k","ultrawide":true,"rt":"hardware"}}"#;
        let ini = "frame_generator = xess\nframe_generation = 3x\n";
        let env = vodka_launch_env(config, Some(ini));
        assert_eq!(
            env,
            vec![
                ("LARP_RESOLUTION".to_owned(), "2560x1440".to_owned()),
                ("LARP_DLSS_PRESET".to_owned(), "k".to_owned()),
                ("LARP_ULTRAWIDE".to_owned(), "1".to_owned()),
                ("LARP_XESS_FG".to_owned(), "3".to_owned()),
            ]
        );
        let defaults =
            r#"{"launch":{"resolution":"default","dlssPreset":"default","ultrawide":false}}"#;
        assert!(vodka_launch_env(defaults, Some("frame_generator = dlss\n")).is_empty());
    }
}
