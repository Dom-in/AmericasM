//! Anonymous bug reports: the player's one-time choice, finding new problems in the logs, and
//! sending them to the AmericasM developers.
//!
//! Flow (launcher):
//! 1. The first launcher start after this version asks once (big popup). The answer is kept in
//!    `<app_dir>/bug-reports.txt` and can be changed in Settings → Help.
//! 2. With reports on, every launcher start reads what the game logged since the last look
//!    (`americasm.log` lines newer than the saved time stamp, a newer `asi-crash.log`) and picks
//!    out crashes, script errors, refused natives and in-game page (NUI) errors.
//! 3. Found problems become one JSON report (schema `americasm.bugreport/1`) with every line
//!    anonymised (no IPs, tokens, player IDs, Windows user or PC name). It is saved in
//!    `<app_dir>/bug-reports/queue/` first and then sent over HTTPS; a report that can't be sent
//!    stays queued and goes out on a later start. At most [`MAX_QUEUED`] reports are kept.
//!
//! Nothing here touches singleplayer `data/`.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::crash_bundle::redact_sensitive_line;

/// Where reports are sent.
pub const BUG_REPORT_URL: &str = "https://americasm.tech/api/bug-report";
/// Hosts a report may be sent to.
pub const BUG_REPORT_HOSTS: &[&str] = &["americasm.tech"];
/// Settings file inside the launcher's app folder.
pub const SETTINGS_FILENAME: &str = "bug-reports.txt";
/// Schema name of the JSON report.
pub const SCHEMA: &str = "americasm.bugreport/1";
/// Reports kept on disk waiting to be sent.
pub const MAX_QUEUED: usize = 5;
/// Problems kept in one report.
pub const MAX_PROBLEMS: usize = 40;
/// Characters kept of one problem line.
const MAX_PROBLEM_CHARS: usize = 700;
/// Log lines kept as context (the newest ones since the last look).
const MAX_CONTEXT_LINES: usize = 300;
/// Bytes kept of the context log.
const MAX_CONTEXT_BYTES: usize = 160 * 1024;
/// Bytes read from the end of `americasm.log`.
const MAX_LOG_READ: u64 = 3 * 1024 * 1024;
/// Lines kept of a crash log.
const MAX_CRASH_LINES: usize = 200;
/// Largest report sent, in bytes.
pub const MAX_REPORT_BYTES: usize = 512 * 1024;

/// The player's answer to "send anonymous bug reports?".
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Consent {
    /// Not answered yet: the launcher shows the popup.
    Ask,
    Yes,
    No,
}

/// What the launcher remembers about bug reports.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BugReportSettings {
    pub consent: Consent,
    /// Time stamp (`2026-12-17T14:00:00.123Z`) of the newest log line already looked at.
    pub last_log_ts: String,
    /// Modified time (unix seconds) of the newest crash log already looked at.
    pub last_crash_mtime: u64,
}

impl Default for BugReportSettings {
    fn default() -> Self {
        Self {
            consent: Consent::Ask,
            last_log_ts: String::new(),
            last_crash_mtime: 0,
        }
    }
}

