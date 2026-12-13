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
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf, Prefix};

use crate::game_dir::{
    GameDirFile, VODKA_APP_IDENTIFIER, VODKA_CONFIG_FILENAME, VodkaValue, inspect_game_dir_file,
    parse_vodka_field, parse_vodka_game_dir, parse_vodka_value, read_text,
};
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
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    let mut buf = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut buf)
        .ok()?;
    (buf.len() as u64 <= MAX_BYTES).then_some(buf)
}

fn guard_mp_write(path: &Path) -> io::Result<()> {
    crate::guard_installer_mp_write_path(path)
        .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e.to_string()))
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
    let backup = mp_dir.join(BACKUP_FILE);
    let tmp = mp_dir.join("settings.ini.americasm-tmp");
    guard_mp_write(&mp_file)?;
    guard_mp_write(&marker_path)?;
    guard_mp_write(&backup)?;
    guard_mp_write(&tmp)?;

    let sp = read_small(&sp_file);
    let mp = read_small(&mp_file);
    let marker = fs::read_to_string(&marker_path).ok();
    let action = plan(sp.as_deref(), mp.as_deref(), marker.as_deref(), keep_mp);
    if action == Action::CopySp
        && let Some(bytes) = &sp
    {
        fs::create_dir_all(&mp_dir)?;
        if mp.is_some() && !backup.exists() {
            fs::copy(&mp_file, &backup)?;
        }
        fs::write(&tmp, bytes)?;
        if let Err(err) = fs::rename(&tmp, &mp_file) {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        fs::write(&marker_path, marker_for(Some(bytes)))?;
    } else if !keep_mp
        && let Some(bytes) = &sp
        && marker.is_none()
    {
        // SP and MP already match on first launch: record the marker so a later MP-only change
        // survives subsequent launches until SP changes.
        fs::create_dir_all(&mp_dir)?;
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

fn is_safe_local_dir(path: &Path) -> bool {
    path.is_absolute()
        && path.is_dir()
        && path.components().all(|c| match c {
            Component::Prefix(prefix) => matches!(prefix.kind(), Prefix::Disk(_)),
            Component::ParentDir => false,
            _ => true,
        })
}

fn same_game_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.components()
            .map(|c| c.as_os_str().to_ascii_lowercase())
            .eq(b.components().map(|c| c.as_os_str().to_ascii_lowercase()))
    } else {
        a == b
    }
}

/// VODKA's `launcher-config.json` (its folder and text): in the install folder, beside the host
/// program (portable), then `%APPDATA%\app.skuza.vodka\`, as [`crate::game_dir`] looks for it.
pub fn find_vodka_config(
    install_dir: &Path,
    host_dir: Option<&Path>,
    app_data: Option<&Path>,
) -> Option<(PathBuf, String)> {
    find_vodka_config_for_game(install_dir, host_dir, app_data, None)
}

/// Same as [`find_vodka_config`], preferring a config whose `paths.gameDir` matches `game_dir`
/// when both a portable and a roaming config exist on the machine.
pub fn find_vodka_config_for_game(
    install_dir: &Path,
    host_dir: Option<&Path>,
    app_data: Option<&Path>,
    game_dir: Option<&Path>,
) -> Option<(PathBuf, String)> {
    let app = app_data.map(|a| a.join(VODKA_APP_IDENTIFIER));
    let mut found = Vec::new();
    for dir in [Some(install_dir), host_dir, app.as_deref()]
        .into_iter()
        .flatten()
    {
        if let Some(text) = read_text(&dir.join(VODKA_CONFIG_FILENAME)) {
            found.push((dir.to_path_buf(), text));
        }
    }
    if let Some(game) = game_dir
        && let Some(pos) = found.iter().position(|(_, text)| {
            parse_vodka_game_dir(text).is_some_and(|saved| same_game_path(&saved, game))
        })
    {
        return Some(found.swap_remove(pos));
    }
    found.into_iter().next()
}

/// The singleplayer data folder: for VODKA (`config` from [`find_vodka_config`]), its
/// `paths.dataDir`, else the `data` folder beside its config; else `<install>\data`. Only a folder
/// that exists counts.
pub fn sp_data_dir(install_dir: &Path, config: Option<&(PathBuf, String)>) -> Option<PathBuf> {
    sp_data_dir_full(install_dir, None, None, config, false)
}

