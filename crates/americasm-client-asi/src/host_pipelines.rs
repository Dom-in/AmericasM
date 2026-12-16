//! How far the host is with building the game's graphics pipelines.
//!
//! A first start on a fresh install (or after a driver or host update) builds tens of
//! thousands of pipelines before the game starts its scripts, so the join sits on "Loading the
//! world" for minutes or longer. The host (VODKA) writes its count of pipelines still being
//! made to its log, which the launcher saves as `americasm-play.log` beside our own log. This
//! reads the end of that file every few seconds while the loading screen asks, so the screen
//! can show real progress instead of a bar that looks stuck at 94%, and can say when the PC is
//! short of free memory (the host then builds with one or two workers, many times slower).

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// File name the launcher gives the host's output.
pub const PLAY_LOG_FILENAME: &str = "americasm-play.log";

/// How much of the end of the file is read each time.
const TAIL_BYTES: u64 = 96 * 1024;

/// How often the file is read while someone asks.
const POLL_EVERY: Duration = Duration::from_secs(2);

/// The reader stops when nobody has asked for this long (the player is in the world).
const IDLE_AFTER: Duration = Duration::from_secs(10);

/// Free physical memory below which the host throttles its pipeline workers.
pub const LOW_MEMORY_MB: u64 = 2048;

/// Fewer pipelines than this left is not worth a line on the loading screen.
pub const SHOW_FROM: u64 = 300;

/// What the host last said about its pipeline build.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PipelineBuild {
    /// Pipelines still being made, from the newest line that says it.
    pub remaining: u64,
    /// The most that were waiting at once in this run.
    pub peak: u64,
    /// The host's newest free physical memory reading, in MB.
    pub free_ram_mb: Option<u64>,
}

impl PipelineBuild {
    /// Share of the build done, 0..=100.
    pub fn done_pct(&self) -> u8 {
        if self.peak == 0 {
            return 100;
        }
        let done = self.peak.saturating_sub(self.remaining.min(self.peak));
        ((done * 100) / self.peak).min(100) as u8
    }

    /// Whether the build is big enough to explain the wait.
    pub fn building(&self) -> bool {
        self.remaining >= SHOW_FROM
    }

    /// Whether the host said the PC is short of free memory.
    pub fn low_memory(&self) -> bool {
        self.free_ram_mb.is_some_and(|mb| mb < LOW_MEMORY_MB)
    }
}

/// The numbers the newest lines of the host's log carry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TailReading {
    pub remaining: Option<u64>,
    pub free_ram_mb: Option<u64>,
}

/// The number written just before `marker` (`(80739 being made)`).
fn number_before(line: &str, marker: &str) -> Option<u64> {
    let end = line.rfind(marker)?;
    let head = line[..end].trim_end();
    let digits_start = head
        .rfind(|c: char| !c.is_ascii_digit())
        .map_or(0, |i| i + 1);
    head[digits_start..].parse().ok()
}

/// The number written just after `key` (`pc_ram_free_mb=377`).
fn number_after(line: &str, key: &str) -> Option<u64> {
    let start = line.rfind(key)? + key.len();
    let rest = &line[start..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

/// Reads the newest pipeline count and free-memory figure from the end of the host's log.
pub fn parse_tail(text: &str) -> TailReading {
    let mut out = TailReading::default();
    for line in text.lines().rev() {
        if out.remaining.is_none()
            && line.contains("being made")
            && let Some(n) = number_before(line, " being made")
        {
            out.remaining = Some(n);
        }
        if out.free_ram_mb.is_none() {
            out.free_ram_mb = number_after(line, "pc_ram_free_mb=")
                .or_else(|| number_after(line, "avail_phys_mb="))
                .or_else(|| number_after(line, "avail_phys_mb=Some("));
        }
        if out.remaining.is_some() && out.free_ram_mb.is_some() {
            break;
        }
    }
    out
}

/// Folds a new reading into what is known.
pub fn fold(prev: Option<PipelineBuild>, reading: TailReading) -> Option<PipelineBuild> {
    let remaining = reading.remaining?;
    let mut b = prev.unwrap_or_default();
    b.remaining = remaining;
    b.peak = b.peak.max(remaining);
    if reading.free_ram_mb.is_some() {
        b.free_ram_mb = reading.free_ram_mb;
    }
    Some(b)
}

fn read_tail(path: &Path) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES)))
        .ok()?;
    let mut buf = Vec::with_capacity(TAIL_BYTES as usize);
    f.take(TAIL_BYTES).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn play_log_paths() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = crate::diag_log::log_dirs()
        .into_iter()
        .map(|d| d.join(PLAY_LOG_FILENAME))
        .collect();
    out.dedup();
    out
}

struct State {
    build: Option<PipelineBuild>,
    asked_at: Option<Instant>,
}

static STATE: Mutex<State> = Mutex::new(State {
    build: None,
    asked_at: None,
});
static READER_RUNNING: AtomicBool = AtomicBool::new(false);
/// The build as a game reported it to the AmericasM menu window, which has no host log to read.
static REPORTED: Mutex<Option<Option<PipelineBuild>>> = Mutex::new(None);