impl BugReportSettings {
    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v.trim();
            match k.trim() {
                "consent" => {
                    s.consent = match v {
                        "yes" => Consent::Yes,
                        "no" => Consent::No,
                        _ => Consent::Ask,
                    }
                }
                "last_log_ts" if is_log_ts(v) => s.last_log_ts = v.to_owned(),
                "last_crash_mtime" => s.last_crash_mtime = v.parse().unwrap_or(0),
                _ => {}
            }
        }
        s
    }

    pub fn to_text(&self) -> String {
        let consent = match self.consent {
            Consent::Ask => "ask",
            Consent::Yes => "yes",
            Consent::No => "no",
        };
        format!(
            "# AmericasM anonymous bug reports (change it in the launcher: Settings > Help)\nconsent={consent}\nlast_log_ts={}\nlast_crash_mtime={}\n",
            self.last_log_ts, self.last_crash_mtime
        )
    }

    /// Reads the settings from `app_dir`; missing or unreadable means not answered yet.
    pub fn load(app_dir: &Path) -> Self {
        let path = app_dir.join(SETTINGS_FILENAME);
        match fs::symlink_metadata(&path) {
            Ok(m) if m.is_file() && m.len() < 4096 => {
                fs::read_to_string(&path).map_or_else(|_| Self::default(), |t| Self::parse(&t))
            }
            _ => Self::default(),
        }
    }

    pub fn save(&self, app_dir: &Path) -> std::io::Result<()> {
        fs::create_dir_all(app_dir)?;
        let path = app_dir.join(SETTINGS_FILENAME);
        if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(std::io::Error::other("bug-reports.txt is a link"));
        }
        let tmp = app_dir.join(format!("{SETTINGS_FILENAME}.tmp"));
        fs::write(&tmp, self.to_text())?;
        fs::rename(&tmp, &path)
    }

    /// Sets the answer. Turning reports on starts from now: problems logged before the player
    /// said yes are never sent.
    pub fn set_consent(&mut self, on: bool, now_ts: &str, crash_mtime_now: u64) {
        self.consent = if on { Consent::Yes } else { Consent::No };
        if on {
            self.last_log_ts = now_ts.to_owned();
            self.last_crash_mtime = self.last_crash_mtime.max(crash_mtime_now);
        }
    }
}

/// What kind of problem a line shows.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum ProblemKind {
    Crash,
    Script,
    Native,
    Nui,
}

impl ProblemKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Crash => "crash",
            Self::Script => "script",
            Self::Native => "native",
            Self::Nui => "nui",
        }
    }
}

/// One problem found in the logs, already anonymised.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Problem {
    pub kind: ProblemKind,
    pub ts: String,
    pub category: String,
    pub text: String,
    /// How often the same line came back.
    pub count: u32,
}

/// Result of one look at the logs.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Scan {
    pub problems: Vec<Problem>,
    /// Anonymised newest log lines since the last look (context for the developers).
    pub context: Vec<String>,
    /// Anonymised end of a new crash log.
    pub crash_log: Option<String>,
    /// AmericasM client version seen in the log (`3.5.0`).
    pub client_version: Option<String>,
    /// Time stamp of the newest line read (the next look starts after it).
    pub newest_ts: String,
    pub newest_crash_mtime: u64,
}

/// `2026-12-17T14:00:00.123Z`.
pub fn is_log_ts(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 24
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':'
        && b[16] == b':'
        && b[19] == b'.'
        && b[23] == b'Z'
        && b.iter()
            .enumerate()
            .all(|(i, c)| matches!(i, 4 | 7 | 10 | 13 | 16 | 19 | 23) || c.is_ascii_digit())
}

/// Splits `[ts] [v3.5.0 proto=7] [category] detail` into its parts.
pub fn split_log_line(line: &str) -> Option<(&str, &str, &str, &str)> {
    let rest = line.strip_prefix('[')?;
    let (ts, rest) = rest.split_once("] [")?;
    if !is_log_ts(ts) {
        return None;
    }
    let (ver, rest) = rest.split_once("] [")?;
    let (cat, detail) = rest.split_once(']')?;
    Some((ts, ver, cat, detail.trim_start()))
}

fn starts_ci(s: &str, p: &str) -> bool {
    s.get(..p.len()).is_some_and(|h| h.eq_ignore_ascii_case(p))
}

fn contains_ci(s: &str, p: &str) -> bool {
    s.to_ascii_lowercase().contains(p)
}

