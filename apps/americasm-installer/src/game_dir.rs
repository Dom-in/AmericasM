//! Finding the folder that holds the game, and recording it in `game-dir.txt`.
//!
//! Starting the game needs `<install folder>\game-dir.txt`: its first line is the folder that
//! contains `game_scarlett_master.exe`. larp's `configure.cmd` writes it; VODKA ships no such
//! script, so Setup and Play create the file when it is missing. A folder counts only if it
//! holds [`GAME_EXE_FILENAME`] (from the environment or a config file it must also be an
//! absolute path). [`discover_game_dir`] tries, first match wins:
//!
//! 1. a `game-dir.txt` that already names a game folder;
//! 2. the install folder itself when it is a single-folder host layout holding
//!    [`GAME_EXE_FILENAME`] (e.g. OceanDrive `victory.exe` beside `game_scarlett_master.exe`);
//! 3. VODKA's launcher config (`paths.gameDir` in `launcher-config.json`): in the install
//!    folder, beside the host program (portable), then `%APPDATA%\app.skuza.vodka\`. It is the
//!    player's current choice, so it comes before the variables;
//! 4. `LARP_GAME_DIR`, then `<host prefix>_GAME_DIR` when the prefix differs (VODKA only uses
//!    them to seed a first run).
//!
//! The file is only ever **created**: one that exists is left alone, valid or not. A file that
//! points nowhere may be a game on a disk that is unplugged, and rewriting it could silently
//! switch the player to another copy.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use crate::InstallerError;

/// File in the install folder that holds the game folder on its first line.
pub const GAME_DIR_FILENAME: &str = "game-dir.txt";
/// The game executable that marks a game folder.
pub const GAME_EXE_FILENAME: &str = "game_scarlett_master.exe";
/// File VODKA's launcher keeps its settings in.
pub const VODKA_CONFIG_FILENAME: &str = "launcher-config.json";
/// Folder of VODKA's launcher under `%APPDATA%` (its Tauri app identifier).
pub const VODKA_APP_IDENTIFIER: &str = "app.skuza.vodka";
/// Largest `game-dir.txt` or launcher config read.
const MAX_TEXT_BYTES: u64 = 256 * 1024;
/// Deepest JSON nesting [`parse_vodka_game_dir`] steps through.
const MAX_JSON_DEPTH: usize = 32;

/// Everything [`discover_game_dir`] reads from the machine.
pub struct GameDirSources<'a> {
    /// The AmericasM install folder (holds, or will hold, `game-dir.txt`).
    pub install_dir: &'a Path,
    /// Folder of the host program, when it is not the install folder (`bin\` for larp).
    pub host_dir: Option<&'a Path>,
    /// Prefix of the host's environment variables (`LARP`, `VICTORY`, ...).
    pub env_prefix: Option<&'a str>,
    /// Reads an environment variable (empty values count as unset).
    pub env: &'a dyn Fn(&str) -> Option<OsString>,
    /// `%APPDATA%`.
    pub app_data: Option<&'a Path>,
}

/// State of `<install folder>\game-dir.txt`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GameDirFile {
    /// There is nothing at that path.
    Missing,
    /// Its first line names a folder that holds the game.
    Valid(PathBuf),
    /// Something is there but does not name a game folder.
    Invalid,
}

/// What [`heal_game_dir_file`] did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GameDirHeal {
    /// `game-dir.txt` already names a game folder.
    AlreadySet,
    /// The file was missing and has been created for this game folder.
    Written(PathBuf),
    /// The file is missing and no game folder was found or given.
    NotFound,
    /// A `game-dir.txt` exists but names no game folder; it is left for the player to fix.
    Unusable,
}

/// `true` when `dir` holds the game executable.
pub fn is_game_dir(dir: &Path) -> bool {
    dir.join(GAME_EXE_FILENAME).is_file()
}

/// Reads a small regular file as UTF-8 (`None` when missing, too large or not text).
pub(crate) fn read_text(path: &Path) -> Option<String> {
    if !fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_TEXT_BYTES + 1)
        .read_to_end(&mut buf)
        .ok()?;
    (buf.len() as u64 <= MAX_TEXT_BYTES)
        .then(|| String::from_utf8(buf).ok())
        .flatten()
}

/// Looks at `<install_dir>\game-dir.txt`, read the way the launch reads it (first line).
pub fn inspect_game_dir_file(install_dir: &Path) -> GameDirFile {
    let path = install_dir.join(GAME_DIR_FILENAME);
    if matches!(fs::symlink_metadata(&path), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return GameDirFile::Missing;
    }
    read_text(&path)
        .and_then(|text| {
            let line = text.trim_start_matches('\u{FEFF}').lines().next()?.trim();
            (!line.is_empty()).then(|| PathBuf::from(line))
        })
        .filter(|dir| is_game_dir(dir))
        .map_or(GameDirFile::Invalid, GameDirFile::Valid)
}

/// Reads `paths.gameDir` from the text of VODKA's `launcher-config.json`.
pub fn parse_vodka_game_dir(json: &str) -> Option<PathBuf> {
    parse_vodka_field(json, "paths", "gameDir")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// A decoded JSON scalar value from VODKA's `launcher-config.json`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum VodkaValue {
    /// A JSON string literal, unescaped.
    Str(String),
    /// A non-string JSON scalar token (`true`, `false`, `null`, or a number).
    Raw(String),
}

/// Reads `<section>.<key>` from the text of VODKA's `launcher-config.json`: a string decoded, or
/// the text of any other scalar (`true`, `12`, `null`). `None` when it is missing, or an object or
/// an array.
///
/// Walks the text once down to `key` in the top-level `section` object. Strings are stepped over
/// without decoding (an escape this code does not know, in a value it does not need, must not
/// stop the walk); only the value asked for is decoded, including Unicode escapes. Anything that
/// is not that shape, or nests deeper than [`MAX_JSON_DEPTH`], gives `None`.
pub fn parse_vodka_field(json: &str, section: &str, field: &str) -> Option<String> {
    match parse_vodka_value(json, section, field)? {
        VodkaValue::Str(s) | VodkaValue::Raw(s) => Some(s),
    }
}

