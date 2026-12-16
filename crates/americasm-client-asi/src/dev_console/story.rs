//! `storymode`: leave multiplayer for the game's story mode. Multiplayer is chosen when the game
//! starts (see [`crate::isolation`]), so the way back is a restart with multiplayer switched off:
//! a hidden helper waits for this process to end and starts the game again with
//! `AMERICASM_MP=0`, which wins over the `americasm-mp.enabled` marker file.

use std::path::Path;

/// Quotes `s` for a single-quoted PowerShell string.
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The PowerShell script that waits for `pid` and starts `exe` with `args` in `cwd`.
pub fn relaunch_script(pid: u32, exe: &Path, args: &[String], cwd: &Path) -> String {
    let mut script = format!(
        "Wait-Process -Id {pid} -ErrorAction SilentlyContinue; Start-Process -FilePath {} -WorkingDirectory {}",
        ps_quote(&exe.to_string_lossy()),
        ps_quote(&cwd.to_string_lossy()),
    );
    if !args.is_empty() {
        let list: Vec<String> = args
            .iter()
            .map(|a| {
                // Start-Process joins the list with spaces: keep arguments with spaces whole.
                if a.contains(' ') && !a.starts_with('"') {
                    ps_quote(&format!("\"{a}\""))
                } else {
                    ps_quote(a)
                }
            })
            .collect();
        script.push_str(" -ArgumentList ");
        script.push_str(&list.join(","));
    }
    script
}

/// Starts the helper that restarts the game in story mode once this process exits.
pub fn spawn_story_mode_relaunch() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("game path unknown: {e}"))?;
    let cwd = std::env::current_dir().map_err(|e| format!("game folder unknown: {e}"))?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    spawn_relaunch(std::process::id(), &exe, &args, &cwd)
}

fn spawn_relaunch(pid: u32, exe: &Path, args: &[String], cwd: &Path) -> Result<(), String> {
    let script = relaunch_script(pid, exe, args, cwd);
    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-Command",
        &script,
    ])
    .env("AMERICASM_MP", "0")
    .env("CTA_MP", "0")
    .env_remove("AMERICASM_SERVER");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("could not start the story mode helper: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn script_waits_for_the_game_then_restarts_it_with_its_arguments() {
        let s = relaunch_script(
            4242,
            &PathBuf::from(r"C:\Games\It's Here\game.exe"),
            &["-windowed".to_owned(), "two words".to_owned()],
            &PathBuf::from(r"C:\Games\It's Here"),
        );
        assert!(s.starts_with("Wait-Process -Id 4242 "), "{s}");
        assert!(
            s.contains(r"-FilePath 'C:\Games\It''s Here\game.exe'"),
            "{s}"
        );
        assert!(
            s.contains(r"-WorkingDirectory 'C:\Games\It''s Here'"),
            "{s}"
        );
        assert!(
            s.ends_with(r#"-ArgumentList '-windowed','"two words"'"#),
            "{s}"
        );
        let bare = relaunch_script(1, &PathBuf::from("g.exe"), &[], &PathBuf::from("."));
        assert!(!bare.contains("-ArgumentList"));
    }

    /// Runs the helper for real against a small windowless script: it must wait for the old
    /// process, then start the new one with multiplayer off and its arguments intact.
    #[cfg(windows)]
    #[test]
    #[ignore = "starts PowerShell and Windows Script Host"]
    fn helper_really_waits_and_starts_with_multiplayer_off() {
        let dir = std::env::temp_dir().join(format!("americasm it's story {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("out.txt");
        std::fs::write(
            dir.join("probe.vbs"),
            "Set f = CreateObject(\"Scripting.FileSystemObject\").CreateTextFile(\"out.txt\")\r\n\
             f.Write CreateObject(\"WScript.Shell\").Environment(\"Process\")(\"AMERICASM_MP\") & \"|\" & WScript.Arguments(0)\r\nf.Close\r\n",
        )
        .unwrap();
        let mut old = std::process::Command::new("ping")
            .args(["-n", "5", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let exe = PathBuf::from(std::env::var("SystemRoot").unwrap()).join(r"System32\wscript.exe");
        let args = ["//B", "probe.vbs", "two words"].map(str::to_owned);
        spawn_relaunch(old.id(), &exe, &args, &dir).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(2));
        assert!(!out.exists(), "must wait for the old process");
        old.wait().unwrap();
        let mut text = String::new();
        for _ in 0..100 {
            text = std::fs::read_to_string(&out).unwrap_or_default();
            if !text.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert_eq!(text, "0|two words");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
