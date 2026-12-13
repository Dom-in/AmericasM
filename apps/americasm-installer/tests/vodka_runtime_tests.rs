//! VODKA's zip ships no `D3D12\` runtime: starting without it must say so, not close a window.

use std::fs;
use std::path::PathBuf;

use americasm_installer::friendly_error;
use americasm_installer::host::{check_host_runtimes, detect_host};

/// A VODKA-style program that exports `D3D12SDKPath` (it looks in `D3D12\`).
const WITH_SDK_PATH: &[u8] = b"MZ..D3D12SDKPath..";

fn folder(label: &str, exe_rel: &str, bytes: &[u8]) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("americasm_runtime_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let exe = dir.join(exe_rel);
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::write(exe, bytes).unwrap();
    dir
}

#[test]
fn vodka_without_its_d3d12_runtime_is_refused_with_a_clear_error() {
    let dir = folder("vodka_missing", "vodka.exe", WITH_SDK_PATH);
    let host = detect_host(&dir).unwrap();
    assert_eq!(host.name, "vodka");
    let err = check_host_runtimes(&host).unwrap_err().to_string();
    assert!(err.contains("vodka runtimes missing"), "{err}");
    assert!(err.contains("D3D12Core.dll"), "{err}");

    let fe = friendly_error(&err);
    assert_eq!(fe.title, "VODKA needs its runtimes");
    assert!(fe.hint.contains("vodka-launcher.exe") && fe.hint.contains("get-runtimes.ps1"));
    assert!(fe.hint.len() <= 140, "{}", fe.hint.len());
}

#[test]
fn vodka_with_its_d3d12_runtime_passes() {
    let dir = folder("vodka_ok", "vodka.exe", WITH_SDK_PATH);
    fs::create_dir_all(dir.join("D3D12")).unwrap();
    fs::write(dir.join("D3D12").join("D3D12Core.dll"), b"MZ").unwrap();
    assert!(check_host_runtimes(&detect_host(&dir).unwrap()).is_ok());
}

#[test]
fn other_hosts_are_not_asked_for_it() {
    let dir = folder("larp", "bin/larp.exe", WITH_SDK_PATH);
    let host = detect_host(&dir).unwrap();
    assert_eq!(host.name, "larp");
    assert!(check_host_runtimes(&host).is_ok());
}

#[test]
fn a_vodka_exe_that_never_looks_in_d3d12_is_not_refused() {
    // An older build, or another fork that is only called vodka.exe: no `D3D12SDKPath` export.
    let dir = folder("vodka_old", "vodka.exe", b"MZ");
    let host = detect_host(&dir).unwrap();
    assert_eq!(host.name, "vodka");
    assert!(check_host_runtimes(&host).is_ok());
}