/// Same as [`parse_vodka_field`], preserving whether the JSON value was a quoted string or a raw
/// scalar (`true`, `false`, number, `null`).
pub(crate) fn parse_vodka_value(json: &str, section: &str, field: &str) -> Option<VodkaValue> {
    let b = json.as_bytes();
    let (mut i, mut depth, mut paths_depth, mut after_paths_key) = (0, 0usize, None, false);
    while i < b.len() {
        match b[i] {
            b'"' => {
                after_paths_key = false;
                let mut end = i + 1;
                while *b.get(end)? != b'"' {
                    if b[end] == b'\\' {
                        // Ensure the escaped byte exists and avoid landing mid-UTF-8 sequence.
                        let next = *b.get(end + 1)?;
                        if !next.is_ascii() {
                            return None;
                        }
                        end += 2;
                    } else {
                        end += 1;
                    }
                }
                let key = json.get(i + 1..end)?;
                i = end + 1;
                let mut k = i;
                while b.get(k).is_some_and(u8::is_ascii_whitespace) {
                    k += 1;
                }
                if b.get(k) == Some(&b':') {
                    if depth == 1 && key == section {
                        after_paths_key = true;
                    } else if paths_depth == Some(depth) && key == field {
                        let rest = json[k + 1..].trim_start();
                        if rest.starts_with('"') {
                            return decode_json_string(rest).map(VodkaValue::Str);
                        }
                        let end = rest
                            .find(|c: char| c == ',' || c == '}' || c == ']' || c.is_whitespace())
                            .unwrap_or(rest.len());
                        let token = &rest[..end];
                        return (!token.is_empty() && !token.starts_with(['{', '[']))
                            .then(|| VodkaValue::Raw(token.to_owned()));
                    }
                }
                continue;
            }
            open @ (b'{' | b'[') => {
                depth += 1;
                if depth > MAX_JSON_DEPTH {
                    return None;
                }
                if after_paths_key && open == b'{' {
                    paths_depth = Some(depth);
                }
                after_paths_key = false;
            }
            b'}' | b']' => {
                if paths_depth == Some(depth) {
                    return None;
                }
                depth = depth.checked_sub(1)?;
            }
            c if !(c.is_ascii_whitespace() || c == b':' || c == b',') => after_paths_key = false,
            _ => {}
        }
        i += 1;
    }
    None
}

/// Decodes the JSON string `s` starts with (`"` first), with every escape JSON allows: the
/// saved path may hold `\uXXXX` (and surrogate pairs) for characters outside ASCII. `None` for a
/// broken string. The installer's shared parser only takes the escapes its manifests use.
fn decode_json_string(s: &str) -> Option<String> {
    let mut chars = s.strip_prefix('"')?.chars();
    let mut out = String::new();
    let hex4 = |chars: &mut std::str::Chars<'_>| -> Option<u32> {
        let digits: String = chars.by_ref().take(4).collect();
        (digits.len() == 4).then(|| u32::from_str_radix(&digits, 16).ok())?
    };
    loop {
        match chars.next()? {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                c @ ('"' | '\\' | '/') => out.push(c),
                'b' => out.push('\u{8}'),
                'f' => out.push('\u{c}'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let hi = hex4(&mut chars)?;
                    let code = if (0xD800..0xDC00).contains(&hi) {
                        if chars.next()? != '\\' || chars.next()? != 'u' {
                            return None;
                        }
                        let lo = hex4(&mut chars)?;
                        if !(0xDC00..0xE000).contains(&lo) {
                            return None;
                        }
                        0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                    } else {
                        hi
                    };
                    out.push(char::from_u32(code)?);
                }
                _ => return None,
            },
            c if (c as u32) < 0x20 => return None,
            c => out.push(c),
        }
    }
}

/// Finds the game folder from `src`, in the order given in the module docs.
pub fn discover_game_dir(src: &GameDirSources<'_>) -> Option<PathBuf> {
    if let GameDirFile::Valid(dir) = inspect_game_dir_file(src.install_dir) {
        return Some(dir);
    }
    // Single-folder host layout (e.g. OceanDrive `victory.exe` beside `game_scarlett_master.exe`):
    // auto-populate the game files folder from `install_dir` itself with zero extra prompt.
    if src.install_dir.is_absolute() && is_game_dir(src.install_dir) {
        return Some(src.install_dir.to_path_buf());
    }
    let accept = |dir: PathBuf| (dir.is_absolute() && is_game_dir(&dir)).then_some(dir);
    // VODKA's saved config is the player's current choice: it comes before the variable, which
    // only seeds a first run.
    let app_data = src.app_data.map(|a| a.join(VODKA_APP_IDENTIFIER));
    for dir in [Some(src.install_dir), src.host_dir, app_data.as_deref()]
        .into_iter()
        .flatten()
    {
        let config = read_text(&dir.join(VODKA_CONFIG_FILENAME));
        if let Some(found) = config
            .and_then(|t| parse_vodka_game_dir(&t))
            .and_then(accept)
        {
            return Some(found);
        }
    }
    let own = src
        .env_prefix
        .map(|p| format!("{p}_GAME_DIR"))
        .filter(|name| !name.eq_ignore_ascii_case("LARP_GAME_DIR"));
    ["LARP_GAME_DIR".to_owned()]
        .into_iter()
        .chain(own)
        .filter_map(|name| (src.env)(&name).filter(|v| !v.is_empty()))
        .find_map(|v| accept(PathBuf::from(v)))
}

