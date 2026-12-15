//! Test probe for the game's own ability modes: highlight mode (both sticks: loot and doors
//! glow) and focus mode. Off unless one of its two variables is set.
//!
//! The game keeps two abilities per player ped, numbered 0 and 1, and a handful of natives read
//! and change them (enabled, active, amount, disable, activate, charge). This probe logs those
//! readings and runs a list of steps, so one game run shows what a press does and which call
//! makes a mode work.
//!
//! `AMERICASM_ABILITY_PROBE` (multiplayer): `1` runs [`DEFAULT_STEPS`], anything else is a step
//! list of its own. Steps are separated by `;`:
//!
//! - `wait:MS` waits.
//! - `state` logs one reading.
//! - `watch:MS` logs a reading each time it changes, for that long.
//! - `pad:BUTTONS:MS` holds pad buttons down inside the game for that long without waiting for
//!   it, so a `watch` after it sees the press. Buttons are joined by `+`: `ls`, `rs`, `a`, `b`,
//!   `x`, `y`, `lb`, `rb`, `lt`, `rt`, `up`, `down`, `left`, `right`, `view`, `menu`, or a hex
//!   mask.
//! - `n:NATIVE:ARGS>RET` calls a native: a name from [`NATIVE_NAMES`] or a hex hash, arguments
//!   separated by `,` (`p` the player's ped, `i5` an int, `f1.5` a float, `b1` a bool, `hABCD` a
//!   hash), and what it returns (`i`, `f`, `b`; nothing when left out).
//! - `mark:TEXT` logs the text, to line a screenshot up with the log.
//! - `expect:FIELD=0|1` logs `PASS` or `FAIL`: whether `enabled0`, `enabled1`, `active0`,
//!   `active1` or `focusing` had that value at any reading of the last `watch` (or at the last
//!   `state`). This is what a scripted check of a server switch ends with.
//!
//! `AMERICASM_SP_PROBE=<file>` (singleplayer, where the rest of the client stays off): writes to
//! that file each game script the first time it runs, a reading each time it changes, and each
//! different call the game's own scripts make to the natives in [`TRACED`] (more with
//! `AMERICASM_SP_TRACE=<hash>,<hash>`), so the same presses can be compared with a game in which
//! the modes work.

use std::fmt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use crate::native_invoker::{NativeCallArgs, NativeCallContext, NativeGuid};

pub const IS_SPECIAL_ABILITY_ENABLED: u64 = 0xA062_B76B_2193_7A68;
pub const IS_SPECIAL_ABILITY_ACTIVE: u64 = 0x8256_9A0F_4E9D_DC34;
pub const GET_SPECIAL_ABILITY_AMOUNT: u64 = 0xCB46_5154_10D6_6217;
pub const SPECIAL_ABILITY_SET_DISABLED: u64 = 0x10FE_878A_519C_8447;
pub const SPECIAL_ABILITY_SET_ACTIVATE: u64 = 0xD4EA_5753_445E_BFF9;
pub const CHARGE_SPECIAL_ABILITY: u64 = 0x8C63_A232_9E25_363C;
pub const RESET_SPECIAL_ABILITY: u64 = 0x5C6F_8422_C801_AE63;
pub const FILL_SPECIAL_ABILITY_PART: u64 = 0xFBAE_C255_4BC0_3245;
pub const SET_SPECIAL_ABILITY_TYPE: u64 = 0x5FA5_23DC_FF45_CCC2;
pub const IS_PLAYER_FREE_FOCUSING: u64 = 0xF8F7_1B7D_E5AE_4019;
pub const MODIFY_INFINITE_TRAIL_VISION: u64 = 0x4FA3_C27C_D75E_C409;

/// Short names a step list can use in place of a hash.
pub const NATIVE_NAMES: &[(&str, u64)] = &[
    ("enabled", IS_SPECIAL_ABILITY_ENABLED),
    ("active", IS_SPECIAL_ABILITY_ACTIVE),
    ("amount", GET_SPECIAL_ABILITY_AMOUNT),
    ("disabled", SPECIAL_ABILITY_SET_DISABLED),
    ("activate", SPECIAL_ABILITY_SET_ACTIVATE),
    ("charge", CHARGE_SPECIAL_ABILITY),
    ("reset", RESET_SPECIAL_ABILITY),
    ("fill", FILL_SPECIAL_ABILITY_PART),
    ("type", SET_SPECIAL_ABILITY_TYPE),
    ("focusing", IS_PLAYER_FREE_FOCUSING),
    ("trail", MODIFY_INFINITE_TRAIL_VISION),
];

/// The steps `AMERICASM_ABILITY_PROBE=1` runs: both sticks as the game stands, then again with
/// both abilities enabled and charged, then each ability started by a call, then 15 seconds in
/// which keys pressed from outside show up as pad buttons.
pub const DEFAULT_STEPS: &str = "wait:8000;state;\
mark:sticks as is;pad:ls+rs:1500;watch:4000;\
n:disabled:p,i0,b0;n:disabled:p,i1,b0;state;\
n:charge:p,i0,f20,b1,b0;n:charge:p,i1,f20,b1,b0;state;\
mark:sticks after enable and charge;pad:ls+rs:1500;watch:4000;\
mark:activate 1;n:activate:p,i1;watch:5000;\
mark:activate 0;n:activate:p,i0;watch:5000;\
mark:keys by hand now;watch:15000;\
mark:done;state";

/// The two abilities a ped has.
pub const ABILITY_COUNT: usize = 2;

/// One argument of a native call.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Arg {
    /// The player's ped: two cells.
    Ped,
    Int(i32),
    Float(f32),
    Bool(bool),
    Hash(u32),
}

/// What a native call returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ret {
    Nothing,
    Int,
    Float,
    Bool,
}

