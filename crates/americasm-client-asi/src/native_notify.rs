//! Native notifications: the game's own feed ticker and hint box for `ShowNotification`,
//! `Notify`, `NotifyPlayer` (and the compat resources' feed natives, which go through them) and
//! `ShowHelpText`, in place of the overlay's notices. Notices of a coloured type (`success`,
//! `warning`, `error`) stay on the overlay: the ticker has no colours.
//!
//! The ticker native (`0xDEC439A6D9502CAB`) and the hint native (`0x808D0C83BECE7ACE`) take one
//! argument: a pointer to a typed script struct (its type info, then its fields), read field by
//! field through the game's reflection by name hash. It is not a text label. A type info for those
//! structs only exists at run time, so this module does what the natives do after reading the
//! struct (see docs/game/natives.md, "Feed ticker and hint"):
//!
//! 1. takes the HUD natives' lock, gets the feed manager, allocates the message;
//! 2. runs the message's own constructor with an empty type info, so every field keeps the
//!    default a script gets when it leaves the field out;
//! 3. sets the message's text with the game's string set (it copies the text);
//! 4. posts the message to the feed, which returns its id (0 when the feed refuses it and frees it).
//!
//! The text is the message's resolved text (the constructor stores the string a text object gives
//! it, not a label), so no text table entry is needed.
//!
//! Every address comes from `americasm-signatures.toml` ([`ResolvedNativeNotify`]). At install the
//! handlers are checked by the hash in their prologue and by reaching the post functions used here.
//! Posts run on the game's script thread ([`drain_on_script_thread`], from the script tick). The
//! story purge (`story_purge.rs`) keeps messages whose id is one of ours ([`is_own_id`]).
//!
//! `AMERICASM_NATIVE_NOTIFY=0` keeps the overlay toasts.

#![deny(unsafe_op_in_unsafe_fn)]

use std::collections::VecDeque;
use std::ffi::CString;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use americasm_scripting::{HudNotice, NoticeKind};

use crate::discovery::ResolvedNativeNotify;

/// The ticker native's hash (in its handler's prologue).
pub const TICKER_NATIVE_HASH: u64 = 0xdec4_39a6_d950_2cab;
/// The hint native's hash.
pub const HINT_NATIVE_HASH: u64 = 0x808d_0c83_bece_7ace;

/// Longest text posted, in UTF-8 bytes (cut on a character boundary).
pub const MAX_TEXT_BYTES: usize = 200;
/// Messages waiting for the script thread; more fall back to the overlay.
pub const MAX_QUEUED: usize = 16;
/// Messages posted per script tick.
pub const MAX_POSTS_PER_TICK: usize = 2;
/// Our recent message ids, kept for the story purge.
pub const OWN_ID_RING: usize = 32;
/// How long a hint shows when the caller gives no time.
pub const DEFAULT_HINT_MS: u32 = 3000;
/// How long a ticker line shows unless `AMERICASM_NATIVE_TICKER_SECS` says otherwise.
pub const DEFAULT_TICKER_SECS: f32 = 5.0;
/// Hint times are clamped to this range.
pub const MIN_HINT_MS: u32 = 500;
pub const MAX_HINT_MS: u32 = 30_000;

/// Message types the feed post takes (`[msg+0x48]`), as the natives' post functions pass them.
pub const TICKER_MSG_TYPE: u32 = 12;
pub const HINT_MSG_TYPE: u32 = 4;
/// Message sizes the natives allocate.
pub const TICKER_MSG_SIZE: usize = 0xc8;
pub const HINT_MSG_SIZE: usize = 0x68;
/// The text field: the ticker's string `0x58658874`, the hint's string `0x83D27017`.
pub const TICKER_TEXT_OFF: usize = 0x98;
pub const HINT_TEXT_OFF: usize = 0x60;
/// The base message's float `0xE2003103`; the feed clamps it to 4.0 for type 11 messages, so it
/// is taken to be the time shown in seconds. Only written when a time is asked for.
pub const MSG_SECONDS_OFF: usize = 0x4c;
/// The id the feed post gives the message.
pub const MSG_ID_OFF: usize = 0x30;

/// Where the handler calls its post wrapper (`call rel32` at handler +0x7c), and how far into
/// the wrapper the call to the post function is looked for.
const HANDLER_WRAPPER_CALL_OFF: usize = 0x7c;
const WRAPPER_SCAN_LEN: usize = 0x60;
/// How much of a handler is searched for its hash (the ticker's is at +0xa0).
const HANDLER_HASH_SCAN_LEN: usize = 0x200;

/// What to post.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PostKind {
    Ticker,
    Hint { ms: u32 },
}

#[derive(Debug)]
struct Pending {
    kind: PostKind,
    text: CString,
    /// The script notice it came from, shown by the overlay when the post fails.
    notice: Option<HudNotice>,
}