/// [`discover_game_dir`] for `install_dir` on this machine: the host found in the folder, the
/// real environment and `%APPDATA%`. `None` when the folder holds no host (nothing to record
/// the game folder for).
pub fn discover_game_dir_in_system(install_dir: &Path) -> Option<PathBuf> {
    let host = crate::host::detect_host(install_dir)?;
    let app_data = std::env::var_os("APPDATA").map(PathBuf::from);
    discover_game_dir(&GameDirSources {
        install_dir,
        host_dir: host.exe.parent(),
        env_prefix: Some(&host.env_prefix),
        env: &|name| std::env::var_os(name),
        app_data: app_data.as_deref(),
    })
}

/// A Windows path as `game-dir.txt` holds it: `/` turned into `\`; a `\\?\` verbatim path is
/// refused (the game's own tools do not take it).
fn windows_path_text(text: &str) -> Option<String> {
    let text = text.replace('/', "\\");
    (!text.starts_with(r"\\?\")).then_some(text)
}

/// The text of the file for `game_dir`: one line, or why the folder cannot be recorded.
fn file_text(game_dir: &Path) -> Result<String, InstallerError> {
    let bad = |why: &str| InstallerError::Manifest(format!("unusable game folder path: {why}"));
    let text = game_dir
        .to_str()
        .ok_or_else(|| bad("it is not valid Unicode"))?;
    let text = if cfg!(windows) {
        windows_path_text(text).ok_or_else(|| bad(r"\\?\ paths are not accepted"))?
    } else {
        text.to_owned()
    };
    Ok(format!("{text}\r\n"))
}

/// Creates `<install_dir>\game-dir.txt` for `game_dir`; `Ok(false)` when `game_dir` does not
/// hold the game or **anything exists at that path**, even one that appeared a moment ago (a
/// `configure.cmd` running now): the file is only ever created, never replaced. The line is
/// staged and hard-linked into place, which fails if the name is taken; on a disk without hard
/// links it is created with `create_new` instead. No staging file is left behind.
pub fn create_game_dir_file(install_dir: &Path, game_dir: &Path) -> Result<bool, InstallerError> {
    if !is_game_dir(game_dir) {
        return Ok(false);
    }
    let text = file_text(game_dir)?;
    let dest = install_dir.join(GAME_DIR_FILENAME);
    let stage = install_dir.join(format!("{GAME_DIR_FILENAME}.stage.{}", std::process::id()));
    let write = |path: &Path| -> io::Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()
    };
    let _ = fs::remove_file(&stage);
    let created = write(&stage).and_then(|()| match fs::hard_link(&stage, &dest) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => write(&dest).inspect_err(|e| {
            if e.kind() != io::ErrorKind::AlreadyExists {
                let _ = fs::remove_file(&dest);
            }
        }),
        other => other,
    });
    let _ = fs::remove_file(&stage);
    match created {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(InstallerError::Io(e)),
    }
}

/// The game folder to record during an install: `Some` only when the folder holds a host,
/// `game-dir.txt` is missing and a game folder is found on this machine.
pub(crate) fn game_dir_to_record(install_dir: &Path) -> Option<PathBuf> {
    (inspect_game_dir_file(install_dir) == GameDirFile::Missing)
        .then(|| discover_game_dir_in_system(install_dir))
        .flatten()
}

/// Makes sure `game-dir.txt` exists before the game starts: looks the game folder up and, when
/// none is found, calls `ask` once (the GUI shows its folder picker there); the answer is used
/// only if it holds the game. Only created, never replaced. A folder without a host is left
/// alone and nobody is asked.
pub fn heal_game_dir_file(
    install_dir: &Path,
    ask: impl FnOnce() -> Option<PathBuf>,
) -> Result<GameDirHeal, InstallerError> {
    if crate::host::detect_host(install_dir).is_none() {
        return Ok(GameDirHeal::NotFound);
    }
    heal_with(
        install_dir,
        || discover_game_dir_in_system(install_dir),
        ask,
    )
}

/// [`heal_game_dir_file`] with the search passed in.
pub(crate) fn heal_with(
    install_dir: &Path,
    discover: impl FnOnce() -> Option<PathBuf>,
    ask: impl FnOnce() -> Option<PathBuf>,
) -> Result<GameDirHeal, InstallerError> {
    match inspect_game_dir_file(install_dir) {
        GameDirFile::Valid(_) => return Ok(GameDirHeal::AlreadySet),
        GameDirFile::Invalid => return Ok(GameDirHeal::Unusable),
        GameDirFile::Missing => {}
    }
    let Some(game_dir) = discover().or_else(|| ask().filter(|d| is_game_dir(d))) else {
        return Ok(GameDirHeal::NotFound);
    };
    crate::validate_target_dir(install_dir)?;
    Ok(if create_game_dir_file(install_dir, &game_dir)? {
        GameDirHeal::Written(game_dir)
    } else {
        GameDirHeal::AlreadySet
    })
}

/// Outcome of ensuring `<install_dir>\game-dir.txt` is playable before launch (F01).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GameDirLaunchCheck {
    /// `game-dir.txt` is already valid (or no host requiring it is present).
    Ready,
    /// `game-dir.txt` was missing and has been created.
    Healed(PathBuf),
    /// An unusable `game-dir.txt` was repaired after preserving the original file as a backup.
    Repaired {
        new_dir: PathBuf,
        previous_backup: PathBuf,
    },
    /// An existing `game-dir.txt` is invalid/unusable and was preserved because repair was declined.
    NeedsRepair {
        host_name: String,
        file_path: PathBuf,
        recorded_value: Option<String>,
    },
    /// `game-dir.txt` is missing and no valid game folder was discovered or chosen.
    Cancelled {
        host_name: String,
        file_path: PathBuf,
    },
}

