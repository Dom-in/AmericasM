//! Tabs of ours in the game's own settings screen (pause menu > Settings): Key Binds, Voice, and
//! tabs that client resources add (`AddSettingsTab`).
//!
//! The screen's tabs are added one by one by a builder in the title, each with an id, a page and
//! a label key. The account tab (the publisher's account, credits and legal pages) is added
//! last, and only when a check before it says so: that check's branch is made to always skip
//! it, so the tab is never made.
//!
//! Our pages ([`pages`]) become tabs of the same screen, after the game's: when the builder has
//! added its tabs the title's own "add tab" adds one per page, laid out as the game's plain list
//! pages. When a tab is shown the title fills the screen's page model ([`native`]); at the end of
//! that fill a page of ours gets its sections and rows, made as the title makes its own. The
//! screen draws and edits them as its own: the player's changes land in the rows' values, read
//! by [`pages::changes`]. Labels are texts of ours in the game's text table ([`game_text`]).
//!
//! Every address comes from `americasm-signatures.toml` ([`ResolvedSettingsTabs`]); without all
//! of them nothing here is installed. `AMERICASM_SETTINGS_TABS=0` turns the feature off;
//! `AMERICASM_SETTINGS_TRACE=1` logs each page fill and each change the player makes.

pub mod binds_page;
pub mod game_text;
pub mod keys;
pub mod native;
pub mod pages;
pub mod server_tabs;
pub mod voice_page;
pub mod words;

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::discovery::ResolvedSettingsTabs;

/// The branch over the account tab's add (`jne +0x27`), and what it becomes (`jmp +0x27`).
const ACCOUNT_SKIP_WAS: [u8; 2] = [0x75, 0x27];
const ACCOUNT_SKIP_NOW: [u8; 2] = [0xeb, 0x27];
/// After the tab builder's last add: `nop; add rsp, 0x58` (`rsi` the screen).
const TABS_END_BYTES: [u8; 5] = [0x90, 0x48, 0x83, 0xc4, 0x58];
/// The layout of the game's plain list pages.
const LIST_LAYOUT: u32 = 0xe4df_46d5;
/// The end of the page fill: `cmp edi, 2; mov rcx, rsi` (`rsi` the model).
const PAGE_END_BYTES: [u8; 6] = [0x83, 0xff, 0x02, 0x48, 0x89, 0xf1];
/// The settings screen's panel (low half of its data id).
const SCREEN_PANEL: u32 = 0x2e95_ba1e;
/// Where a UI panel's data id is.
const PANEL_ID: usize = 0x80;
/// Slots of the two panel classes' vtables that are hooked (at most; the walk stops at an entry
/// that is not the title's code).
const PANEL_VT_SLOTS: usize = 107;

/// The title's base, its add-tab and value-changed functions, and the language words.
static IMAGE: AtomicUsize = AtomicUsize::new(0);
static ADD_TAB: AtomicUsize = AtomicUsize::new(0);
static VALUE_CHANGED: AtomicUsize = AtomicUsize::new(0);
static LANGUAGE: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
static INSTALLED: AtomicBool = AtomicBool::new(false);
static TRACE: AtomicBool = AtomicBool::new(false);
/// The multiplayer data folder (`keybinds.json`, `voice-settings.txt`, language files).
static DATA_MP: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