/// Pad buttons and triggers held by a `pad` step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PadHold {
    pub buttons: u32,
    pub lt: bool,
    pub rt: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Wait(u64),
    State,
    Watch(u64),
    Pad(PadHold, u64),
    Native { hash: u64, args: Vec<Arg>, ret: Ret },
    Mark(String),
    Expect { field: usize, value: bool },
}

/// The flags an `expect` step can name, in the order of [`Reading::flags`].
pub const FIELDS: [&str; 5] = ["enabled0", "enabled1", "active0", "active1", "focusing"];

fn parse_expect(raw: &str) -> Option<Step> {
    let (field, value) = raw.split_once('=')?;
    let field = field.trim();
    Some(Step::Expect {
        field: FIELDS.iter().position(|f| f.eq_ignore_ascii_case(field))?,
        value: match value.trim() {
            "0" => false,
            "1" => true,
            _ => return None,
        },
    })
}

fn parse_hex_u64(raw: &str) -> Option<u64> {
    let t = raw.trim();
    let t = t
        .strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .unwrap_or(t);
    u64::from_str_radix(t, 16).ok()
}

fn parse_pad(raw: &str) -> Option<PadHold> {
    let mut hold = PadHold::default();
    for part in raw.split('+') {
        let part = part.trim();
        match part.to_ascii_lowercase().as_str() {
            "menu" => hold.buttons |= 0x0001,
            "view" => hold.buttons |= 0x0002,
            "a" => hold.buttons |= 0x0004,
            "b" => hold.buttons |= 0x0008,
            "x" => hold.buttons |= 0x0010,
            "y" => hold.buttons |= 0x0020,
            "up" => hold.buttons |= 0x0040,
            "down" => hold.buttons |= 0x0080,
            "left" => hold.buttons |= 0x0100,
            "right" => hold.buttons |= 0x0200,
            "lb" => hold.buttons |= 0x0400,
            "rb" => hold.buttons |= 0x0800,
            "ls" => hold.buttons |= 0x1000,
            "rs" => hold.buttons |= 0x2000,
            "lt" => hold.lt = true,
            "rt" => hold.rt = true,
            _ => hold.buttons |= u32::try_from(parse_hex_u64(part)?).ok()?,
        }
    }
    Some(hold)
}

fn parse_arg(raw: &str) -> Option<Arg> {
    let raw = raw.trim();
    if raw.eq_ignore_ascii_case("p") {
        return Some(Arg::Ped);
    }
    let (kind, value) = raw.split_at_checked(1)?;
    match kind {
        "i" => value.parse().ok().map(Arg::Int),
        "f" => value
            .parse::<f32>()
            .ok()
            .filter(|f| f.is_finite())
            .map(Arg::Float),
        "b" => match value {
            "0" => Some(Arg::Bool(false)),
            "1" => Some(Arg::Bool(true)),
            _ => None,
        },
        "h" => parse_hex_u64(value)
            .and_then(|h| u32::try_from(h).ok())
            .map(Arg::Hash),
        _ => None,
    }
}

fn parse_native(raw: &str) -> Option<Step> {
    let (call, ret) = match raw.rsplit_once('>') {
        Some((call, ret)) => (
            call,
            match ret.trim() {
                "i" => Ret::Int,
                "f" => Ret::Float,
                "b" => Ret::Bool,
                _ => return None,
            },
        ),
        None => (raw, Ret::Nothing),
    };
    let (name, args) = call.split_once(':').unwrap_or((call, ""));
    let name = name.trim();
    let hash = NATIVE_NAMES
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, h)| *h)
        .or_else(|| parse_hex_u64(name))
        .filter(|h| *h != 0)?;
    let args = args
        .split(',')
        .filter(|a| !a.trim().is_empty())
        .map(parse_arg)
        .collect::<Option<Vec<_>>>()?;
    // A ped takes two cells; the invoker takes 24 cells at most.
    let cells: usize = args
        .iter()
        .map(|a| if *a == Arg::Ped { 2 } else { 1 })
        .sum();
    (cells <= crate::native_invoker::MAX_SYNC_NATIVE_ARGS).then_some(Step::Native {
        hash,
        args,
        ret,
    })
}

/// Reads a step list. A step that cannot be read is an error naming it, so a typing mistake
/// never runs half a test.
pub fn parse_steps(raw: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    for part in raw.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (kind, rest) = part.split_once(':').unwrap_or((part, ""));
        let step = match kind.trim().to_ascii_lowercase().as_str() {
            "wait" => rest.trim().parse().ok().map(Step::Wait),
            "state" if rest.is_empty() => Some(Step::State),
            "watch" => rest.trim().parse().ok().map(Step::Watch),
            "pad" => rest.split_once(':').and_then(|(buttons, ms)| {
                Some(Step::Pad(parse_pad(buttons)?, ms.trim().parse().ok()?))
            }),
            "n" => parse_native(rest),
            "mark" if !rest.trim().is_empty() => Some(Step::Mark(rest.trim().to_owned())),
            "expect" => parse_expect(rest),
            _ => None,
        };
        steps.push(step.ok_or_else(|| format!("bad step `{part}`"))?);
    }
    if steps.is_empty() {
        return Err("no steps".to_owned());
    }
    Ok(steps)
}

/// The steps for a value of `AMERICASM_ABILITY_PROBE`: none when unset, empty or `0`.
pub fn steps_for(value: Option<&str>) -> Option<Result<Vec<Step>, String>> {
    let v = value?.trim();
    match v {
        "" | "0" => None,
        "1" => Some(parse_steps(DEFAULT_STEPS)),
        _ => Some(parse_steps(v)),
    }
}

/// One reading of both abilities. `None` is a native that did not answer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reading {
    pub enabled: [Option<bool>; ABILITY_COUNT],
    pub active: [Option<bool>; ABILITY_COUNT],
    pub amount: [Option<f32>; ABILITY_COUNT],
    pub focusing: Option<bool>,
    /// The pad buttons the game was given last.
    pub pad: u32,
}