/// Full singleplayer data folder lookup across VODKA's configured `paths.dataDir`, inherited
/// `LARP_DATA_DIR`, `<game>\data`, `<host>\data`, `<config>\data`, and `<install>\data`. Only
/// local absolute directories without parent traversal count.
pub fn sp_data_dir_full(
    install_dir: &Path,
    host_dir: Option<&Path>,
    game_dir: Option<&Path>,
    config: Option<&(PathBuf, String)>,
    is_vodka: bool,
) -> Option<PathBuf> {
    sp_data_dir_with_env(install_dir, host_dir, game_dir, config, is_vodka, None)
}

fn sp_data_dir_with_env(
    install_dir: &Path,
    host_dir: Option<&Path>,
    game_dir: Option<&Path>,
    config: Option<&(PathBuf, String)>,
    is_vodka: bool,
    env_larp_data: Option<&Path>,
) -> Option<PathBuf> {
    if let Some((cfg_dir, text)) = config {
        if let Some(configured) = parse_vodka_field(text, "paths", "dataDir")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("null"))
            .map(PathBuf::from)
            .filter(|p| is_safe_local_dir(p))
        {
            return Some(configured);
        }
        if is_vodka {
            for candidate in [
                env_larp_data.map(Path::to_path_buf),
                game_dir.map(|g| g.join("data")),
                host_dir.map(|h| h.join("data")),
                Some(cfg_dir.join("data")),
            ]
            .into_iter()
            .flatten()
            {
                if is_safe_local_dir(&candidate) {
                    return Some(candidate);
                }
            }
        } else {
            let beside_cfg = cfg_dir.join("data");
            if is_safe_local_dir(&beside_cfg) {
                return Some(beside_cfg);
            }
        }
    } else if is_vodka {
        for candidate in [
            env_larp_data.map(Path::to_path_buf),
            game_dir.map(|g| g.join("data")),
            host_dir.map(|h| h.join("data")),
        ]
        .into_iter()
        .flatten()
        {
            if is_safe_local_dir(&candidate) {
                return Some(candidate);
            }
        }
    }
    let install_data = install_dir.join("data");
    is_safe_local_dir(&install_data).then_some(install_data)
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

fn is_valid_resolution(res: &str) -> bool {
    let Some((w, h)) = res.split_once(['x', 'X']) else {
        return false;
    };
    [w, h].iter().all(|n| {
        !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
            && n.parse::<u16>().is_ok_and(|v| v > 0)
    })
}

fn is_valid_dlss_preset(preset: &str) -> bool {
    matches!(
        preset.to_ascii_uppercase().as_str(),
        "A" | "B" | "C" | "D" | "E" | "J" | "K" | "L" | "M"
    )
}

fn json_str_field(config: &str, section: &str, key: &str) -> Option<String> {
    match parse_vodka_value(config, section, key)? {
        VodkaValue::Str(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("default"))
                .then(|| trimmed.to_owned())
        }
        VodkaValue::Raw(_) => None,
    }
}

fn json_bool_field(config: &str, section: &str, key: &str) -> Option<bool> {
    match parse_vodka_value(config, section, key)? {
        VodkaValue::Raw(s) if s == "true" => Some(true),
        VodkaValue::Raw(s) if s == "false" => Some(false),
        _ => None,
    }
}

fn json_u64_field(config: &str, section: &str, key: &str) -> Option<u64> {
    match parse_vodka_value(config, section, key)? {
        VodkaValue::Raw(s) => s.parse::<u64>().ok(),
        VodkaValue::Str(_) => None,
    }
}

fn json_f64_field(config: &str, section: &str, key: &str) -> Option<f64> {
    match parse_vodka_value(config, section, key)? {
        VodkaValue::Raw(s) => s.parse::<f64>().ok().filter(|v| v.is_finite()),
        VodkaValue::Str(_) => None,
    }
}