/// The multiplayer data folder, once installed.
pub fn data_mp() -> Option<std::path::PathBuf> {
    DATA_MP.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn trace(what: &str, detail: &str) {
    if TRACE.load(Ordering::Relaxed) {
        crate::diag_log::log(what, detail);
    }
}

/// Takes the account tab out of the settings and makes room for ours; starts the threads that
/// keep our pages. Called once the title is attached, before the pause menu is first built.
/// `data_mp` is the multiplayer data folder (language files).
///
/// # Safety
/// `image` must be the running title (`size` bytes) the addresses were resolved from.
pub unsafe fn install(
    image: usize,
    size: usize,
    r: &ResolvedSettingsTabs,
    data_mp: &std::path::Path,
) -> Result<(), String> {
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return Err("already installed".into());
    }
    TRACE.store(
        std::env::var("AMERICASM_SETTINGS_TRACE").as_deref() == Ok("1"),
        Ordering::Relaxed,
    );
    IMAGE.store(image, Ordering::Relaxed);
    ADD_TAB.store(image + r.add_tab, Ordering::Relaxed);
    VALUE_CHANGED.store(image + r.value_changed, Ordering::Relaxed);
    LANGUAGE[0].store(image + r.language_current, Ordering::Relaxed);
    LANGUAGE[1].store(image + r.language_system, Ordering::Relaxed);
    native::set_addrs(native::Addrs::new(image, r));
    words::set_dir(data_mp.join("languages"));
    *DATA_MP.lock().unwrap_or_else(|e| e.into_inner()) = Some(data_mp.to_path_buf());
    // SAFETY: the running title's code, checked before it is changed; no menu is built yet.
    unsafe {
        patch_checked(
            image + r.account_tab_branch,
            &ACCOUNT_SKIP_WAS,
            &ACCOUNT_SKIP_NOW,
        )
        .map_err(|e| format!("account tab branch: {e}"))?;
        hook_rsi(
            image + r.tabs_added_site,
            &TABS_END_BYTES,
            tabs_added as *const () as usize,
        )
        .map_err(|e| format!("tab builder: {e}"))?;
        hook_rsi(
            image + r.page_filled_site,
            &PAGE_END_BYTES,
            page_filled as *const () as usize,
        )
        .map_err(|e| format!("page fill: {e}"))?;
        let n = hook_vtable(image, image + r.vtable_panel)?
            + hook_vtable(image, image + r.vtable_holder_part)?;
        crate::diag_log::log("settings_tabs_panel_calls", &format!("slots={n}"));
    }
    spawn("americasm-settings-text", move || {
        game_text::keep((image, image + size))
    });
    spawn("americasm-settings-keys", keys::run);
    spawn("americasm-settings-voice", voice_page::run);
    spawn("americasm-settings-binds", binds_page::run);
    Ok(())
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        crate::diag_log::log("settings_tabs_thread", &format!("{name}: {e}"));
    }
}

