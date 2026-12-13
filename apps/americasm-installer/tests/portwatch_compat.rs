//! Source-derived launcher fixtures. No downloaded binaries or game processes.
//! See docs/PORTWATCH_HOSTS.md for the snapshot and the limits of these checks.

use std::fs;
use std::path::PathBuf;

use americasm_installer::wizard::build_game_launch_spec_with_appdata;

// Executable, data/cache prefix, Run accepts --stream-budget, NO_MODS marker.
const HOSTS: &[(&str, &str, bool, bool)] = &[
    ("kovak.exe", "KOVAK", true, true),
    ("vcrr.exe", "VCRR", true, true),
    ("palmline.exe", "PALMLINE", true, true),
    ("vodka.exe", "LARP", true, true),
    ("larp.exe", "LARP", true, true),
    ("clancy.exe", "CLANCY", true, true),
    ("boxon.exe", "BOXON", false, false),
    ("bandaid.exe", "LARP", true, false),
    ("vigilante.exe", "VIGILANTE", true, true),
    ("kestrel-next.exe", "KN", true, true),
    ("port.exe", "PORT", true, true),
    ("MiniXS.exe", "LARP", true, true),
    ("flint-vi.exe", "LARP", true, true),
    ("victory.exe", "VICTORY", false, false),
    ("darner.exe", "DARNER", false, false),
    ("ctavi.exe", "CTAVI", false, false),
    ("fatality.exe", "VICTORY", false, false),
    ("DarlingLucia.exe", "LARP", true, true),
    ("godfather.exe", "GODFATHER", true, true),
    ("MiamiViceRuntime.exe", "MIVC", true, true),
    ("longroad.exe", "LONGROAD", false, false),
    ("sixmoon.exe", "SIXMOON", false, false),
    ("victory.exe", "VICTORY", false, true),
];

fn fixture(name: &str, prefix: &str, budget: bool, folder: bool, in_bin: bool) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "am35-{}-{name}-{folder}-{in_bin}",
        std::process::id()
    ));
    let game = dir.join("Game Files");
    let install = dir.join("Runtime");
    let exe_dir = if in_bin {
        install.join("bin")
    } else {
        install.clone()
    };
    fs::create_dir_all(&exe_dir).unwrap();
    fs::create_dir_all(&game).unwrap();
    fs::write(game.join("game_scarlett_master.exe"), b"MZ").unwrap();
    fs::write(install.join("game-dir.txt"), game.to_str().unwrap()).unwrap();
    fs::write(install.join("options.ini"), "stream_budget = 8192\n").unwrap();

    // clap stores names and values separately. Pad out the variable count so
    // renamed binaries exercise content detection just like a large package.
    let mut markers =
        format!("MZ run execute console series-s series-x {prefix}_DATA_DIR {prefix}_CACHE_DIR ");
    for n in 0..30 {
        markers.push_str(&format!("{prefix}_OPTION_{n} "));
    }
    if budget {
        markers.push_str("stream-budget ");
    }
    if folder {
        markers.push_str(&format!("{prefix}_NO_MODS "));
    }
    fs::write(exe_dir.join(name), markers).unwrap();
    install
}

#[test]
fn setup_distinguishes_flat_renamed_hosts_from_ordinary_tools() {
    let root = fixture("renamed.exe", "LARP", true, true, false);
    let is_host = americasm_installer::is_likely_host_runtime_dir(&root);
    fs::write(root.join("renamed.exe"), b"MZ tool").unwrap();
    let is_tool = americasm_installer::is_likely_host_runtime_dir(&root);
    fs::remove_dir_all(root.parent().unwrap()).unwrap();
    assert!(is_host);
    assert!(!is_tool);
}

#[test]
fn fallback_script_checks_split_console_markers_and_optional_budget() {
    let root = fixture("fallback.exe", "VICTORY", false, false, true);
    americasm_installer::write_launcher_script(&root).unwrap();
    let script = fs::read_to_string(root.join("bin/launch-americasm.ps1")).unwrap();
    fs::remove_dir_all(root.parent().unwrap()).unwrap();
    assert!(script.contains(".Contains('series-x')"));
    assert!(script.contains(".Contains('series-s')"));
    assert!(script.contains(".Contains('console')"));
    assert!(script.contains(".Contains('stream-budget')"));
}

#[test]
fn source_layouts_route_saves_and_only_send_supported_run_options() {
    let mut failures = Vec::new();
    for &(name, prefix, budget, folder) in HOSTS {
        for in_bin in [false, true] {
            let root = fixture(name, prefix, budget, folder, in_bin);
            for series_s in [false, true] {
                let result = build_game_launch_spec_with_appdata(&root, None, series_s, None);
                let spec = match result {
                    Ok(spec) => spec,
                    Err(err) => {
                        failures.push(format!("{name}: {err}"));
                        break;
                    }
                };
                let expected = if in_bin {
                    root.join("bin")
                } else {
                    root.clone()
                };
                assert_eq!(spec.larp_exe, expected.join(name));
                for (suffix, subdir) in [("DATA_DIR", "data-mp"), ("CACHE_DIR", "cache")] {
                    assert_eq!(
                        spec.env[&format!("{prefix}_{suffix}")],
                        root.join(subdir).to_string_lossy(),
                        "{name}"
                    );
                }
                let console = if series_s { "series-s" } else { "series-x" };
                let mut args = vec!["--execute", "--console", console];
                if budget {
                    args.extend(["--stream-budget", "8192"]);
                }
                args.extend(["--", "-skipToIIS"]);
                assert_eq!(spec.args[0], "run");
                assert_eq!(spec.args[1], spec.game_exe.to_string_lossy());
                if spec.args[2..] != args {
                    failures.push(format!("{name}: {:?}", &spec.args[2..]));
                    break;
                }
            }
            fs::remove_dir_all(root.parent().unwrap()).unwrap();
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