/// Which problem a log line (category + detail) shows, if any.
pub fn classify(category: &str, detail: &str) -> Option<ProblemKind> {
    let cat = category.to_ascii_lowercase();
    if detail.contains("[americasm-panic]")
        || contains_ci(detail, "[americasm-veh] unhandled")
        || contains_ci(detail, "ended unexpectedly")
        || cat == "panic"
        || cat == "crash"
    {
        return Some(ProblemKind::Crash);
    }
    if cat == "script" {
        // `[resource] ERROR: ...`, `[resource] SCRIPT ERROR: ...`, `[resource] stopped: ...`.
        let body = match detail.strip_prefix('[').and_then(|r| r.split_once(']')) {
            Some((_, b)) => b.trim_start(),
            None => detail,
        };
        if starts_ci(body, "error")
            || starts_ci(body, "script error")
            || starts_ci(body, "stopped:")
            || contains_ci(body, "stack traceback")
        {
            return Some(ProblemKind::Script);
        }
        return None;
    }
    if cat.starts_with("script")
        && (cat.ends_with("_err") || cat.ends_with("_error") || cat.contains("fail"))
    {
        return Some(ProblemKind::Script);
    }
    if cat.contains("native")
        && (cat.contains("refused")
            || cat.contains("unresolved")
            || cat.contains("fail")
            || cat.ends_with("_err")
            || cat.ends_with("_error"))
    {
        return Some(ProblemKind::Native);
    }
    if cat.starts_with("nui")
        && (cat.ends_with("_err")
            || cat.ends_with("_error")
            || cat.contains("refused")
            || cat.contains("fail"))
    {
        return Some(ProblemKind::Nui);
    }
    None
}

/// Removes everything that could point at the player: tokens and passwords, IP addresses,
/// Windows user and PC names, player IDs and long numeric account ids, e-mail addresses and
/// `name=` style values.
pub fn anonymise(line: &str, own_names: &[String]) -> String {
    let (mut s, _) = redact_sensitive_line(line);
    for n in own_names {
        if n.chars().count() >= 3 {
            s = replace_ci(&s, n, "<user>");
        }
    }
    s = redact_all_ipv4(&s);
    s = redact_words(&s);
    s
}

fn replace_ci(s: &str, needle: &str, with: &str) -> String {
    let lower = s.to_lowercase();
    let n = needle.to_lowercase();
    if n.is_empty() || lower.len() != s.len() {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while let Some(pos) = lower[i..].find(&n) {
        out.push_str(&s[i..i + pos]);
        out.push_str(with);
        i += pos + n.len();
    }
    out.push_str(&s[i..]);
    out
}

/// Every dotted IPv4 address except loopback and 0.0.0.0 becomes `[IP]`.
fn redact_all_ipv4(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        let boundary = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'.');
        if boundary && b[i].is_ascii_digit() {
            let mut j = i;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == b'.') {
                j += 1;
            }
            let cand = s[i..j].trim_end_matches('.');
            let end = i + cand.len();
            let parts: Vec<&str> = cand.split('.').collect();
            let is_ip = parts.len() == 4
                && parts
                    .iter()
                    .all(|p| !p.is_empty() && p.len() <= 3 && p.parse::<u16>().is_ok_and(|v| v <= 255));
            let after_ok = end >= b.len() || !b[end].is_ascii_alphanumeric();
            if is_ip && after_ok {
                if cand.starts_with("127.") || cand == "0.0.0.0" {
                    out.push_str(cand);
                } else {
                    out.push_str("[IP]");
                }
                i = end;
                continue;
            }
            out.push_str(&s[i..j]);
            i = j;
            continue;
        }
        let ch = s[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Keys whose value names or identifies the player.
const IDENTITY_KEYS: [&str; 14] = [
    "name", "player", "player_name", "display_name", "character", "char", "identity",
    "identity_id", "license", "steam", "discord", "user", "username", "email",
];

/// Word-level pass: `key=value` identity values, long hex ids, long digit ids, e-mails.
fn redact_words(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, word) in s.split(' ').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&redact_word(word));
    }
    out
}

fn redact_word(word: &str) -> String {
    if let Some((k, v)) = word.split_once('=') {
        let key = k.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_');
        if !v.is_empty() && IDENTITY_KEYS.iter().any(|ik| key.eq_ignore_ascii_case(ik)) {
            return format!("{k}=[REDACTED]");
        }
        return format!("{k}={}", redact_word(v));
    }
    let core = word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '@' && c != '.');
    if core.contains('@') && core.contains('.') && core.len() >= 6 {
        return word.replace(core, "[EMAIL]");
    }
    let hex_run = longest_run(word, |c| c.is_ascii_hexdigit());
    if hex_run >= 32 {
        return redact_runs(word, 32, |c| c.is_ascii_hexdigit(), "[ID]");
    }
    if longest_run(word, |c| c.is_ascii_digit()) >= 15 {
        return redact_runs(word, 15, |c| c.is_ascii_digit(), "[ID]");
    }
    word.to_owned()
}

