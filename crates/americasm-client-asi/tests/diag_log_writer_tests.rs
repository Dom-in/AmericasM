//! The diagnostic log end to end: `log` hands lines to the writer thread and returns, and the
//! file gets every line, whole and in order. One test only, in its own process, because the log
//! session is process-wide.

use std::fs;
use std::time::{Duration, Instant};

use americasm::diag_log::{DIAGNOSTIC_LOG_FILENAME, flush, init_session, log};
use americasm::sp_isolation::guard_mp_write_path;

#[test]
fn logged_lines_reach_the_file_whole_and_in_order_off_the_callers_thread() {
    let root = std::env::temp_dir().join(format!("americasm-log-writer-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let path = root.join("logs").join(DIAGNOSTIC_LOG_FILENAME);
    if guard_mp_write_path(&path).is_err() {
        // The write guard does not know this platform's temp folder.
        return;
    }
    // SAFETY: this test binary has one test, so no other thread reads the environment now.
    unsafe { std::env::set_var("AMERICASM_APPDATA_DIR", &root) };
    init_session(None, false, "");

    const LINES: usize = 1000;
    let started = Instant::now();
    for k in 0..LINES {
        log("writer_test", &format!("line={k}"));
    }
    let logging_took = started.elapsed();
    assert!(flush(Duration::from_secs(30)), "the writer answers a flush");

    let text = fs::read_to_string(&path).expect("the log file exists after a flush");
    let got: Vec<usize> = text
        .lines()
        .filter_map(|l| l.split("[writer_test] line=").nth(1))
        .map(|n| n.parse().expect("a whole line"))
        .collect();
    assert_eq!(got, (0..LINES).collect::<Vec<_>>());
    assert!(
        text.lines()
            .next()
            .is_some_and(|l| l.contains("[session_start]"))
    );

    // A thousand lines used to be a thousand open, write and close rounds on the caller's
    // thread (about eight seconds in the game). Handing them over takes no time to speak of.
    assert!(
        logging_took < Duration::from_secs(2),
        "logging 1000 lines took {logging_took:?}"
    );

    // A flush with nothing waiting answers too.
    assert!(flush(Duration::from_secs(30)));
    let _ = fs::remove_dir_all(&root);
}
