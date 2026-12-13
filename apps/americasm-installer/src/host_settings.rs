//! Brings the host's own settings for the title into multiplayer: `<data>\7952987A\settings.ini`,
//! where larp and VODKA keep the upscaler, frame generation, frame-rate cap, display mode and the
//! other options their launcher and F10 menu set.
//!
//! Multiplayer runs with its own data folder (`data-mp\`), so the host reads another
//! `settings.ini` there, one the player never filled in: every option is at its default (a
//! 30 fps cap, the title's own upscaler, no frame generation). Players saw singleplayer at
//! 80-90 fps with frame generation and multiplayer at 27-30 (Vonsek/AmericasM#38).
//!
//! The host reads the file when it starts, before any mod is loaded, so the launcher brings it
//! over before it starts the host. The rules match the mod's mirror of the game's own
//! `settings.xml`:
//! - Singleplayer's file is only ever read, never written.
//! - When singleplayer's file changed since the last mirror (or was never mirrored), multiplayer
//!   gets a copy of it. Multiplayer's previous file is kept beside it as `settings.ini.mp-own`.
//! - Between singleplayer changes, a change made in multiplayer (the F10 menu) stays.
//! - `AMERICASM_KEEP_MP_SETTINGS=1` leaves multiplayer's file alone.
//!
//! Singleplayer's data folder is found the way the host's own launcher finds it. For VODKA:
//! `paths.dataDir` of its `launcher-config.json`, else `LARP_DATA_DIR`, `<game>\data`,
//! `data\` beside the program, then `data\` beside the config. For the larp package: `data\` in
//! the install folder, where its `launch.ps1` points `LARP_DATA_DIR`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::game_dir::{VODKA_APP_IDENTIFIER, VODKA_CONFIG_FILENAME, parse_vodka_path, read_text};

/// The title's folder inside a host data folder.
pub const TITLE_DIR: &str = "7952987A";
/// The host's settings file inside [`TITLE_DIR`].
pub const SETTINGS_FILE: &str = "settings.ini";
/// Remembers which singleplayer file was mirrored last (a BLAKE3 hash, or `none`).
pub const MARKER_FILE: &str = "americasm-sp-settings-ini.txt";
/// Multiplayer's own file, kept when it is replaced.
pub const BACKUP_FILE: &str = "settings.ini.mp-own";
/// Opt-out switch, shared with the mod's `settings.xml` mirror.
pub const KEEP_ENV: &str = "AMERICASM_KEEP_MP_SETTINGS";
/// Frame-rate caps the hosts take in `frame_rate`.
const FRAME_RATES: &[&str] = &["20", "30", "40", "60"];

/// `<data>\7952987A\settings.ini`.
pub fn settings_path(data_dir: &Path) -> PathBuf {
    data_dir.join(TITLE_DIR).join(SETTINGS_FILE)
}

/// What [`plan`] decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MirrorAction {
    /// Nothing to do.
    Keep,
    /// Copy singleplayer's file over multiplayer's.
    CopySp,
}

/// Marker text for a singleplayer file (or its absence).
pub fn marker_for(sp: Option<&[u8]>) -> String {
    match sp {
        Some(bytes) => format!("sp_blake3={}", blake3::hash(bytes).to_hex()),
        None => "sp=none".to_owned(),
    }
}

/// Decides what to do. Pure, so every rule is unit-tested. With no singleplayer file there is
/// nothing to bring over: multiplayer keeps its own (unlike the game's `settings.xml`, the
/// host's file only holds choices the player made, never title defaults).
pub fn plan(
    sp: Option<&[u8]>,
    mp: Option<&[u8]>,
    marker: Option<&str>,
    keep_mp: bool,
) -> MirrorAction {
    let Some(sp) = sp else {
        return MirrorAction::Keep;
    };
    let already = marker.map(str::trim) == Some(marker_for(Some(sp)).as_str());
    if keep_mp || mp == Some(sp) || already {
        MirrorAction::Keep
    } else {
        MirrorAction::CopySp
    }
}