#[derive(Clone, Copy, Debug)]
struct FeedFns {
    lock: usize,
    lock_enter: usize,
    lock_leave: usize,
    manager_get: usize,
    alloc: usize,
    ticker_ctor: usize,
    hint_ctor: usize,
    post: usize,
    string_set: usize,
}

static FNS: OnceLock<FeedFns> = OnceLock::new();
static READY: AtomicBool = AtomicBool::new(false);
static ROUTE_LOGGED: AtomicBool = AtomicBool::new(false);
static FAIL_LOGGED: AtomicBool = AtomicBool::new(false);
static POSTED_LOGGED: AtomicBool = AtomicBool::new(false);
static PENDING_COUNT: AtomicUsize = AtomicUsize::new(0);
static QUEUE: Mutex<VecDeque<Pending>> = Mutex::new(VecDeque::new());
static LAST_HINT: Mutex<Option<(String, Instant, u32)>> = Mutex::new(None);
/// Seconds written to a ticker ([`ticker_secs`]), as `f32` bits; 0 = game default.
static TICKER_SECS_BITS: AtomicU32 = AtomicU32::new(0);
/// `AMERICASM_NATIVE_NOTIFY_TRACE=1`: each post, then the feed's state on its next frames.
static TRACE_ON: AtomicBool = AtomicBool::new(false);
/// Traced posts: id, kind, feed frames still to log.
static TRACED: Mutex<Vec<(u32, PostKind, u8)>> = Mutex::new(Vec::new());
/// Feed frames logged per traced post.
const TRACE_FRAMES: u8 = 3;

static OWN_IDS: [AtomicU32; OWN_ID_RING] = [const { AtomicU32::new(0) }; OWN_ID_RING];
static OWN_CURSOR: AtomicUsize = AtomicUsize::new(0);

/// `false` for `0`, `false`, `off` or `no` (any case, trimmed); `true` otherwise and when unset.
pub fn env_switch_on(value: Option<&str>) -> bool {
    match value.map(|v| v.trim().to_ascii_lowercase()) {
        Some(v) => !matches!(v.as_str(), "0" | "false" | "off" | "no"),
        None => true,
    }
}

/// A positive number of seconds (at most 60), or `None`.
pub fn parse_seconds(value: Option<&str>) -> Option<f32> {
    let secs: f32 = value?.trim().parse().ok()?;
    (secs.is_finite() && secs > 0.0).then_some(secs.min(60.0))
}

/// The text as the feed gets it: control characters dropped (line breaks and tabs become
/// spaces), runs of spaces collapsed, trimmed, cut to `max_bytes` on a character boundary.
/// `None` when nothing is left.
pub fn sanitize_text(raw: &str, max_bytes: usize) -> Option<CString> {
    let mut out = String::with_capacity(raw.len().min(max_bytes));
    let mut prev_space = true;
    for ch in raw.chars() {
        let ch = match ch {
            '\n' | '\r' | '\t' => ' ',
            c if c.is_control() => continue,
            c => c,
        };
        if ch.is_whitespace() {
            if prev_space {
                continue;
            }
            prev_space = true;
        } else {
            prev_space = false;
        }
        if out.len() + ch.len_utf8() > max_bytes {
            break;
        }
        out.push(ch);
    }
    let trimmed = out.trim_end();
    if trimmed.is_empty() {
        return None;
    }
    // Control characters (NUL included) were dropped above.
    CString::new(trimmed).ok()
}

/// A hint's time, clamped; 0 means the default.
pub fn clamp_hint_ms(ms: u32) -> u32 {
    if ms == 0 {
        DEFAULT_HINT_MS
    } else {
        ms.clamp(MIN_HINT_MS, MAX_HINT_MS)
    }
}

/// Whether a hint is posted: not when the same text was posted less than its time ago (scripts
/// call `ShowHelpText` every tick while the player stands somewhere).
pub fn hint_due(last: Option<(&str, Instant, u32)>, text: &str, now: Instant) -> bool {
    match last {
        Some((prev, at, ms)) if prev == text => {
            now.saturating_duration_since(at) >= Duration::from_millis(u64::from(ms))
        }
        _ => true,
    }
}

/// The target of a `call rel32` (`E8`) at `bytes[0]`, the instruction being at `addr`.
pub fn call_target(bytes: &[u8], addr: usize) -> Option<usize> {
    if bytes.len() < 5 || bytes[0] != 0xe8 {
        return None;
    }
    let rel = i32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
    addr.checked_add(5)?.checked_add_signed(rel as isize)
}

/// Whether the code in `bytes` (at `addr`) has a `call rel32` to `target`.
pub fn calls_target(bytes: &[u8], addr: usize, target: usize) -> bool {
    (0..bytes.len()).any(|i| call_target(&bytes[i..], addr + i) == Some(target))
}

