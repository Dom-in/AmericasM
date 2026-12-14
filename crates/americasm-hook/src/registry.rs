//! Central lock-free/low-overhead [`HookRegistry`] with per-hook telemetry and automatic
//! panic circuit-breaking for `NonCritical` cosmetic/UI hooks.
//!
//! # Hot-path overhead
//! Once a hook is registered (returning an [`Arc<HookSlot>`]), every invocation executes strictly
//! with atomic counters and a fixed 128-entry lock-free latency ring buffer — zero mutexes and
//! zero heap allocations on the hot path.
//!
//! # Circuit-breaker contract
//! - [`HookCriticality::NonCritical`]: after `>= threshold` (default [`DEFAULT_CIRCUIT_BREAKER_THRESHOLD`] = `3`)
//!   caught panics, the hook automatically transitions to `bypassed = true`, logs **once** to
//!   `stderr`, and skips future callback invocations cleanly (returning the caller's fallback value
//!   without wedging frames).
//! - [`HookCriticality::Critical`]: panics are always safely caught across the FFI boundary and
//!   counted, but the hook is **never** auto-bypassed.

use std::io::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use crate::CAUGHT_PANICS;

/// Default caught-panic threshold after which a [`HookCriticality::NonCritical`] hook auto-bypasses.
pub const DEFAULT_CIRCUIT_BREAKER_THRESHOLD: u64 = 3;

/// Fixed power-of-two ring buffer size for lock-free per-hook p99 latency sampling (µs).
const LATENCY_RING_LEN: usize = 128;
const LATENCY_RING_MASK: usize = LATENCY_RING_LEN - 1;

/// Criticality class governing whether a hook may auto-bypass on repeated panics.
#[derive(Copy, Clone, Debug, Eq, Hash, PartialEq)]
pub enum HookCriticality {
    /// Core engine/rendering/sync hook: panics are caught & counted, NEVER auto-bypassed.
    Critical,
    /// Cosmetic/UI/optional hook: auto-bypasses cleanly after `>= threshold` caught panics.
    NonCritical,
}

/// Point-in-time metrics snapshot for one registered hook.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookMetricsSnapshot {
    pub name: &'static str,
    pub criticality: HookCriticality,
    pub hits: u64,
    pub panics: u64,
    pub bypassed: bool,
    pub max_latency_us: u64,
    pub p99_latency_us: u64,
    pub circuit_breaker_threshold: u64,
}

/// Lock-free per-hook telemetry and circuit-breaker state slot.
pub struct HookSlot {
    name: &'static str,
    criticality: HookCriticality,
    threshold: u64,
    hits: AtomicU64,
    panics: AtomicU64,
    bypassed: AtomicBool,
    bypass_logged: AtomicBool,
    max_latency_us: AtomicU64,
    sample_count: AtomicU64,
    samples_us: [AtomicU32; LATENCY_RING_LEN],
}

impl std::fmt::Debug for HookSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HookSlot")
            .field("name", &self.name)
            .field("criticality", &self.criticality)
            .field("hits", &self.hits.load(Ordering::Relaxed))
            .field("panics", &self.panics.load(Ordering::Relaxed))
            .field("bypassed", &self.bypassed.load(Ordering::Relaxed))
            .field("max_latency_us", &self.max_latency_us.load(Ordering::Relaxed))
            .finish()
    }
}

impl HookSlot {
    fn new(name: &'static str, criticality: HookCriticality, threshold: u64) -> Self {
        Self {
            name,
            criticality,
            threshold: threshold.max(1),
            hits: AtomicU64::new(0),
            panics: AtomicU64::new(0),
            bypassed: AtomicBool::new(false),
            bypass_logged: AtomicBool::new(false),
            max_latency_us: AtomicU64::new(0),
            sample_count: AtomicU64::new(0),
            samples_us: std::array::from_fn(|_| AtomicU32::new(0)),
        }
    }