impl Reading {
    /// The flags in the order of [`FIELDS`].
    pub fn flags(&self) -> [Option<bool>; 5] {
        [
            self.enabled[0],
            self.enabled[1],
            self.active[0],
            self.active[1],
            self.focusing,
        ]
    }

    /// Whether `other` differs enough to log: any flag, the pad, or an amount by a tenth.
    pub fn differs(&self, other: &Self) -> bool {
        self.enabled != other.enabled
            || self.active != other.active
            || self.focusing != other.focusing
            || self.pad != other.pad
            || self
                .amount
                .iter()
                .zip(&other.amount)
                .any(|(a, b)| match (a, b) {
                    (Some(a), Some(b)) => (a - b).abs() >= 0.1,
                    (None, None) => false,
                    _ => true,
                })
    }
}

fn flag(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "1",
        Some(false) => "0",
        None => "?",
    }
}

impl fmt::Display for Reading {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let amount = |v: Option<f32>| v.map_or_else(|| "?".to_owned(), |a| format!("{a:.1}"));
        write!(
            f,
            "enabled={}/{} active={}/{} amount={}/{} focusing={} pad={:#06x}",
            flag(self.enabled[0]),
            flag(self.enabled[1]),
            flag(self.active[0]),
            flag(self.active[1]),
            amount(self.amount[0]),
            amount(self.amount[1]),
            flag(self.focusing),
            self.pad
        )
    }
}

/// What the steps act on: the running game, or a stand-in under test.
pub trait Game {
    /// Calls a native; `None` when it is not there or the player's ped is not known.
    fn call(&mut self, hash: u64, args: &[Arg], ret: Ret) -> Option<u64>;
    fn hold_pad(&mut self, hold: PadHold, ms: u64);
    /// The pad buttons the game was given last.
    fn pad(&mut self) -> u32;
    fn log(&mut self, line: &str);
}

/// Reads both abilities through `game`.
pub fn read(game: &mut dyn Game) -> Reading {
    let mut r = Reading::default();
    for k in 0..ABILITY_COUNT {
        let args = [Arg::Ped, Arg::Int(k as i32)];
        r.enabled[k] = game
            .call(IS_SPECIAL_ABILITY_ENABLED, &args, Ret::Bool)
            .map(|v| v & 0xFF != 0);
        r.active[k] = game
            .call(IS_SPECIAL_ABILITY_ACTIVE, &args, Ret::Bool)
            .map(|v| v & 0xFF != 0);
        r.amount[k] = game
            .call(GET_SPECIAL_ABILITY_AMOUNT, &args, Ret::Float)
            .map(|v| f32::from_bits(v as u32));
    }
    r.focusing = game
        .call(IS_PLAYER_FREE_FOCUSING, &[Arg::Int(0)], Ret::Bool)
        .map(|v| v & 0xFF != 0);
    r.pad = game.pad();
    r
}

/// Most readings one `watch` step logs, so a value that flickers cannot fill the log.
const WATCH_MAX_LINES: u32 = 120;

/// Runs a step list, a little each tick.
#[derive(Debug)]
pub struct Runner {
    steps: Vec<Step>,
    next: usize,
    /// When the running `wait` or `watch` ends.
    until: Option<u64>,
    watching: bool,
    watch_lines: u32,
    last: Option<Reading>,
    /// Which flags read true, and which false, since the last `watch` or `state` began: one
    /// bit per entry of [`FIELDS`].
    seen_true: u8,
    seen_false: u8,
}

impl Runner {
    pub fn new(steps: Vec<Step>) -> Self {
        Self {
            steps,
            next: 0,
            until: None,
            watching: false,
            watch_lines: 0,
            last: None,
            seen_true: 0,
            seen_false: 0,
        }
    }

    fn note(&mut self, r: &Reading) {
        for (k, f) in r.flags().iter().enumerate() {
            match f {
                Some(true) => self.seen_true |= 1 << k,
                Some(false) => self.seen_false |= 1 << k,
                None => {}
            }
        }
    }

    pub fn done(&self) -> bool {
        self.next >= self.steps.len() && self.until.is_none()
    }

    /// Logs a reading and starts a new span for `expect`.
    fn log_reading(&mut self, game: &mut dyn Game, why: &str) {
        let r = read(game);
        game.log(&format!("{why} {r}"));
        (self.seen_true, self.seen_false) = (0, 0);
        self.note(&r);
        self.last = Some(r);
    }

    /// One tick at `now_ms`: finishes a wait, logs a watched change, then runs steps until the
    /// next one that takes time.
    pub fn step(&mut self, now_ms: u64, game: &mut dyn Game) {
        if let Some(until) = self.until {
            if self.watching {
                let r = read(game);
                self.note(&r);
                if self.watch_lines < WATCH_MAX_LINES && self.last.is_none_or(|l| l.differs(&r)) {
                    self.watch_lines += 1;
                    game.log(&format!("change {r}"));
                    self.last = Some(r);
                }
            }
            if now_ms < until {
                return;
            }
            self.until = None;
            self.watching = false;
        }
        while let Some(step) = self.steps.get(self.next).cloned() {
            self.next += 1;
            match step {
                Step::Wait(ms) => {
                    self.until = Some(now_ms + ms);
                    return;
                }
                Step::Watch(ms) => {
                    self.log_reading(game, "watch");
                    self.until = Some(now_ms + ms);
                    self.watching = true;
                    self.watch_lines = 0;
                    return;
                }
                Step::State => self.log_reading(game, "state"),
                Step::Pad(hold, ms) => {
                    game.hold_pad(hold, ms);
                    game.log(&format!(
                        "pad hold buttons={:#06x} lt={} rt={} ms={ms}",
                        hold.buttons,
                        u8::from(hold.lt),
                        u8::from(hold.rt)
                    ));
                }
                Step::Native { hash, args, ret } => {
                    let out = game.call(hash, &args, ret);
                    let shown = match (out, ret) {
                        (None, _) => "not called".to_owned(),
                        (Some(_), Ret::Nothing) => "called".to_owned(),
                        (Some(v), Ret::Int) => format!("{}", v as i32),
                        (Some(v), Ret::Float) => format!("{:.3}", f32::from_bits(v as u32)),
                        (Some(v), Ret::Bool) => format!("{}", u8::from(v & 0xFF != 0)),
                    };
                    game.log(&format!("native {hash:#018x} {args:?} -> {shown}"));
                }
                Step::Mark(text) => game.log(&format!("mark {text}")),
                Step::Expect { field, value } => {
                    let seen = if value {
                        self.seen_true
                    } else {
                        self.seen_false
                    };
                    let ok = seen & (1 << field) != 0;
                    game.log(&format!(
                        "{} expect {}={}",
                        if ok { "PASS" } else { "FAIL" },
                        FIELDS[field],
                        u8::from(value)
                    ));
                }
            }
        }
        if self.next >= self.steps.len() && self.until.is_none() {
            // Logged once: `next` moves past the end so later ticks do nothing.
            if self.next == self.steps.len() {
                self.next += 1;
                game.log("steps done");
            }
        }
    }
}