fn longest_run(s: &str, f: impl Fn(char) -> bool) -> usize {
    let (mut best, mut cur) = (0, 0);
    for c in s.chars() {
        if f(c) {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

fn redact_runs(s: &str, min: usize, f: impl Fn(char) -> bool, with: &str) -> String {
    let mut out = String::new();
    let mut run = String::new();
    for c in s.chars() {
        if f(c) {
            run.push(c);
        } else {
            out.push_str(if run.chars().count() >= min { with } else { &run });
            run.clear();
            out.push(c);
        }
    }
    out.push_str(if run.chars().count() >= min { with } else { &run });
    out
}

/// Names that identify this PC: the Windows user name and the computer name.
pub fn own_names() -> Vec<String> {
    ["USERNAME", "USER", "COMPUTERNAME"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .map(|v| v.trim().to_owned())
        .filter(|v| v.chars().count() >= 3)
        .collect()
}

fn clip_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let mut t: String = s.chars().take(max).collect();
    t.push('…');
    t
}

/// Same line except for numbers (so `took 12ms` and `took 13ms` count as one problem).
fn shape(s: &str) -> String {
    s.chars().filter(|c| !c.is_ascii_digit()).collect()
}

fn read_tail(path: &Path, max: u64) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut f = fs::File::open(path).ok()?;
    let len = meta.len();
    if len > max {
        f.seek(SeekFrom::Start(len - max)).ok()?;
    }
    let mut buf = Vec::new();
    f.take(max).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn mtime_secs(path: &Path) -> Option<u64> {
    let m = fs::symlink_metadata(path).ok()?;
    if !m.is_file() {
        return None;
    }
    m.modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

/// Looks at the game's logs for problems newer than `settings`.
///
/// `log_files` are `americasm.log` copies to read (missing ones are skipped); `crash_logs` are
/// `asi-crash.log` candidates.
pub fn scan(
    settings: &BugReportSettings,
    log_files: &[PathBuf],
    crash_logs: &[PathBuf],
    own: &[String],
) -> Scan {
    let mut out = Scan {
        newest_ts: settings.last_log_ts.clone(),
        newest_crash_mtime: settings.last_crash_mtime,
        ..Scan::default()
    };
    // Read the one log with the newest line (the AppData copy and the install copy are the same
    // lines when both exist).
    let mut best: Option<String> = None;
    let mut best_ts = String::new();
    for p in log_files {
        if let Some(text) = read_tail(p, MAX_LOG_READ) {
            let last = text
                .lines()
                .rev()
                .find_map(|l| split_log_line(l).map(|(ts, ..)| ts.to_owned()))
                .unwrap_or_default();
            if best.is_none() || last > best_ts {
                best_ts = last;
                best = Some(text);
            }
        }
    }
    let mut context: Vec<String> = Vec::new();
    if let Some(text) = best {
        for line in text.lines() {
            let Some((ts, ver, cat, detail)) = split_log_line(line) else {
                continue;
            };
            if ts <= settings.last_log_ts.as_str() {
                continue;
            }
            if ts > out.newest_ts.as_str() {
                out.newest_ts = ts.to_owned();
            }
            if let Some(v) = ver.strip_prefix('v').and_then(|v| v.split(' ').next()) {
                out.client_version = Some(v.to_owned());
            }
            let clean = anonymise(line, own);
            context.push(clean);
            if let Some(kind) = classify(cat, detail) {
                let text = clip_chars(&anonymise(detail, own), MAX_PROBLEM_CHARS);
                let key = shape(&text);
                if let Some(p) = out
                    .problems
                    .iter_mut()
                    .find(|p| p.kind == kind && p.category == cat && shape(&p.text) == key)
                {
                    p.count = p.count.saturating_add(1);
                } else if out.problems.len() < MAX_PROBLEMS {
                    out.problems.push(Problem {
                        kind,
                        ts: ts.to_owned(),
                        category: cat.to_owned(),
                        text,
                        count: 1,
                    });
                }
            }
        }
    }
    if context.len() > MAX_CONTEXT_LINES {
        context.drain(..context.len() - MAX_CONTEXT_LINES);
    }
    let mut bytes: usize = context.iter().map(|l| l.len() + 1).sum();
    while bytes > MAX_CONTEXT_BYTES && !context.is_empty() {
        bytes -= context.remove(0).len() + 1;
    }
    out.context = context;

    for p in crash_logs {
        let Some(mt) = mtime_secs(p) else { continue };
        if mt <= settings.last_crash_mtime {
            continue;
        }
        out.newest_crash_mtime = out.newest_crash_mtime.max(mt);
        if out.crash_log.is_some() {
            continue;
        }
        if let Some(text) = read_tail(p, 256 * 1024) {
            let lines: Vec<&str> = text.lines().collect();
            let start = lines.len().saturating_sub(MAX_CRASH_LINES);
            let clean: Vec<String> = lines[start..].iter().map(|l| anonymise(l, own)).collect();
            let first = clean
                .iter()
                .rev()
                .find(|l| l.contains("[americasm-panic]") || contains_ci(l, "[americasm-veh]"))
                .cloned()
                .unwrap_or_else(|| "The game crashed (see crash log).".to_owned());
            out.problems.insert(
                0,
                Problem {
                    kind: ProblemKind::Crash,
                    ts: String::new(),
                    category: "asi-crash.log".to_owned(),
                    text: clip_chars(&first, MAX_PROBLEM_CHARS),
                    count: 1,
                },
            );
            out.problems.truncate(MAX_PROBLEMS);
            out.crash_log = Some(clean.join("\n"));
        }
    }
    out
}

/// JSON string with quotes.
pub fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// UTC time stamp in the log's format.
pub fn utc_ts(t: SystemTime) -> String {
    let ms = t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis()) as i64;
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        sod / 3600,
        (sod / 60) % 60,
        sod % 60
    )
}

/// A random-looking report id (not tied to the player or PC).
pub fn new_report_id() -> String {
    let mut h = blake3::Hasher::new();
    h.update(
        &SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
            .to_le_bytes(),
    );
    h.update(&std::process::id().to_le_bytes());
    let stack = 0u8;
    h.update(&(std::ptr::addr_of!(stack) as usize).to_le_bytes());
    h.finalize().to_hex()[..16].to_owned()
}

/// Builds the JSON report for `scan`, or `None` when there's nothing to report.
pub fn build_report(scan: &Scan, report_id: &str, launcher_version: &str, now: &str) -> Option<String> {
    if scan.problems.is_empty() {
        return None;
    }
    let mut kinds: Vec<ProblemKind> = scan.problems.iter().map(|p| p.kind).collect();
    kinds.sort();
    kinds.dedup();
    let mut j = String::new();
    j.push('{');
    j.push_str(&format!("\"schema\":{},", json_str(SCHEMA)));
    j.push_str(&format!("\"report_id\":{},", json_str(report_id)));
    j.push_str(&format!("\"created_utc\":{},", json_str(now)));
    j.push_str(&format!("\"launcher_version\":{},", json_str(launcher_version)));
    j.push_str(&format!(
        "\"client_version\":{},",
        json_str(scan.client_version.as_deref().unwrap_or(""))
    ));
    j.push_str(&format!("\"os\":{},", json_str(std::env::consts::OS)));
    j.push_str("\"trigger\":\"auto\",");
    j.push_str(&format!(
        "\"kinds\":[{}],",
        kinds
            .iter()
            .map(|k| json_str(k.as_str()))
            .collect::<Vec<_>>()
            .join(",")
    ));
    j.push_str("\"problems\":[");
    for (i, p) in scan.problems.iter().enumerate() {
        if i > 0 {
            j.push(',');
        }
        j.push_str(&format!(
            "{{\"kind\":{},\"ts\":{},\"category\":{},\"text\":{},\"count\":{}}}",
            json_str(p.kind.as_str()),
            json_str(&p.ts),
            json_str(&p.category),
            json_str(&p.text),
            p.count
        ));
    }
    j.push_str("],");
    j.push_str(&format!("\"log_tail\":{},", json_str(&scan.context.join("\n"))));
    match &scan.crash_log {
        Some(c) => j.push_str(&format!("\"crash_log\":{}", json_str(c))),
        None => j.push_str("\"crash_log\":null"),
    }
    j.push('}');
    while j.len() > MAX_REPORT_BYTES {
        // Too big: drop the context, then the crash log tail.
        let mut smaller = scan.clone();
        if !smaller.context.is_empty() {
            let keep = smaller.context.len() / 2;
            smaller.context.drain(..smaller.context.len() - keep);
        } else if smaller.crash_log.is_some() {
            smaller.crash_log = None;
        } else {
            smaller.problems.truncate(smaller.problems.len() / 2);
        }
        return build_report(&smaller, report_id, launcher_version, now);
    }
    Some(j)
}

/// Folder holding reports waiting to be sent.
pub fn queue_dir(app_dir: &Path) -> PathBuf {
    app_dir.join("bug-reports").join("queue")
}

/// Saves a report in the queue, keeping at most [`MAX_QUEUED`] (oldest dropped).
pub fn enqueue(app_dir: &Path, report_id: &str, json: &str) -> std::io::Result<PathBuf> {
    let dir = queue_dir(app_dir);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{report_id}.json"));
    let tmp = dir.join(format!("{report_id}.json.tmp"));
    fs::write(&tmp, json)?;
    fs::rename(&tmp, &path)?;
    let mut all = queued(app_dir);
    while all.len() > MAX_QUEUED {
        let _ = fs::remove_file(all.remove(0));
    }
    Ok(path)
}

/// Queued reports, oldest first.
pub fn queued(app_dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(queue_dir(app_dir)) else {
        return Vec::new();
    };
    let mut v: Vec<(SystemTime, PathBuf)> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| {
            let m = fs::symlink_metadata(&p).ok()?;
            (m.is_file() && m.len() as usize <= MAX_REPORT_BYTES)
                .then(|| (m.modified().unwrap_or(UNIX_EPOCH), p))
        })
        .collect();
    v.sort();
    v.into_iter().map(|(_, p)| p).collect()
}

/// Deletes every queued report (used when the player turns reports off).
pub fn clear_queue(app_dir: &Path) {
    for p in queued(app_dir) {
        let _ = fs::remove_file(p);
    }
}

/// What one background run did.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RunOutcome {
    /// Problems found in this run.
    pub found: usize,
    pub sent: usize,
    pub still_queued: usize,
    pub error: Option<String>,
}