    #[inline]
    pub const fn name(&self) -> &'static str {
        self.name
    }

    #[inline]
    pub const fn criticality(&self) -> HookCriticality {
        self.criticality
    }

    #[inline]
    pub const fn circuit_breaker_threshold(&self) -> u64 {
        self.threshold
    }

    #[inline]
    pub fn hits(&self) -> u64 {
        self.hits.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn panics(&self) -> u64 {
        self.panics.load(Ordering::Acquire)
    }

    #[inline]
    pub fn is_bypassed(&self) -> bool {
        self.bypassed.load(Ordering::Acquire)
    }

    #[inline]
    pub fn max_latency_us(&self) -> u64 {
        self.max_latency_us.load(Ordering::Relaxed)
    }

    /// Records one latency sample in microseconds (lock-free).
    #[inline]
    pub fn record_latency_us(&self, us: u64) {
        self.max_latency_us.fetch_max(us, Ordering::Relaxed);
        let idx = (self.sample_count.fetch_add(1, Ordering::Relaxed) as usize) & LATENCY_RING_MASK;
        let clamped = us.min(u64::from(u32::MAX)) as u32;
        self.samples_us[idx].store(clamped, Ordering::Relaxed);
    }

    /// Computes nearest-rank p99 latency (µs) across the most recent 128 samples.
    pub fn p99_latency_us(&self) -> u64 {
        let count = (self.sample_count.load(Ordering::Relaxed) as usize).min(LATENCY_RING_LEN);
        if count == 0 {
            return 0;
        }
        let mut buf = [0u32; LATENCY_RING_LEN];
        for (dst, src) in buf.iter_mut().zip(self.samples_us.iter()).take(count) {
            *dst = src.load(Ordering::Relaxed);
        }
        let slice = &mut buf[..count];
        slice.sort_unstable();
        // Nearest-rank p99 index: ceil(0.99 * count) - 1, clamped to valid bounds.
        let idx = ((count * 99).div_ceil(100))
            .saturating_sub(1)
            .min(count - 1);
        u64::from(slice[idx])
    }

    /// Returns a point-in-time [`HookMetricsSnapshot`] for diagnostics / telemetry.
    pub fn snapshot(&self) -> HookMetricsSnapshot {
        HookMetricsSnapshot {
            name: self.name,
            criticality: self.criticality,
            hits: self.hits(),
            panics: self.panics(),
            bypassed: self.is_bypassed(),
            max_latency_us: self.max_latency_us(),
            p99_latency_us: self.p99_latency_us(),
            circuit_breaker_threshold: self.threshold,
        }
    }

    /// Resets the circuit-breaker bypass flag and panic counter (for controlled recovery/tests).
    pub fn reset_circuit_breaker(&self) {
        self.panics.store(0, Ordering::Release);
        self.bypass_logged.store(false, Ordering::Release);
        self.bypassed.store(false, Ordering::Release);
    }

    /// Executes `f` inside `catch_unwind` with lock-free latency tracking and automatic
    /// circuit-breaking for [`HookCriticality::NonCritical`] hooks.
    ///
    /// If the circuit breaker has already tripped for this hook, `f` is NOT invoked and `default`
    /// is returned immediately.
    #[inline]
    pub fn execute<R, F: FnOnce() -> R>(&self, default: R, f: F) -> R {
        if self.is_bypassed() {
            return default;
        }
        self.hits.fetch_add(1, Ordering::Relaxed);
        let started = Instant::now();
        match catch_unwind(AssertUnwindSafe(f)) {
            Ok(v) => {
                let elapsed_us = started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
                self.record_latency_us(elapsed_us);
                v
            }
            Err(payload) => {
                let elapsed_us = started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
                self.record_latency_us(elapsed_us);
                let global_count = CAUGHT_PANICS.fetch_add(1, Ordering::Relaxed) + 1;
                let hook_panics = self.panics.fetch_add(1, Ordering::AcqRel) + 1;
                let msg = if let Some(s) = payload.downcast_ref::<&str>() {
                    *s
                } else if let Some(s) = payload.downcast_ref::<String>() {
                    s.as_str()
                } else {
                    "non-string panic payload"
                };
                let _ = std::io::stderr().write_all(
                    format!(
                        "[americasm-hook] PANIC caught at FFI boundary '{}' (hook #{hook_panics}, global #{global_count}): {msg}\n",
                        self.name
                    )
                    .as_bytes(),
                );
                if self.criticality == HookCriticality::NonCritical && hook_panics >= self.threshold
                {
                    self.bypassed.store(true, Ordering::Release);
                    if !self.bypass_logged.swap(true, Ordering::AcqRel) {
                        let _ = std::io::stderr().write_all(
                            format!(
                                "[americasm-hook] CIRCUIT BREAKER tripped for NonCritical hook '{}' after {hook_panics} panics (threshold={}); auto-bypassing future invocations\n",
                                self.name, self.threshold
                            )
                            .as_bytes(),
                        );
                    }
                }
                default
            }
        }
    }
}