/// The variables VODKA's launcher sets from its launch options and `settings.ini`, strictly
/// validated against VODKA's allowlisted graphics options. Never trusts paths from config JSON.
pub fn vodka_launch_env(config: &str, settings_ini: Option<&str>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(resolution) =
        json_str_field(config, "launch", "resolution").filter(|r| is_valid_resolution(r))
    {
        out.push(("LARP_RESOLUTION".to_owned(), resolution));
    }
    if let Some(preset) =
        json_str_field(config, "launch", "dlssPreset").filter(|p| is_valid_dlss_preset(p))
    {
        out.push(("LARP_DLSS_PRESET".to_owned(), preset));
    }
    if json_bool_field(config, "launch", "ultrawide") == Some(true) {
        out.push(("LARP_ULTRAWIDE".to_owned(), "1".to_owned()));
    }
    if let Some(ini) = settings_ini
        && ini_value(ini, "frame_generator").is_some_and(|v| v.eq_ignore_ascii_case("xess"))
        && let Some(mult) = ini_value(ini, "frame_generation").and_then(|v| {
            match v.to_ascii_lowercase().as_str() {
                "2x" | "2" => Some("2"),
                "3x" | "3" => Some("3"),
                "4x" | "4" => Some("4"),
                _ => None,
            }
        })
    {
        out.push(("LARP_XESS_FG".to_owned(), mult.to_owned()));
    }
    if let Some(bias) =
        json_f64_field(config, "launch", "mipBias").filter(|v| v.abs() <= f64::from(f32::MAX))
    {
        out.push(("LARP_MIP_BIAS".to_owned(), bias.to_string()));
    }
    for (key, name, range) in [
        ("subrenderWorkers", "LARP_SUBRENDER_WORKERS", 5u64..=8),
        ("keptMipsMb", "LARP_KEPT_MIPS_MB", 0..=(u64::MAX >> 20)),
        (
            "dstorageCacheGb",
            "LARP_DSTORAGE_CACHE_GB",
            0..=(u64::MAX >> 30),
        ),
    ] {
        if let Some(n) = json_u64_field(config, "launch", key).filter(|v| range.contains(v)) {
            out.push((name.to_owned(), n.to_string()));
        }
    }
    for (key, flag, name, value) in [
        ("lazyPipelines", true, "LARP_LAZY_PIPELINES", "1"),
        ("perfOverlay", true, "LARP_PERF_OVERLAY", "1"),
        ("vsync", true, "LARP_VSYNC", "1"),
        ("allowTearing", false, "LARP_NO_TEARING", "1"),
        ("asyncCompute", false, "LARP_ASYNC_COMPUTE", "0"),
        ("weatherFix", true, "LARP_WEATHER_FIX", "1"),
        ("hidePipelineBanner", true, "LARP_HIDE_PIPELINE_BANNER", "1"),
    ] {
        if json_bool_field(config, "launch", key) == Some(flag) {
            out.push((name.to_owned(), value.to_owned()));
        }
    }
    if json_str_field(config, "launch", "rt").is_some_and(|v| v.eq_ignore_ascii_case("hardware")) {
        out.push(("LARP_RT".to_owned(), "hardware".to_owned()));
    }
    out
}

/// Discovers VODKA's local upscaler / Streamline / shader-replace runtime folders strictly beside
/// the host executable and `<game_dir>\bin` (never trusting search paths from JSON config).
pub fn vodka_runtime_env(
    host_dir: &Path,
    game_dir: Option<&Path>,
    config: &str,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let shaders = host_dir.join("shader-replace");
    if shaders.is_dir() {
        out.push((
            "LARP_SHADER_REPLACE".to_owned(),
            shaders.to_string_lossy().into_owned(),
        ));
    }
    let game_bin = game_dir.map(|g| g.join("bin"));
    let runtime = |dir: &str, marker: &str| {
        [Some(host_dir.join(dir)), game_bin.as_ref().map(|b| b.join(dir))]
            .into_iter()
            .flatten()
            .find(|p| p.join(marker).is_file())
    };
    for (name, dir) in [
        ("LARP_DLSS_PATH", runtime("dlss", "nvngx_dlss.dll")),
        ("LARP_FSR_PATH", runtime("fsr", "amd_fidelityfx_loader_dx12.dll")),
        (
            "LARP_XESS_PATH",
            runtime("xess", "libxess.dll").or_else(|| runtime("xess", "libxess_fg.dll")),
        ),
        (
            "LARP_STREAMLINE_DIR",
            runtime("streamline", "sl.interposer.dll"),
        ),
    ] {
        if let Some(path) = dir {
            out.push((name.to_owned(), path.to_string_lossy().into_owned()));
        }
    }
    if let Some(mode) = parse_vodka_field(config, "launch", "dlssInt8")
        && matches!(
            mode.trim(),
            "auto-precision" | "auto-performance" | "m-int8" | "m-perf" | "l-int8" | "l-perf"
        )
        && let Some(dir) = runtime("dlss-int8", "dlssg_sm86.dll")
    {
        out.push(("LARP_DLSS_INT8".to_owned(), mode.trim().to_owned()));
        out.push((
            "LARP_DLSS_INT8_DIR".to_owned(),
            dir.to_string_lossy().into_owned(),
        ));
    }
    out
}

