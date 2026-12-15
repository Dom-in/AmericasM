use std::process::Command;

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_americasm-server"))
        .args(args)
        .output()
        .unwrap()
}

fn tmp(name: &str, body: &str) -> String {
    let p = std::env::temp_dir().join(format!("am_check_{}_{name}", std::process::id()));
    std::fs::write(&p, body).unwrap();
    p.display().to_string()
}

#[test]
fn valid_config_ok() {
    let p = tmp("ok.toml", "");
    let o = run(&["--check-config", "--config", &p]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(String::from_utf8_lossy(&o.stdout).contains("config OK"));
}

#[test]
fn invalid_config_fails() {
    let p = tmp("bad.toml", "[server\nname = \n");
    let o = run(&["--check-config", "--config", &p]);
    assert!(!o.status.success());
    assert!(!o.stderr.is_empty());
}

#[test]
fn missing_config_fails() {
    let o = run(&["--check-config", "--config", "definitely_missing.toml"]);
    assert!(!o.status.success());
}

#[test]
fn version_ok() {
    assert!(run(&["--version"]).status.success());
}