/// A handler's hash and its offset: the first `mov rcx, imm64; mov [rax], rcx`
/// (`48 B9 <imm64> 48 89 08`) in `code`, which the handler runs for a negative argument count.
pub fn handler_hash(code: &[u8]) -> Option<(usize, u64)> {
    code.windows(13).enumerate().find_map(|(i, w)| {
        (w[0] == 0x48 && w[1] == 0xb9 && w[10] == 0x48 && w[11] == 0x89 && w[12] == 0x08).then(
            || {
                let mut raw = [0u8; 8];
                raw.copy_from_slice(&w[2..10]);
                (i, u64::from_le_bytes(raw))
            },
        )
    })
}

fn hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Keeps the entries `keep` says yes to, in order, at the front; returns how many.
pub fn compact_entries(entries: &mut [usize], mut keep: impl FnMut(usize) -> bool) -> usize {
    let mut kept = 0;
    for i in 0..entries.len() {
        let entry = entries[i];
        if keep(entry) {
            entries[kept] = entry;
            kept += 1;
        }
    }
    kept
}

/// Records a message id the feed gave one of our posts.
pub fn record_own_id(id: u32) {
    if id == 0 {
        return;
    }
    let slot = OWN_CURSOR.fetch_add(1, Ordering::Relaxed) % OWN_ID_RING;
    OWN_IDS[slot].store(id, Ordering::Release);
}

/// Whether `id` is one of our recent messages.
pub fn is_own_id(id: u32) -> bool {
    id != 0 && OWN_IDS.iter().any(|s| s.load(Ordering::Acquire) == id)
}

/// Whether any message of ours was posted (the story purge then keeps ours).
pub fn has_own_ids() -> bool {
    OWN_IDS.iter().any(|s| s.load(Ordering::Acquire) != 0)
}

/// Whether native posts are on (installed, patterns found, not switched off).
pub fn is_ready() -> bool {
    READY.load(Ordering::Acquire)
}

fn log_route_once() {
    if !ROUTE_LOGGED.swap(true, Ordering::AcqRel) {
        let route = if is_ready() {
            "native (game feed ticker and hint)"
        } else {
            "overlay toasts"
        };
        crate::diag_log::log("native_notify", &format!("route={route}"));
    }
}

fn enqueue(kind: PostKind, text: CString, notice: Option<HudNotice>) -> bool {
    let Ok(mut q) = QUEUE.lock() else {
        return false;
    };
    if q.len() >= MAX_QUEUED {
        return false;
    }
    q.push_back(Pending { kind, text, notice });
    PENDING_COUNT.store(q.len(), Ordering::Release);
    true
}

/// The ticker line for a script notice (`Notify`, `NotifyPlayer`, `ShowNotification`): the
/// title and the body as `title: body`. `None` for a coloured type (`success`, `warning`,
/// `error`): the ticker has no colours, so the overlay shows those.
pub fn ticker_text(notice: &HudNotice) -> Option<String> {
    if notice.kind != NoticeKind::Info {
        return None;
    }
    let (title, body) = (notice.title.trim(), notice.body.trim());
    let text = match (title.is_empty(), body.is_empty()) {
        (true, true) => return None,
        (true, false) => body.to_owned(),
        (false, true) => title.to_owned(),
        (false, false) => format!("{title}: {body}"),
    };
    Some(text)
}

/// Shows a script notice: on the game's feed ticker when native posts are on and the ticker can
/// show it ([`ticker_text`]), else as the overlay's notice.
pub fn show_notice(notice: HudNotice) {
    log_route_once();
    // F07 Streamer Mode & F03 private-message privacy guard: never send notices to the unredacted
    // native game feed ticker when Streamer Mode is active or when the notice looks like a PM.
    let allow_native = !crate::overlay_d3d12::is_streamer_mode_enabled()
        && !crate::streamer_mode::is_private_chat_line(&notice.title)
        && !crate::streamer_mode::is_private_chat_line(&notice.body);
    let queued = allow_native
        && is_ready()
        && match ticker_text(&notice).and_then(|t| sanitize_text(&t, MAX_TEXT_BYTES)) {
            Some(clean) => enqueue(PostKind::Ticker, clean, Some(notice.clone())),
            None => false,
        };
    if queued {
        // Still record into the F03 Session Notification Inbox (without popping a duplicate toast).
        crate::overlay_d3d12::record_native_notice_in_inbox(notice);
    } else {
        crate::overlay_d3d12::push_notice(notice);
    }
}

/// Queues `text` for the game's feed ticker. `false` when native posts are off or the queue is
/// full: the caller shows it its own way.
pub fn post_ticker(text: &str) -> bool {
    log_route_once();
    if !is_ready() {
        return false;
    }
    match sanitize_text(text, MAX_TEXT_BYTES) {
        Some(clean) => enqueue(PostKind::Ticker, clean, None),
        // Nothing to show; handled.
        None => true,
    }
}