/// Whether `options.ini` in the install folder sets a valid frame rate (`30`, `40`, or `60`),
/// matching [`crate::wizard::build_game_launch_spec_with_appdata`].
fn options_set_frame_rate(install_dir: &Path) -> bool {
    read_text(&install_dir.join("options.ini")).is_some_and(|t| {
        t.trim_start_matches('\u{feff}')
            .lines()
            .map(|l| l.split(['#', ';']).next().unwrap_or("").trim())
            .filter_map(|l| l.split_once('='))
            .any(|(k, v)| {
                k.trim().eq_ignore_ascii_case("frame_rate")
                    && matches!(v.trim().to_ascii_lowercase().as_str(), "30" | "40" | "60")
            })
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
    let game_dir = match inspect_game_dir_file(install_dir) {
        GameDirFile::Valid(dir) => Some(dir),
        _ => None,
    };
    let host_dir = host.exe.parent();
    let config = vodka
        .then(|| find_vodka_config_for_game(install_dir, host_dir, app_data, game_dir.as_deref()))
        .flatten();
    let env_larp_data = std::env::var_os("LARP_DATA_DIR")
        .map(PathBuf::from)
        .filter(|p| !same_place(p, mp_data));
    let sp = sp_data_dir_with_env(
        install_dir,
        host_dir,
        game_dir.as_deref(),
        config.as_ref(),
        vodka,
        env_larp_data.as_deref(),
    );
    let action = sp.as_ref().map(|sp_dir| {
        let keep = std::env::var(KEEP_ENV).is_ok_and(|v| v.trim() == "1");
        let res = mirror(sp_dir, mp_data, keep);
        env.insert(SP_DATA_ENV.to_owned(), sp_dir.to_string_lossy().into_owned());
        res
    });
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
    if vodka {
        let cfg_text = config.as_ref().map_or("", |(_, t)| t.as_str());
        let host_root = host_dir.unwrap_or(install_dir);
        for (k, v) in vodka_runtime_env(host_root, game_dir.as_deref(), cfg_text)
            .into_iter()
            .chain(vodka_launch_env(cfg_text, mp_ini.as_deref()))
        {
            if !env.keys().any(|e| e.eq_ignore_ascii_case(&k)) {
                passed.push(k.clone());
                env.insert(k, v);
            }
        }
    }
    match (sp, action) {
        (Some(sp), Some(action)) => format!(
            "host_settings: sp={} mirror={action:?} frame_rate_from_ini={frame_rate_from_ini} passed={passed:?}",
            sp.display()
        ),
        _ => format!(
            "host_settings: sp=none frame_rate_from_ini={frame_rate_from_ini} passed={passed:?}"
        ),
    }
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
        let (sp, mp) = (root.join("data"), root.join("data-mp"));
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
        let (sp, mp) = (root.join("data"), root.join("data-mp"));
        fs::create_dir_all(&sp).unwrap();
        put(&mp, "upscaler = fsr\n");
        assert_eq!(mirror(&sp, &mp, false).unwrap(), Action::Keep);
        assert_eq!(mp_text(&mp), "upscaler = fsr\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn identical_initial_files_seed_marker_so_later_mp_changes_survive() {
        let root = temp("seed-marker");
        let (sp, mp) = (root.join("data"), root.join("data-mp"));
        put(&sp, "upscaler = dlss\n");
        put(&mp, "upscaler = dlss\n");
        assert_eq!(mirror(&sp, &mp, false).unwrap(), Action::Keep);
        // Player edits MP settings later without touching SP: MP edit must stay!
        put(&mp, "upscaler = xess\n");
        assert_eq!(mirror(&sp, &mp, false).unwrap(), Action::Keep);
        assert_eq!(mp_text(&mp), "upscaler = xess\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mirror_refuses_writes_outside_isolated_data_mp() {
        let root = temp("sp-guard");
        let (sp, bad_mp) = (root.join("sp"), root.join("data"));
        put(&sp, "upscaler = dlss\n");
        let err = mirror(&sp, &bad_mp, false).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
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
                ("LARP_RT".to_owned(), "hardware".to_owned()),
            ]
        );
        let defaults =
            r#"{"launch":{"resolution":"default","dlssPreset":"default","ultrawide":false}}"#;
        assert!(vodka_launch_env(defaults, Some("frame_generator = dlss\n")).is_empty());
        // Invalid, null, and out-of-range launch fields are rejected.
        let bad = r#"{"launch":{"resolution":"bad","dlssPreset":"Z","ultrawide":null,"subrenderWorkers":0,"mipBias":"nan","vsync":"true"}}"#;
        assert!(vodka_launch_env(bad, None).is_empty());
        // Full allowlisted graphics flags from VODKA's launch section.
        let full = r#"{"launch":{"mipBias":-0.5,"subrenderWorkers":6,"keptMipsMb":512,"dstorageCacheGb":4,"lazyPipelines":true,"perfOverlay":true,"vsync":true,"allowTearing":false,"asyncCompute":false,"weatherFix":true,"hidePipelineBanner":true}}"#;
        let full_env: BTreeMap<String, String> = vodka_launch_env(full, None).into_iter().collect();
        assert_eq!(full_env.get("LARP_MIP_BIAS").map(String::as_str), Some("-0.5"));
        assert_eq!(full_env.get("LARP_SUBRENDER_WORKERS").map(String::as_str), Some("6"));
        assert_eq!(full_env.get("LARP_KEPT_MIPS_MB").map(String::as_str), Some("512"));
        assert_eq!(full_env.get("LARP_DSTORAGE_CACHE_GB").map(String::as_str), Some("4"));
        assert_eq!(full_env.get("LARP_LAZY_PIPELINES").map(String::as_str), Some("1"));
        assert_eq!(full_env.get("LARP_PERF_OVERLAY").map(String::as_str), Some("1"));
        assert_eq!(full_env.get("LARP_VSYNC").map(String::as_str), Some("1"));
        assert_eq!(full_env.get("LARP_NO_TEARING").map(String::as_str), Some("1"));
        assert_eq!(full_env.get("LARP_ASYNC_COMPUTE").map(String::as_str), Some("0"));
        assert_eq!(full_env.get("LARP_WEATHER_FIX").map(String::as_str), Some("1"));
        assert_eq!(full_env.get("LARP_HIDE_PIPELINE_BANNER").map(String::as_str), Some("1"));
        // Case-insensitive XeSS and multiplier values.
        let mixed = "frame_generator = XeSS\nframe_generation = 4X\n";
        assert_eq!(
            vodka_launch_env("{}", Some(mixed)),
            vec![("LARP_XESS_FG".to_owned(), "4".to_owned())]
        );
    }

    #[test]
    fn matching_roaming_config_wins_and_local_runtime_dirs_are_discovered() {
        let root = temp("roaming-runtime");
        let install = root.join("install");
        let game = root.join("game");
        let appdata = root.join("appdata");
        let roaming = appdata.join(VODKA_APP_IDENTIFIER);
        fs::create_dir_all(install.join("streamline")).unwrap();
        fs::create_dir_all(install.join("xess")).unwrap();
        fs::create_dir_all(install.join("dlss-int8")).unwrap();
        fs::create_dir_all(install.join("shader-replace")).unwrap();
        fs::create_dir_all(game.join("data")).unwrap();
        fs::create_dir_all(&roaming).unwrap();
        fs::write(install.join("streamline").join("sl.interposer.dll"), b"MZ").unwrap();
        fs::write(install.join("xess").join("libxess_fg.dll"), b"MZ").unwrap();
        fs::write(install.join("dlss-int8").join("dlssg_sm86.dll"), b"MZ").unwrap();
        // Stale portable config points at another game; roaming config matches `game`.
        fs::write(
            install.join(VODKA_CONFIG_FILENAME),
            r#"{"paths":{"gameDir":"C:\\Other\\Game"},"launch":{"dlssPreset":"E"}}"#,
        )
        .unwrap();
        fs::write(
            roaming.join(VODKA_CONFIG_FILENAME),
            format!(
                "{{\"paths\":{{\"gameDir\":{:?},\"dataDir\":\"../escape\"}},\"launch\":{{\"dlssPreset\":\"K\",\"dlssInt8\":\"auto-precision\"}}}}",
                game.to_string_lossy()
            ),
        )
        .unwrap();

        let cfg = find_vodka_config_for_game(&install, Some(&install), Some(&appdata), Some(&game))
            .expect("matched roaming config");
        assert_eq!(cfg.0, roaming);
        // Traversal `../escape` in dataDir is rejected; falls back to `<game>\data`.
        assert_eq!(
            sp_data_dir_full(&install, Some(&install), Some(&game), Some(&cfg), true),
            Some(game.join("data"))
        );
        let rt: BTreeMap<String, String> = vodka_runtime_env(&install, Some(&game), &cfg.1)
            .into_iter()
            .collect();
        assert_eq!(
            rt.get("LARP_STREAMLINE_DIR").map(PathBuf::from),
            Some(install.join("streamline"))
        );
        assert_eq!(
            rt.get("LARP_XESS_PATH").map(PathBuf::from),
            Some(install.join("xess"))
        );
        assert_eq!(
            rt.get("LARP_DLSS_INT8").map(String::as_str),
            Some("auto-precision")
        );
        assert_eq!(
            rt.get("LARP_DLSS_INT8_DIR").map(PathBuf::from),
            Some(install.join("dlss-int8"))
        );
        assert_eq!(
            rt.get("LARP_SHADER_REPLACE").map(PathBuf::from),
            Some(install.join("shader-replace"))
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn apply_passes_vodka_options_without_sp_data_and_honors_frame_rate_precedence() {
        let root = temp("apply-precedence");
        let install = root.join("install");
        let mp = root.join("data-mp");
        let appdata = root.join("appdata");
        let vodka_app = appdata.join(VODKA_APP_IDENTIFIER);
        fs::create_dir_all(&install).unwrap();
        fs::create_dir_all(&mp).unwrap();
        fs::create_dir_all(&vodka_app).unwrap();
        fs::write(install.join("vodka.exe"), b"MZ").unwrap();
        fs::write(
            vodka_app.join(VODKA_CONFIG_FILENAME),
            r#"{"paths":{},"launch":{"resolution":"3440x1440","dlssPreset":"j","ultrawide":true}}"#,
        )
        .unwrap();
        let host = crate::host::detect_host(&install).expect("detect vodka");

        // 1. No SP data dir yet: VODKA launch options still pass through, pre-existing env stays.
        let mut env = BTreeMap::from([
            ("LARP_FRAME_RATE".to_owned(), "60".to_owned()),
            ("LARP_DLSS_PRESET".to_owned(), "existing".to_owned()),
        ]);
        let line = apply(&install, &host, &mp, Some(&appdata), &mut env);
        assert!(line.contains("sp=none"), "{line}");
        assert_eq!(env.get("LARP_RESOLUTION").map(String::as_str), Some("3440x1440"));
        assert_eq!(env.get("LARP_DLSS_PRESET").map(String::as_str), Some("existing"));
        assert_eq!(env.get("LARP_ULTRAWIDE").map(String::as_str), Some("1"));
        assert_eq!(env.get("LARP_FRAME_RATE").map(String::as_str), Some("60"));

        // 2. settings.ini sets frame_rate = 120; options.ini has only "frame_rate = default" ->
        // LARP_FRAME_RATE must be dropped so settings.ini wins.
        let sp = vodka_app.join("data");
        put(&sp, "frame_rate = 120\n");
        fs::write(install.join("options.ini"), "frame_rate = default\n").unwrap();
        let mut env = BTreeMap::from([("LARP_FRAME_RATE".to_owned(), "60".to_owned())]);
        let _ = apply(&install, &host, &mp, Some(&appdata), &mut env);
        assert!(!env.contains_key("LARP_FRAME_RATE"));
        assert_eq!(
            env.get(SP_DATA_ENV).map(PathBuf::from),
            Some(sp.clone())
        );

        // 3. BOM-prefixed options.ini explicitly sets frame_rate = 40 -> LARP_FRAME_RATE stays!
        fs::write(install.join("options.ini"), "\u{feff}frame_rate = 40\n").unwrap();
        let mut env = BTreeMap::from([("LARP_FRAME_RATE".to_owned(), "40".to_owned())]);
        let _ = apply(&install, &host, &mp, Some(&appdata), &mut env);
        assert_eq!(env.get("LARP_FRAME_RATE").map(String::as_str), Some("40"));

        let _ = fs::remove_dir_all(&root);
    }
}
