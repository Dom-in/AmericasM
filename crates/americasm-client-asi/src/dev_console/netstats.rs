//! Network rates for `netgraph`, the `net_statsFile` CSV writer, the client CPU sampler for
//! `cl_drawperf` and the rate limit of `netEventLog` lines.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Running totals read from the transport.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct NetCounters {
    pub rx_bytes: u64,
    pub rx_packets: u64,
    pub tx_bytes: u64,
    pub tx_packets: u64,
}

/// Per-second rates over the last window.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct NetRates {
    pub in_packets: f32,
    pub out_packets: f32,
    pub in_bytes: f32,
    pub out_bytes: f32,
}

/// Turns running totals into per-second rates once per [`NetRateTracker::WINDOW`].
#[derive(Clone, Debug, Default)]
pub struct NetRateTracker {
    last: Option<(Instant, NetCounters)>,
    rates: NetRates,
}

impl NetRateTracker {
    pub const WINDOW: Duration = Duration::from_secs(1);

    pub fn new() -> Self {
        Self::default()
    }

    pub fn rates(&self) -> NetRates {
        self.rates
    }

    /// Records totals at `now`. Returns the new rates when a window closed. Totals that went
    /// down (a new session) start a new window.
    pub fn sample(&mut self, now: Instant, counters: NetCounters) -> Option<NetRates> {
        let Some((t0, c0)) = self.last else {
            self.last = Some((now, counters));
            return None;
        };
        if counters.rx_bytes < c0.rx_bytes
            || counters.tx_bytes < c0.tx_bytes
            || counters.rx_packets < c0.rx_packets
            || counters.tx_packets < c0.tx_packets
        {
            self.last = Some((now, counters));
            self.rates = NetRates::default();
            return None;
        }
        let dt = now.saturating_duration_since(t0);
        if dt < Self::WINDOW {
            return None;
        }
        let secs = dt.as_secs_f32();
        self.rates = NetRates {
            in_packets: (counters.rx_packets - c0.rx_packets) as f32 / secs,
            out_packets: (counters.tx_packets - c0.tx_packets) as f32 / secs,
            in_bytes: (counters.rx_bytes - c0.rx_bytes) as f32 / secs,
            out_bytes: (counters.tx_bytes - c0.tx_bytes) as f32 / secs,
        };
        self.last = Some((now, counters));
        Some(self.rates)
    }
}

/// One CSV row of `net_statsFile`.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct StatsRow {
    pub unix_ms: u64,
    pub ping_ms: u32,
    pub loss_pct: f32,
    pub rates: NetRates,
    pub fps: u32,
}

pub const CSV_HEADER: &str =
    "unix_ms,ping_ms,loss_pct,in_packets_s,out_packets_s,in_bytes_s,out_bytes_s,fps";

impl StatsRow {
    pub fn to_csv(&self) -> String {
        format!(
            "{},{},{:.2},{:.1},{:.1},{:.0},{:.0},{}",
            self.unix_ms,
            self.ping_ms,
            if self.loss_pct.is_finite() {
                self.loss_pct
            } else {
                0.0
            },
            self.rates.in_packets,
            self.rates.out_packets,
            self.rates.in_bytes,
            self.rates.out_bytes,
            self.fps
        )
    }
}

/// Checks a `net_statsFile` name: a plain `name.csv`, no folders.
pub fn validate_stats_file_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    let stem_ok = name.len() > 4
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        && !name.starts_with('.');
    // Windows opens a device, not a file, for these names with any extension (`NUL.csv`).
    let base = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((base.starts_with("COM") || base.starts_with("LPT"))
            && base.len() == 4
            && base.as_bytes()[3].is_ascii_digit());
    if !stem_ok || reserved || !name.to_ascii_lowercase().ends_with(".csv") || name.contains("..") {
        return Err(format!(
            "'{name}' is not a valid file name: use a plain name ending in .csv (letters, digits, _ - .)"
        ));
    }
    Ok(name.to_owned())
}

/// Appends rows to a CSV on its own thread, so the game thread never waits on the disk.
pub struct CsvStatsSink {
    path: PathBuf,
    tx: mpsc::Sender<String>,
}