/// Queues `text` for the game's hint box for `ms` milliseconds (0: [`DEFAULT_HINT_MS`]).
/// The same text again within its time is not posted again. `false` when native posts are off
/// or the queue is full.
pub fn show_hint(text: &str, ms: u32) -> bool {
    log_route_once();
    if !is_ready() || crate::overlay_d3d12::is_streamer_mode_enabled() {
        return false;
    }
    let Some(clean) = sanitize_text(text, MAX_TEXT_BYTES) else {
        return true;
    };
    let ms = clamp_hint_ms(ms);
    let now = Instant::now();
    let as_str = clean.to_string_lossy().into_owned();
    let Ok(mut last) = LAST_HINT.lock() else {
        return false;
    };
    let prev = last.as_ref().map(|(t, at, ms)| (t.as_str(), *at, *ms));
    if !hint_due(prev, &as_str, now) {
        return true;
    }
    if !enqueue(PostKind::Hint { ms }, clean, None) {
        return false;
    }
    *last = Some((as_str, now, ms));
    true
}

/// Checks the natives and arms native posts. Logs what it finds.
///
/// # Safety
/// `base` must be the running title the patterns in `r` were resolved in.
pub unsafe fn install(base: usize, r: &ResolvedNativeNotify) -> Result<(), String> {
    if !env_switch_on(std::env::var("AMERICASM_NATIVE_NOTIFY").ok().as_deref()) {
        return Err("AMERICASM_NATIVE_NOTIFY=0".into());
    }
    let abs = |rva: usize| base.wrapping_add(rva);
    for (name, rva, hash) in [
        ("ticker", r.ticker_native, TICKER_NATIVE_HASH),
        ("hint", r.hint_native, HINT_NATIVE_HASH),
    ] {
        // The hash sits in the handler's negative-argc branch, after the body (+0xa0 here),
        // past the 48 bytes `native_invoker` scans: read the whole handler.
        let addr = abs(rva);
        if !crate::discovery::is_readable_range(addr, HANDLER_HASH_SCAN_LEN) {
            return Err(format!("{name} native at rva 0x{rva:x} is not readable"));
        }
        // SAFETY: readable, checked above.
        let code = unsafe { std::slice::from_raw_parts(addr as *const u8, HANDLER_HASH_SCAN_LEN) };
        let found = handler_hash(code);
        let seen = match found {
            Some((off, h)) => format!("0x{h:016x} at +0x{off:x}"),
            None => format!("none; first bytes {}", hex_bytes(&code[..32])),
        };
        crate::diag_log::log(
            "native_notify",
            &format!("{name} handler rva 0x{rva:x}: expected 0x{hash:016x}, found {seen}"),
        );
        if found.map(|(_, h)| h) != Some(hash) {
            return Err(format!(
                "{name} native hash not found at rva 0x{rva:x} ({seen})"
            ));
        }
    }
    for (name, handler, post) in [
        ("ticker", r.ticker_native, r.ticker_post),
        ("hint", r.hint_native, r.hint_post),
    ] {
        // SAFETY: the handler and its wrapper are in the title's mapped `.text`.
        if !unsafe { handler_reaches(abs(handler), abs(post)) } {
            return Err(format!(
                "{name} native does not reach its post (rva 0x{post:x})"
            ));
        }
    }
    let fns = FeedFns {
        lock: abs(r.feed_lock),
        lock_enter: abs(r.feed_lock_enter),
        lock_leave: abs(r.feed_lock_leave),
        manager_get: abs(r.feed_manager_get),
        alloc: abs(r.ui_alloc),
        ticker_ctor: abs(r.ticker_ctor),
        hint_ctor: abs(r.hint_ctor),
        post: abs(r.feed_post),
        string_set: abs(r.string_set),
    };
    let _ = FNS.set(fns);
    let secs = ticker_secs(
        std::env::var("AMERICASM_NATIVE_TICKER_SECS")
            .ok()
            .as_deref(),
    );
    TICKER_SECS_BITS.store(secs.to_bits(), Ordering::Relaxed);
    let trace = std::env::var("AMERICASM_NATIVE_NOTIFY_TRACE").as_deref() == Ok("1");
    TRACE_ON.store(trace, Ordering::Release);
    READY.store(true, Ordering::Release);
    crate::diag_log::log(
        "native_notify",
        &format!(
            "ready ticker=0x{:x} hint=0x{:x} post=0x{:x} ticker_secs={secs} trace={trace}",
            r.ticker_native, r.hint_native, r.feed_post,
        ),
    );
    Ok(())
}

/// Turns native posts off (detach); queued texts are dropped.
pub fn deactivate() {
    READY.store(false, Ordering::Release);
    PENDING_COUNT.store(0, Ordering::Release);
    if let Ok(mut q) = QUEUE.try_lock() {
        q.clear();
    }
}