/// Central registry of installed/guarded hooks, tracking per-hook hit count, latency, panics,
/// and circuit-breaker state.
#[derive(Default)]
pub struct HookRegistry {
    slots: Mutex<Vec<Arc<HookSlot>>>,
}

static GLOBAL_REGISTRY: OnceLock<HookRegistry> = OnceLock::new();

impl HookRegistry {
    /// Creates an isolated registry instance (useful for deterministic unit tests).
    pub const fn new() -> Self {
        Self {
            slots: Mutex::new(Vec::new()),
        }
    }

    /// Returns the process-wide global [`HookRegistry`].
    pub fn global() -> &'static Self {
        GLOBAL_REGISTRY.get_or_init(Self::new)
    }

    /// Registers a hook with the default circuit-breaker threshold
    /// ([`DEFAULT_CIRCUIT_BREAKER_THRESHOLD`] = 3).
    ///
    /// If a hook with the same `name` is already registered, returns the existing [`Arc<HookSlot>`]
    /// without duplicating entries (preserving telemetry across hot-detach/re-attach cycles).
    pub fn register(&self, name: &'static str, criticality: HookCriticality) -> Arc<HookSlot> {
        self.register_with_threshold(name, criticality, DEFAULT_CIRCUIT_BREAKER_THRESHOLD)
    }

    /// Registers a hook with a custom circuit-breaker panic threshold (`>= 1`).
    ///
    /// If a hook with the same `name` is already registered with identical `(criticality, threshold)`,
    /// returns the existing [`Arc<HookSlot>`]; if `criticality` or `threshold` changed, replaces
    /// the slot in place so updated criticality is never silently ignored.
    pub fn register_with_threshold(
        &self,
        name: &'static str,
        criticality: HookCriticality,
        threshold: u64,
    ) -> Arc<HookSlot> {
        let clamped_threshold = threshold.max(1);
        let mut guard = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.iter_mut().find(|s| s.name == name) {
            if existing.criticality == criticality && existing.threshold == clamped_threshold {
                return Arc::clone(existing);
            }
            let replacement = Arc::new(HookSlot::new(name, criticality, clamped_threshold));
            *existing = Arc::clone(&replacement);
            return replacement;
        }
        let slot = Arc::new(HookSlot::new(name, criticality, clamped_threshold));
        guard.push(Arc::clone(&slot));
        slot
    }

    /// Looks up a previously registered hook slot by exact name.
    pub fn get(&self, name: &str) -> Option<Arc<HookSlot>> {
        let guard = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        guard.iter().find(|s| s.name == name).map(Arc::clone)
    }

    /// Returns a snapshot of every registered hook's metrics.
    pub fn snapshots(&self) -> Vec<HookMetricsSnapshot> {
        let guard = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        guard.iter().map(|s| s.snapshot()).collect()
    }

    /// Returns the total number of registered hooks.
    pub fn len(&self) -> usize {
        let guard = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        guard.len()
    }

    /// Returns `true` if no hooks are registered yet.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the count of currently circuit-broken (`bypassed`) hooks.
    pub fn tripped_count(&self) -> usize {
        let guard = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        guard.iter().filter(|s| s.is_bypassed()).count()
    }

    /// Removes one hook slot by exact `name` during atomic hot-detach teardown.
    /// Returns `true` if an entry was removed.
    pub fn unregister(&self, name: &str) -> bool {
        let mut guard = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let before = guard.len();
        guard.retain(|s| s.name != name);
        guard.len() != before
    }

    /// Clears all registered hook slots during full hot-detach teardown, returning how many
    /// slots were removed so callers can verify zero leaked entries across server switches.
    pub fn clear(&self) -> usize {
        let mut guard = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let removed = guard.len();
        guard.clear();
        removed
    }
}

/// Returns the process-wide global [`HookRegistry`].
#[inline]
pub fn global_registry() -> &'static HookRegistry {
    HookRegistry::global()
}

/// Registers a hook in [`HookRegistry::global`].
#[inline]
pub fn register_hook(name: &'static str, criticality: HookCriticality) -> Arc<HookSlot> {
    HookRegistry::global().register(name, criticality)
}

/// Executes `f` inside a registered [`HookSlot`]'s panic guard, latency tracker, and
/// circuit-breaker.
#[inline]
pub fn ffi_guard_slot<R, F: FnOnce() -> R>(slot: &HookSlot, default: R, f: F) -> R {
    slot.execute(default, f)
}