impl CsvStatsSink {
    /// Opens (appends to) `<data_mp>/<name>` and writes the header to a new file.
    pub fn open(data_mp: &Path, name: &str) -> io::Result<Self> {
        let name = validate_stats_file_name(name)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let path = crate::sp_isolation::guard_mp_write_path_io(&data_mp.join(&name))?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let is_new = fs::metadata(&path).map(|m| m.len() == 0).unwrap_or(true);
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;
        if is_new {
            writeln!(file, "{CSV_HEADER}")?;
        }
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::Builder::new()
            .name("americasm-netstats-csv".to_owned())
            .spawn(move || {
                let mut file = io::BufWriter::new(file);
                while let Ok(line) = rx.recv() {
                    if writeln!(file, "{line}").is_err() || file.flush().is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self { path, tx })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Queues one row. `false` once the writer stopped (disk error).
    pub fn write(&self, row: &StatsRow) -> bool {
        self.tx.send(row.to_csv()).is_ok()
    }
}

/// Share of the machine's CPU time this process used between two samples.
#[derive(Debug, Default)]
pub struct CpuSampler {
    last: Option<(Instant, u64)>,
    value: Option<f32>,
}

impl CpuSampler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Process CPU in percent of all cores; `None` until two samples a quarter second apart.
    pub fn sample(&mut self, now: Instant) -> Option<f32> {
        let cpu_100ns = process_cpu_time_100ns()?;
        if let Some((t0, c0)) = self.last {
            let wall = now.saturating_duration_since(t0);
            if wall < Duration::from_millis(250) {
                return self.value;
            }
            let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
            let used_secs = cpu_100ns.saturating_sub(c0) as f64 / 10_000_000.0;
            let pct = (used_secs / wall.as_secs_f64() / cores * 100.0).clamp(0.0, 100.0);
            self.value = Some(pct as f32);
        }
        self.last = Some((now, cpu_100ns));
        self.value
    }
}

#[cfg(windows)]
fn process_cpu_time_100ns() -> Option<u64> {
    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
        fn GetProcessTimes(
            process: *mut core::ffi::c_void,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
    }
    let (mut c, mut e, mut k, mut u) = (
        FileTime::default(),
        FileTime::default(),
        FileTime::default(),
        FileTime::default(),
    );
    // SAFETY: the pseudo handle of this process and four writable FILETIMEs.
    let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u) };
    if ok == 0 {
        return None;
    }
    let as_u64 = |f: &FileTime| (u64::from(f.high) << 32) | u64::from(f.low);
    Some(as_u64(&k).saturating_add(as_u64(&u)))
}

#[cfg(not(windows))]
fn process_cpu_time_100ns() -> Option<u64> {
    None
}

/// Lets through at most `per_second` `netEventLog` lines a second and counts the rest.
#[derive(Debug, Default)]
pub struct LineLimiter {
    window_start: Option<Instant>,
    shown: u32,
    suppressed: u32,
}

impl LineLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// `(show_this_line, lines_suppressed_in_the_window_that_just_ended)`.
    pub fn admit(&mut self, now: Instant, per_second: u32) -> (bool, u32) {
        let mut ended = 0;
        if self
            .window_start
            .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(1))
        {
            ended = std::mem::take(&mut self.suppressed);
            self.window_start = Some(now);
            self.shown = 0;
        }
        if self.shown < per_second {
            self.shown += 1;
            (true, ended)
        } else {
            self.suppressed += 1;
            (false, ended)
        }
    }
}

/// What the runtime keeps for the console: rates, CPU sampler, the open CSV and the event line
/// limit.
#[derive(Default)]
pub struct RuntimeFeed {
    pub rates: NetRateTracker,
    pub cpu: CpuSampler,
    pub last_publish: Option<Instant>,
    pub event_lines: LineLimiter,
    csv: Option<(String, CsvStatsSink)>,
    /// A name that failed to open, not tried again until the name changes.
    csv_failed: Option<String>,
}