/// Whether the handler's post wrapper (`call` at handler +0x7c) calls `post`.
unsafe fn handler_reaches(handler: usize, post: usize) -> bool {
    let site = handler + HANDLER_WRAPPER_CALL_OFF;
    if !crate::discovery::is_readable_range(site, 5) {
        return false;
    }
    // SAFETY: 5 readable bytes at `site`.
    let call = unsafe { std::slice::from_raw_parts(site as *const u8, 5) };
    let Some(wrapper) = call_target(call, site) else {
        return false;
    };
    if !crate::discovery::is_readable_range(wrapper, WRAPPER_SCAN_LEN + 4) {
        return false;
    }
    // SAFETY: the wrapper's first bytes are readable.
    let code = unsafe { std::slice::from_raw_parts(wrapper as *const u8, WRAPPER_SCAN_LEN + 4) };
    calls_target(code, wrapper, post)
}

/// Posts up to [`MAX_POSTS_PER_TICK`] queued messages. A post that fails goes to the overlay.
///
/// # Safety
/// Must run on the game's script thread, outside any native (the script tick's after-hook).
pub unsafe fn drain_on_script_thread() {
    if !is_ready() || PENDING_COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    let Some(fns) = FNS.get().copied() else {
        return;
    };
    let batch: Vec<Pending> = {
        let Ok(mut q) = QUEUE.try_lock() else {
            return;
        };
        let n = q.len().min(MAX_POSTS_PER_TICK);
        let batch = q.drain(..n).collect();
        PENDING_COUNT.store(q.len(), Ordering::Release);
        batch
    };
    let streamer_on = crate::overlay_d3d12::is_streamer_mode_enabled();
    for item in batch {
        if streamer_on {
            continue;
        }
        // SAFETY: script thread (caller); `fns` were checked at install.
        let id = unsafe { post_one(&fns, item.kind, &item.text) };
        match id {
            Some(id) => {
                record_own_id(id);
                if TRACE_ON.load(Ordering::Acquire) {
                    crate::diag_log::log(
                        "native_notify",
                        &format!("trace post id={id} kind={:?}", item.kind),
                    );
                    if let Ok(mut t) = TRACED.lock() {
                        if t.len() >= OWN_ID_RING {
                            t.remove(0);
                        }
                        t.push((id, item.kind, TRACE_FRAMES));
                    }
                }
                if !POSTED_LOGGED.swap(true, Ordering::AcqRel) {
                    crate::diag_log::log(
                        "native_notify",
                        &format!("first post kind={:?} id={id}", item.kind),
                    );
                }
            }
            None => {
                if !FAIL_LOGGED.swap(true, Ordering::AcqRel) {
                    crate::diag_log::log(
                        "native_notify",
                        &format!("post failed kind={:?}; overlay shows it", item.kind),
                    );
                }
                let text = item.text.to_string_lossy().into_owned();
                match (item.kind, item.notice) {
                    (_, Some(notice)) => crate::overlay_d3d12::push_notice(notice),
                    (PostKind::Ticker, None) => crate::overlay_d3d12::push_toast(text),
                    (PostKind::Hint { .. }, None) => crate::overlay_d3d12::set_help_text(text),
                }
            }
        }
    }
}

/// Builds and posts one message the way the natives do. `None` when there is no feed yet, the
/// allocation fails or the feed refuses the message.
unsafe fn post_one(fns: &FeedFns, kind: PostKind, text: &CString) -> Option<u32> {
    type LockFn = unsafe extern "C" fn(usize);
    type GetFn = unsafe extern "C" fn() -> usize;
    type AllocFn = unsafe extern "C" fn(usize) -> usize;
    type CtorFn = unsafe extern "C" fn(usize, *mut usize, *const u64) -> usize;
    type StringSetFn = unsafe extern "C" fn(usize, *const std::ffi::c_char);
    type PostFn = unsafe extern "C" fn(usize, u32, usize) -> u32;

    // SAFETY: each address is the resolved function with this Win64 signature.
    let (enter, leave, get, alloc, set, post) = unsafe {
        (
            std::mem::transmute::<usize, LockFn>(fns.lock_enter),
            std::mem::transmute::<usize, LockFn>(fns.lock_leave),
            std::mem::transmute::<usize, GetFn>(fns.manager_get),
            std::mem::transmute::<usize, AllocFn>(fns.alloc),
            std::mem::transmute::<usize, StringSetFn>(fns.string_set),
            std::mem::transmute::<usize, PostFn>(fns.post),
        )
    };
    let (size, ctor, msg_type, text_off, secs) = match kind {
        PostKind::Ticker => (
            TICKER_MSG_SIZE,
            fns.ticker_ctor,
            TICKER_MSG_TYPE,
            TICKER_TEXT_OFF,
            f32::from_bits(TICKER_SECS_BITS.load(Ordering::Relaxed)),
        ),
        PostKind::Hint { ms } => (
            HINT_MSG_SIZE,
            fns.hint_ctor,
            HINT_MSG_TYPE,
            HINT_TEXT_OFF,
            ms as f32 / 1000.0,
        ),
    };
    // SAFETY: the constructor's address, signature as above.
    let ctor = unsafe { std::mem::transmute::<usize, CtorFn>(ctor) };

    // An empty type info: id 0 at +0x18 (not a registered type) and no parent at +0x20, so the
    // constructors' field lookups all miss and every field keeps its default.
    let type_info = [0u64; 6];
    let mut fields = [0u64; 4];
    let mut fields_ptr = fields.as_mut_ptr() as usize;

    // SAFETY: script thread; the lock is the one the natives take around this same sequence.
    unsafe { enter(fns.lock) };
    // SAFETY: as above; every pointer passed lives for the call.
    let manager = unsafe { get() };
    // SAFETY: as above.
    let msg = if manager == 0 {
        0
    } else {
        unsafe { alloc(size) }
    };
    let id = if msg == 0 {
        0
    } else {
        // SAFETY: `msg` is a fresh allocation of the message's size; `type_info` and `fields`
        // outlive the calls; `text` is NUL-terminated and copied by the string set.
        unsafe {
            ctor(msg, &mut fields_ptr, type_info.as_ptr());
            set(msg + text_off, text.as_ptr());
            if secs > 0.0 {
                std::ptr::write_unaligned((msg + MSG_SECONDS_OFF) as *mut f32, secs);
            }
            // The feed frees the message itself when it refuses it.
            post(manager, msg_type, msg)
        }
    };
    // SAFETY: taken above.
    unsafe { leave(fns.lock) };
    (id != 0).then_some(id)
}