/// Lays `args` out as the game's script runtime does, with `ped` for [`Arg::Ped`].
pub fn build_args(args: &[Arg], ret: Ret, ped: Option<NativeGuid>) -> Option<NativeCallArgs> {
    let mut out = NativeCallArgs::with_returns(u32::from(ret != Ret::Nothing));
    for a in args {
        match *a {
            Arg::Ped => {
                out.push_guid(ped?);
            }
            Arg::Int(v) => {
                out.push_i32(v);
            }
            Arg::Float(v) => {
                out.push_f32(v);
            }
            Arg::Bool(v) => {
                out.push_bool(v);
            }
            Arg::Hash(v) => {
                out.push_u32(v);
            }
        }
    }
    (!out.is_overflowed()).then_some(out)
}

// ---- Multiplayer: the step list ----

struct MpProbe {
    runner: Runner,
    started: Instant,
}

static MP: Mutex<Option<MpProbe>> = Mutex::new(None);
static MP_INIT: std::sync::Once = std::sync::Once::new();

struct MpGame {
    ped: Option<NativeGuid>,
}

impl Game for MpGame {
    fn call(&mut self, hash: u64, args: &[Arg], ret: Ret) -> Option<u64> {
        let mut a = build_args(args, ret, self.ped)?;
        // SAFETY: called from `tick`, on the main script thread.
        unsafe { crate::native_invoker::invoke_sync_optional(hash, &mut a) }.map(|r| r.as_u64())
    }

    fn hold_pad(&mut self, hold: PadHold, ms: u64) {
        crate::pad_input::hold_for_test(hold.buttons, hold.lt, hold.rt, ms);
    }

    fn pad(&mut self) -> u32 {
        crate::pad_input::last_buttons()
    }

    fn log(&mut self, line: &str) {
        crate::diag_log::log("ability_probe", line);
    }
}

/// Once per script tick in the world. Does nothing unless `AMERICASM_ABILITY_PROBE` is set.
///
/// # Safety
/// Main thread only, inside the script tick. `ped` is the local player's ped handle.
pub unsafe fn tick(ped: Option<NativeGuid>, now: Instant) {
    MP_INIT.call_once(|| {
        let raw = std::env::var("AMERICASM_ABILITY_PROBE").ok();
        match steps_for(raw.as_deref()) {
            Some(Ok(steps)) => {
                crate::diag_log::log(
                    "ability_probe",
                    &format!(
                        "start steps={} pad_readings={}",
                        steps.len(),
                        crate::pad_input::readings()
                    ),
                );
                if let Ok(mut g) = MP.lock() {
                    *g = Some(MpProbe {
                        runner: Runner::new(steps),
                        started: now,
                    });
                }
            }
            Some(Err(e)) => crate::diag_log::log("ability_probe", &format!("not started: {e}")),
            None => {}
        }
    });
    let Ok(mut g) = MP.lock() else { return };
    let Some(p) = g.as_mut() else { return };
    if p.runner.done() {
        *g = None;
        return;
    }
    let now_ms = now.saturating_duration_since(p.started).as_millis() as u64;
    p.runner.step(now_ms, &mut MpGame { ped });
}

// ---- Singleplayer: watch only ----

/// The file `AMERICASM_SP_PROBE` names, when set.
pub fn sp_log_path() -> Option<&'static std::path::Path> {
    static PATH: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        std::env::var_os("AMERICASM_SP_PROBE")
            .filter(|p| !p.is_empty())
            .map(std::path::PathBuf::from)
    })
    .as_deref()
}

/// Time of day in UTC, to line the file up with the times keys were pressed.
fn utc_clock() -> String {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let s = d.as_secs() % 86_400;
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        s / 3600,
        s / 60 % 60,
        s % 60,
        d.subsec_millis()
    )
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Most lines the singleplayer file gets in one session.
const SP_MAX_LINES: u64 = 20_000;
static SP_LINES: AtomicU64 = AtomicU64::new(0);

/// Appends one line to the singleplayer file.
pub fn sp_log(line: &str) {
    use std::io::Write;
    static FILE: Mutex<Option<std::fs::File>> = Mutex::new(None);
    let Some(path) = sp_log_path() else { return };
    if SP_LINES.fetch_add(1, Ordering::Relaxed) >= SP_MAX_LINES {
        return;
    }
    let Ok(mut g) = FILE.lock() else { return };
    if g.is_none() {
        *g = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok();
    }
    if let Some(f) = g.as_mut() {
        let _ = writeln!(f, "{} {line}", utc_clock());
    }
}