impl RuntimeFeed {
    /// Opens, switches or closes the CSV to match `wanted`. Returns a console line on a change.
    pub fn sync_csv(&mut self, wanted: Option<&str>, data_mp: &Path) -> Option<String> {
        let current = self.csv.as_ref().map(|(n, _)| n.as_str());
        if wanted == current || (wanted.is_some() && wanted == self.csv_failed.as_deref()) {
            return None;
        }
        self.csv = None;
        self.csv_failed = None;
        let name = wanted?;
        match CsvStatsSink::open(data_mp, name) {
            Ok(sink) => {
                let line = format!("net_statsFile: writing {}", sink.path().display());
                self.csv = Some((name.to_owned(), sink));
                Some(line)
            }
            Err(e) => {
                self.csv_failed = Some(name.to_owned());
                Some(format!(
                    "ERROR: net_statsFile {name} could not be opened: {e}"
                ))
            }
        }
    }

    /// The CSV name being written.
    pub fn csv_name(&self) -> Option<&str> {
        self.csv.as_ref().map(|(n, _)| n.as_str())
    }

    /// Writes a row to the open CSV; closes it when its writer stopped.
    pub fn write_csv(&mut self, row: &StatsRow) {
        if let Some((name, sink)) = &self.csv
            && !sink.write(row)
        {
            self.csv_failed = Some(name.clone());
            self.csv = None;
        }
    }
}

