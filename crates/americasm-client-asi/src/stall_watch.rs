//! Deadlock-free Win64 thread-stall sampler for hung game threads.
//!
//! When the title's main or script thread stops making progress, a background watchdog thread
//! calls [`sample_stalled_threads`] to capture real hardware call stacks across all other threads
//! of the process and format deduplicated title-image RVA chains for the crash/diagnostics bundle.
//!
//! **Deadlock-safety invariant:** Inside `SuspendThread` .. `ResumeThread` (enforced via an RAII
//! `Drop` guard), ONLY `GetThreadContext` and a bounded `ReadProcessMemory` copy of the thread's
//! stack into a fixed stack buffer execute — ZERO heap allocations, ZERO Rust locks, ZERO logging,
//! and ZERO `RtlLookupFunctionEntry`/`RtlVirtualUnwind` calls (which acquire ntdll's inverted
//! function-table lock!). All unwinding runs strictly AFTER `ResumeThread` against the immutable
//! copied stack slice with verified `UNWIND_INFO` bounds.

#![deny(unsafe_op_in_unsafe_fn)]

/// Maximum number of peer threads enumerated in one stall snapshot.
pub const MAX_SAMPLED_THREADS: usize = 128;

/// Maximum number of unwound stack frames captured per thread.
pub const MAX_UNWIND_FRAMES: usize = 40;

/// Maximum bytes copied from a suspended thread's stack (`RSP..`) before immediately resuming it.
pub const STACK_COPY_BYTES: usize = 16 * 1024;

/// Builds the bounded list of peer thread IDs to sample, always prioritizing `mark_tid` at index 0
/// (when non-zero and distinct from `self_tid`) so >128-thread host processes never omit the
/// stalled main script thread.
pub fn prioritize_thread_ids(
    enumerated: &[u32],
    self_tid: u32,
    mark_tid: u32,
    max_threads: usize,
) -> Vec<u32> {
    if max_threads == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(max_threads.min(enumerated.len().saturating_add(1)));
    if mark_tid != 0 && mark_tid != self_tid {
        out.push(mark_tid);
    }
    for &tid in enumerated {
        if out.len() >= max_threads {
            break;
        }
        if tid == 0 || tid == self_tid || tid == mark_tid || out.contains(&tid) {
            continue;
        }
        out.push(tid);
    }
    out
}

/// Raw unwound instruction pointers captured from a single thread while suspended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CapturedThreadStack {
    pub tid: u32,
    pub frames: Vec<u64>,
}

/// Deduplicated call-chain entry across one or more threads.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeduplicatedStackChain {
    /// Formatted RVA chain (innermost first, `,` adjacent title frames, `|` gap outside title,
    /// `wait>` prefix when the innermost frame is outside the title image).
    pub chain: String,
    /// Number of sampled threads sharing this exact chain.
    pub thread_count: usize,
    /// `true` if `mark_tid` (e.g. the main script thread) is one of the threads in this bucket.
    pub includes_marked_thread: bool,
}

/// Structured result returned by [`format_stall_snapshot`] and [`sample_stalled_threads`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct StallSnapshot {
    pub total_other_threads: usize,
    pub no_title_frames_count: usize,
    pub chains: Vec<DeduplicatedStackChain>,
    pub summary_line: String,
}

impl StallSnapshot {
    /// Formats a single crash-log line suitable for `asi-crash.log` and crash breadcrumbs.
    pub fn to_crash_log_line(&self) -> String {
        format!(
            "[americasm-stall] sha={} {}\n",
            crate::diag_log::BUILD_GIT_SHA,
            self.summary_line
        )
    }
}

/// Returns `true` when `addr` lies inside the executable code region of `[title_base, title_base + title_size)`.
#[inline]
pub const fn is_in_title_code(addr: u64, title_base: usize, title_size: usize) -> bool {
    if title_base == 0 || title_size <= 0x1000 {
        return false;
    }
    let a = addr as usize;
    a >= title_base.saturating_add(0x1000) && a < title_base.saturating_add(title_size)
}

