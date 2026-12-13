//! Back up and restore the player ID (`identity.key`).
//!
//! Servers save characters, money and cars under the player's Ed25519 key, never the name. The
//! key file is the only way back into a character: a new PC or a Windows reinstall without it
//! starts from nothing. Setup copies it to a file the player keeps, and puts such a file back.

#![forbid(unsafe_code)]

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use americasm_proto::PlayerIdentity;

use crate::{
    AppDataLayout, DATA_MP_SUBDIR, IDENTITY_KEY_FILENAME, InstallerError,
    is_symlink_or_reparse_point,
};

static BACKUP_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// What a restore did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayerIdRestore {
    /// The player ID now in use (`cta:...`).
    pub id: String,
    /// Where the replaced key was kept, when there was a different one.
    pub previous_saved_to: Option<PathBuf>,
}

fn invalid(msg: &str) -> InstallerError {
    InstallerError::Io(io::Error::new(io::ErrorKind::InvalidData, msg.to_owned()))
}

/// Where this PC keeps the player ID for the game in `target_dir`: the AppData profile, or
/// `<target>\data-mp\` in portable mode.
pub fn player_id_key_path(target_dir: Option<&Path>) -> Option<PathBuf> {
    match target_dir {
        Some(target) => Some(
            crate::resolve_active_appdata_for_target(target, true)
                .map(|l| l.identity_key_path())
                .unwrap_or_else(|| target.join(DATA_MP_SUBDIR).join(IDENTITY_KEY_FILENAME)),
        ),
        None => AppDataLayout::resolve().map(|l| l.identity_key_path()),
    }
}

/// File name of a backup: `AmericasM-PlayerID-<first 8 hex digits of the ID>.key`.
pub fn player_id_backup_name(id: &str) -> String {
    let short: String = id
        .trim_start_matches("cta:")
        .chars()
        .filter(char::is_ascii_hexdigit)
        .take(8)
        .collect();
    format!("AmericasM-PlayerID-{short}.key")
}

/// The player ID (`cta:...`) held in `key_path`, if the file is a valid key.
pub fn read_player_id(key_path: &Path) -> Option<String> {
    PlayerIdentity::load(key_path)
        .ok()
        .map(|i| i.id().as_str().to_owned())
}

/// Candidate backup filename (`n == 0` is the canonical `AmericasM-PlayerID-<short>.key`,
/// `n >= 1` appends `-<n>` before `.key`).
fn player_id_backup_candidate_name(id: &str, n: u32) -> String {
    let base = player_id_backup_name(id);
    if n == 0 {
        return base;
    }
    let stem = base.strip_suffix(".key").unwrap_or(&base);
    format!("{stem}-{n}.key")
}

fn is_verified_identical_backup(path: &Path, expected_id: &str, expected_bytes: &[u8]) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if is_symlink_or_reparse_point(&meta) || !meta.is_file() {
        return false;
    }
    read_key_bytes(path).ok().as_deref() == Some(expected_bytes)
        && read_player_id(path).as_deref() == Some(expected_id)
}

/// Copies the player's key into `out_dir` via a private temporary file, verifies the staged copy
/// before publishing to an unused path, and treats an already-present verified identical backup
/// as success. Never overwrites or deletes unrelated existing files.
pub fn backup_player_id(key_path: &Path, out_dir: &Path) -> Result<PathBuf, InstallerError> {
    backup_player_id_with_verify(key_path, out_dir, |staged, id, expected_bytes| {
        read_player_id(staged).as_deref() == Some(id)
            && read_key_bytes(staged).ok().as_deref() == Some(expected_bytes)
    })
}