/// Looks for new problems, queues a report and sends every queued one. Call on a worker thread
/// and only when the player said yes.
pub fn run_once(
    app_dir: &Path,
    log_files: &[PathBuf],
    crash_logs: &[PathBuf],
    send: &dyn Fn(&str) -> Result<(), String>,
) -> RunOutcome {
    let mut out = RunOutcome::default();
    let mut settings = BugReportSettings::load(app_dir);
    if settings.consent != Consent::Yes {
        return out;
    }
    let s = scan(&settings, log_files, crash_logs, &own_names());
    out.found = s.problems.len();
    let id = new_report_id();
    if let Some(json) = build_report(
        &s,
        &id,
        env!("CARGO_PKG_VERSION"),
        &utc_ts(SystemTime::now()),
    ) && let Err(e) = enqueue(app_dir, &id, &json)
    {
        out.error = Some(format!("couldn't save the report: {e}"));
    }
    settings.last_log_ts = s.newest_ts;
    settings.last_crash_mtime = s.newest_crash_mtime;
    // Another window may have changed the answer meanwhile: keep that answer.
    settings.consent = BugReportSettings::load(app_dir).consent;
    let _ = settings.save(app_dir);
    if settings.consent != Consent::Yes {
        clear_queue(app_dir);
        return out;
    }
    for p in queued(app_dir) {
        let Ok(json) = fs::read_to_string(&p) else {
            let _ = fs::remove_file(&p);
            continue;
        };
        match send(&json) {
            Ok(()) => {
                let _ = fs::remove_file(&p);
                out.sent += 1;
            }
            Err(e) => {
                out.error = Some(e);
                break;
            }
        }
    }
    out.still_queued = queued(app_dir).len();
    out
}