/// Starts the singleplayer probe when `AMERICASM_SP_PROBE` is set: waits on its own thread for
/// the game image, finds the natives and hooks the script run call. Returns whether the thread
/// started. The rest of the client stays off.
pub fn sp_start() -> bool {
    static STARTED: std::sync::Once = std::sync::Once::new();
    if sp_log_path().is_none() {
        return false;
    }
    let mut spawned = false;
    STARTED.call_once(|| {
        spawned = std::thread::Builder::new()
            .name("americasm-sp-probe".to_owned())
            .spawn(|| {
                // The hook points into this module for the rest of the session.
                crate::runtime::pin_self_module();
                sp_log("probe thread started");
                while !crate::runtime::is_detaching() {
                    let Some(title) = crate::discovery::discover_title_in_process() else {
                        std::thread::sleep(std::time::Duration::from_millis(250));
                        continue;
                    };
                    let natives =
                        crate::native_invoker::index_title_natives(title.base, title.size);
                    // SAFETY: `title` was just found and checked in this process.
                    let hook = unsafe {
                        crate::boot_spawn::install_script_watch(title.base, &title.save_free_boot)
                    };
                    // SAFETY: the natives were indexed from this image just above.
                    let traces = unsafe { install_traces() };
                    sp_log(&format!(
                        "probe ready natives={natives} script_watch={} traces={traces}",
                        hook.is_some()
                    ));
                    // Kept for the whole session: never unhooked.
                    std::mem::forget(hook);
                    break;
                }
            })
            .is_ok();
    });
    spawned
}

/// The natives whose calls by the game's own scripts the singleplayer probe logs: name, hash,
/// and whether the first two cells are an entity (left out when telling calls apart, since the
/// same entity can come with a new handle each time).
pub const TRACED: &[(&str, u64, bool)] = &[
    ("enabled", IS_SPECIAL_ABILITY_ENABLED, true),
    ("active", IS_SPECIAL_ABILITY_ACTIVE, true),
    ("amount", GET_SPECIAL_ABILITY_AMOUNT, true),
    ("disabled", SPECIAL_ABILITY_SET_DISABLED, true),
    ("activate", SPECIAL_ABILITY_SET_ACTIVATE, true),
    ("charge", CHARGE_SPECIAL_ABILITY, true),
    ("reset", RESET_SPECIAL_ABILITY, true),
    ("fill", FILL_SPECIAL_ABILITY_PART, true),
    ("type", SET_SPECIAL_ABILITY_TYPE, true),
    ("trail", MODIFY_INFINITE_TRAIL_VISION, true),
    ("aura", 0xD7A5_B498_8971_7E51, true),
    ("mask_add", 0xEACA_FCDC_3907_E032, true),
    ("mask_add_intensity", 0xCAC3_F6CA_6A72_1426, true),
    ("mask_remove", 0x800A_CB87_A958_7917, true),
];

/// Most cells of a traced call that are logged.
const TRACE_MAX_CELLS: usize = 8;
/// Most lines one traced native gets.
const TRACE_MAX_LINES: u32 = 300;

thread_local! {
    /// The game script this thread is running, from the script run hook.
    static CURRENT_PROG: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// Set while the probe itself calls natives, so its own calls are not logged.
    static IN_PROBE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// One traced native: its name, whether it starts with an entity, and its line count.
struct Traced {
    name: String,
    lead_entity: bool,
    lines: std::sync::atomic::AtomicU32,
}

static TRACE_TABLE: std::sync::OnceLock<Vec<Traced>> = std::sync::OnceLock::new();
static TRACE_SEEN: Mutex<Option<std::collections::HashSet<u64>>> = Mutex::new(None);

/// A key for "this script made this call": the native, the script, and the cells after a
/// leading entity.
pub fn trace_key(native: usize, prog: u32, cells: &[u64], lead_entity: bool) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |v: u64| {
        h ^= v;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    };
    mix(native as u64);
    mix(u64::from(prog));
    for c in cells.iter().skip(if lead_entity { 2 } else { 0 }) {
        mix(*c);
    }
    h
}

/// The natives to trace: [`TRACED`] plus the hashes in `extra` (comma separated hex).
pub fn trace_list(extra: &str) -> Vec<(String, u64, bool)> {
    let mut out: Vec<(String, u64, bool)> = TRACED
        .iter()
        .map(|(n, h, e)| ((*n).to_owned(), *h, *e))
        .collect();
    for h in extra.split(',').filter_map(parse_hex_u64) {
        if h != 0 && !out.iter().any(|(_, x, _)| *x == h) {
            out.push((format!("{h:#018x}"), h, false));
        }
    }
    out
}

/// Entry of a traced native, called by one of the game's scripts: logs the call the first time
/// this script makes it with these values.
fn on_traced_native(regs: &mut americasm_hook::HookRegs, index: usize) {
    if IN_PROBE.with(std::cell::Cell::get) {
        return;
    }
    let Some(t) = TRACE_TABLE.get().and_then(|t| t.get(index)) else {
        return;
    };
    let ctx = regs.rcx as usize;
    if !crate::discovery::is_readable_range(ctx, 0x18) {
        return;
    }
    // SAFETY: 0x18 readable bytes checked above: the argument pointer and the two counts.
    let (args, argc) = unsafe {
        (
            (ctx as *const usize).read_unaligned(),
            ((ctx + 0x10) as *const u32).read_unaligned() as usize,
        )
    };
    let n = argc.min(TRACE_MAX_CELLS);
    let mut cells = [0u64; TRACE_MAX_CELLS];
    if n > 0 {
        if !crate::discovery::is_readable_range(args, n * 8) {
            return;
        }
        for (k, c) in cells.iter_mut().enumerate().take(n) {
            // SAFETY: `n` cells readable, checked above.
            *c = unsafe { ((args + k * 8) as *const u64).read_unaligned() };
        }
    }
    let prog = CURRENT_PROG.with(std::cell::Cell::get);
    let key = trace_key(index, prog, &cells[..n], t.lead_entity);
    {
        let Ok(mut seen) = TRACE_SEEN.lock() else {
            return;
        };
        if !seen.get_or_insert_with(Default::default).insert(key) {
            return;
        }
    }
    if t.lines.fetch_add(1, Ordering::Relaxed) >= TRACE_MAX_LINES {
        return;
    }
    let shown: Vec<String> = cells[..n].iter().map(|c| format!("{c:#x}")).collect();
    sp_log(&format!(
        "call {} by prog_hash=0x{prog:08x} argc={argc} cells=[{}]",
        t.name,
        shown.join(",")
    ));
}