/// Replaces an existing unusable `<install_dir>\game-dir.txt` with `new_game_dir`:
/// verifies `new_game_dir` holds the game, stages and verifies the replacement first, preserves
/// the previous file under a unique `game-dir.txt.before-repair-<unix>[-<n>]` backup, and
/// atomically renames the verified replacement into place. Returns the backup path.
pub fn repair_game_dir_file(
    install_dir: &Path,
    new_game_dir: &Path,
) -> Result<PathBuf, InstallerError> {
    if !is_game_dir(new_game_dir) {
        return Err(InstallerError::Manifest(format!(
            "'{}' does not contain {GAME_EXE_FILENAME}",
            new_game_dir.display()
        )));
    }
    crate::validate_target_dir(install_dir)?;
    let text = file_text(new_game_dir)?;
    let dest = install_dir.join(GAME_DIR_FILENAME);
    crate::ensure_outside_sp_data(install_dir, &dest)?;

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());

    // 1. Stage and verify the replacement before touching the original file.
    let stage = install_dir.join(format!(
        "{GAME_DIR_FILENAME}.repair-stage.{}.{stamp}",
        std::process::id()
    ));
    let _ = fs::remove_file(&stage);
    {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&stage)?;
        if let Err(err) = f.write_all(text.as_bytes()).and_then(|()| f.sync_all()) {
            drop(f);
            let _ = fs::remove_file(&stage);
            return Err(err.into());
        }
    }
    let verified = read_text(&stage)
        .and_then(|t| t.trim_start_matches('\u{FEFF}').lines().next().map(str::trim).map(PathBuf::from))
        .is_some_and(|d| is_game_dir(&d));
    if !verified {
        let _ = fs::remove_file(&stage);
        return Err(InstallerError::Manifest(
            "replacement game-dir.txt could not be verified after staging".to_owned(),
        ));
    }

    // 2. Preserve the original file under a unique backup name before replacing it.
    let orig_bytes = fs::read(&dest).inspect_err(|_| {
        let _ = fs::remove_file(&stage);
    })?;
    let mut backup_path = None;
    for n in 0..1000u32 {
        let name = if n == 0 {
            format!("{GAME_DIR_FILENAME}.before-repair-{stamp}")
        } else {
            format!("{GAME_DIR_FILENAME}.before-repair-{stamp}-{n}")
        };
        let cand = install_dir.join(name);
        crate::ensure_outside_sp_data(install_dir, &cand)?;
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&cand)
        {
            Ok(mut f) => {
                if let Err(err) = f.write_all(&orig_bytes).and_then(|()| f.sync_all()) {
                    drop(f);
                    let _ = fs::remove_file(&cand);
                    let _ = fs::remove_file(&stage);
                    return Err(err.into());
                }
                backup_path = Some(cand);
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                let _ = fs::remove_file(&stage);
                return Err(e.into());
            }
        }
    }
    let backup = match backup_path {
        Some(p) => p,
        None => {
            let _ = fs::remove_file(&stage);
            return Err(InstallerError::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "no free backup name to preserve existing game-dir.txt",
            )));
        }
    };

    // 3. Atomically swap the verified replacement into place.
    if let Err(err) = fs::rename(&stage, &dest) {
        let _ = fs::remove_file(&stage);
        return Err(err.into());
    }
    Ok(backup)
}

/// Explicitly sets `<install_dir>\game-dir.txt` to `new_game_dir` in response to a user choice.
/// Validates `new_game_dir` holds [`GAME_EXE_FILENAME`] and enforces SP-data isolation.
/// Creates the file when missing (`Ok(None)`), leaves an already-matching file untouched
/// (`Ok(None)`), or safely replaces an existing file after backing it up (`Ok(Some(backup))`) via
/// [`repair_game_dir_file`].
pub fn set_game_dir_file(
    install_dir: &Path,
    new_game_dir: &Path,
) -> Result<Option<PathBuf>, InstallerError> {
    if !is_game_dir(new_game_dir) {
        return Err(InstallerError::Manifest(format!(
            "'{}' does not contain {GAME_EXE_FILENAME}",
            new_game_dir.display()
        )));
    }
    crate::validate_target_dir(install_dir)?;
    let dest = install_dir.join(GAME_DIR_FILENAME);
    crate::ensure_outside_sp_data(install_dir, &dest)?;
    if matches!(inspect_game_dir_file(install_dir), GameDirFile::Valid(ref existing) if existing == new_game_dir)
    {
        return Ok(None);
    }
    if create_game_dir_file(install_dir, new_game_dir)? {
        return Ok(None);
    }
    repair_game_dir_file(install_dir, new_game_dir).map(Some)
}

/// Ensures `game-dir.txt` is playable before launch, surfacing an explicit repair flow when an
/// existing file is invalid/unusable instead of silently discarding `GameDirHeal::Unusable`.
pub fn resolve_game_dir_for_launch(
    install_dir: &Path,
    ask_missing: impl FnOnce() -> Option<PathBuf>,
    confirm_repair: impl FnOnce(&str, &Path, Option<&str>) -> Option<PathBuf>,
) -> Result<GameDirLaunchCheck, InstallerError> {
    resolve_with(
        install_dir,
        || discover_game_dir_in_system(install_dir),
        ask_missing,
        confirm_repair,
    )
}