/// The story purge's filter: in the feed manager's pending list (`count` at `count_addr`,
/// the array pointer at `list_addr`), keeps only our messages. Returns how many were kept.
///
/// # Safety
/// `count_addr` and `list_addr` must be the feed manager's pending count and list fields, on the
/// thread that processes the feed.
pub unsafe fn keep_own_pending(count_addr: usize, list_addr: usize) -> usize {
    use crate::discovery::{is_readable_range, is_writable_range};
    const MAX_PENDING: usize = 256;
    if !is_writable_range(count_addr, 4) || !is_readable_range(list_addr, 8) {
        return 0;
    }
    // SAFETY: checked above.
    let count = unsafe { std::ptr::read_unaligned(count_addr as *const u32) } as usize;
    // SAFETY: checked above.
    let list = unsafe { std::ptr::read_unaligned(list_addr as *const usize) };
    if count == 0 || count > MAX_PENDING || !is_writable_range(list, count * 8) {
        return 0;
    }
    // SAFETY: `count` pointers at `list`, writable.
    let entries = unsafe { std::slice::from_raw_parts_mut(list as *mut usize, count) };
    let kept = compact_entries(entries, |msg| {
        let id_addr = msg.wrapping_add(MSG_ID_OFF);
        // SAFETY: read only after the range check.
        is_readable_range(id_addr, 4)
            && is_own_id(unsafe { std::ptr::read_unaligned(id_addr as *const u32) })
    });
    // SAFETY: checked above.
    unsafe { std::ptr::write_unaligned(count_addr as *mut u32, kept as u32) };
    kept
}

/// The ticker's time from `AMERICASM_NATIVE_TICKER_SECS`: unset or not a number,
/// [`DEFAULT_TICKER_SECS`]; `0`, the game's own default (nothing written); else 0..=60 s.
pub fn ticker_secs(value: Option<&str>) -> f32 {
    match value.map(str::trim) {
        Some("0") => 0.0,
        v => parse_seconds(v).unwrap_or(DEFAULT_TICKER_SECS),
    }
}

/// The feed's type mask while our messages are pending: the mask the game had (`saved`, from
/// before the story purge zeroed it) with the ticker's and the hint's types on.
/// `ProcessQueue` skips a pending message whose type bit is clear.
pub fn own_feed_mask(saved: u32) -> u32 {
    saved | (1 << TICKER_MSG_TYPE) | (1 << HINT_MSG_TYPE)
}

/// Whether trace logging is on and a traced post still wants feed frames.
pub fn trace_wanted() -> bool {
    TRACE_ON.load(Ordering::Acquire) && TRACED.try_lock().is_ok_and(|t| !t.is_empty())
}