fn backup_player_id_with_verify(
    key_path: &Path,
    out_dir: &Path,
    verify: impl Fn(&Path, &str, &[u8]) -> bool,
) -> Result<PathBuf, InstallerError> {
    if !key_path.is_file() {
        return Err(invalid(
            "There is no player ID on this PC yet: join a server once first.",
        ));
    }
    let id = read_player_id(key_path)
        .ok_or_else(|| invalid("The player ID file on this PC is damaged."))?;
    let key_bytes = read_key_bytes(key_path)?;
    if !out_dir.is_dir() {
        return Err(InstallerError::InvalidTargetDir(out_dir.to_path_buf()));
    }

    // 1. If a verified identical backup already exists under one of our names, treat it as
    //    success without touching or rewriting it.
    for n in 0..1000u32 {
        let cand = out_dir.join(player_id_backup_candidate_name(&id, n));
        crate::guard_installer_safe_output_path(&cand)?;
        match fs::symlink_metadata(&cand) {
            Ok(_) => {
                if is_verified_identical_backup(&cand, &id, &key_bytes) {
                    return Ok(cand);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(_) => continue,
        }
    }

    // 2. Write to a private temporary file in `out_dir`, flush, and verify BEFORE publishing.
    let base_name = player_id_backup_name(&id);
    let stem = base_name.strip_suffix(".key").unwrap_or(&base_name);
    let mut staged_path = None;
    for _ in 0..1000u32 {
        let seq = BACKUP_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let cand = out_dir.join(format!("{stem}.tmp.{}.{seq}", std::process::id()));
        crate::guard_installer_safe_output_path(&cand)?;
        match OpenOptions::new().write(true).create_new(true).open(&cand) {
            Ok(mut f) => {
                if let Err(err) = f.write_all(&key_bytes).and_then(|()| f.sync_all()) {
                    drop(f);
                    let _ = fs::remove_file(&cand);
                    return Err(err.into());
                }
                staged_path = Some(cand);
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    let tmp = staged_path.ok_or_else(|| {
        InstallerError::Io(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "no free temporary file name for the player ID backup",
        ))
    })?;

    if !verify(&tmp, &id, &key_bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(invalid("The backup could not be checked after writing it."));
    }

    // 3. Atomically publish to the first unused path via hard link (never clobbers existing files),
    //    falling back to `create_new` on filesystems without hard-link support.
    for n in 0..1000u32 {
        let cand = out_dir.join(player_id_backup_candidate_name(&id, n));
        crate::guard_installer_safe_output_path(&cand)?;
        match fs::hard_link(&tmp, &cand) {
            Ok(()) => {
                let _ = fs::remove_file(&tmp);
                return Ok(cand);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if is_verified_identical_backup(&cand, &id, &key_bytes) {
                    let _ = fs::remove_file(&tmp);
                    return Ok(cand);
                }
                continue;
            }
            Err(_) => {
                match OpenOptions::new().write(true).create_new(true).open(&cand) {
                    Ok(mut f) => {
                        let write_ok = f.write_all(&key_bytes).and_then(|()| f.sync_all());
                        drop(f);
                        if let Err(err) = write_ok {
                            let _ = fs::remove_file(&cand);
                            let _ = fs::remove_file(&tmp);
                            return Err(err.into());
                        }
                        if !verify(&cand, &id, &key_bytes) {
                            let _ = fs::remove_file(&cand);
                            let _ = fs::remove_file(&tmp);
                            return Err(invalid(
                                "The backup could not be checked after writing it.",
                            ));
                        }
                        let _ = fs::remove_file(&tmp);
                        return Ok(cand);
                    }
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        if is_verified_identical_backup(&cand, &id, &key_bytes) {
                            let _ = fs::remove_file(&tmp);
                            return Ok(cand);
                        }
                        continue;
                    }
                    Err(e) => {
                        let _ = fs::remove_file(&tmp);
                        return Err(e.into());
                    }
                }
            }
        }
    }

    let _ = fs::remove_file(&tmp);
    Err(InstallerError::Io(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free file name for the player ID backup",
    )))
}

/// Largest key file read (a key is a few hundred bytes).
const MAX_KEY_FILE_BYTES: u64 = 64 * 1024;

fn read_key_bytes(path: &Path) -> Result<Vec<u8>, InstallerError> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_KEY_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_KEY_FILE_BYTES {
        return Err(invalid("The player ID file is too large."));
    }
    Ok(bytes)
}

/// Creates a new file in the folder of `key_path` whose name starts with `prefix`, never
/// replacing an existing file (exclusive creation; a taken name gets a `-<n>` suffix), and
/// writes `bytes` to it.
fn write_unique_beside(key_path: &Path, prefix: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    for n in 0..1000u32 {
        let name = if n == 0 {
            prefix.to_owned()
        } else {
            format!("{prefix}-{n}")
        };
        let path = key_path.with_file_name(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                let res = f.write_all(bytes).and_then(|()| f.sync_all());
                if let Err(err) = res {
                    drop(f);
                    let _ = fs::remove_file(&path);
                    return Err(err);
                }
                return Ok(path);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free file name for the player ID copy",
    ))
}

/// Makes the key in `src` this PC's player ID. A different key already here is kept beside it
/// as `identity.key.before-restore-<unix seconds>[-<n>]` (a new file every time, never deleted
/// or overwritten). The new key is written and checked beside the live one first, then put in
/// place with one rename; if the result cannot be checked, the previous key is put back.
pub fn restore_player_id(key_path: &Path, src: &Path) -> Result<PlayerIdRestore, InstallerError> {
    let id = read_player_id(src)
        .ok_or_else(|| invalid("That file is not an AmericasM player ID backup."))?;
    let new_bytes = read_key_bytes(src)?;
    crate::guard_installer_mp_write_path(key_path)?;
    if let Some(parent) = key_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());

    // 1. Stage the new key in the destination folder and check it there.
    let stage = write_unique_beside(
        key_path,
        &format!(
            "{IDENTITY_KEY_FILENAME}.restore-stage-{}-{stamp}",
            std::process::id()
        ),
        &new_bytes,
    )?;
    if read_player_id(&stage).as_deref() != Some(id.as_str()) {
        let _ = fs::remove_file(&stage);
        return Err(invalid(
            "The player ID could not be checked before restoring it.",
        ));
    }

    // 2. Keep the key in use under a name no other restore can take.
    let mut previous_saved_to = None;
    let mut previous_bytes = None;
    if key_path.is_file() {
        if read_player_id(key_path).as_deref() == Some(id.as_str()) {
            let _ = fs::remove_file(&stage);
            return Ok(PlayerIdRestore {
                id,
                previous_saved_to: None,
            });
        }
        let old = match read_key_bytes(key_path) {
            Ok(b) => b,
            Err(e) => {
                let _ = fs::remove_file(&stage);
                return Err(e);
            }
        };
        let keep = match write_unique_beside(
            key_path,
            &format!("{IDENTITY_KEY_FILENAME}.before-restore-{stamp}"),
            &old,
        ) {
            Ok(p) => p,
            Err(e) => {
                let _ = fs::remove_file(&stage);
                return Err(e.into());
            }
        };
        if read_key_bytes(&keep).ok().as_deref() != Some(old.as_slice()) {
            let _ = fs::remove_file(&stage);
            return Err(invalid("The current player ID could not be kept safely."));
        }
        previous_saved_to = Some(keep);
        previous_bytes = Some(old);
    }

    // 3. One rename puts the checked key in place.
    if let Err(err) = fs::rename(&stage, key_path) {
        let _ = fs::remove_file(&stage);
        return Err(err.into());
    }
    if read_player_id(key_path).as_deref() != Some(id.as_str()) {
        // Put the previous key back the same way.
        if let Some(old) = previous_bytes {
            let back = write_unique_beside(
                key_path,
                &format!(
                    "{IDENTITY_KEY_FILENAME}.restore-back-{}-{stamp}",
                    std::process::id()
                ),
                &old,
            )
            .and_then(|p| {
                fs::rename(&p, key_path).inspect_err(|_| {
                    let _ = fs::remove_file(&p);
                })
            });
            if back.is_err() {
                return Err(invalid(
                    "The player ID could not be checked after restoring it, and the previous one could not be put back: it is kept beside it as identity.key.before-restore-*.",
                ));
            }
        }
        return Err(invalid(
            "The player ID could not be checked after restoring it; the previous one was put back.",
        ));
    }
    Ok(PlayerIdRestore {
        id,
        previous_saved_to,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "americasm_player_id_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn layout_at(root: &Path) -> AppDataLayout {
        AppDataLayout::from_root(root.to_path_buf())
    }

    #[test]
    fn a_backup_restores_the_same_player_on_another_pc() {
        let pc1 = temp_root("pc1");
        let pc2 = temp_root("pc2");
        let desk = temp_root("desk");
        let k1 = layout_at(&pc1).identity_key_path();
        let k2 = layout_at(&pc2).identity_key_path();

        // No key yet: nothing to back up.
        assert!(backup_player_id(&k1, &desk).is_err());

        let me = PlayerIdentity::load_or_generate(&k1).unwrap();
        let my_id = me.id().as_str().to_owned();
        let file = backup_player_id(&k1, &desk).unwrap();
        assert_eq!(
            file.file_name().unwrap().to_string_lossy(),
            player_id_backup_name(&my_id)
        );
        assert!(player_id_backup_name(&my_id).starts_with("AmericasM-PlayerID-"));

        // The second PC already made its own key: it is kept, then replaced by the backup.
        let other = PlayerIdentity::load_or_generate(&k2).unwrap();
        let done = restore_player_id(&k2, &file).unwrap();
        assert_eq!(done.id, my_id);
        assert_eq!(read_player_id(&k2).unwrap(), my_id);
        let kept = done.previous_saved_to.expect("old key kept");
        assert_eq!(read_player_id(&kept).unwrap(), other.id().as_str());

        // Restoring the same key again changes nothing.
        let again = restore_player_id(&k2, &file).unwrap();
        assert_eq!(again.previous_saved_to, None);

        // A file that is not a key is refused and leaves the key alone.
        let junk = desk.join("junk.key");
        fs::write(&junk, b"not a key").unwrap();
        assert!(restore_player_id(&k2, &junk).is_err());
        assert_eq!(read_player_id(&k2).unwrap(), my_id);

        for d in [pc1, pc2, desk] {
            let _ = fs::remove_dir_all(d);
        }
    }

    /// R30: restores in the same second each keep their own copy of the replaced key, and a
    /// file already holding a backup name is never overwritten.
    #[test]
    fn restore_never_overwrites_an_earlier_backup() {
        let pc = temp_root("unique_backup");
        let desk = temp_root("unique_desk");
        let key = layout_at(&pc).identity_key_path();
        let first = PlayerIdentity::load_or_generate(&key).unwrap();
        let first_id = first.id().as_str().to_owned();

        let other_dir = temp_root("unique_other");
        let other_key = other_dir.join(IDENTITY_KEY_FILENAME);
        let other = PlayerIdentity::load_or_generate(&other_key).unwrap();
        let other_id = other.id().as_str().to_owned();
        let other_backup = backup_player_id(&other_key, &desk).unwrap();
        let first_backup = backup_player_id(&key, &other_dir).unwrap();

        // Names a second-resolution scheme would pick in the next seconds already hold data.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let mut sentinels = Vec::new();
        for s in now..now + 3 {
            let p = key.with_file_name(format!("{IDENTITY_KEY_FILENAME}.before-restore-{s}"));
            fs::write(&p, b"earlier backup").unwrap();
            sentinels.push(p);
        }

        let a = restore_player_id(&key, &other_backup).unwrap();
        let b = restore_player_id(&key, &first_backup).unwrap();
        let kept_a = a.previous_saved_to.unwrap();
        let kept_b = b.previous_saved_to.unwrap();
        assert_ne!(kept_a, kept_b);
        assert_eq!(read_player_id(&kept_a).unwrap(), first_id);
        assert_eq!(read_player_id(&kept_b).unwrap(), other_id);
        assert_eq!(read_player_id(&key).unwrap(), first_id);
        for p in &sentinels {
            assert_eq!(fs::read(p).unwrap(), b"earlier backup", "{}", p.display());
        }
        // No staging file is left behind.
        let leftovers: Vec<_> = fs::read_dir(key.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("restore-stage"))
            .collect();
        assert!(leftovers.is_empty());

        for d in [pc, desk, other_dir] {
            let _ = fs::remove_dir_all(d);
        }
    }

    #[test]
    fn f08_backup_preserves_unrelated_file_publishes_unused_path_and_reuses_identical_backup() {
        let pc1 = temp_root("f08_pc1");
        let pc2 = temp_root("f08_pc2");
        let desk = temp_root("f08_desk");
        let k1 = layout_at(&pc1).identity_key_path();
        let k2 = layout_at(&pc2).identity_key_path();

        let me = PlayerIdentity::load_or_generate(&k1).unwrap();
        let my_id = me.id().as_str().to_owned();

        // Precreate an unrelated file at the default proposed backup path.
        let proposed = desk.join(player_id_backup_name(&my_id));
        let unrelated_bytes = b"UNRELATED-USER-FILE-DO-NOT-OVERWRITE-OR-DELETE";
        fs::write(&proposed, unrelated_bytes).unwrap();

        // First backup MUST leave unrelated file completely untouched and write to an unused path.
        let first_out = backup_player_id(&k1, &desk).unwrap();
        assert_ne!(
            first_out, proposed,
            "backup must pick an unused path rather than overwriting unrelated file"
        );
        assert_eq!(
            fs::read(&proposed).unwrap(),
            unrelated_bytes,
            "unrelated pre-existing file MUST retain its exact original bytes"
        );
        assert_eq!(read_player_id(&first_out).as_deref(), Some(my_id.as_str()));

        // Running backup a second time treats the verified identical backup as success without
        // creating another duplicate or touching the unrelated file.
        let second_out = backup_player_id(&k1, &desk).unwrap();
        assert_eq!(
            second_out, first_out,
            "verified identical backup should be reused idempotently"
        );
        assert_eq!(fs::read(&proposed).unwrap(), unrelated_bytes);

        // No temporary backup files left behind.
        let temps: Vec<_> = fs::read_dir(&desk)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(temps.is_empty(), "leftover temp files: {temps:?}");

        // Restore on a fresh profile reproduces the exact player identity.
        let restored = restore_player_id(&k2, &first_out).unwrap();
        assert_eq!(restored.id, my_id);
        assert_eq!(read_player_id(&k2).as_deref(), Some(my_id.as_str()));

        for d in [pc1, pc2, desk] {
            let _ = fs::remove_dir_all(d);
        }
    }

    #[test]
    fn f08_failed_verify_deletes_only_temp_and_leaves_unrelated_existing_file_intact() {
        let pc = temp_root("f08_fail_pc");
        let desk = temp_root("f08_fail_desk");
        let key = layout_at(&pc).identity_key_path();
        let me = PlayerIdentity::load_or_generate(&key).unwrap();
        let my_id = me.id().as_str().to_owned();

        let proposed = desk.join(player_id_backup_name(&my_id));
        let unrelated = b"KEEP-MY-EXISTING-FILE-BYTES";
        fs::write(&proposed, unrelated).unwrap();

        let err = backup_player_id_with_verify(&key, &desk, |_, _, _| false)
            .expect_err("simulated verify failure must return error");
        assert!(err.to_string().contains("could not be checked"));
        assert_eq!(
            fs::read(&proposed).unwrap(),
            unrelated,
            "failed verification MUST NEVER delete or alter unrelated existing file"
        );
        let temps: Vec<_> = fs::read_dir(&desk)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(temps.is_empty(), "temp file must be removed on verify failure");

        for d in [pc, desk] {
            let _ = fs::remove_dir_all(d);
        }
    }
}