/// One `netEventLog` console line.
pub fn net_event_line(outgoing: bool, name: &str, size: usize) -> String {
    let dir = if outgoing { "OUT" } else { "IN " };
    let name: String = name.chars().filter(|c| !c.is_control()).take(96).collect();
    format!("[net] {dir} {name} ({size} B)")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counters(rx_b: u64, rx_p: u64, tx_b: u64, tx_p: u64) -> NetCounters {
        NetCounters {
            rx_bytes: rx_b,
            rx_packets: rx_p,
            tx_bytes: tx_b,
            tx_packets: tx_p,
        }
    }

    #[test]
    fn rates_are_per_second_over_the_window() {
        let mut t = NetRateTracker::new();
        let t0 = Instant::now();
        assert_eq!(t.sample(t0, counters(0, 0, 0, 0)), None);
        assert_eq!(
            t.sample(t0 + Duration::from_millis(500), counters(10, 1, 10, 1)),
            None
        );
        let r = t
            .sample(t0 + Duration::from_secs(2), counters(4000, 60, 2000, 40))
            .expect("window closed");
        assert_eq!(r.in_bytes, 2000.0);
        assert_eq!(r.in_packets, 30.0);
        assert_eq!(r.out_bytes, 1000.0);
        assert_eq!(r.out_packets, 20.0);
        assert_eq!(t.rates(), r);
        // A new session resets the totals: no negative rates.
        assert_eq!(
            t.sample(t0 + Duration::from_secs(3), counters(5, 1, 5, 1)),
            None
        );
        assert_eq!(t.rates(), NetRates::default());
    }

    #[test]
    fn csv_rows_match_the_header() {
        let row = StatsRow {
            unix_ms: 1_700_000_000_000,
            ping_ms: 42,
            loss_pct: 1.25,
            rates: NetRates {
                in_packets: 30.0,
                out_packets: 20.5,
                in_bytes: 2048.4,
                out_bytes: 1000.0,
            },
            fps: 60,
        };
        let line = row.to_csv();
        assert_eq!(line, "1700000000000,42,1.25,30.0,20.5,2048,1000,60");
        assert_eq!(
            line.split(',').count(),
            CSV_HEADER.split(',').count(),
            "row and header columns"
        );
        let nan = StatsRow {
            loss_pct: f32::NAN,
            ..row
        };
        assert!(nan.to_csv().contains(",0.00,"));
    }

    #[test]
    fn stats_file_names_stay_inside_the_data_folder() {
        assert_eq!(validate_stats_file_name(" net.csv ").unwrap(), "net.csv");
        assert!(validate_stats_file_name("run-2.CSV").is_ok());
        for bad in [
            "",
            ".csv",
            "net.txt",
            "../net.csv",
            "a/net.csv",
            r"a\net.csv",
            "C:net.csv",
            "net..csv",
            ".hidden.csv",
        ] {
            assert!(validate_stats_file_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn stats_file_names_refuse_windows_device_names() {
        for bad in [
            "CON.csv",
            "nul.csv",
            "Aux.csv",
            "prn.CSV",
            "COM1.csv",
            "com9.csv",
            "LPT1.csv",
            "lpt9.csv",
            "NUL.txt.csv",
            "con.stats.csv",
        ] {
            assert!(validate_stats_file_name(bad).is_err(), "{bad}");
        }
        for ok in [
            "console.csv",
            "nuls.csv",
            "com10.csv",
            "lpt.csv",
            "auxx.csv",
        ] {
            assert!(validate_stats_file_name(ok).is_ok(), "{ok}");
        }
    }

    #[test]
    fn csv_sink_writes_header_once_and_appends_rows() {
        let dir = std::env::temp_dir().join(format!(
            "americasm_netstats_csv_{}_{}",
            std::process::id(),
            line!()
        ));
        let data_mp = dir.join("data-mp");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&data_mp).unwrap();
        let row = StatsRow {
            unix_ms: 1,
            ping_ms: 2,
            ..StatsRow::default()
        };
        {
            let sink = CsvStatsSink::open(&data_mp, "net.csv").unwrap();
            assert!(sink.write(&row));
            assert!(sink.write(&row));
        }
        {
            let sink = CsvStatsSink::open(&data_mp, "net.csv").unwrap();
            assert!(sink.write(&row));
        }
        let path = data_mp.join("net.csv");
        let mut text = String::new();
        for _ in 0..200 {
            text = fs::read_to_string(&path).unwrap_or_default();
            if text.lines().count() >= 4 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], CSV_HEADER);
        assert_eq!(lines.len(), 4, "{text}");
        assert!(lines[1..].iter().all(|l| *l == row.to_csv()));
        assert!(CsvStatsSink::open(&data_mp, "../escape.csv").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn runtime_feed_opens_switches_and_closes_the_csv() {
        let dir = std::env::temp_dir().join(format!(
            "americasm_netstats_feed_{}_{}",
            std::process::id(),
            line!()
        ));
        let data_mp = dir.join("data-mp");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&data_mp).unwrap();
        let mut feed = RuntimeFeed::default();
        assert_eq!(feed.sync_csv(None, &data_mp), None);
        let msg = feed.sync_csv(Some("a.csv"), &data_mp).unwrap();
        assert!(msg.starts_with("net_statsFile: writing"), "{msg}");
        assert_eq!(feed.csv_name(), Some("a.csv"));
        assert_eq!(feed.sync_csv(Some("a.csv"), &data_mp), None, "no change");
        feed.write_csv(&StatsRow::default());
        assert!(feed.sync_csv(Some("b.csv"), &data_mp).is_some());
        assert_eq!(feed.csv_name(), Some("b.csv"));
        let err = feed.sync_csv(Some("../bad.csv"), &data_mp).unwrap();
        assert!(err.starts_with("ERROR:"), "{err}");
        assert_eq!(
            feed.sync_csv(Some("../bad.csv"), &data_mp),
            None,
            "failed name not retried"
        );
        assert_eq!(feed.csv_name(), None);
        assert!(data_mp.join("a.csv").is_file() && data_mp.join("b.csv").is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn line_limiter_counts_what_it_drops() {
        let mut l = LineLimiter::new();
        let t0 = Instant::now();
        assert_eq!(l.admit(t0, 2), (true, 0));
        assert_eq!(l.admit(t0, 2), (true, 0));
        assert_eq!(l.admit(t0, 2), (false, 0));
        assert_eq!(l.admit(t0, 2), (false, 0));
        assert_eq!(l.admit(t0 + Duration::from_secs(1), 2), (true, 2));
    }

    #[test]
    fn net_event_lines_show_direction_name_and_size() {
        assert_eq!(
            net_event_line(true, "shop:buy", 12),
            "[net] OUT shop:buy (12 B)"
        );
        assert_eq!(net_event_line(false, "a\nb", 0), "[net] IN  ab (0 B)");
    }

    #[test]
    fn cpu_sampler_reports_a_bounded_share() {
        let mut s = CpuSampler::new();
        let t0 = Instant::now();
        let _ = s.sample(t0);
        let v = s.sample(t0 + Duration::from_secs(1));
        if cfg!(windows) {
            let v = v.expect("windows reports process CPU");
            assert!((0.0..=100.0).contains(&v));
        } else {
            assert_eq!(v, None);
        }
    }
}