/// Everything [`sp_data_dir`] reads from the machine.
pub struct SpDataSources<'a> {
    /// The AmericasM install folder.
    pub install_dir: &'a Path,
    /// Folder of the host program.
    pub host_dir: Option<&'a Path>,
    /// The host's name from its profile (`larp`, `vodka`, ...).
    pub host_name: &'a str,
    /// The game folder (`game-dir.txt`).
    pub game_dir: Option<&'a Path>,
    /// `%APPDATA%`.
    pub app_data: Option<&'a Path>,
    /// Reads an environment variable of the shell the launcher runs in.
    pub env: &'a dyn Fn(&str) -> Option<std::ffi::OsString>,
}

/// Singleplayer's data folder for this host, the way its own launcher finds it. Only a folder
/// that exists is returned.
pub fn sp_data_dir(src: &SpDataSources<'_>) -> Option<PathBuf> {
    let existing = |dir: PathBuf| (dir.is_absolute() && dir.is_dir()).then_some(dir);
    if src.host_name != "vodka" {
        return existing(src.install_dir.join("data"));
    }
    // VODKA keeps its config beside the launcher when portable, else under `%APPDATA%`.
    let app_dir = src.app_data.map(|a| a.join(VODKA_APP_IDENTIFIER));
    let config_dir = [Some(src.install_dir), src.host_dir, app_dir.as_deref()]
        .into_iter()
        .flatten()
        .find(|dir| dir.join(VODKA_CONFIG_FILENAME).is_file());
    let saved = config_dir
        .and_then(|dir| read_text(&dir.join(VODKA_CONFIG_FILENAME)))
        .and_then(|text| parse_vodka_path(&text, "dataDir"))
        .and_then(existing);
    if saved.is_some() {
        return saved;
    }
    (src.env)("LARP_DATA_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .and_then(existing)
        .or_else(|| src.game_dir.and_then(|g| existing(g.join("data"))))
        .or_else(|| src.host_dir.and_then(|h| existing(h.join("data"))))
        .or_else(|| {
            config_dir
                .or(app_dir.as_deref())
                .and_then(|c| existing(c.join("data")))
        })
}

/// The frame-rate cap a host `settings.ini` sets (`frame_rate = 60`), if any.
pub fn frame_rate_in(text: &str) -> Option<&str> {
    text.lines().find_map(|line| {
        let clean = line.split([';', '#']).next().unwrap_or("").trim();
        let (key, value) = clean.split_once('=')?;
        let value = value.trim();
        (key.trim().eq_ignore_ascii_case("frame_rate") && FRAME_RATES.contains(&value))
            .then_some(value)
    })
}

/// Whether the install's `options.ini` sets the frame rate itself.
pub fn options_set_frame_rate(install_dir: &Path) -> bool {
    read_text(&install_dir.join("options.ini")).is_some_and(|text| {
        text.lines().any(|line| {
            let clean = line.split(['#', ';']).next().unwrap_or("").trim();
            clean.split_once('=').is_some_and(|(k, v)| {
                k.trim().eq_ignore_ascii_case("frame_rate")
                    && matches!(v.trim(), "30" | "40" | "60")
            })
        })
    })
}

fn same_place(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// Applies the rules to `<sp_data>` (read only) and `<mp_data>`. Returns what was done.
pub fn mirror(
    sp_data: &Path,
    mp_data: &Path,
    keep_mp: bool,
) -> Result<MirrorAction, crate::InstallerError> {
    let mp_file = settings_path(mp_data);
    let sp_file = settings_path(sp_data);
    if same_place(&sp_file, &mp_file) || same_place(sp_data, mp_data) {
        return Ok(MirrorAction::Keep);
    }
    let mp_dir = mp_data.join(TITLE_DIR);
    let marker_path = mp_dir.join(MARKER_FILE);
    let backup_path = mp_dir.join(BACKUP_FILE);
    let tmp_path = mp_dir.join("settings.ini.americasm-tmp");
    for path in [&mp_file, &marker_path, &backup_path, &tmp_path] {
        crate::guard_installer_mp_write_path(path)?;
    }
    let sp = read_text(&sp_file);
    let mp = read_text(&mp_file);
    let marker = read_text(&marker_path);
    let action = plan(
        sp.as_deref().map(str::as_bytes),
        mp.as_deref().map(str::as_bytes),
        marker.as_deref(),
        keep_mp,
    );
    if let (MirrorAction::CopySp, Some(sp_text)) = (action, sp.as_deref()) {
        fs::create_dir_all(&mp_dir)?;
        if mp.is_some() && !backup_path.exists() {
            fs::copy(&mp_file, &backup_path)?;
        }
        // Write beside, then swap, so a crash never leaves a half file for the host.
        fs::write(&tmp_path, sp_text)?;
        fs::rename(&tmp_path, &mp_file)?;
    }
    if action == MirrorAction::CopySp || (sp.is_some() && marker.is_none()) {
        fs::create_dir_all(&mp_dir)?;
        fs::write(&marker_path, marker_for(sp.as_deref().map(str::as_bytes)))?;
    }
    Ok(action)
}

/// Before a multiplayer start: brings singleplayer's host settings into the multiplayer data
/// folder the launch uses (`AMERICASM_DATA_DIR` in `env`), then lets that file's frame-rate cap
/// stand unless `options.ini` sets one: the launch's `<PREFIX>_FRAME_RATE` variables would
/// otherwise win over it. Returns a line for the launch log. Never fails the start.
pub fn prepare_launch(
    install_dir: &Path,
    sources: &SpDataSources<'_>,
    env: &mut BTreeMap<String, String>,
) -> String {
    let Some(mp_data) = env.get("AMERICASM_DATA_DIR").map(PathBuf::from) else {
        return "host settings: no multiplayer data folder in the launch".to_owned();
    };
    let keep = (sources.env)(KEEP_ENV).is_some_and(|v| v.to_string_lossy().trim() == "1");
    let mut note = match sp_data_dir(sources) {
        None => {
            "host settings: no singleplayer data folder found, multiplayer keeps its own".to_owned()
        }
        Some(sp_data) => match mirror(&sp_data, &mp_data, keep) {
            Ok(action) => format!(
                "host settings: {action:?} from {} to {}",
                settings_path(&sp_data).display(),
                settings_path(&mp_data).display()
            ),
            Err(err) => format!("host settings: not mirrored ({err})"),
        },
    };
    if !options_set_frame_rate(install_dir)
        && let Some(text) = read_text(&settings_path(&mp_data))
        && let Some(rate) = frame_rate_in(&text)
    {
        for (key, value) in env.iter_mut() {
            if key.ends_with("_FRAME_RATE") {
                rate.clone_into(value);
            }
        }
        note.push_str(&format!("; frame rate {rate} from it"));
    }
    note
}

#[cfg(test)]
mod tests {
    use super::*;

    const SP: &[u8] = b"[picture]\nupscaler = dlss\nframe_rate = 60\n";
    const MP: &[u8] = b"[picture]\nupscaler = default\n";

    #[test]
    fn plan_follows_singleplayer_and_keeps_later_multiplayer_changes() {
        assert_eq!(plan(Some(SP), Some(MP), None, false), MirrorAction::CopySp);
        assert_eq!(plan(Some(SP), None, None, false), MirrorAction::CopySp);
        assert_eq!(plan(Some(SP), Some(SP), None, false), MirrorAction::Keep);
        let m = marker_for(Some(SP));
        assert_eq!(
            plan(Some(SP), Some(MP), Some(&m), false),
            MirrorAction::Keep
        );
        let old = marker_for(Some(b"older"));
        assert_eq!(
            plan(Some(SP), Some(MP), Some(&old), false),
            MirrorAction::CopySp
        );
        assert_eq!(plan(None, Some(MP), None, false), MirrorAction::Keep);
        assert_eq!(plan(Some(SP), Some(MP), None, true), MirrorAction::Keep);
    }

    #[test]
    fn frame_rate_is_read_from_the_value_not_the_comments() {
        let text = "; Frame-rate cap. Values: default, 20, 30, 40, 60.\n; frame_rate = 30\nframe_rate = 60 ; ours\n";
        assert_eq!(frame_rate_in(text), Some("60"));
        assert_eq!(frame_rate_in("frame_rate = default\n"), None);
        assert_eq!(frame_rate_in("frame_rate = 144\n"), None);
        assert_eq!(frame_rate_in("FRAME_RATE=40"), Some("40"));
    }
}