/// Writes `now` over `was` at `site` (checked first).
///
/// # Safety
/// `site` must be the running title's code.
unsafe fn patch_checked(site: usize, was: &[u8], now: &[u8]) -> Result<(), String> {
    if !americasm_hook::is_code_readable(site, was.len()) {
        return Err("unreadable".into());
    }
    // SAFETY: readable, checked just above.
    let found = unsafe { std::slice::from_raw_parts(site as *const u8, was.len()) };
    if found != was {
        return Err(format!("unexpected code {found:02x?}"));
    }
    // SAFETY: the caller's promise; same length as what it replaces.
    unsafe { americasm_hook::patch_code(site, now) }
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Keeps generated code alive for the process.
static CODE: Mutex<Vec<americasm_hook::TrampolineMem>> = Mutex::new(Vec::new());

/// Replaces `bytes` at `site` with a jump to a thunk that calls `ours(rsi) -> u64` (the volatile
/// registers kept; a non-zero answer goes to `edi` (low half) and `ebx` (high half)), then runs
/// `bytes` as they were and jumps back after them.
///
/// # Safety
/// `site` must be the title's code holding `bytes` (whole instructions, none RIP-relative), with
/// the stack 16-aligned there.
unsafe fn hook_rsi(site: usize, bytes: &[u8], ours: usize) -> Result<(), String> {
    if bytes.len() < 5 || !americasm_hook::is_code_readable(site, bytes.len()) {
        return Err("site too short or unreadable".into());
    }
    // SAFETY: readable, checked just above.
    let found = unsafe { std::slice::from_raw_parts(site as *const u8, bytes.len()) };
    if found != bytes {
        return Err(format!("unexpected code {found:02x?}"));
    }
    let mut t = rsi_thunk(ours);
    t.extend_from_slice(bytes);
    americasm_hook::asm::emit_abs_jmp(&mut t, site + bytes.len());
    let mem =
        americasm_hook::TrampolineMem::allocate_and_seal(site, &t).map_err(|e| e.to_string())?;
    let disp = americasm_hook::rel32(site + 5, mem.addr()).map_err(|e| e.to_string())?;
    let mut patch = vec![0x90u8; bytes.len()];
    patch[0] = 0xE9;
    patch[1..5].copy_from_slice(&disp.to_le_bytes());
    // SAFETY: the caller's promise; the window is the checked bytes.
    unsafe { americasm_hook::patch_code(site, &patch) }.map_err(|e| e.to_string())?;
    CODE.lock().unwrap_or_else(|e| e.into_inner()).push(mem);
    Ok(())
}

/// The thunk's call of `ours(rsi)`: saves the volatile registers, calls, writes a non-zero
/// answer to `edi` / `ebx`, restores.
fn rsi_thunk(ours: usize) -> Vec<u8> {
    let mut t: Vec<u8> = vec![
        0x50, 0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x41, 0x52, 0x41, 0x53, // push rax..r11
        0x48, 0x83, 0xec, 0x28, // sub rsp, 0x28 (shadow space; aligned)
        0x48, 0x89, 0xf1, // mov rcx, rsi
        0x48, 0xb8, // mov rax, ours
    ];
    t.extend_from_slice(&(ours as u64).to_le_bytes());
    t.extend_from_slice(&[
        0xff, 0xd0, // call rax
        0x48, 0x85, 0xc0, // test rax, rax
        0x74, 0x08, // jz +8
        0x89, 0xc7, // mov edi, eax
        0x48, 0xc1, 0xe8, 0x20, // shr rax, 32
        0x89, 0xc3, // mov ebx, eax
        0x48, 0x83, 0xc4, 0x28, // add rsp, 0x28
        0x41, 0x5b, 0x41, 0x5a, 0x41, 0x59, 0x41, 0x58, 0x5a, 0x59, 0x58, // pop r11..rax
    ]);
    t
}

/// One vtable slot's thunk size.
const THUNK: usize = 112;

/// A thunk that keeps every argument register (and rax, r10, r11, xmm0-3), calls
/// `callback(slot, rcx)` and jumps on to the original entry stored in its last 8 bytes.
/// Position independent.
fn slot_thunk(slot: u32, callback: usize, orig: usize) -> Vec<u8> {
    let mut c: Vec<u8> = vec![
        0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x50, 0x41, 0x52, 0x41, 0x53, // pushes
        0x48, 0x83, 0xec, 0x60, // sub rsp, 0x60
        0xf3, 0x0f, 0x7f, 0x44, 0x24, 0x20, // movdqu [rsp+0x20], xmm0
        0xf3, 0x0f, 0x7f, 0x4c, 0x24, 0x30, // xmm1
        0xf3, 0x0f, 0x7f, 0x54, 0x24, 0x40, // xmm2
        0xf3, 0x0f, 0x7f, 0x5c, 0x24, 0x50, // xmm3
        0x48, 0x89, 0xca, // mov rdx, rcx
        0xb9, // mov ecx, slot
    ];
    c.extend_from_slice(&slot.to_le_bytes());
    c.extend_from_slice(&[0x48, 0xb8]); // mov rax, callback
    c.extend_from_slice(&(callback as u64).to_le_bytes());
    c.extend_from_slice(&[0xff, 0xd0]); // call rax
    c.extend_from_slice(&[
        0xf3, 0x0f, 0x6f, 0x44, 0x24, 0x20, // movdqu xmm0, [rsp+0x20]
        0xf3, 0x0f, 0x6f, 0x4c, 0x24, 0x30, 0xf3, 0x0f, 0x6f, 0x54, 0x24, 0x40, 0xf3, 0x0f, 0x6f,
        0x5c, 0x24, 0x50, 0x48, 0x83, 0xc4, 0x60, // add rsp, 0x60
        0x41, 0x5b, 0x41, 0x5a, 0x58, 0x41, 0x59, 0x41, 0x58, 0x5a, 0x59, // pops
        0xff, 0x25, // jmp [rip+d]
    ]);
    let d = (THUNK - 8) as i64 - (c.len() + 4) as i64;
    c.extend_from_slice(&(d as i32).to_le_bytes());
    c.resize(THUNK - 8, 0xcc);
    c.extend_from_slice(&(orig as u64).to_le_bytes());
    c
}

/// Has [`on_panel_call`] called before every slot of the vtable at `vt` (it ends early at an
/// entry that is not the title's code). Returns the slots hooked.
///
/// # Safety
/// `vt` must be a vtable of one of the title's UI panel classes.
#[cfg(windows)]
unsafe fn hook_vtable(image: usize, vt: usize) -> Result<usize, String> {
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    // The title's code lies below its vtables.
    let code = image + 0x1000..vt;
    // SAFETY: reading the title's vtable.
    let n = (0..PANEL_VT_SLOTS)
        .take_while(|&i| code.contains(&unsafe { ((vt + i * 8) as *const usize).read() }))
        .count();
    if n == 0 {
        return Err(format!("vtable {:#x}: no code entries", vt - image));
    }
    let cb = on_panel_call as *const () as usize;
    let mut block = Vec::with_capacity(n * THUNK);
    for i in 0..n {
        // SAFETY: an entry counted above.
        let orig = unsafe { ((vt + i * 8) as *const usize).read() };
        block.extend(slot_thunk(i as u32, cb, orig));
    }
    let mem =
        americasm_hook::TrampolineMem::allocate_and_seal(vt, &block).map_err(|e| e.to_string())?;
    let mut old = 0u32;
    // SAFETY: the title's vtable, unprotected around our writes; aligned 8-byte stores.
    unsafe {
        if VirtualProtect(vt as *const _, n * 8, PAGE_READWRITE, &mut old) == 0 {
            return Err("vtable protect failed".into());
        }
        for i in 0..n {
            let slot = &*((vt + i * 8) as *const AtomicUsize);
            slot.store(mem.addr() + i * THUNK, Ordering::Release);
        }
        let mut tmp = 0u32;
        VirtualProtect(vt as *const _, n * 8, old, &mut tmp);
    }
    CODE.lock().unwrap_or_else(|e| e.into_inner()).push(mem);
    Ok(n)
}

#[cfg(not(windows))]
unsafe fn hook_vtable(_image: usize, _vt: usize) -> Result<usize, String> {
    Err("windows only".into())
}

/// Could be an object of the game's heap (which sits above 4 GiB).
fn heap(p: usize) -> bool {
    (0x1_0000_0000..0x7fff_0000_0000).contains(&p) && p.is_multiple_of(8)
}

/// Before each call on a UI panel (slot 0 is the destructor).
extern "system" fn on_panel_call(slot: u32, this: usize) {
    if slot == 0 || !heap(this) {
        return;
    }
    // SAFETY: a live panel the game is calling; all are 0x1c8 bytes or more.
    let id = unsafe { ((this + PANEL_ID) as *const u64).read() };
    if id as u32 != SCREEN_PANEL {
        return;
    }
    americasm_hook::ffi_guard("settings_tabs_panel", (), || {
        // SAFETY: a part of the settings screen the game is calling, on its UI thread.
        unsafe { on_panel(this) }
    });
}

/// A tab's id and page hash for our page `id`.
fn tab_ids(id: &str) -> (u32, u32) {
    (
        game_text::our_key(&format!("tab:{id}")),
        game_text::our_key(&format!("page:{id}")),
    )
}

/// The title has added its tabs to `screen`: ours after them.
extern "win64" fn tabs_added(screen: usize) -> u64 {
    americasm_hook::ffi_guard("settings_tabs_added", 0, || {
        let add = ADD_TAB.load(Ordering::Relaxed);
        let tabs: Vec<(u32, u32, u32, String)> = pages::with_pages(|ps| {
            ps.iter()
                .filter(|p| p.on.is_none())
                .map(|p| {
                    let (id, page) = tab_ids(&p.id);
                    let label = game_text::set(&format!("tab:{}", p.id), &p.label);
                    (id, page, label, p.id.clone())
                })
                .collect()
        });
        let names: Vec<&str> = tabs.iter().map(|t| t.3.as_str()).collect();
        crate::diag_log::log("settings_tabs_added", &names.join(","));
        for (id, page, label, _) in &tabs {
            // SAFETY: the title's own add, called as its builder calls it, on the thread building
            // the screen.
            unsafe {
                let f: extern "win64" fn(usize, *const u32, u32, u32, u32) =
                    std::mem::transmute(add);
                f(screen, id, *page, *label, LIST_LAYOUT);
            }
        }
        0
    })
}

/// Our rows, by (page, row): made once, kept for the process.
static ROWS: Mutex<Option<HashMap<(String, String), native::Row>>> = Mutex::new(None);

/// The title has filled the page model `model`: if the tab is ours, its sections and rows go in.
extern "win64" fn page_filled(model: usize) -> u64 {
    americasm_hook::ffi_guard("settings_tabs_page", 0, || {
        // SAFETY: called from the page fill with the screen's model, on the UI thread.
        unsafe { fill(model) }
    })
}

/// See [`page_filled`].
///
/// # Safety
/// Inside the page fill, on its thread, with its model.
unsafe fn fill(model: usize) -> u64 {
    let Some(a) = native::addrs() else {
        return 0;
    };
    // SAFETY: the caller's promise.
    let tab = unsafe { native::tab(model) };
    let Some(page) = pages::with_pages(|ps| {
        ps.iter()
            .find(|p| p.on.unwrap_or(tab_ids(&p.id).0) == tab)
            .cloned()
    }) else {
        return 0;
    };
    let text = |name: String, t: &str| game_text::set(&name, t);
    let mut rows = ROWS.lock().unwrap_or_else(|e| e.into_inner());
    let rows = rows.get_or_insert_with(HashMap::new);
    let mut shown = 0usize;
    for (si, sec) in page.sections.iter().enumerate() {
        let title = text(format!("{}:s{si}", page.id), &sec.title);
        // SAFETY: inside the fill, on its thread, with its model.
        let s = unsafe { native::section(a, model, title) };
        if s.is_null() {
            continue;
        }
        for r in &sec.rows {
            let Some(cell) = pages::cell(&page.id, &r.id) else {
                continue;
            };
            let name = format!("{}:{}", page.id, r.id);
            let label = text(format!("{name}:l"), &r.label);
            let description = text(format!("{name}:d"), &r.description);
            let (style, list, min, max) = match &r.kind {
                pages::Kind::Slider { min, max } => (native::Style::Slider, 0, *min, *max),
                pages::Kind::Button => (native::Style::Button, 0, 0, 0),
                pages::Kind::Text(t) => {
                    // Two places for the text: a new text goes to the one not shown, and the row
                    // moves to it (the screen draws an option's text when the value changes).
                    let keys = [text(format!("{name}:v0"), t), text(format!("{name}:v1"), t)];
                    // SAFETY: on the UI thread, inside the fill.
                    let list = unsafe { native::list_id(a, &keys) };
                    (native::Style::List, list, 0, 1)
                }
                pages::Kind::List(_) | pages::Kind::Switch { .. } => {
                    let words: Vec<&str> = match &r.kind {
                        pages::Kind::Switch { off, on } => vec![off, on],
                        pages::Kind::List(o) => o.iter().map(String::as_str).collect(),
                        pages::Kind::Slider { .. } | pages::Kind::Button | pages::Kind::Text(_) => {
                            Vec::new()
                        }
                    };
                    let keys: Vec<u32> =
                        words.iter().map(|w| text(format!("word:{w}"), w)).collect();
                    let style = if matches!(r.kind, pages::Kind::Switch { .. }) {
                        native::Style::Switch
                    } else {
                        native::Style::List
                    };
                    // SAFETY: on the UI thread, inside the fill.
                    let list = unsafe { native::list_id(a, &keys) };
                    (style, list, 0, keys.len().saturating_sub(1) as u32)
                }
            };
            let row = rows
                .entry((page.id.clone(), r.id.clone()))
                // SAFETY: on the UI thread; the cell lives forever.
                .or_insert_with(|| unsafe { native::Row::new(a, cell.as_ptr()) });
            let look = native::Look {
                style,
                label,
                description,
                list,
                min,
                max,
            };
            // SAFETY: our row, on the UI thread, inside the fill.
            unsafe {
                row.set(a, &look);
                native::push(a, s, row.ptr);
            }
            shown += 1;
        }
    }
    trace(
        "settings_tabs_fill",
        &format!("page={} rows={shown}", page.id),
    );
    // The fill counted its items before ours went in: counted again, as the fill counts them.
    // SAFETY: inside the fill, with its model.
    let (items, more) = unsafe { native::count(a, model) };
    (u64::from(more) << 32) | u64::from(items)
}

/// Values an owner changed, to be shown: told to the screen on its thread.
static CHANGED: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Sets a row's value from its owner and has the screen show it, open or not.
pub fn update(page: &str, row: &str, value: u32) {
    if pages::value(page, row) == Some(value) {
        return;
    }
    pages::set_value(page, row, value);
    if let Some(cell) = pages::cell(page, row) {
        let p = cell.as_ptr() as usize;
        let mut q = CHANGED.lock().unwrap_or_else(|e| e.into_inner());
        if !q.contains(&p) {
            q.push(p);
        }
    }
}

/// Shows `text` on the right of a `Kind::Text` row, in place.
pub fn show_text(page: &str, row: &str, text: &str) {
    if IMAGE.load(Ordering::Relaxed) == 0 {
        return;
    }
    let now = pages::value(page, row).unwrap_or(0).min(1);
    let next = 1 - now;
    game_text::set(&format!("{page}:{row}:v{next}"), text);
    update(page, row, next);
    // The other place too, for when the player moves the row.
    game_text::set(&format!("{page}:{row}:v{now}"), text);
}

/// The settings screen's panel is being called (on the game's UI thread): notes the row the
/// player is on, hides the binds rows' counters, and tells the screen the changed values.
///
/// # Safety
/// `part` a live part of the settings screen the game is calling.
unsafe fn on_panel(part: usize) {
    let Some(a) = native::addrs() else {
        return;
    };
    note_focus();
    let screen = unsafe { native::screen() };
    let on_binds = screen.is_some_and(|s| unsafe {
        native::tab(s + native::MODEL) == tab_ids(binds_page::PAGE).0
    });
    // The binds rows show only their keys, where the counters were. Hide them before
    // `settings_mouse::capture` reads the part tree so hidden counter arrows are never clickable.
    // SAFETY: a part of the screen the game is calling, on its UI thread.
    unsafe {
        native::on_part(a, part, || on_binds);
    }
    if let Some(screen) = screen {
        // SAFETY: a part of the screen the game is calling, on its UI thread.
        unsafe {
            crate::settings_mouse::capture(
                part,
                screen,
                a.row_part_vt,
                a.counter_part_vt,
                on_binds,
            );
        }
    }
    let Ok(mut q) = CHANGED.try_lock() else {
        return;
    };
    if q.is_empty() {
        return;
    }
    let Ok(rows) = ROWS.try_lock() else {
        return;
    };
    let changed = VALUE_CHANGED.load(Ordering::Relaxed);
    for p in q.drain(..) {
        // SAFETY: the title's own notice, on its UI thread, for a value that lives forever.
        unsafe {
            let row = rows
                .iter()
                .flat_map(|m| m.values())
                .find(|r| r.value_ptr() == p);
            let f: extern "win64" fn(usize) = std::mem::transmute(changed);
            f(p);
            if let Some(r) = row {
                native::paint(a, r.ptr);
            }
        }
    }
}

/// The language the game shows its text in (the joaat of its code; 0 while unknown).
pub fn language() -> u32 {
    let current = LANGUAGE[0].load(Ordering::Relaxed);
    let system = LANGUAGE[1].load(Ordering::Relaxed);
    if current == 0 {
        return 0;
    }
    // SAFETY: two u32 globals of the title, written by it.
    unsafe {
        match (current as *const u32).read_volatile() {
            0 => (system as *const u32).read_volatile(),
            id => id,
        }
    }
}

/// Our row the player is on: (page, row), and when it was seen.
static FOCUSED: Mutex<Option<(String, String, std::time::Instant)>> = Mutex::new(None);

/// Notes which of our rows the player is on (on the UI thread, while the screen is up).
fn note_focus() {
    // SAFETY: the screen's panel is being called, on its UI thread.
    let row = unsafe { native::focused_row() };
    let Ok(rows) = ROWS.try_lock() else {
        return;
    };
    let ours = row.and_then(|p| {
        rows.iter()
            .flat_map(|m| m.iter())
            .find(|(_, r)| r.ptr == p)
            .map(|((page, row), _)| (page.clone(), row.clone()))
    });
    *FOCUSED.lock().unwrap_or_else(|e| e.into_inner()) =
        ours.map(|(p, r)| (p, r, std::time::Instant::now()));
}

/// Our row the player is on now, as (page, row): none when the screen is not up or the player
/// is on one of the game's rows.
pub fn focused() -> Option<(String, String)> {
    let g = FOCUSED.lock().unwrap_or_else(|e| e.into_inner());
    let (p, r, at) = g.as_ref()?;
    (at.elapsed() < std::time::Duration::from_millis(300)).then(|| (p.clone(), r.clone()))
}

/// Changes the game's texts of `page`'s rows and sections in place (as the page fill names
/// them), for a page that is up. New or removed rows show the next time the tab is opened.
pub fn retext(page: &pages::Page) {
    if IMAGE.load(Ordering::Relaxed) == 0 {
        return;
    }
    for (si, sec) in page.sections.iter().enumerate() {
        game_text::set(&format!("{}:s{si}", page.id), &sec.title);
        for r in &sec.rows {
            let name = format!("{}:{}", page.id, r.id);
            game_text::set(&format!("{name}:l"), &r.label);
            game_text::set(&format!("{name}:d"), &r.description);
        }
    }
}

/// Whether the tabs are installed (the screen hooks are in).
pub fn installed() -> bool {
    INSTALLED.load(Ordering::Relaxed) && IMAGE.load(Ordering::Relaxed) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slot_thunk_jumps_on_to_the_entry_it_replaced() {
        let t = slot_thunk(7, 0x1122_3344_5566_7788, 0x0000_7ff6_1234_5678);
        assert_eq!(t.len(), THUNK);
        assert_eq!(&t[THUNK - 8..], &0x0000_7ff6_1234_5678u64.to_le_bytes());
        // `jmp [rip+d]` lands on the stored entry, wherever the thunk is.
        let at = t.windows(2).rposition(|w| w == [0xff, 0x25]).unwrap();
        let d = i32::from_le_bytes(t[at + 2..at + 6].try_into().unwrap()) as usize;
        assert_eq!(at + 6 + d, THUNK - 8);
        // The slot goes in ecx.
        let ecx = t.iter().position(|&b| b == 0xb9).unwrap();
        assert_eq!(&t[ecx + 1..ecx + 5], &7u32.to_le_bytes());
    }

    #[test]
    fn the_rsi_thunk_keeps_the_stack_aligned() {
        let t = rsi_thunk(0x1234);
        // 7 pushes (rax, rcx, rdx, r8-r11: 0x38) + `sub rsp, 0x28` move the stack by 0x60, so
        // a 16-aligned site stays aligned for the call.
        let pushes = t.iter().take(11).filter(|&&b| b != 0x41).count();
        assert_eq!(pushes, 7);
        assert_eq!(&t[11..15], &[0x48, 0x83, 0xec, 0x28]);
        assert_eq!((pushes * 8 + 0x28) % 16, 0);
        assert_eq!(&t[20..28], &0x1234u64.to_le_bytes());
    }

    #[test]
    fn our_tabs_have_ids_of_their_own() {
        let (a, b) = tab_ids("voice");
        assert_ne!(a, b);
        assert_ne!(tab_ids("binds").0, a);
        assert!(!heap(0x7ff6_0000_0000 + 1));
        assert!(heap(0x2_0000_0000));
    }
}
