//! The Node child process: spawn, write lines, read lines on a background thread.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// The Node side of the bridge, written next to the server's temp files at first start.
pub(crate) const BOOTSTRAP_JS: &str = include_str!("../js/bootstrap.js");

/// What the stdout reader hands over.
pub(crate) enum Line {
    Text(String),
    Closed,
}

pub(crate) struct NodeProcess {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<Line>,
    pub(crate) version: String,
}

pub(crate) enum Recv {
    Line(String),
    Timeout,
    Closed,
}

impl NodeProcess {
    pub(crate) fn spawn(node: &Path, ready_timeout: Duration) -> Result<Self, String> {
        let script = write_bootstrap()?;
        let mut cmd = Command::new(node);
        cmd.arg("--no-warnings")
            .arg(&script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(|e| {
            format!(
                "could not start Node.js ('{}'): {e}. Install Node.js 22.13 or newer, or set AMERICASM_NODE to its path",
                node.display()
            )
        })?;
        let stdin = child.stdin.take().ok_or("Node stdin missing")?;
        let stdout = child.stdout.take().ok_or("Node stdout missing")?;
        let stderr = child.stderr.take().ok_or("Node stderr missing")?;
        let (tx, lines) = mpsc::channel();
        std::thread::Builder::new()
            .name("node-stdout".to_owned())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if tx.send(Line::Text(line)).is_err() {
                        return;
                    }
                }
                let _ = tx.send(Line::Closed);
            })
            .map_err(|e| e.to_string())?;
        std::thread::Builder::new()
            .name("node-stderr".to_owned())
            .spawn(move || {
                for line in BufReader::new(stderr).lines() {
                    let Ok(line) = line else { break };
                    tracing::warn!(target: "node", "{line}");
                }
            })
            .map_err(|e| e.to_string())?;
        let mut proc = Self {
            child,
            stdin,
            lines,
            version: String::new(),
        };
        let deadline = Instant::now() + ready_timeout;
        loop {
            match proc.recv_until(deadline) {
                Recv::Line(text) => {
                    if let Ok(msg) = crate::wire::In::parse(&text)
                        && msg.kind() == "ready"
                    {
                        proc.version = msg.str("node").unwrap_or("").to_owned();
                        return Ok(proc);
                    }
                }
                Recv::Timeout => {
                    proc.kill();
                    return Err("Node.js did not start in time".to_owned());
                }
                Recv::Closed => {
                    proc.kill();
                    return Err(
                        "Node.js exited at start (Node.js 22.13 or newer is needed)".to_owned()
                    );
                }
            }
        }
    }

    pub(crate) fn send(&mut self, line: &str) -> Result<(), String> {
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|()| self.stdin.flush())
            .map_err(|e| format!("Node.js is gone: {e}"))
    }

    pub(crate) fn recv_until(&mut self, deadline: Instant) -> Recv {
        let wait = deadline.saturating_duration_since(Instant::now());
        match self.lines.recv_timeout(wait) {
            Ok(Line::Text(t)) => Recv::Line(t),
            Ok(Line::Closed) | Err(RecvTimeoutError::Disconnected) => Recv::Closed,
            Err(RecvTimeoutError::Timeout) => Recv::Timeout,
        }
    }

    pub(crate) fn try_recv(&mut self) -> Option<Recv> {
        match self.lines.try_recv() {
            Ok(Line::Text(t)) => Some(Recv::Line(t)),
            Ok(Line::Closed) | Err(mpsc::TryRecvError::Disconnected) => Some(Recv::Closed),
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }

    pub(crate) fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for NodeProcess {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Writes the bootstrap to a per-process temp file (Node takes a script path, and the
/// command line is too short for the whole script on Windows).
fn write_bootstrap() -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join(format!("americasm-node-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("node temp dir: {e}"))?;
    let path = dir.join("bootstrap.js");
    std::fs::write(&path, BOOTSTRAP_JS).map_err(|e| format!("node bootstrap: {e}"))?;
    Ok(path)
}
