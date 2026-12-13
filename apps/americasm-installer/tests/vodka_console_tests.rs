//! `--console series-x|series-s` reaches VODKA, whose clap-built program does not carry the
//! text `--console series-s`.

use std::fs;
use std::path::PathBuf;

use americasm_installer::host::accepts_console_flag;
use americasm_installer::wizard::build_game_launch_spec_with_options;

/// A program file with `bytes` in it, named `name`, in its own folder.
fn program(label: &str, name: &str, bytes: &[u8]) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("americasm_console_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let exe = dir.join(name);
    fs::write(&exe, bytes).unwrap();
    exe
}

/// What VODKA 0.7.0's program holds: the values, not the flag text.
const CLAP_STYLE: &[u8] = b"MZ..console..series-x..series-s..stream-budget..";

#[test]
fn a_clap_style_vodka_takes_the_flag() {
    assert!(accepts_console_flag(&program("v", "vodka.exe", CLAP_STYLE)));
    assert!(accepts_console_flag(&program(
        "v2",
        "VODKA.EXE",
        CLAP_STYLE
    )));
}

#[test]
fn nothing_else_is_sent_a_flag_it_may_reject() {
    // Same words in a program of another name, or a vodka.exe without the values.
    assert!(!accepts_console_flag(&program(
        "o",
        "other.exe",
        CLAP_STYLE
    )));
    assert!(!accepts_console_flag(&program(
        "n",
        "vodka.exe",
        b"MZ..stream-budget.."
    )));
    // An old build with the values but no console option at all.
    assert!(!accepts_console_flag(&program(
        "c",
        "vodka.exe",
        b"MZ..series-x..series-s.."
    )));
    // The old marker still works for any name.
    assert!(accepts_console_flag(&program(
        "l",
        "larp.exe",
        b"MZ --console series-s "
    )));
}

#[test]
fn the_series_s_switch_reaches_the_vodka_command_line() {
    let dir = std::env::temp_dir().join(format!("americasm_console_spec_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let game = dir.join("game");
    fs::create_dir_all(&game).unwrap();
    fs::write(game.join("game_scarlett_master.exe"), b"MZ").unwrap();
    let install = dir.join("VODKA");
    fs::create_dir_all(&install).unwrap();
    fs::write(install.join("vodka.exe"), CLAP_STYLE).unwrap();
    fs::write(
        install.join("game-dir.txt"),
        format!("{}\r\n", game.display()),
    )
    .unwrap();

    let console = |series_s| {
        let args = build_game_launch_spec_with_options(&install, None, series_s)
            .unwrap()
            .args;
        let at = args
            .iter()
            .position(|a| a == "--console")
            .expect("--console");
        args[at + 1].clone()
    };
    assert_eq!(console(true), "series-s");
    assert_eq!(console(false), "series-x");
}