/// With `AMERICASM_NATIVE_NOTIFY_TRACE=1`, logs for each traced post whether its message is in
/// the feed's pending list (and its shown flag `+0x50`), with the list's count and the type mask.
/// `last` ends the frame (each post is logged on [`TRACE_FRAMES`] frames).
///
/// # Safety
/// The addresses must be the feed manager's count, list and mask fields, on the feed's thread.
pub unsafe fn trace_feed_frame(
    stage: &str,
    count_addr: usize,
    list_addr: usize,
    mask_addr: usize,
    last: bool,
) {
    use crate::discovery::is_readable_range;
    if !TRACE_ON.load(Ordering::Acquire) {
        return;
    }
    let Ok(mut traced) = TRACED.try_lock() else {
        return;
    };
    if traced.is_empty() {
        return;
    }
    let read_u32 = |addr: usize| {
        // SAFETY: read only after the range check.
        is_readable_range(addr, 4).then(|| unsafe { std::ptr::read_unaligned(addr as *const u32) })
    };
    let count = read_u32(count_addr);
    let mask = read_u32(mask_addr);
    let mut pending: Vec<(u32, u8)> = Vec::new();
    if let Some(n) = count.map(|c| c as usize).filter(|&c| c <= 256)
        && is_readable_range(list_addr, 8)
    {
        // SAFETY: checked above.
        let list = unsafe { std::ptr::read_unaligned(list_addr as *const usize) };
        if n > 0 && is_readable_range(list, n * 8) {
            for i in 0..n {
                // SAFETY: `n` readable pointers at `list`.
                let msg = unsafe { std::ptr::read_unaligned((list + i * 8) as *const usize) };
                if is_readable_range(msg, 0x58) {
                    // SAFETY: checked above.
                    let (id, shown) = unsafe {
                        (
                            std::ptr::read_unaligned((msg + MSG_ID_OFF) as *const u32),
                            std::ptr::read_unaligned((msg + 0x50) as *const u8),
                        )
                    };
                    pending.push((id, shown));
                }
            }
        }
    }
    for (id, kind, left) in traced.iter_mut() {
        let entry = pending.iter().find(|(p, _)| p == id);
        crate::diag_log::log(
            "native_notify",
            &format!(
                "trace feed {stage} id={id} kind={kind:?} pending={} shown={} count={count:?} mask={}",
                entry.is_some(),
                entry.map_or(-1, |(_, s)| i32::from(*s)),
                mask.map_or("?".to_owned(), |m| format!("0x{m:x}")),
            ),
        );
        if last {
            *left = left.saturating_sub(1);
        }
    }
    traced.retain(|(_, _, left)| *left > 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_reads_off_values() {
        assert!(env_switch_on(None));
        assert!(env_switch_on(Some("1")));
        assert!(env_switch_on(Some("")));
        for off in ["0", " 0 ", "false", "OFF", "no"] {
            assert!(!env_switch_on(Some(off)), "{off}");
        }
    }

    #[test]
    fn seconds_are_positive_and_bounded() {
        assert_eq!(parse_seconds(None), None);
        assert_eq!(parse_seconds(Some("abc")), None);
        assert_eq!(parse_seconds(Some("0")), None);
        assert_eq!(parse_seconds(Some("-2")), None);
        assert_eq!(parse_seconds(Some("NaN")), None);
        assert_eq!(parse_seconds(Some(" 5 ")), Some(5.0));
        assert_eq!(parse_seconds(Some("1000")), Some(60.0));
    }

    #[test]
    fn text_is_cleaned_and_cut_on_a_char_boundary() {
        assert_eq!(sanitize_text("  ", 10), None);
        assert_eq!(sanitize_text("\u{0}\u{7}", 10), None);
        let t = sanitize_text(" a\n\tb\u{0}c  d ", 64).unwrap();
        assert_eq!(t.to_str().unwrap(), "a bc d");
        // 'é' is two bytes: a cut inside it drops it.
        let t = sanitize_text("aé", 2).unwrap();
        assert_eq!(t.to_str().unwrap(), "a");
        let long = "x".repeat(500);
        assert_eq!(
            sanitize_text(&long, MAX_TEXT_BYTES)
                .unwrap()
                .as_bytes()
                .len(),
            MAX_TEXT_BYTES
        );
        // A cut right after a space leaves no trailing space.
        let t = sanitize_text("ab cd", 3).unwrap();
        assert_eq!(t.to_str().unwrap(), "ab");
    }

    #[test]
    fn hint_time_is_clamped() {
        assert_eq!(clamp_hint_ms(0), DEFAULT_HINT_MS);
        assert_eq!(clamp_hint_ms(1), MIN_HINT_MS);
        assert_eq!(clamp_hint_ms(5000), 5000);
        assert_eq!(clamp_hint_ms(u32::MAX), MAX_HINT_MS);
    }

    #[test]
    fn same_hint_waits_for_its_time() {
        let t0 = Instant::now();
        assert!(hint_due(None, "a", t0));
        let last = Some(("a", t0, 3000));
        assert!(!hint_due(last, "a", t0 + Duration::from_millis(2999)));
        assert!(hint_due(last, "a", t0 + Duration::from_millis(3000)));
        assert!(hint_due(last, "b", t0));
    }

    #[test]
    fn call_targets_decode() {
        // call +0x10 at 0x1000 -> 0x1015; call -0x20 -> 0x0fe5.
        assert_eq!(call_target(&[0xe8, 0x10, 0, 0, 0], 0x1000), Some(0x1015));
        assert_eq!(
            call_target(&[0xe8, 0xe0, 0xff, 0xff, 0xff], 0x1000),
            Some(0x0fe5)
        );
        assert_eq!(call_target(&[0xe9, 0x10, 0, 0, 0], 0x1000), None);
        assert_eq!(call_target(&[0xe8, 0x10], 0x1000), None);
        let code = [0x90, 0x90, 0xe8, 0x0b, 0, 0, 0, 0xc3];
        assert!(calls_target(&code, 0x2000, 0x2012));
        assert!(!calls_target(&code, 0x2000, 0x2013));
    }

    #[test]
    fn handler_hash_is_found_past_the_body() {
        // The ticker handler's tail at +0x9d: `mov rax, [rsi]; mov rcx, imm64; mov [rax], rcx`.
        let mut code = vec![0xccu8; 0x200];
        let tail = [
            0x48, 0x8b, 0x06, 0x48, 0xb9, 0xab, 0x2c, 0x50, 0xd9, 0xa6, 0x39, 0xc4, 0xde, 0x48,
            0x89, 0x08,
        ];
        code[0x9d..0x9d + tail.len()].copy_from_slice(&tail);
        assert_eq!(handler_hash(&code), Some((0xa0, TICKER_NATIVE_HASH)));
        // A bare `mov rcx, imm64` is not the hash.
        let mut bare = vec![0xccu8; 0x40];
        bare[4..14].copy_from_slice(&tail[3..13]);
        assert_eq!(handler_hash(&bare), None);
        assert_eq!(hex_bytes(&[0x48, 0x0b]), "48 0b");
    }

    #[test]
    fn ticker_time_defaults_and_zero_keeps_the_game_default() {
        assert_eq!(ticker_secs(None), DEFAULT_TICKER_SECS);
        assert_eq!(ticker_secs(Some("x")), DEFAULT_TICKER_SECS);
        assert_eq!(ticker_secs(Some(" 0 ")), 0.0);
        assert_eq!(ticker_secs(Some("8")), 8.0);
    }

    #[test]
    fn own_mask_turns_our_types_on() {
        assert_eq!(own_feed_mask(0), (1 << 12) | (1 << 4));
        assert_eq!(own_feed_mask(0b1), (1 << 12) | (1 << 4) | 1);
    }

    #[test]
    fn compaction_keeps_order() {
        let mut e = [1usize, 2, 3, 4, 5];
        let kept = compact_entries(&mut e, |v| v % 2 == 1);
        assert_eq!(kept, 3);
        assert_eq!(&e[..kept], &[1, 3, 5]);
        let mut none = [7usize, 8];
        assert_eq!(compact_entries(&mut none, |_| false), 0);
    }

    #[test]
    fn own_ids_ring_forgets_the_oldest() {
        assert!(!is_own_id(0));
        record_own_id(0);
        let start = 0x7000_0000u32;
        for id in start..start + OWN_ID_RING as u32 {
            record_own_id(id);
        }
        assert!(has_own_ids());
        assert!(is_own_id(start));
        record_own_id(start + OWN_ID_RING as u32);
        assert!(!is_own_id(start));
        assert!(is_own_id(start + 1));
        assert!(is_own_id(start + OWN_ID_RING as u32));
    }

    #[test]
    fn ticker_shows_plain_notices_only() {
        let plain = HudNotice::text("Paid $50");
        assert_eq!(ticker_text(&plain).as_deref(), Some("Paid $50"));
        let titled = HudNotice::new("Bank", "Paid $50", NoticeKind::Info, 6000);
        assert_eq!(ticker_text(&titled).as_deref(), Some("Bank: Paid $50"));
        let title_only = HudNotice::new("Bank", "", NoticeKind::Info, 6000);
        assert_eq!(ticker_text(&title_only).as_deref(), Some("Bank"));
        for kind in [NoticeKind::Success, NoticeKind::Warning, NoticeKind::Error] {
            let coloured = HudNotice::new("", "Paid", kind, 6000);
            assert_eq!(ticker_text(&coloured), None, "{kind:?}");
        }
        assert_eq!(ticker_text(&HudNotice::text("")), None);
    }

    #[test]
    fn posts_fall_back_when_not_ready() {
        // Never installed in unit tests: the caller keeps the overlay.
        assert!(!is_ready());
        assert!(!post_ticker("hello"));
        assert!(!show_hint("hello", 0));
    }

    #[test]
    fn every_pattern_is_in_the_signatures_file_and_all_are_needed() {
        let toml = include_str!("../../../americasm-signatures.toml");
        let mut map = std::collections::HashMap::new();
        for (i, name) in ResolvedNativeNotify::NAMES.iter().enumerate() {
            assert!(
                toml.contains(&format!("name = \"{name}\"")),
                "{name} missing from americasm-signatures.toml"
            );
            map.insert((*name).to_owned(), 0x1000 + i);
        }
        let r = ResolvedNativeNotify::from_symbol_map(&map).expect("all present");
        assert_eq!(r.ticker_native, 0x1000);
        for name in ResolvedNativeNotify::NAMES {
            let mut short = map.clone();
            short.remove(name);
            assert!(
                ResolvedNativeNotify::from_symbol_map(&short).is_none(),
                "{name}"
            );
        }
    }
}