/// Sends one report to [`BUG_REPORT_URL`].
pub fn send_report(json: &str) -> Result<(), String> {
    crate::winhttp::https_post_json(
        BUG_REPORT_URL,
        BUG_REPORT_HOSTS,
        json.as_bytes(),
        Duration::from_secs(20),
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// The newest crash log's modified time (so turning reports on doesn't send an old crash).
pub fn newest_mtime(paths: &[PathBuf]) -> u64 {
    paths.iter().filter_map(|p| mtime_secs(p)).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("am-bugrep-{name}-{}", new_report_id()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn settings_round_trip_and_default_is_ask() {
        assert_eq!(BugReportSettings::parse("").consent, Consent::Ask);
        let mut s = BugReportSettings::default();
        s.set_consent(true, "2026-12-17T14:00:00.000Z", 5);
        let back = BugReportSettings::parse(&s.to_text());
        assert_eq!(back, s);
        assert_eq!(back.consent, Consent::Yes);
        s.set_consent(false, "x", 0);
        assert_eq!(BugReportSettings::parse(&s.to_text()).consent, Consent::No);
    }

    #[test]
    fn classifies_script_native_nui_and_crash_lines() {
        assert_eq!(
            classify("script", "[shop] SCRIPT ERROR: @shop/client.lua:12: attempt to index a nil value"),
            Some(ProblemKind::Script)
        );
        assert_eq!(classify("script", "[shop] ERROR: boom"), Some(ProblemKind::Script));
        assert_eq!(classify("script", "[shop] stopped: watchdog"), Some(ProblemKind::Script));
        assert_eq!(classify("script", "[shop] payment error happened"), None);
        assert_eq!(classify("script", "[shop] hello"), None);
        assert_eq!(classify("native_call_refused", "0x1234"), Some(ProblemKind::Native));
        assert_eq!(classify("native_notify_unresolved", "a,b"), Some(ProblemKind::Native));
        assert_eq!(classify("native_notify", "route=x"), None);
        assert_eq!(classify("nui_mount_err", "resource=x"), Some(ProblemKind::Nui));
        assert_eq!(classify("nui_asset_refused", "url=x"), Some(ProblemKind::Nui));
        assert_eq!(classify("nui_attach", "ok"), None);
        assert_eq!(
            classify("boot", "[americasm-panic] sha=abc thread=main at x.rs:1:2: oops"),
            Some(ProblemKind::Crash)
        );
        assert_eq!(classify("connect_error", "endpoint=x err=y"), None);
    }

    #[test]
    fn anonymises_ips_ids_users_and_names() {
        let own = vec!["LucasPC".to_owned(), "lucas".to_owned()];
        let line = r"C:\Users\Lucas\AppData endpoint=192.168.1.20:30120 peer=8.8.8.8 name=Bob token=abc key=7f3a9c2e7f3a9c2e7f3a9c2e7f3a9c2e7f3a host LucasPC discord=123456789012345678 mail a.b@c.se ok 127.0.0.1";
        let out = anonymise(line, &own);
        for bad in ["Lucas", "lucas", "192.168", "8.8.8.8", "Bob", "abc", "7f3a9c2e7f3a9c2e7f3a", "123456789012345678", "a.b@c.se"] {
            assert!(!out.contains(bad), "{bad} left in {out}");
        }
        assert!(out.contains("127.0.0.1"));
        assert!(out.contains("ok"));
        // Versions and plain numbers stay.
        assert_eq!(anonymise("v3.5.0 took 12ms", &[]), "v3.5.0 took 12ms");
    }

    #[test]
    fn scan_finds_only_new_problems_and_dedupes() {
        let d = tmp("scan");
        let log = d.join("americasm.log");
        fs::write(
            &log,
            "[2026-12-17T10:00:00.000Z] [v3.5.0 proto=7] [script] [old] ERROR: before consent\n\
             [2026-12-17T12:00:00.000Z] [v3.5.0 proto=7] [world_ready] ok\n\
             [2026-12-17T12:00:01.000Z] [v3.5.0 proto=7] [script] [shop] ERROR: nil at line 12\n\
             [2026-12-17T12:00:02.000Z] [v3.5.0 proto=7] [script] [shop] ERROR: nil at line 13\n\
             [2026-12-17T12:00:03.000Z] [v3.5.0 proto=7] [nui_mount_err] resource=hud url=x err=404\n\
             [2026-12-17T12:00:04.000Z] [v3.5.0 proto=7] [native_call_refused] 0xDEAD by peer 8.8.4.4\n",
        )
        .unwrap();
        let st = BugReportSettings {
            consent: Consent::Yes,
            last_log_ts: "2026-12-17T11:00:00.000Z".to_owned(),
            last_crash_mtime: 0,
        };
        let s = scan(&st, &[log.clone()], &[], &[]);
        assert_eq!(s.problems.len(), 3, "{:?}", s.problems);
        assert_eq!(s.problems[0].count, 2);
        assert_eq!(s.problems[0].kind, ProblemKind::Script);
        assert_eq!(s.client_version.as_deref(), Some("3.5.0"));
        assert_eq!(s.newest_ts, "2026-12-17T12:00:04.000Z");
        assert!(!s.context.iter().any(|l| l.contains("before consent")));
        assert!(!s.context.iter().any(|l| l.contains("8.8.4.4")));
        let json = build_report(&s, "abc", "3.5.0", "2026-12-17T12:01:00.000Z").unwrap();
        assert!(json.starts_with("{\"schema\":\"americasm.bugreport/1\""));
        assert!(json.contains("\"kinds\":[\"script\",\"native\",\"nui\"]"));
        // Nothing new the second time.
        let st2 = BugReportSettings {
            last_log_ts: s.newest_ts.clone(),
            ..st
        };
        assert!(scan(&st2, &[log], &[], &[]).problems.is_empty());
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn new_crash_log_is_a_crash_problem_once() {
        let d = tmp("crash");
        let c = d.join("asi-crash.log");
        fs::write(&c, "[americasm-veh] unhandled process terminating exception=0xC0000005\n").unwrap();
        let st = BugReportSettings {
            consent: Consent::Yes,
            ..BugReportSettings::default()
        };
        let s = scan(&st, &[], &[c.clone()], &[]);
        assert_eq!(s.problems[0].kind, ProblemKind::Crash);
        assert!(s.crash_log.is_some());
        let st2 = BugReportSettings {
            last_crash_mtime: s.newest_crash_mtime,
            ..st
        };
        assert!(scan(&st2, &[], &[c], &[]).problems.is_empty());
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn run_once_queues_sends_and_respects_consent() {
        let d = tmp("run");
        let app = d.join("app");
        let log = d.join("americasm.log");
        fs::write(
            &log,
            "[2026-12-17T12:00:01.000Z] [v3.5.0 proto=7] [script] [shop] ERROR: boom\n",
        )
        .unwrap();
        // No answer yet: nothing happens.
        let r = run_once(&app, &[log.clone()], &[], &|_| Ok(()));
        assert_eq!(r, RunOutcome::default());
        let mut s = BugReportSettings::default();
        s.set_consent(true, "2026-12-17T11:00:00.000Z", 0);
        s.save(&app).unwrap();
        // Send fails: report stays queued.
        let r = run_once(&app, &[log.clone()], &[], &|_| Err("offline".into()));
        assert_eq!((r.found, r.sent, r.still_queued), (1, 0, 1));
        // Next start sends it; the line isn't reported twice.
        let sent = std::cell::RefCell::new(Vec::new());
        let r = run_once(&app, &[log], &[], &|j| {
            sent.borrow_mut().push(j.to_owned());
            Ok(())
        });
        assert_eq!((r.found, r.sent, r.still_queued), (0, 1, 0));
        assert!(sent.borrow()[0].contains("ERROR: boom"));
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn utc_ts_matches_log_format() {
        let t = UNIX_EPOCH + Duration::from_millis(1_797_516_000_123);
        let s = utc_ts(t);
        assert!(is_log_ts(&s), "{s}");
        assert_eq!(&s[..4], "2026");
    }
}