/// [`resolve_game_dir_for_launch`] with the search passed in.
pub(crate) fn resolve_with(
    install_dir: &Path,
    discover: impl FnOnce() -> Option<PathBuf>,
    ask_missing: impl FnOnce() -> Option<PathBuf>,
    confirm_repair: impl FnOnce(&str, &Path, Option<&str>) -> Option<PathBuf>,
) -> Result<GameDirLaunchCheck, InstallerError> {
    let Some(host) = crate::host::detect_host(install_dir) else {
        return Ok(GameDirLaunchCheck::Ready);
    };
    let file_path = install_dir.join(GAME_DIR_FILENAME);
    match heal_with(install_dir, discover, ask_missing)? {
        GameDirHeal::AlreadySet => Ok(GameDirLaunchCheck::Ready),
        GameDirHeal::Written(dir) => Ok(GameDirLaunchCheck::Healed(dir)),
        GameDirHeal::NotFound => Ok(GameDirLaunchCheck::Cancelled {
            host_name: host.name,
            file_path,
        }),
        GameDirHeal::Unusable => {
            let recorded_value = read_text(&file_path)
                .and_then(|t| t.trim_start_matches('\u{FEFF}').lines().next().map(|l| l.trim().to_owned()))
                .filter(|s| !s.is_empty());
            match confirm_repair(&host.name, &file_path, recorded_value.as_deref()) {
                Some(new_dir) => {
                    let previous_backup = repair_game_dir_file(install_dir, &new_dir)?;
                    Ok(GameDirLaunchCheck::Repaired {
                        new_dir,
                        previous_backup,
                    })
                }
                None => Ok(GameDirLaunchCheck::NeedsRepair {
                    host_name: host.name,
                    file_path,
                    recorded_value,
                }),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("americasm_gd_{label}_{}_{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A folder that holds the game executable.
    fn game(root: &Path, name: &str) -> PathBuf {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(GAME_EXE_FILENAME), b"MZ").unwrap();
        dir
    }

    /// A folder without it.
    fn plain(root: &Path, name: &str) -> PathBuf {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// `launcher-config.json` as VODKA writes it.
    fn config(game_dir: &Path) -> String {
        let escaped = game_dir.to_string_lossy().replace('\\', "\\\\");
        format!(
            "{{\n \"paths\": {{\"gameDir\": \"{escaped}\", \"larpExe\": \"x\"}},\n \"language\": \"en\"\n}}"
        )
    }

    fn put_config(dir: &Path, game_dir: &Path) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(VODKA_CONFIG_FILENAME), config(game_dir)).unwrap();
    }

    fn env_of(pairs: &[(&str, &Path)]) -> Box<dyn Fn(&str) -> Option<OsString>> {
        let pairs: Vec<(String, OsString)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.as_os_str().to_owned()))
            .collect();
        Box::new(move |k| pairs.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()))
    }

    fn found(
        install: &Path,
        host_dir: Option<&Path>,
        prefix: Option<&str>,
        env: &dyn Fn(&str) -> Option<OsString>,
        app_data: Option<&Path>,
    ) -> Option<PathBuf> {
        discover_game_dir(&GameDirSources {
            install_dir: install,
            host_dir,
            env_prefix: prefix,
            env,
            app_data,
        })
    }

    #[test]
    fn a_folder_counts_only_when_it_holds_the_game_exe() {
        let root = temp_dir("exe");
        let install = plain(&root, "vodka");
        assert_eq!(found(&install, None, None, &env_of(&[]), None), None);
        // The env var and a relative path are refused when there is no game behind them.
        let bad = plain(&root, "bad");
        assert_eq!(
            found(
                &install,
                None,
                None,
                &env_of(&[("LARP_GAME_DIR", &bad)]),
                None
            ),
            None
        );
        let relative = |k: &str| (k == "LARP_GAME_DIR").then(|| OsString::from("game"));
        assert_eq!(found(&install, None, None, &relative, None), None);
    }

    #[test]
    fn a_valid_game_dir_txt_wins_and_a_bad_one_is_skipped() {
        let root = temp_dir("existing");
        let install = plain(&root, "larp");
        let (configured, other) = (game(&root, "configured"), game(&root, "other"));
        let env = env_of(&[("LARP_GAME_DIR", &other)]);
        fs::write(
            install.join(GAME_DIR_FILENAME),
            format!("\u{FEFF}{}\r\n", configured.display()),
        )
        .unwrap();
        assert_eq!(found(&install, None, None, &env, None), Some(configured));
        fs::write(install.join(GAME_DIR_FILENAME), "Z:\\gone\r\n").unwrap();
        assert_eq!(found(&install, None, None, &env, None), Some(other));
    }

    #[test]
    fn the_environment_is_the_last_source_and_the_host_prefix_counts() {
        let root = temp_dir("env");
        let install = plain(&root, "ocean");
        let (larp_game, own_game) = (game(&root, "larp"), game(&root, "own"));
        let own = env_of(&[("VICTORY_GAME_DIR", &own_game)]);
        assert_eq!(
            found(&install, None, Some("VICTORY"), &own, None),
            Some(own_game.clone())
        );
        assert_eq!(found(&install, None, Some("LARP"), &own, None), None);
        let both = env_of(&[
            ("LARP_GAME_DIR", &larp_game),
            ("VICTORY_GAME_DIR", &own_game),
        ]);
        assert_eq!(
            found(&install, None, Some("VICTORY"), &both, None),
            Some(larp_game)
        );
    }

    #[test]
    fn the_vodka_config_is_read_from_the_install_folder_the_host_folder_and_appdata() {
        let root = temp_dir("config");
        let (portable, in_bin, in_appdata, env_game) = (
            game(&root, "p"),
            game(&root, "b"),
            game(&root, "a"),
            game(&root, "e"),
        );
        let install = plain(&root, "vodka");
        let bin = plain(&install, "bin");
        let appdata = root.join("Roaming");
        put_config(&appdata.join(VODKA_APP_IDENTIFIER), &in_appdata);
        let none = env_of(&[]);
        assert_eq!(
            found(&install, Some(&bin), None, &none, Some(&appdata)),
            Some(in_appdata)
        );
        put_config(&bin, &in_bin);
        assert_eq!(
            found(&install, Some(&bin), None, &none, Some(&appdata)),
            Some(in_bin)
        );
        put_config(&install, &portable);
        assert_eq!(
            found(&install, Some(&bin), None, &none, Some(&appdata)),
            Some(portable.clone())
        );
        // The saved config is the player's current choice: the variable does not override it.
        let env = env_of(&[("LARP_GAME_DIR", &env_game)]);
        assert_eq!(
            found(&install, Some(&bin), None, &env, Some(&appdata)),
            Some(portable)
        );
        // Without any config the variable is used.
        let bare = plain(&root, "bare");
        assert_eq!(found(&bare, None, None, &env, None), Some(env_game));
    }

    #[test]
    fn escaped_vodka_folder_beats_a_stale_environment_path() {
        let root = temp_dir("escaped");
        let install = plain(&root, "vodka");
        let chosen = game(&root, "Café 🎮");
        let other = game(&root, "old");
        let json = config(&chosen).replace("é 🎮", r"\u00e9 \uD83C\uDFAE");
        fs::write(install.join(VODKA_CONFIG_FILENAME), json).unwrap();
        let env = env_of(&[("LARP_GAME_DIR", &other)]);
        assert_eq!(found(&install, None, None, &env, None), Some(chosen));
        for invalid in [r"\uD83C", r"\uDFAE", r"\uD83C\u0041", r"\u00xz"] {
            let bad = config(&other).replace("old", invalid);
            assert_eq!(parse_vodka_game_dir(&bad), None);
        }
    }

    #[test]
    fn a_missing_garbage_or_huge_config_is_ignored() {
        let root = temp_dir("garbage");
        let install = plain(&root, "vodka");
        let none = env_of(&[]);
        assert_eq!(
            found(&install, Some(&install), None, &none, Some(&root)),
            None
        );
        let cfg = install.join(VODKA_CONFIG_FILENAME);
        for text in ["", "{", "[1]", "not json", "{\"paths\": {\"gameDir\": 7}}"] {
            fs::write(&cfg, text).unwrap();
            assert_eq!(found(&install, None, None, &none, None), None, "{text}");
        }
        let mut big = config(&game(&root, "gta"));
        big.push_str(&" ".repeat(MAX_TEXT_BYTES as usize));
        fs::write(&cfg, big).unwrap();
        assert_eq!(found(&install, None, None, &none, None), None);
    }

    #[test]
    fn the_parser_reads_only_paths_game_dir() {
        let p = |s: &str| parse_vodka_game_dir(s);
        assert_eq!(
            p(r#"{"paths":{"gameDir":"C:\\Games\\GTA VI"}}"#),
            Some(PathBuf::from(r"C:\Games\GTA VI"))
        );
        let busy = r##"{"gameDir":"wrong","theme":{"list":[1,2.5e3,true,null,"a\"b",{"gameDir":"no"}]},
            "paths":{"larpExe":"x","nested":{"gameDir":"no"},"gameDir" : "D:\\Game"},"language":"en"}"##;
        assert_eq!(p(busy), Some(PathBuf::from(r"D:\Game")));
        // An escape this code does not decode, in a value it does not need.
        let accent = r#"{"theme":{"x":"caf\u00e9\b"},"paths":{"gameDir":"D:\\G"}}"#;
        assert_eq!(p(accent), Some(PathBuf::from(r"D:\G")));
        // The saved path itself may carry any JSON escape: `\uXXXX` (with surrogate pairs), `\/`,
        // `\b`, `\f`. It must still be read, not treated as missing.
        assert_eq!(
            p(r#"{"paths":{"gameDir":"D:\\Jogos\\Caf\u00e9 \ud83c\udfae\/GTA"}}"#),
            Some(PathBuf::from("D:\\Jogos\\Caf\u{e9} \u{1f3ae}/GTA"))
        );
        assert_eq!(
            p(r#"{"paths":{"gameDir":"D:\\a\u0042"}}"#),
            Some(PathBuf::from(r"D:\aB"))
        );
        // Broken escapes in the saved path give nothing rather than a wrong folder.
        assert_eq!(p(r#"{"paths":{"gameDir":"D:\\x\ud83c"}}"#), None);
        assert_eq!(p(r#"{"paths":{"gameDir":"D:\\x\u00zz"}}"#), None);
        assert_eq!(p(r#"{"paths":{"gameDir":"D:\\x\q"}}"#), None);
        assert_eq!(p(r#"{"launch":{"gameDir":"E:\\No"}}"#), None);
        assert_eq!(p(r#"{"paths":{"x":"gameDir"}}"#), None);
        assert_eq!(p(r#"{"paths":{"gameDir":""}}"#), None);
        let deep = format!("{}1{}", "[".repeat(5000), "]".repeat(5000));
        assert_eq!(p(&deep), None);
    }

    #[test]
    fn healing_creates_the_file_and_never_changes_one_that_exists() {
        let root = temp_dir("heal");
        let install = plain(&root, "vodka");
        let (g, other) = (game(&root, "gta"), game(&root, "other"));
        let file = install.join(GAME_DIR_FILENAME);

        let out = heal_with(&install, || Some(g.clone()), || panic!("must not ask")).unwrap();
        assert_eq!(out, GameDirHeal::Written(g.clone()));
        assert_eq!(inspect_game_dir_file(&install), GameDirFile::Valid(g));
        let names: Vec<_> = fs::read_dir(&install)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            names,
            [OsString::from(GAME_DIR_FILENAME)],
            "no staging file is left"
        );

        let original = fs::read_to_string(&file).unwrap();
        let out = heal_with(&install, || Some(other.clone()), || panic!("must not ask")).unwrap();
        assert_eq!(out, GameDirHeal::AlreadySet);
        fs::write(&file, "Z:\\unplugged\\GTA\r\n").unwrap();
        let out = heal_with(&install, || Some(other.clone()), || panic!("must not ask")).unwrap();
        assert_eq!(out, GameDirHeal::Unusable);
        assert_eq!(fs::read_to_string(&file).unwrap(), "Z:\\unplugged\\GTA\r\n");
        assert_ne!(original, "Z:\\unplugged\\GTA\r\n");
    }

    #[test]
    fn healing_asks_when_nothing_is_found_and_checks_the_answer() {
        let root = temp_dir("ask");
        let install = plain(&root, "vodka");
        let (g, bad) = (game(&root, "gta"), plain(&root, "bad"));
        assert_eq!(
            heal_with(&install, || None, || None).unwrap(),
            GameDirHeal::NotFound
        );
        assert_eq!(
            heal_with(&install, || None, || Some(bad.clone())).unwrap(),
            GameDirHeal::NotFound
        );
        assert_eq!(inspect_game_dir_file(&install), GameDirFile::Missing);
        assert_eq!(
            heal_with(&install, || None, || Some(g.clone())).unwrap(),
            GameDirHeal::Written(g)
        );
    }

    #[test]
    fn healing_refuses_an_install_folder_inside_the_game() {
        let root = temp_dir("inside");
        let g = game(&root, "gta");
        let inside = plain(&g, "vodka");
        assert!(heal_with(&inside, || Some(g.clone()), || None).is_err());
        assert!(!inside.join(GAME_DIR_FILENAME).exists());
    }

    #[test]
    fn the_file_is_only_ever_created() {
        let root = temp_dir("create");
        let install = plain(&root, "vodka");
        let (g, other, bad) = (
            game(&root, "gta"),
            game(&root, "other"),
            plain(&root, "bad"),
        );
        // A folder without the game is not recorded.
        assert!(!create_game_dir_file(&install, &bad).unwrap());
        assert!(create_game_dir_file(&install, &g).unwrap());
        // A file that is there now (say a configure.cmd that just ran) is never replaced.
        let file = install.join(GAME_DIR_FILENAME);
        let before = fs::read_to_string(&file).unwrap();
        assert!(!create_game_dir_file(&install, &other).unwrap());
        assert_eq!(fs::read_to_string(&file).unwrap(), before);
        let names: Vec<_> = fs::read_dir(&install)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            names,
            [OsString::from(GAME_DIR_FILENAME)],
            "no staging file is left"
        );
    }

    #[test]
    fn recorded_paths_are_windows_paths() {
        assert_eq!(
            windows_path_text("D:/Games/GTA").as_deref(),
            Some(r"D:\Games\GTA")
        );
        assert_eq!(
            windows_path_text(r"D:\Games\GTA").as_deref(),
            Some(r"D:\Games\GTA")
        );
        assert_eq!(windows_path_text(r"\\?\D:\Games"), None);
    }

    #[test]
    fn a_folder_without_a_host_is_left_alone_and_nobody_is_asked() {
        let root = temp_dir("nohost");
        let install = plain(&root, "empty");
        let out = heal_game_dir_file(&install, || panic!("must not ask")).unwrap();
        assert_eq!(out, GameDirHeal::NotFound);
        assert!(!install.join(GAME_DIR_FILENAME).exists());
    }

    #[test]
    fn parse_vodka_field_handles_scalars_nested_objects_bom_and_malformed_utf8_escapes() {
        let json = "\u{feff}{\"launch\":{\"nested\":{\"resolution\":\"720p\"},\"resolution\":\"2560x1440\",\"ultrawide\":true,\"nullVal\":null,\"arr\":[1,2]}}";
        assert_eq!(
            parse_vodka_field(json, "launch", "resolution").as_deref(),
            Some("2560x1440")
        );
        assert_eq!(
            parse_vodka_field(json, "launch", "ultrawide").as_deref(),
            Some("true")
        );
        assert_eq!(
            parse_vodka_field(json, "launch", "nullVal").as_deref(),
            Some("null")
        );
        assert_eq!(parse_vodka_field(json, "launch", "nested"), None);
        assert_eq!(parse_vodka_field(json, "launch", "arr"), None);
        // Malformed backslash before a multi-byte UTF-8 character must return None, never panic.
        assert_eq!(
            parse_vodka_field("{\"launch\":{\"\\é\":\"x\",\"resolution\":\"1080p\"}}", "launch", "resolution"),
            None
        );
    }

    #[test]
    fn f01_unusable_or_quoted_game_dir_offers_repair_and_preserves_original_until_verified() {
        let root = temp_dir("f01_unusable");
        let install = plain(&root, "vodka_install");
        fs::create_dir_all(install.join("bin")).unwrap();
        fs::write(install.join("bin").join("vodka.exe"), b"MZ").unwrap();
        let valid_game = game(&root, "SaintsGame");
        let not_a_game = plain(&root, "not_a_game");

        // Quoted or broken existing game-dir.txt is Unusable.
        let file_path = install.join(GAME_DIR_FILENAME);
        let original_bytes = format!("\"{}\"\r\n", valid_game.display()).into_bytes();
        fs::write(&file_path, &original_bytes).unwrap();

        // 1. Declining repair MUST return NeedsRepair naming host + path, never Ready, and keep original bytes.
        let declined = resolve_game_dir_for_launch(
            &install,
            || panic!("must not use missing-file picker for existing unusable file"),
            |_host, _path, _recorded| None,
        )
        .unwrap();
        assert!(
            matches!(
                declined,
                GameDirLaunchCheck::NeedsRepair { ref host_name, ref file_path, .. }
                if host_name.eq_ignore_ascii_case("vodka") && file_path.ends_with(GAME_DIR_FILENAME)
            ),
            "declined repair of unusable game-dir.txt must return NeedsRepair, not Ready; got {declined:?}"
        );
        assert_eq!(fs::read(&file_path).unwrap(), original_bytes);

        // 2. Providing an invalid replacement folder MUST fail and keep original file untouched.
        let bad_replace = resolve_game_dir_for_launch(
            &install,
            || None,
            |_host, _path, _recorded| Some(not_a_game.clone()),
        );
        assert!(bad_replace.is_err(), "invalid replacement folder must be rejected");
        assert_eq!(fs::read(&file_path).unwrap(), original_bytes);

        // 3. Providing a valid replacement folder preserves original in backup and writes verified replacement.
        let repaired = resolve_game_dir_for_launch(
            &install,
            || None,
            |_host, _path, _recorded| Some(valid_game.clone()),
        )
        .unwrap();
        match repaired {
            GameDirLaunchCheck::Repaired {
                new_dir,
                previous_backup,
            } => {
                assert_eq!(new_dir, valid_game);
                assert_eq!(fs::read(&previous_backup).unwrap(), original_bytes);
                assert_eq!(inspect_game_dir_file(&install), GameDirFile::Valid(valid_game));
            }
            other => panic!("expected Repaired, got {other:?}"),
        }

        // 4. Missing file when user cancels folder picker MUST return Cancelled, not Ready.
        fs::remove_file(&file_path).unwrap();
        // The search is stubbed out so a game folder installed on this machine is not found.
        let cancelled = resolve_with(&install, || None, || None, |_, _, _| None).unwrap();
        assert!(
            matches!(cancelled, GameDirLaunchCheck::Cancelled { .. }),
            "cancelled missing-file prompt must return Cancelled, not Ready; got {cancelled:?}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn set_game_dir_file_creates_updates_with_backup_and_rejects_invalid() {
        let root = std::env::temp_dir().join(format!(
            "americasm-set-game-dir-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let install = root.join("vodka");
        let game_a = root.join("game-a");
        let game_b = root.join("game-b");
        let invalid = root.join("not-a-game");
        fs::create_dir_all(&install).unwrap();
        fs::create_dir_all(&game_a).unwrap();
        fs::create_dir_all(&game_b).unwrap();
        fs::create_dir_all(&invalid).unwrap();
        fs::write(game_a.join(GAME_EXE_FILENAME), b"mz").unwrap();
        fs::write(game_b.join(GAME_EXE_FILENAME), b"mz").unwrap();

        // Missing game_scarlett_master.exe is rejected without creating game-dir.txt.
        assert!(set_game_dir_file(&install, &invalid).is_err());
        assert_eq!(inspect_game_dir_file(&install), GameDirFile::Missing);

        // First valid selection creates game-dir.txt cleanly (no backup needed).
        assert_eq!(set_game_dir_file(&install, &game_a).unwrap(), None);
        assert_eq!(
            inspect_game_dir_file(&install),
            GameDirFile::Valid(game_a.clone())
        );

        // Selecting the same valid folder again is a no-op (no spurious backup).
        assert_eq!(set_game_dir_file(&install, &game_a).unwrap(), None);

        // Switching to a second valid folder backs up the previous file and swaps cleanly.
        let backup = set_game_dir_file(&install, &game_b)
            .unwrap()
            .expect("replacing existing game-dir.txt must preserve a backup");
        assert!(backup.is_file());
        assert_eq!(
            inspect_game_dir_file(&install),
            GameDirFile::Valid(game_b.clone())
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn issue60_single_folder_host_layout_discovers_install_dir_and_preserves_guards() {
        let root = temp_dir("issue60_single_folder");

        // 1. OceanDrive single-folder host layout: victory.exe beside game_scarlett_master.exe + data\.
        let ocean = game(&root, "OceanDrive");
        fs::write(ocean.join("victory.exe"), b"MZ").unwrap();
        fs::create_dir_all(ocean.join("data")).unwrap();
        fs::write(ocean.join("data").join("save.dat"), b"sp-save").unwrap();
        fs::create_dir_all(ocean.join("data").join("sub")).unwrap();
        fs::create_dir_all(ocean.join("nested")).unwrap();

        assert!(crate::validate_target_dir(&ocean).is_ok());
        assert_eq!(discover_game_dir_in_system(&ocean), Some(ocean.clone()));
        assert_eq!(
            heal_game_dir_file(&ocean, || panic!("must auto-discover single-folder game dir"))
                .unwrap(),
            GameDirHeal::Written(ocean.clone())
        );
        assert_eq!(
            inspect_game_dir_file(&ocean),
            GameDirFile::Valid(ocean.clone())
        );
        assert_eq!(fs::read(ocean.join("data").join("save.dat")).unwrap(), b"sp-save");

        // 2. SP data\, nested subfolders inside data\, and nested subfolders inside a game dir are STILL refused.
        assert!(crate::validate_target_dir(&ocean.join("data")).is_err());
        assert!(crate::validate_target_dir(&ocean.join("data").join("sub")).is_err());
        assert!(crate::validate_target_dir(&ocean.join("nested")).is_err());

        // 3. Plain game directory without any host runtime is STILL refused.
        let plain_game = game(&root, "PlainGame");
        assert!(crate::validate_target_dir(&plain_game).is_err());
        assert_eq!(discover_game_dir_in_system(&plain_game), None);

        // 4. Leonardo\game is unconditionally refused even if a host exe is present.
        let leonardo = root.join("Leonardo").join("game");
        fs::create_dir_all(&leonardo).unwrap();
        fs::write(leonardo.join(GAME_EXE_FILENAME), b"MZ").unwrap();
        fs::write(leonardo.join("victory.exe"), b"MZ").unwrap();
        assert!(crate::validate_target_dir(&leonardo).is_err());

        let _ = fs::remove_dir_all(&root);
    }
}