/// Pure, deterministic formatter & deduplicator turning captured thread RIP arrays into a
/// compact, deduplicated [`StallSnapshot`] with module-relative title RVAs.
pub fn format_stall_snapshot(
    captured: &[CapturedThreadStack],
    total_other_threads: usize,
    title_base: usize,
    title_size: usize,
    mark_tid: u32,
) -> StallSnapshot {
    let mut chains: Vec<DeduplicatedStackChain> = Vec::new();
    let mut no_title_frames_count = 0usize;

    for thread in captured {
        let is_marked = mark_tid != 0 && thread.tid == mark_tid;
        if !thread
            .frames
            .iter()
            .any(|&ip| is_in_title_code(ip, title_base, title_size))
        {
            no_title_frames_count += 1;
            continue;
        }

        let mut text = String::new();
        let mut had_gap = false;
        for &ip in &thread.frames {
            if is_in_title_code(ip, title_base, title_size) {
                if !text.is_empty() {
                    text.push(if had_gap { '|' } else { ',' });
                }
                let rva = (ip as usize).saturating_sub(title_base);
                text.push_str(&format!("{rva:x}"));
                had_gap = false;
            } else {
                had_gap = true;
            }
        }
        if thread
            .frames
            .first()
            .is_some_and(|&ip| !is_in_title_code(ip, title_base, title_size))
        {
            text.insert_str(0, "wait>");
        }

        if let Some(existing) = chains.iter_mut().find(|c| c.chain == text) {
            existing.thread_count += 1;
            existing.includes_marked_thread |= is_marked;
        } else {
            chains.push(DeduplicatedStackChain {
                chain: text,
                thread_count: 1,
                includes_marked_thread: is_marked,
            });
        }
    }

    let mut summary_line = format!(
        "threads={} no_title_frames={}",
        total_other_threads, no_title_frames_count
    );
    for entry in &chains {
        summary_line.push_str(&format!(
            " {}x{}[{}]",
            entry.thread_count,
            if entry.includes_marked_thread {
                "*"
            } else {
                ""
            },
            entry.chain
        ));
    }

    StallSnapshot {
        total_other_threads,
        no_title_frames_count,
        chains,
        summary_line,
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod win64_unwind {
    use super::{
        CapturedThreadStack, MAX_SAMPLED_THREADS, MAX_UNWIND_FRAMES, STACK_COPY_BYTES,
        StallSnapshot, format_stall_snapshot, prioritize_thread_ids,
    };
    use crate::process_mem::{ProcessMemory, SelfProcessMemory};

    const TH32CS_SNAPTHREAD: u32 = 0x0000_0004;
    /// `THREAD_SUSPEND_RESUME (0x2) | THREAD_GET_CONTEXT (0x8) | THREAD_QUERY_INFORMATION (0x40)`.
    const THREAD_SAMPLE_ACCESS: u32 = 0x004A;
    /// `CONTEXT_AMD64 (0x100000) | CONTEXT_CONTROL (0x1) | CONTEXT_INTEGER (0x2) | CONTEXT_FLOATING_POINT (0x8)`.
    const CONTEXT_UNWIND_FLAGS: u32 = 0x0010_000B;
    const CTX_OFF_FLAGS: usize = 0x30;
    const CTX_OFF_RAX: usize = 0x78;
    const CTX_OFF_RSP: usize = 0x98;
    const CTX_OFF_RIP: usize = 0xF8;
    const CTX_INT_REG_COUNT: usize = 16;

    #[repr(C)]
    struct ThreadEntry32 {
        dw_size: u32,
        cnt_usage: u32,
        th32_thread_id: u32,
        th32_owner_process_id: u32,
        tp_base_pri: i32,
        tp_delta_pri: i32,
        dw_flags: u32,
    }

    /// 16-byte aligned AMD64 `CONTEXT` buffer (`0x4D0` bytes).
    #[repr(C, align(16))]
    pub(super) struct Amd64Context(pub(super) [u8; 0x4D0]);

    struct ThreadHandleGuard(isize);
    impl Drop for ThreadHandleGuard {
        fn drop(&mut self) {
            if self.0 != 0 && self.0 != -1 {
                // SAFETY: valid handle owned exclusively by this guard.
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    struct SuspendGuard(isize);
    impl Drop for SuspendGuard {
        fn drop(&mut self) {
            if self.0 != 0 && self.0 != -1 {
                // SAFETY: matches one successful `SuspendThread(self.0)`.
                unsafe {
                    ResumeThread(self.0);
                }
            }
        }
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcessId() -> u32;
        fn GetCurrentThreadId() -> u32;
        fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> isize;
        fn Thread32First(h_snapshot: isize, lpte: *mut ThreadEntry32) -> i32;
        fn Thread32Next(h_snapshot: isize, lpte: *mut ThreadEntry32) -> i32;
        fn OpenThread(dw_desired_access: u32, b_inherit_handle: i32, dw_thread_id: u32) -> isize;
        fn SuspendThread(h_thread: isize) -> u32;
        fn ResumeThread(h_thread: isize) -> u32;
        fn GetThreadContext(h_thread: isize, lp_context: *mut Amd64Context) -> i32;
        fn CloseHandle(h_object: isize) -> i32;
        fn RtlLookupFunctionEntry(
            control_pc: u64,
            image_base: *mut u64,
            history_table: *mut core::ffi::c_void,
        ) -> *mut core::ffi::c_void;
        fn RtlVirtualUnwind(
            handler_type: u32,
            image_base: u64,
            control_pc: u64,
            function_entry: *mut core::ffi::c_void,
            context_record: *mut Amd64Context,
            handler_data: *mut *mut core::ffi::c_void,
            establisher_frame: *mut u64,
            context_pointers: *mut core::ffi::c_void,
        ) -> *mut core::ffi::c_void;
    }

    #[inline]
    pub(super) fn read_ctx_u64(ctx: &Amd64Context, off: usize) -> u64 {
        u64::from_le_bytes([
            ctx.0[off],
            ctx.0[off + 1],
            ctx.0[off + 2],
            ctx.0[off + 3],
            ctx.0[off + 4],
            ctx.0[off + 5],
            ctx.0[off + 6],
            ctx.0[off + 7],
        ])
    }

    #[inline]
    pub(super) fn write_ctx_u64(ctx: &mut Amd64Context, off: usize, val: u64) {
        ctx.0[off..off + 8].copy_from_slice(&val.to_le_bytes());
    }

    /// Relocates any AMD64 integer register (`Rax..R15`) in `ctx` whose value falls within
    /// `[orig_rsp, orig_rsp + copied_len)` so it points to the matching offset inside `local_buf_addr`.
    /// This lets post-resume `RtlVirtualUnwind` read strictly from the immutable copied stack slice.
    ///
    /// Safe to invoke after every `RtlVirtualUnwind` step whenever `[orig_rsp, orig_rsp + copied_len)`
    /// and `[local_buf_addr, local_buf_addr + copied_len)` are disjoint (normal thread stack vs heap),
    /// ensuring popped callee-saved frame pointers (e.g. caller `RBP`) are relocated too.
    pub(super) fn relocate_context_for_stack_copy(
        ctx: &mut Amd64Context,
        orig_rsp: u64,
        copied_len: usize,
        local_buf_addr: u64,
    ) {
        if copied_len == 0 {
            return;
        }
        let orig_end = orig_rsp.saturating_add(copied_len as u64);
        let local_end = local_buf_addr.saturating_add(copied_len as u64);
        // Never double-relocate if the ranges overlap.
        if orig_rsp < local_end && local_buf_addr < orig_end {
            return;
        }
        for reg in 0..CTX_INT_REG_COUNT {
            let off = CTX_OFF_RAX + reg * 8;
            let val = read_ctx_u64(ctx, off);
            if val >= orig_rsp && val < orig_end {
                let rel = val - orig_rsp;
                write_ctx_u64(ctx, off, local_buf_addr.wrapping_add(rel));
            }
        }
    }

    /// Safely copies up to `dst.len()` contiguous readable bytes starting at `rsp` via kernel-probed
    /// `ReadProcessMemory` in page-bounded chunks so guard pages / stack ends never fault.
    fn copy_stack_prefix_safe(rsp: usize, dst: &mut [u8]) -> usize {
        if !(0x1_0000..0x7FFF_FFFF_0000).contains(&rsp) || dst.is_empty() {
            return 0;
        }
        let mem = SelfProcessMemory::new();
        let mut copied = 0usize;
        while copied < dst.len() {
            let Some(addr) = rsp.checked_add(copied) else {
                break;
            };
            let page_rem = 0x1000 - (addr & 0xFFF);
            let step = (dst.len() - copied).min(page_rem);
            if !mem.read_bytes(addr, &mut dst[copied..copied + step]) {
                // On partial failure within the final page, stop cleanly at the verified prefix.
                break;
            }
            copied += step;
        }
        copied
    }

    /// Conservative stack-access bounds extracted from PE32+ `UNWIND_INFO` (including chained hops).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) struct UnwindStackSpan {
        pub(super) max_read_bytes: usize,
        pub(super) frame_reg: u8,
        pub(super) frame_offset_bytes: usize,
    }

    /// Conservatively bounds the stack bytes read by `RtlVirtualUnwind` for `fn_entry` by reading
    /// its PE32+ `UNWIND_INFO` via [`ProcessMemory`]. Tracks `frame_reg`, `FrameOffset * 16`, and
    /// cumulative `total_alloc` across all `UNW_FLAG_CHAININFO` hops, returning `None` if the
    /// unwind metadata is unreadable, corrupt, unsupported, or has conflicting chained frame regs.
    pub(super) fn estimate_unwind_stack_span<M: ProcessMemory>(
        mem: &M,
        image_base: u64,
        fn_entry_addr: usize,
    ) -> Option<UnwindStackSpan> {
        let mut cur_entry_addr = fn_entry_addr;
        let mut total_alloc: usize = 0;
        let mut max_offset: usize = 0;
        let mut effective_frame_reg: u8 = 0;
        let mut effective_frame_offset_bytes: usize = 0;

        for _hop in 0..8usize {
            let rf = mem.read_array::<12>(cur_entry_addr)?;
            let unwind_rva = u32::from_le_bytes([rf[8], rf[9], rf[10], rf[11]]) as usize;
            if unwind_rva == 0 {
                return None;
            }
            let info_addr = (image_base as usize).checked_add(unwind_rva)?;
            let hdr = mem.read_array::<4>(info_addr)?;
            let version = hdr[0] & 0x07;
            let flags = hdr[0] >> 3;
            if version != 1 && version != 2 {
                return None;
            }
            let code_count = usize::from(hdr[2]);
            let frame_reg = hdr[3] & 0x0F;
            let frame_offset_bytes = usize::from(hdr[3] >> 4) * 16;
            if frame_reg != 0 {
                if usize::from(frame_reg) >= CTX_INT_REG_COUNT {
                    return None;
                }
                if effective_frame_reg == 0 {
                    effective_frame_reg = frame_reg;
                    effective_frame_offset_bytes = frame_offset_bytes;
                } else if effective_frame_reg != frame_reg
                    || effective_frame_offset_bytes != frame_offset_bytes
                {
                    // Bail cleanly if chained hops disagree on the frame register/offset.
                    return None;
                }
            }

            let mut i = 0usize;
            while i < code_count {
                let code_addr = info_addr.checked_add(4 + i * 2)?;
                let code = mem.read_array::<2>(code_addr)?;
                let op = code[1] & 0x0F;
                let info = usize::from(code[1] >> 4);
                match op {
                    0 => {
                        // UWOP_PUSH_NONVOL
                        total_alloc = total_alloc.checked_add(8)?;
                        max_offset = max_offset.max(total_alloc);
                        i += 1;
                    }
                    1 => {
                        // UWOP_ALLOC_LARGE
                        let alloc = if info == 0 {
                            if i + 1 >= code_count {
                                return None;
                            }
                            let raw = usize::from(mem.read_u16(info_addr.checked_add(4 + (i + 1) * 2)?)?);
                            i += 2;
                            raw.checked_mul(8)?
                        } else if info == 1 {
                            if i + 2 >= code_count {
                                return None;
                            }
                            let raw = mem.read_u32(info_addr.checked_add(4 + (i + 1) * 2)?)? as usize;
                            i += 3;
                            raw
                        } else {
                            return None;
                        };
                        total_alloc = total_alloc.checked_add(alloc)?;
                        max_offset = max_offset.max(total_alloc);
                    }
                    2 => {
                        // UWOP_ALLOC_SMALL
                        total_alloc = total_alloc.checked_add((info + 1) * 8)?;
                        max_offset = max_offset.max(total_alloc);
                        i += 1;
                    }
                    3 => {
                        // UWOP_SET_FPREG
                        i += 1;
                    }
                    4 => {
                        // UWOP_SAVE_NONVOL (relative to current RSP after prior unwind ops/hops)
                        if i + 1 >= code_count {
                            return None;
                        }
                        let off = usize::from(mem.read_u16(info_addr.checked_add(4 + (i + 1) * 2)?)?)
                            .checked_mul(8)?;
                        max_offset = max_offset.max(total_alloc.checked_add(off)?.checked_add(8)?);
                        i += 2;
                    }
                    5 => {
                        // UWOP_SAVE_NONVOL_FAR
                        if i + 2 >= code_count {
                            return None;
                        }
                        let off = mem.read_u32(info_addr.checked_add(4 + (i + 1) * 2)?)? as usize;
                        max_offset = max_offset.max(total_alloc.checked_add(off)?.checked_add(8)?);
                        i += 3;
                    }
                    6 => {
                        // UWOP_EPILOG (v2)
                        i += 1;
                    }
                    8 => {
                        // UWOP_SAVE_XMM128
                        if i + 1 >= code_count {
                            return None;
                        }
                        let off = usize::from(mem.read_u16(info_addr.checked_add(4 + (i + 1) * 2)?)?)
                            .checked_mul(16)?;
                        max_offset = max_offset.max(total_alloc.checked_add(off)?.checked_add(16)?);
                        i += 2;
                    }
                    9 => {
                        // UWOP_SAVE_XMM128_FAR
                        if i + 2 >= code_count {
                            return None;
                        }
                        let off = mem.read_u32(info_addr.checked_add(4 + (i + 1) * 2)?)? as usize;
                        max_offset = max_offset.max(total_alloc.checked_add(off)?.checked_add(16)?);
                        i += 3;
                    }
                    10 => {
                        // UWOP_PUSH_MACHFRAME
                        let sz = if info == 0 { 40 } else { 48 };
                        total_alloc = total_alloc.checked_add(sz)?;
                        max_offset = max_offset.max(total_alloc);
                        i += 1;
                    }
                    _ => return None,
                }
            }

            // Return address sits at `[rsp + total_alloc]`.
            max_offset = max_offset.max(total_alloc.checked_add(8)?);

            // UNW_FLAG_CHAININFO (0x4): follow chained RUNTIME_FUNCTION.
            if (flags & 0x04) != 0 {
                let aligned_codes = (code_count + 1) & !1;
                cur_entry_addr = info_addr.checked_add(4 + aligned_codes * 2)?;
            } else {
                return Some(UnwindStackSpan {
                    max_read_bytes: max_offset,
                    frame_reg: effective_frame_reg,
                    frame_offset_bytes: effective_frame_offset_bytes,
                });
            }
        }
        None
    }

    /// Verifies that both `cur_rsp` and any active frame register (`fp`, including `fp - FrameOffset*16`)
    /// plus `span.max_read_bytes` lie strictly inside `[local_buf_start, local_buf_end]`.
    pub(super) fn validate_unwind_bounds(
        ctx: &Amd64Context,
        span: UnwindStackSpan,
        local_buf_start: u64,
        local_buf_end: u64,
    ) -> bool {
        let cur_rsp = read_ctx_u64(ctx, CTX_OFF_RSP);
        if cur_rsp < local_buf_start || cur_rsp >= local_buf_end {
            return false;
        }
        let needed = span.max_read_bytes as u64;
        if cur_rsp.checked_add(needed).is_none_or(|e| e > local_buf_end) {
            return false;
        }
        if span.frame_reg != 0 {
            if usize::from(span.frame_reg) >= CTX_INT_REG_COUNT {
                return false;
            }
            let fp = read_ctx_u64(ctx, CTX_OFF_RAX + usize::from(span.frame_reg) * 8);
            if fp < local_buf_start || fp >= local_buf_end {
                return false;
            }
            let Some(fp_low) = fp.checked_sub(span.frame_offset_bytes as u64) else {
                return false;
            };
            if fp_low < local_buf_start {
                return false;
            }
            if fp.checked_add(needed).is_none_or(|e| e > local_buf_end) {
                return false;
            }
        }
        true
    }

    /// Captures deduplicated unwound call stacks for all other threads in the current process.
    ///
    /// Strictly zero heap allocations, zero locks, and zero `RtlLookupFunctionEntry`/
    /// `RtlVirtualUnwind` calls occur while any target thread is suspended.
    pub fn sample_stalled_threads(
        title_base: usize,
        title_size: usize,
        mark_tid: u32,
    ) -> StallSnapshot {
        let mut enumerated_tids = Vec::with_capacity(MAX_SAMPLED_THREADS);
        let self_tid: u32;

        // SAFETY: standard Win32 Toolhelp snapshot over our own stack struct.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snap == -1 || snap == 0 {
                return StallSnapshot {
                    summary_line: "threads=0 error=snapshot_failed".to_owned(),
                    ..StallSnapshot::default()
                };
            }
            let _snap_guard = ThreadHandleGuard(snap);
            let pid = GetCurrentProcessId();
            self_tid = GetCurrentThreadId();
            let mut entry = ThreadEntry32 {
                dw_size: core::mem::size_of::<ThreadEntry32>() as u32,
                cnt_usage: 0,
                th32_thread_id: 0,
                th32_owner_process_id: 0,
                tp_base_pri: 0,
                tp_delta_pri: 0,
                dw_flags: 0,
            };
            if Thread32First(snap, &mut entry) != 0 {
                loop {
                    if entry.th32_owner_process_id == pid && entry.th32_thread_id != self_tid {
                        enumerated_tids.push(entry.th32_thread_id);
                    }
                    entry.dw_size = core::mem::size_of::<ThreadEntry32>() as u32;
                    if Thread32Next(snap, &mut entry) == 0 {
                        break;
                    }
                }
            }
        }

        let total_other_threads = enumerated_tids.len();
        let tids = prioritize_thread_ids(&enumerated_tids, self_tid, mark_tid, MAX_SAMPLED_THREADS);

        let mem = SelfProcessMemory::new();
        let mut captured: Vec<CapturedThreadStack> = Vec::with_capacity(tids.len());
        let mut stack_copy = vec![0u8; STACK_COPY_BYTES];

        for tid in tids {
            let mut ctx = Amd64Context([0u8; 0x4D0]);
            ctx.0[CTX_OFF_FLAGS..CTX_OFF_FLAGS + 4]
                .copy_from_slice(&CONTEXT_UNWIND_FLAGS.to_le_bytes());

            let (got_ctx, orig_rsp, copied_len) = {
                // SAFETY: `OpenThread` handle closed by `ThreadHandleGuard`, `SuspendThread`
                // resumed unconditionally by `SuspendGuard` on scope exit. ONLY `GetThreadContext`
                // and bounded `ReadProcessMemory` execute while suspended.
                let handle = unsafe { OpenThread(THREAD_SAMPLE_ACCESS, 0, tid) };
                if handle == 0 {
                    continue;
                }
                let _handle_guard = ThreadHandleGuard(handle);
                if unsafe { SuspendThread(handle) } == u32::MAX {
                    continue;
                }
                let suspend_guard = SuspendGuard(handle);
                let ok = unsafe { GetThreadContext(handle, &mut ctx) } != 0;
                let (rsp, copied) = if ok {
                    let rsp_val = read_ctx_u64(&ctx, CTX_OFF_RSP);
                    let n = copy_stack_prefix_safe(rsp_val as usize, &mut stack_copy);
                    (rsp_val, n)
                } else {
                    (0, 0)
                };
                // Immediately resume the target thread before ANY unwind/ntdll lock acquisition!
                drop(suspend_guard);
                (ok, rsp, copied)
            };

            if !got_ctx {
                continue;
            }

            // Relocate stack-pointing registers in `ctx` into our immutable `stack_copy` buffer
            // so post-resume `RtlVirtualUnwind` never touches the resumed thread's live stack.
            let local_buf_start = stack_copy.as_ptr() as u64;
            let local_buf_end = local_buf_start.saturating_add(copied_len as u64);
            relocate_context_for_stack_copy(&mut ctx, orig_rsp, copied_len, local_buf_start);

            let mut stack_frames = [0u64; MAX_UNWIND_FRAMES];
            let mut frame_count = 0usize;

            while frame_count < MAX_UNWIND_FRAMES {
                let rip = read_ctx_u64(&ctx, CTX_OFF_RIP);
                if rip < 0x1_0000 {
                    break;
                }
                stack_frames[frame_count] = rip;
                frame_count += 1;

                let cur_rsp = read_ctx_u64(&ctx, CTX_OFF_RSP);
                if copied_len == 0 || cur_rsp < local_buf_start || cur_rsp >= local_buf_end {
                    break;
                }

                let mut image_base = 0u64;
                // SAFETY: target thread has already been resumed; ntdll lock is deadlock-free.
                let fn_entry =
                    unsafe { RtlLookupFunctionEntry(rip, &mut image_base, core::ptr::null_mut()) };
                if fn_entry.is_null() {
                    // Leaf function: return address sits at [RSP] inside `stack_copy`.
                    let rel = (cur_rsp - local_buf_start) as usize;
                    if rel.checked_add(8).is_none_or(|e| e > copied_len) {
                        break;
                    }
                    let ret_rip = u64::from_le_bytes([
                        stack_copy[rel],
                        stack_copy[rel + 1],
                        stack_copy[rel + 2],
                        stack_copy[rel + 3],
                        stack_copy[rel + 4],
                        stack_copy[rel + 5],
                        stack_copy[rel + 6],
                        stack_copy[rel + 7],
                    ]);
                    write_ctx_u64(&mut ctx, CTX_OFF_RIP, ret_rip);
                    write_ctx_u64(&mut ctx, CTX_OFF_RSP, cur_rsp.wrapping_add(8));
                } else {
                    let Some(span) =
                        estimate_unwind_stack_span(&mem, image_base, fn_entry as usize)
                    else {
                        break;
                    };
                    // Validate BOTH `cur_rsp` and any active `frame_reg` (including `FrameOffset * 16`
                    // lower bound and upper `fp + max_read_bytes <= local_buf_end`) stay strictly
                    // inside `stack_copy` so `RtlVirtualUnwind` can never AV.
                    if !validate_unwind_bounds(&ctx, span, local_buf_start, local_buf_end) {
                        break;
                    }
                    let mut handler_data = core::ptr::null_mut();
                    let mut establisher = 0u64;
                    // SAFETY: `fn_entry` is valid from `RtlLookupFunctionEntry`, target thread is
                    // resumed, and every stack access in `UNWIND_INFO` was verified inside `stack_copy`.
                    unsafe {
                        RtlVirtualUnwind(
                            0,
                            image_base,
                            rip,
                            fn_entry,
                            &mut ctx,
                            &mut handler_data,
                            &mut establisher,
                            core::ptr::null_mut(),
                        );
                    }
                    // Re-relocate any popped callee-saved registers (e.g. caller `RBP`) that still
                    // point into `[orig_rsp, orig_rsp + copied_len)` so subsequent frames unwind
                    // strictly from `stack_copy` rather than the resumed thread's live stack.
                    relocate_context_for_stack_copy(&mut ctx, orig_rsp, copied_len, local_buf_start);
                    // Guard against degenerate zero-progress unwind loops or out-of-buffer RSP.
                    let next_rsp = read_ctx_u64(&ctx, CTX_OFF_RSP);
                    let next_rip = read_ctx_u64(&ctx, CTX_OFF_RIP);
                    if next_rsp < local_buf_start
                        || next_rsp >= local_buf_end
                        || (next_rsp <= cur_rsp && next_rip == rip)
                    {
                        break;
                    }
                }
            }

            if frame_count > 0 {
                captured.push(CapturedThreadStack {
                    tid,
                    frames: stack_frames[..frame_count].to_vec(),
                });
            }
        }

        format_stall_snapshot(
            &captured,
            total_other_threads,
            title_base,
            title_size,
            mark_tid,
        )
    }
}

/// Samples every peer thread in the process via lock-free `SuspendThread` + `GetThreadContext` +
/// `RtlLookupFunctionEntry` + `RtlVirtualUnwind` (with zero allocations while suspended) and
/// returns a deduplicated [`StallSnapshot`] with title-image RVAs.
pub fn sample_stalled_threads(title_base: usize, title_size: usize, mark_tid: u32) -> StallSnapshot {
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        win64_unwind::sample_stalled_threads(title_base, title_size, mark_tid)
    }
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    {
        let _ = (title_base, title_size, mark_tid);
        StallSnapshot::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stall_snapshot_formats_deduplicated_rvas_gaps_wait_prefix_and_marked_thread() {
        let base = 0x1_4000_0000usize;
        let size = 0x0600_0000usize;
        let outside = 0x7FF9_1234_5678u64;

        let captured = vec![
            // Main thread (tid 100): blocked in OS wait -> title+0x2215c -> gap -> title+0x1040
            CapturedThreadStack {
                tid: 100,
                frames: vec![
                    outside,
                    (base + 0x2_215C) as u64,
                    outside + 0x40,
                    (base + 0x1040) as u64,
                ],
            },
            // Two identical idle workers sharing the exact same chain inside the title
            CapturedThreadStack {
                tid: 201,
                frames: vec![(base + 0x5_0000) as u64, (base + 0x5_0100) as u64],
            },
            CapturedThreadStack {
                tid: 202,
                frames: vec![(base + 0x5_0000) as u64, (base + 0x5_0100) as u64],
            },
            // Pure OS thread with zero title frames
            CapturedThreadStack {
                tid: 300,
                frames: vec![outside, outside + 0x100],
            },
        ];

        let snap = format_stall_snapshot(&captured, 4, base, size, 100);
        assert_eq!(snap.total_other_threads, 4);
        assert_eq!(snap.no_title_frames_count, 1);
        assert_eq!(snap.chains.len(), 2);

        assert_eq!(snap.chains[0].chain, "wait>2215c|1040");
        assert_eq!(snap.chains[0].thread_count, 1);
        assert!(snap.chains[0].includes_marked_thread);

        assert_eq!(snap.chains[1].chain, "50000,50100");
        assert_eq!(snap.chains[1].thread_count, 2);
        assert!(!snap.chains[1].includes_marked_thread);

        assert_eq!(
            snap.summary_line,
            "threads=4 no_title_frames=1 1x*[wait>2215c|1040] 2x[50000,50100]"
        );
        let log_line = snap.to_crash_log_line();
        assert!(log_line.starts_with("[americasm-stall] sha="));
        assert!(log_line.contains("1x*[wait>2215c|1040]"));
        assert!(log_line.ends_with('\n'));
    }

    #[test]
    fn title_code_bounds_reject_pe_header_and_out_of_range_addresses() {
        let base = 0x1_4000_0000usize;
        let size = 0x0100_0000usize;
        assert!(!is_in_title_code(base as u64, base, size));
        assert!(!is_in_title_code((base + 0xFFF) as u64, base, size));
        assert!(is_in_title_code((base + 0x1000) as u64, base, size));
        assert!(is_in_title_code((base + size - 1) as u64, base, size));
        assert!(!is_in_title_code((base + size) as u64, base, size));
        assert!(!is_in_title_code(0x1_4000_2000, 0, size));
    }

    #[test]
    fn prioritize_thread_ids_always_places_marked_tid_first_even_beyond_cap() {
        let all: Vec<u32> = (1000..1200).collect();
        let prioritized = prioritize_thread_ids(&all, 1005, 1180, MAX_SAMPLED_THREADS);
        assert_eq!(prioritized.len(), MAX_SAMPLED_THREADS);
        assert_eq!(prioritized[0], 1180, "mark_tid must always be sampled first");
        assert!(!prioritized.contains(&1005), "self_tid must never be sampled");
        assert_eq!(
            prioritized.iter().filter(|&&t| t == 1180).count(),
            1,
            "mark_tid must not be duplicated"
        );
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn win64_relocate_and_unwind_span_guard_and_live_sample_safe() {
        use crate::process_mem::FakeMemory;

        // 1. Context relocation maps only stack-pointing registers into `local_buf`.
        let mut ctx = win64_unwind::Amd64Context([0u8; 0x4D0]);
        let orig_rsp = 0x0000_00F0_0000_1000u64;
        let local_buf = 0x0000_00A0_0000_2000u64;
        win64_unwind::write_ctx_u64(&mut ctx, 0x98, orig_rsp); // RSP
        win64_unwind::write_ctx_u64(&mut ctx, 0xA0, orig_rsp + 0x120); // RBP
        win64_unwind::write_ctx_u64(&mut ctx, 0x78, 0x1234_5678); // RAX (non-stack)
        win64_unwind::relocate_context_for_stack_copy(&mut ctx, orig_rsp, 0x400, local_buf);
        assert_eq!(win64_unwind::read_ctx_u64(&ctx, 0x98), local_buf);
        assert_eq!(win64_unwind::read_ctx_u64(&ctx, 0xA0), local_buf + 0x120);
        assert_eq!(win64_unwind::read_ctx_u64(&ctx, 0x78), 0x1234_5678);

        // 2. UNWIND_INFO span estimation handles PUSH_NONVOL + ALLOC_SMALL + SAVE_NONVOL.
        let mut mem = FakeMemory::new();
        let base = 0x1_4000_0000usize;
        let rf_addr = base + 0x1000;
        let info_rva = 0x2000u32;
        mem.write_u32(rf_addr, 0x100);
        mem.write_u32(rf_addr + 4, 0x180);
        mem.write_u32(rf_addr + 8, info_rva);
        // Version=1, Flags=0, Prolog=0x10, CountOfCodes=4, FrameReg=0
        mem.write_bytes(base + info_rva as usize, &[0x01, 0x10, 4, 0]);
        // Code 0: UWOP_ALLOC_SMALL (op=2, info=4 -> (4+1)*8 = 40 bytes)
        mem.write_bytes(base + info_rva as usize + 4, &[0x0C, (4 << 4) | 2]);
        // Code 1: UWOP_PUSH_NONVOL (op=0 -> +8 bytes => total 48)
        mem.write_bytes(base + info_rva as usize + 6, &[0x04, 0]);
        // Code 2-3: UWOP_SAVE_NONVOL (op=4, slot offset = 12 * 8 = 96 -> reads [96..104])
        mem.write_bytes(base + info_rva as usize + 8, &[0x08, 4]);
        mem.write_u16(base + info_rva as usize + 10, 12);

        let span = win64_unwind::estimate_unwind_stack_span(&mem, base as u64, rf_addr);
        // 40 (ALLOC_SMALL) + 8 (PUSH_NONVOL) + 96 (SAVE_NONVOL off) + 8 = 152 bytes.
        assert_eq!(
            span,
            Some(win64_unwind::UnwindStackSpan {
                max_read_bytes: 152,
                frame_reg: 0,
                frame_offset_bytes: 0,
            })
        );

        // Unreadable UNWIND_INFO returns None cleanly.
        assert_eq!(
            win64_unwind::estimate_unwind_stack_span(&mem, base as u64, base + 0x9000),
            None
        );

        // 3. R2-P1-1 regression: fp upper bound (`fp + needed_bytes > buf_end`), `FrameOffset * 16`
        // lower-bound underflow, and chained `UNW_FLAG_CHAININFO` parent `frame_reg` + `total_alloc`.
        let mut fp_ctx = win64_unwind::Amd64Context([0u8; 0x4D0]);
        let buf_start = 0x0000_00A0_0000_2000u64;
        let buf_end = buf_start + 0x400;
        win64_unwind::write_ctx_u64(&mut fp_ctx, 0x98, buf_start + 0x20); // RSP (plenty of room)
        win64_unwind::write_ctx_u64(&mut fp_ctx, 0xA0, buf_end - 0x40); // RBP (frame_reg = 5) near end
        let span_oob_upper = win64_unwind::UnwindStackSpan {
            max_read_bytes: 0x80,
            frame_reg: 5, // RBP
            frame_offset_bytes: 0,
        };
        assert!(
            !win64_unwind::validate_unwind_bounds(&fp_ctx, span_oob_upper, buf_start, buf_end),
            "must reject fp + needed_bytes > buf_end even when cur_rsp + needed_bytes fits"
        );
        // `FrameOffset * 16` lower-bound underflow (`fp - 0x50 < buf_start`).
        win64_unwind::write_ctx_u64(&mut fp_ctx, 0xA0, buf_start + 0x30);
        let span_underflow = win64_unwind::UnwindStackSpan {
            max_read_bytes: 0x40,
            frame_reg: 5,
            frame_offset_bytes: 0x50,
        };
        assert!(
            !win64_unwind::validate_unwind_bounds(&fp_ctx, span_underflow, buf_start, buf_end),
            "must reject fp - FrameOffset*16 < buf_start"
        );
        // Valid frame-pointer bounds pass cleanly.
        win64_unwind::write_ctx_u64(&mut fp_ctx, 0xA0, buf_start + 0x100);
        assert!(win64_unwind::validate_unwind_bounds(
            &fp_ctx,
            span_underflow,
            buf_start,
            buf_end
        ));

        // Chained UNWIND_INFO: hop 0 has frame_reg=0 + ALLOC_SMALL(32) + UNW_FLAG_CHAININFO;
        // hop 1 has frame_reg=5 (RBP), FrameOffset=3 (48 B) + SAVE_NONVOL(off=4*8=32).
        let chain_rf = base + 0x3000;
        let hop0_rva = 0x3100u32;
        let hop1_rva = 0x3200u32;
        mem.write_u32(chain_rf, 0x200);
        mem.write_u32(chain_rf + 4, 0x240);
        mem.write_u32(chain_rf + 8, hop0_rva);
        // Hop 0: Version=1, Flags=UNW_FLAG_CHAININFO(0x4) => byte0 = (4<<3)|1 = 0x21, Count=1, Frame=0
        mem.write_bytes(base + hop0_rva as usize, &[0x21, 0x08, 1, 0]);
        // Code 0: UWOP_ALLOC_SMALL(info=3 => 32 bytes)
        mem.write_bytes(base + hop0_rva as usize + 4, &[0x04, (3 << 4) | 2]);
        // Aligned to even code count (2 codes = 4 bytes -> chained RUNTIME_FUNCTION at +8).
        mem.write_u32(base + hop0_rva as usize + 8, 0x100);
        mem.write_u32(base + hop0_rva as usize + 12, 0x200);
        mem.write_u32(base + hop0_rva as usize + 16, hop1_rva);
        // Hop 1: Version=1, Flags=0, Count=2, FrameReg=5 (RBP), FrameOffset=3 (48 bytes) => hdr[3] = (3<<4)|5
        mem.write_bytes(base + hop1_rva as usize, &[0x01, 0x10, 2, (3 << 4) | 5]);
        // Code 0-1: UWOP_SAVE_NONVOL (slot 4 -> 32 bytes); total_alloc is already 32 from hop 0!
        mem.write_bytes(base + hop1_rva as usize + 4, &[0x08, 4]);
        mem.write_u16(base + hop1_rva as usize + 6, 4);

        let chained = win64_unwind::estimate_unwind_stack_span(&mem, base as u64, chain_rf);
        assert_eq!(
            chained,
            Some(win64_unwind::UnwindStackSpan {
                max_read_bytes: 32 + 32 + 8, // hop0 alloc + hop1 save off + 8
                frame_reg: 5,
                frame_offset_bytes: 48,
            })
        );

        // 4. Live sampling of a sleeping peer thread completes without deadlock or AV.
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop2 = std::sync::Arc::clone(&stop);
        let worker = std::thread::spawn(move || {
            while !stop2.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });
        let snap = sample_stalled_threads(base, 0x0100_0000, 0);
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = worker.join();
        assert!(snap.total_other_threads >= 1);
    }
}