/// The menu window: the build its game reports stands in for the host log.
pub fn set_reported(build: Option<PipelineBuild>) {
    if let Ok(mut slot) = REPORTED.lock() {
        *slot = Some(build);
    }
}

fn reader_loop() {
    let mut logged_peak = 0u64;
    loop {
        let paths = play_log_paths();
        let newest = paths
            .iter()
            .filter_map(|p| {
                let modified = std::fs::metadata(p).and_then(|m| m.modified()).ok()?;
                Some((modified, p))
            })
            .max_by_key(|(m, _)| *m)
            .map(|(_, p)| p.clone());
        let reading = newest
            .as_deref()
            .and_then(read_tail)
            .map(|t| parse_tail(&t));
        let idle = {
            let Ok(mut st) = STATE.lock() else {
                break;
            };
            if let Some(r) = reading {
                st.build = fold(st.build, r).or(st.build);
            }
            if let Some(b) = st.build
                && b.peak >= SHOW_FROM
                && b.peak > logged_peak
            {
                logged_peak = b.peak;
                crate::diag_log::log(
                    "pipeline_build",
                    &format!(
                        "remaining={} peak={} free_ram_mb={:?}",
                        b.remaining, b.peak, b.free_ram_mb
                    ),
                );
            }
            st.asked_at.is_none_or(|t| t.elapsed() > IDLE_AFTER)
        };
        if idle {
            break;
        }
        std::thread::sleep(POLL_EVERY);
    }
    READER_RUNNING.store(false, Ordering::Release);
}

/// The newest known state of the host's pipeline build. Starts (or keeps) the reader going;
/// it stops by itself once nobody has asked for a few seconds.
pub fn snapshot() -> Option<PipelineBuild> {
    if let Ok(slot) = REPORTED.lock()
        && let Some(reported) = *slot
    {
        return reported;
    }
    let build = {
        let Ok(mut st) = STATE.lock() else {
            return None;
        };
        st.asked_at = Some(Instant::now());
        st.build
    };
    if !READER_RUNNING.swap(true, Ordering::AcqRel)
        && std::thread::Builder::new()
            .name("americasm-pipeline-progress".to_owned())
            .spawn(reader_loop)
            .is_err()
    {
        READER_RUNNING.store(false, Ordering::Release);
    }
    build
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
\x1b[2m2026-12-15T22:29:18.578392Z\x1b[0m \x1b[32m INFO\x1b[0m larp_gpu::host: 30.0 fps, 33.3 ms/frame (0.1 ms preparing), 1 draws/frame; dropped per frame: 0 without a host pipeline (80733 being made), 0 indirect executions
2026-12-15T22:29:19.176967Z  INFO larp_gpu::cardmem: card memory summary pools=Textures 406 ram_mb=24541 committed_mb=9728 pc_ram_free_mb=510 pc_commit_free_mb=42794
2026-12-15T22:36:22.438768Z  INFO larp_gpu::host: 30.0 fps, 33.3 ms/frame; dropped per frame: 0 without a host pipeline (15635 being made), 0 indirect executions
2026-12-15T22:36:25.655291Z  WARN larp_gpu::pipeline::host: host root signature: said once
";

    #[test]
    fn reads_the_newest_count_and_free_memory_from_the_host_log() {
        let r = parse_tail(SAMPLE);
        assert_eq!(r.remaining, Some(15635));
        assert_eq!(r.free_ram_mb, Some(510));
    }

    #[test]
    fn reads_the_throttle_warning_memory_figure() {
        let line = "WARN larp_gpu::pipeline::make: host pipeline workers: low Windows memory headroom, throttling bulk compile avail_commit_mb=42190 avail_phys_mb=977 workers=1";
        assert_eq!(parse_tail(line).free_ram_mb, Some(977));
        let start = "host pipeline workers: started workers=3 avail_phys_mb=Some(6054)";
        assert_eq!(parse_tail(start).free_ram_mb, Some(6054));
    }

    #[test]
    fn progress_follows_the_peak() {
        let a = fold(
            None,
            TailReading {
                remaining: Some(80_000),
                free_ram_mb: Some(400),
            },
        )
        .unwrap();
        assert_eq!(a.done_pct(), 0);
        assert!(a.building() && a.low_memory());
        let b = fold(
            Some(a),
            TailReading {
                remaining: Some(20_000),
                free_ram_mb: None,
            },
        )
        .unwrap();
        assert_eq!(b.peak, 80_000);
        assert_eq!(b.done_pct(), 75);
        assert_eq!(b.free_ram_mb, Some(400));
        let c = fold(
            Some(b),
            TailReading {
                remaining: Some(12),
                free_ram_mb: Some(9000),
            },
        )
        .unwrap();
        assert!(!c.building() && !c.low_memory());
    }

    #[test]
    fn a_log_without_counts_changes_nothing() {
        assert_eq!(parse_tail("nothing here\n"), TailReading::default());
        assert_eq!(fold(None, TailReading::default()), None);
    }
}