/// Hooks the entry of each native to trace. Returns how many were hooked.
///
/// # Safety
/// The native index must be the running game's.
unsafe fn install_traces() -> usize {
    let list = trace_list(&std::env::var("AMERICASM_SP_TRACE").unwrap_or_default());
    let table = TRACE_TABLE.get_or_init(|| {
        list.iter()
            .map(|(name, _, lead_entity)| Traced {
                name: name.clone(),
                lead_entity: *lead_entity,
                lines: std::sync::atomic::AtomicU32::new(0),
            })
            .collect()
    });
    let mut hooked = 0;
    for (index, (name, hash, _)) in list.iter().enumerate().take(table.len()) {
        let Some(handler) = crate::native_invoker::resolve_native_handler(*hash) else {
            sp_log(&format!("trace {name}: native not found"));
            continue;
        };
        // SAFETY: the handler is a function entry from the scan of the game's native stubs.
        match unsafe {
            americasm_hook::EntryDetour::install_safe(
                handler,
                "asi::ability_trace",
                on_traced_native,
                index,
            )
        } {
            Ok(detour) => {
                hooked += 1;
                // Kept for the whole session: never unhooked.
                std::mem::forget(detour);
            }
            Err(e) => sp_log(&format!("trace {name}: not hooked: {e}")),
        }
    }
    hooked
}

/// How often the singleplayer probe reads the abilities.
const SP_POLL_MS: u64 = 200;
/// How long a ped handle is kept before it is asked for again (a character switch changes it).
const SP_PED_KEEP_MS: u64 = 15_000;

struct SpGame {
    ped: Option<NativeGuid>,
}

/// Calls a native's handler directly, as the game's own scripts reach it.
///
/// # Safety
/// On a game script thread, with arguments in the native's own layout.
unsafe fn call_direct(hash: u64, args: &mut NativeCallArgs) -> Option<[u64; 3]> {
    let handler = crate::native_invoker::resolve_native_handler(hash)?;
    let mut ret = crate::native_invoker::AlignedRetBuf::default();
    let mut ctx = NativeCallContext {
        args: args.as_slice().as_ptr(),
        return_value: ret.0.as_mut_ptr(),
        arg_count: args.len() as u32,
        return_count: args.expected_returns(),
        scratch_ptrs: [0; 4],
        scratch_vecs: [[0.0; 4]; 4],
    };
    type Handler = unsafe extern "C" fn(*mut NativeCallContext);
    // SAFETY: the handler came from the scan of the game's own native stubs.
    let f: Handler = unsafe { std::mem::transmute(handler) };
    unsafe { f(&raw mut ctx) };
    Some([ret.0[0], ret.0[1], ret.0[2]])
}

impl Game for SpGame {
    fn call(&mut self, hash: u64, args: &[Arg], ret: Ret) -> Option<u64> {
        let mut a = build_args(args, ret, self.ped)?;
        // SAFETY: called from `sp_on_script_run`, on a game script thread.
        unsafe { call_direct(hash, &mut a) }.map(|r| r[0])
    }

    fn hold_pad(&mut self, _hold: PadHold, _ms: u64) {}

    fn pad(&mut self) -> u32 {
        0
    }

    fn log(&mut self, line: &str) {
        sp_log(line);
    }
}

/// Clears [`IN_PROBE`] when the probe's own calls are over.
struct ProbeCalls;

impl Drop for ProbeCalls {
    fn drop(&mut self) {
        IN_PROBE.with(|f| f.set(false));
    }
}

/// Singleplayer, before each run of a game script: notes a script seen for the first time and,
/// a few times a second, the abilities when they changed.
///
/// # Safety
/// On a game script thread, from the hook on the script run call.
pub unsafe fn sp_on_script_run(prog_hash: u32) {
    static POLLED_AT: AtomicU64 = AtomicU64::new(0);
    static STATE: Mutex<(Option<(NativeGuid, u64)>, Option<Reading>)> = Mutex::new((None, None));
    CURRENT_PROG.with(|c| c.set(prog_hash));
    if crate::boot_spawn::note_script_seen(prog_hash) {
        sp_log(&format!("seen prog_hash=0x{prog_hash:08x}"));
    }
    let now = unix_ms();
    let last = POLLED_AT.load(Ordering::Relaxed);
    if now.saturating_sub(last) < SP_POLL_MS
        || POLLED_AT
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    // Scripts run on several threads: one reading at a time, the others skip theirs.
    let Ok(mut g) = STATE.try_lock() else { return };
    // The probe's own calls are not the game's: keep them out of the trace.
    IN_PROBE.with(|f| f.set(true));
    let _reset = ProbeCalls;
    let (ped, last_reading) = &mut *g;
    if ped.is_none_or(|(_, at)| now.saturating_sub(at) >= SP_PED_KEEP_MS) {
        let mut a = NativeCallArgs::with_returns(2);
        // SAFETY: same contract as this function; the native takes no arguments.
        let guid = unsafe { call_direct(crate::native_hashes::PLAYER_PED_ID, &mut a) }
            .map(|r| NativeGuid([r[0], r[1]]))
            .filter(|g| g.0[0] != 0);
        *ped = guid.map(|g| (g, now));
    }
    let Some((guid, _)) = *ped else { return };
    let r = read(&mut SpGame { ped: Some(guid) });
    if last_reading.is_none_or(|l| l.differs(&r)) {
        sp_log(&format!("change {r}"));
        *last_reading = Some(r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        enabled: [bool; 2],
        active: [bool; 2],
        amount: [f32; 2],
        pad: u32,
        holds: Vec<(PadHold, u64)>,
        calls: Vec<(u64, Vec<Arg>)>,
        lines: Vec<String>,
    }

    impl Game for Fake {
        fn call(&mut self, hash: u64, args: &[Arg], _ret: Ret) -> Option<u64> {
            let k = match args.get(1) {
                Some(Arg::Int(k)) => *k as usize,
                _ => 0,
            };
            match hash {
                IS_SPECIAL_ABILITY_ENABLED => Some(u64::from(self.enabled[k])),
                IS_SPECIAL_ABILITY_ACTIVE => Some(u64::from(self.active[k])),
                GET_SPECIAL_ABILITY_AMOUNT => Some(u64::from(self.amount[k].to_bits())),
                IS_PLAYER_FREE_FOCUSING => Some(0),
                SPECIAL_ABILITY_SET_ACTIVATE => {
                    self.active[k] = true;
                    self.calls.push((hash, args.to_vec()));
                    Some(0)
                }
                0xDEAD => None,
                _ => {
                    self.calls.push((hash, args.to_vec()));
                    Some(7)
                }
            }
        }

        fn hold_pad(&mut self, hold: PadHold, ms: u64) {
            self.holds.push((hold, ms));
        }

        fn pad(&mut self) -> u32 {
            self.pad
        }

        fn log(&mut self, line: &str) {
            self.lines.push(line.to_owned());
        }
    }

    #[test]
    fn default_steps_parse_and_press_both_sticks() {
        let steps = parse_steps(DEFAULT_STEPS).expect("default steps");
        let sticks = PadHold {
            buttons: 0x3000,
            lt: false,
            rt: false,
        };
        assert_eq!(steps[0], Step::Wait(8000));
        assert_eq!(
            steps
                .iter()
                .filter(|s| **s == Step::Pad(sticks, 1500))
                .count(),
            2
        );
        assert!(steps.contains(&Step::Native {
            hash: SPECIAL_ABILITY_SET_DISABLED,
            args: vec![Arg::Ped, Arg::Int(1), Arg::Bool(false)],
            ret: Ret::Nothing,
        }));
        assert!(steps.contains(&Step::Native {
            hash: CHARGE_SPECIAL_ABILITY,
            args: vec![
                Arg::Ped,
                Arg::Int(0),
                Arg::Float(20.0),
                Arg::Bool(true),
                Arg::Bool(false)
            ],
            ret: Ret::Nothing,
        }));
    }

    #[test]
    fn steps_read_names_hashes_arguments_and_returns() {
        let steps = parse_steps(
            " n:0xA062B76B21937A68:p,i1>b ; n:amount:p,i0>f; n:1234:hABCD,f-1.5 ;pad:lt+rs+0x4:250; mark: hello there ",
        )
        .expect("steps");
        assert_eq!(
            steps,
            vec![
                Step::Native {
                    hash: IS_SPECIAL_ABILITY_ENABLED,
                    args: vec![Arg::Ped, Arg::Int(1)],
                    ret: Ret::Bool,
                },
                Step::Native {
                    hash: GET_SPECIAL_ABILITY_AMOUNT,
                    args: vec![Arg::Ped, Arg::Int(0)],
                    ret: Ret::Float,
                },
                Step::Native {
                    hash: 0x1234,
                    args: vec![Arg::Hash(0xABCD), Arg::Float(-1.5)],
                    ret: Ret::Nothing,
                },
                Step::Pad(
                    PadHold {
                        buttons: 0x2004,
                        lt: true,
                        rt: false
                    },
                    250
                ),
                Step::Mark("hello there".to_owned()),
            ]
        );
    }

    #[test]
    fn a_bad_step_stops_the_whole_list() {
        for bad in [
            "wait:soon",
            "state;jump",
            "n:enabled:p,q1",
            "n:enabled:p>z",
            "n:0:p",
            "pad:ls",
            "pad:nope:100",
            "mark:",
            "",
            " ; ",
        ] {
            assert!(parse_steps(bad).is_err(), "{bad}");
        }
        assert!(steps_for(None).is_none());
        assert!(steps_for(Some("0")).is_none());
        assert!(steps_for(Some(" ")).is_none());
        assert!(steps_for(Some("1")).is_some_and(|s| s.is_ok()));
        assert!(steps_for(Some("state")).is_some_and(|s| s == Ok(vec![Step::State])));
        assert!(steps_for(Some("stat")).is_some_and(|s| s.is_err()));
    }

    #[test]
    fn a_reading_prints_each_ability_and_unknowns() {
        let r = Reading {
            enabled: [Some(true), Some(false)],
            active: [Some(false), None],
            amount: [Some(10.0), None],
            focusing: Some(false),
            pad: 0x3000,
        };
        assert_eq!(
            r.to_string(),
            "enabled=1/0 active=0/? amount=10.0/? focusing=0 pad=0x3000"
        );
        let mut close = r;
        close.amount[0] = Some(10.04);
        assert!(!r.differs(&close));
        close.amount[0] = Some(10.2);
        assert!(r.differs(&close));
        let mut known = r;
        known.active[1] = Some(false);
        assert!(r.differs(&known));
    }

    #[test]
    fn the_runner_waits_presses_watches_and_calls_in_order() {
        let steps = parse_steps(
            "wait:100;state;pad:ls+rs:1500;watch:300;n:activate:p,i1;n:0xDEAD:p>i;n:77:i3>i;state",
        )
        .unwrap();
        let mut run = Runner::new(steps);
        let mut game = Fake {
            amount: [10.0, 0.0],
            ..Fake::default()
        };
        run.step(0, &mut game);
        assert!(game.lines.is_empty(), "still waiting");
        run.step(50, &mut game);
        assert!(game.lines.is_empty());
        run.step(100, &mut game);
        assert_eq!(game.holds.len(), 1);
        assert_eq!(game.holds[0].1, 1500);
        assert_eq!(game.lines.len(), 3, "{:?}", game.lines);
        assert!(game.lines[0].starts_with("state enabled=0/0 active=0/0 amount=10.0/0.0"));
        assert!(game.lines[1].starts_with("pad hold buttons=0x3000"));
        assert!(game.lines[2].starts_with("watch "));
        // Nothing changed: a watch tick logs nothing.
        run.step(200, &mut game);
        assert_eq!(game.lines.len(), 3);
        // The press arrives and an ability starts: one line for the change.
        game.pad = 0x3000;
        game.active[1] = true;
        run.step(250, &mut game);
        assert_eq!(game.lines.len(), 4);
        assert!(game.lines[3].starts_with("change enabled=0/0 active=0/1"));
        assert!(game.lines[3].ends_with("pad=0x3000"));
        run.step(300, &mut game);
        assert_eq!(game.lines.len(), 4);
        assert!(!run.done());
        // The watch ends; the calls and the last reading follow in one tick.
        game.active[1] = false;
        run.step(400, &mut game);
        assert_eq!(
            game.calls,
            vec![
                (SPECIAL_ABILITY_SET_ACTIVATE, vec![Arg::Ped, Arg::Int(1)]),
                (0x77, vec![Arg::Int(3)])
            ]
        );
        let tail: Vec<&str> = game.lines[4..].iter().map(String::as_str).collect();
        assert!(tail[0].starts_with("change "), "{tail:?}");
        assert!(tail[1].ends_with("-> called"), "{tail:?}");
        assert!(tail[2].ends_with("-> not called"), "{tail:?}");
        assert!(tail[3].ends_with("-> 7"), "{tail:?}");
        assert!(
            tail[4].starts_with("state enabled=0/0 active=0/1"),
            "{tail:?}"
        );
        assert_eq!(tail[5], "steps done");
        assert!(run.done());
        run.step(500, &mut game);
        assert_eq!(game.lines.len(), 10, "nothing after the end");
    }

    #[test]
    fn expect_passes_on_a_value_seen_at_any_time_in_the_last_watch() {
        let steps = parse_steps(
            "watch:300;expect:active1=1;expect:active1=0;expect:active0=1;expect:enabled0=0;\
             state;expect:active1=1;expect:Focusing=0",
        )
        .unwrap();
        assert_eq!(
            steps[1],
            Step::Expect {
                field: 3,
                value: true
            }
        );
        let mut run = Runner::new(steps);
        let mut game = Fake::default();
        run.step(0, &mut game);
        // The ability is on for a moment in the middle of the watch, and off again at its end.
        game.active[1] = true;
        run.step(100, &mut game);
        game.active[1] = false;
        run.step(200, &mut game);
        run.step(300, &mut game);
        let verdicts: Vec<&str> = game
            .lines
            .iter()
            .filter(|l| l.contains(" expect "))
            .map(String::as_str)
            .collect();
        assert_eq!(
            verdicts,
            vec![
                "PASS expect active1=1",
                "PASS expect active1=0",
                "FAIL expect active0=1",
                "PASS expect enabled0=0",
                // A `state` starts a new span: the earlier moment no longer counts.
                "FAIL expect active1=1",
                "PASS expect focusing=0",
            ]
        );
        for bad in ["expect:active2=1", "expect:active1", "expect:active1=yes"] {
            assert!(parse_steps(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn traced_calls_are_told_apart_by_script_and_values_not_by_entity_handle() {
        let a = trace_key(3, 0x1111, &[0xAAAA, 0xBBBB, 1, 0], true);
        // The same ped under a new handle is the same call.
        assert_eq!(a, trace_key(3, 0x1111, &[0xCCCC, 0xDDDD, 1, 0], true));
        assert_ne!(a, trace_key(3, 0x1111, &[0xAAAA, 0xBBBB, 0, 0], true));
        assert_ne!(a, trace_key(3, 0x2222, &[0xAAAA, 0xBBBB, 1, 0], true));
        assert_ne!(a, trace_key(4, 0x1111, &[0xAAAA, 0xBBBB, 1, 0], true));
        // Without a leading entity every cell counts.
        assert_ne!(
            trace_key(3, 0x1111, &[0xAAAA, 0xBBBB, 1, 0], false),
            trace_key(3, 0x1111, &[0xCCCC, 0xDDDD, 1, 0], false)
        );
    }

    #[test]
    fn the_trace_list_takes_extra_hashes_once() {
        let base = trace_list("");
        assert_eq!(base.len(), TRACED.len());
        let more = trace_list("0x924B1FEF0B26A913, nope, 0, 924b1fef0b26a913,A062B76B21937A68");
        assert_eq!(more.len(), TRACED.len() + 1);
        let last = more.last().unwrap();
        assert_eq!(last.1, 0x924B_1FEF_0B26_A913);
        assert!(!last.2);
        assert_eq!(last.0, "0x924b1fef0b26a913");
    }

    #[test]
    fn a_ped_argument_takes_two_cells_and_needs_a_ped() {
        let args = [Arg::Ped, Arg::Int(1), Arg::Bool(true), Arg::Float(1.0)];
        assert!(build_args(&args, Ret::Nothing, None).is_none());
        let built = build_args(&args, Ret::Bool, Some(NativeGuid([0x11, 0x22]))).unwrap();
        assert_eq!(
            built.as_slice(),
            &[0x11, 0x22, 1, 1, u64::from(1.0f32.to_bits())]
        );
        assert_eq!(built.expected_returns(), 1);
        assert_eq!(
            build_args(&[Arg::Int(0)], Ret::Nothing, None)
                .unwrap()
                .expected_returns(),
            0
        );
    }
}
