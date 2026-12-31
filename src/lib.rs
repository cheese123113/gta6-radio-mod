// Radio song picker: a small standalone GTA 6 (1.0.2.1) mod for the mods folder of Larp More Better (LARP and VODKA too).
// Pick a song on the radio station you are listening to.
//
// Credit: the way this finds the game, binds script commands and runs on a game script thread is
// ported from "worldsmith by worldsmithh" (GPL-3.0-or-later, https://github.com/worldsmithh/WorldSmithTrainerVI).
// So this mod is GPL-3.0-or-later too.
//
// The menu is the one of the PengVIn version (../pengvin) without its Spotify part: keys, drawing and song logic are
// the same files. What Windows needs is here: finding the game, the hooks (this file), the pad and the game's
// keyboard (pad.rs), the launcher's keys (swallow.rs), reading keys (keyboard.rs) and showing the menu (window.rs).
//
// It does not touch WorldSmith's hook (PLAYER_PED_ID): it hooks GET_FRAME_COUNT instead, a command
// scripts call every frame and WorldSmith never hooks. It only patches when the game build and the
// exact bytes match, and never writes any file except radio.log and radio-settings.txt beside this DLL.

mod catalog;
mod input;
mod keyboard;
#[allow(dead_code)] // the radio wheel's buttons are for Spotify, which is only in the PengVIn version
#[path = "../pengvin/src/keys.rs"]
mod keys;
#[path = "../pengvin/src/overlay.rs"]
mod overlay;
mod pad;
#[allow(dead_code)] // covers
#[path = "../pengvin/src/paint.rs"]
mod paint;
mod player;
mod radio;
mod songs;
mod store;
mod swallow;
#[cfg(test)]
mod tests;
#[allow(dead_code)] // icons and covers of the Spotify pages
#[path = "../pengvin/src/ui.rs"]
mod ui;
mod vise;
mod window;

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::HINSTANCE;
use windows_sys::Win32::System::Diagnostics::Debug::{FlushInstructionCache, ReadProcessMemory, WriteProcessMemory};
use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, PAGE_GUARD, PAGE_NOACCESS, VirtualAlloc, VirtualProtect, VirtualQuery,
};
use windows_sys::Win32::System::ProcessStatus::EnumProcessModules;
use windows_sys::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

// ---- game build 1.0.2.1 (same identity WorldSmith checks) ----
const GUID: [u8; 16] = [0xba, 0x12, 0x69, 0x2a, 0x4f, 0xeb, 0x7f, 0x42, 0x4c, 0x4c, 0x44, 0x20, 0x50, 0x44, 0x42, 0x2e];
const AGE: u32 = 1;
const SIZE_OF_IMAGE: u32 = 0x0b06_d000;

pub const PLAYER_PED_ID_ID: u64 = 0x6471_F11F_F69D_8A77;
const GET_FRAME_COUNT: u64 = 0x030E_FF3E_8820_56A7;
/// push rsi; sub rsp,20h; cmp dword ptr [rcx+10h],0  -- the first 5 bytes move into the trampoline.
const EXPECT: [u8; 8] = [0x56, 0x48, 0x83, 0xec, 0x20, 0x83, 0x79, 0x10];

static LOG: OnceLock<PathBuf> = OnceLock::new();
static HANDLERS: OnceLock<HashMap<u64, u64>> = OnceLock::new();
static GAME_BASE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn game_base() -> u64 {
    GAME_BASE.load(Ordering::SeqCst)
}
static OPEN: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);
static LAST: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
/// Never set here: the mod stays until the game closes. ../pengvin/src/overlay.rs looks at it.
static STOP: AtomicBool = AtomicBool::new(false);
use window::Overlay;

/// The menu code has run just now: the game is not paused or loading.
pub fn menu_runs() -> bool {
    OPEN.load(Ordering::Relaxed) && LAST.lock().is_ok_and(|l| pad::lately(*l))
}

/// For PengVIn, where other mods get keys the same way.
fn keep_keys(_menu: bool) {}

pub fn log(text: &str) {
    let Some(path) = LOG.get() else { return };
    if std::fs::metadata(path).is_ok_and(|m| m.len() > 256 * 1024) {
        let _ = std::fs::remove_file(path);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        let _ = writeln!(f, "[{secs:.3}] {text}");
    }
}

/// A file beside radio.log (in the mods folder).
pub fn beside(name: &str) -> Option<PathBuf> {
    LOG.get().map(|p| p.with_file_name(name))
}

pub fn read_bytes(at: u64, len: usize) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; len];
    let mut got = 0usize;
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, buf.as_mut_ptr().cast(), len, &mut got) };
    (ok != 0 && got == len).then_some(buf)
}

pub fn read<T: Copy>(at: u64) -> Option<T> {
    let b = read_bytes(at, size_of::<T>())?;
    Some(unsafe { (b.as_ptr() as *const T).read_unaligned() })
}

pub fn read_u32(at: u64) -> Option<u32> {
    read(at)
}

pub fn read_u64(at: u64) -> Option<u64> {
    read(at)
}

/// Only for a station's next-song field, which takes any song's id.
pub fn write_u32(at: u64, v: u32) -> bool {
    let mut done = 0;
    unsafe { WriteProcessMemory(GetCurrentProcess(), at as *const _, (&raw const v).cast(), 4, &mut done) != 0 && done == 4 }
}

/// Calls a function of the game, with up to four values. Only from the script thread, after `radio::check_game` or
/// `is_game` looked at the code.
pub fn call(rva: u64, args: &[u64]) -> Option<u64> {
    let mut a = [0; 4];
    a.get_mut(..args.len())?.copy_from_slice(args);
    let f: unsafe extern "system" fn(u64, u64, u64, u64) -> u64 = unsafe { std::mem::transmute(game_base() + rva) };
    Some(unsafe { f(a[0], a[1], a[2], a[3]) })
}

// ---- find the game image ----
fn is_game(base: u64) -> bool {
    (|| -> Option<bool> {
        if read::<u16>(base)? != 0x5a4d {
            return Some(false);
        }
        let pe = base + u64::from(read::<u32>(base + 0x3c)?);
        if read::<u32>(pe)? != 0x0000_4550 || read::<u16>(pe + 0x18)? != 0x20b {
            return Some(false);
        }
        let opt = pe + 0x18;
        // Larp More Better's larp.exe is the same game with sections added behind it
        if read::<u32>(opt + 56)? < SIZE_OF_IMAGE {
            return Some(false);
        }
        let (dbg_rva, dbg_size): (u32, u32) = (read(opt + 112 + 6 * 8)?, read(opt + 112 + 6 * 8 + 4)?);
        for k in 0..(dbg_size / 28).min(16) {
            let entry = base + u64::from(dbg_rva) + u64::from(k) * 28;
            if read::<u32>(entry + 12)? != 2 {
                continue;
            }
            let cv = base + u64::from(read::<u32>(entry + 20)?);
            if read::<u32>(cv)? != 0x5344_5352 {
                continue;
            }
            return Some(read::<[u8; 16]>(cv + 4)? == GUID && read::<u32>(cv + 20)? == AGE);
        }
        Some(false)
    })()
    .unwrap_or(false)
}

fn find_game() -> Option<u64> {
    let mut mods = [std::ptr::null_mut(); 2048];
    let mut need = 0u32;
    let mut cands: Vec<u64> = Vec::new();
    if unsafe { EnumProcessModules(GetCurrentProcess(), mods.as_mut_ptr(), size_of_val(&mods) as u32, &mut need) } != 0 {
        cands.extend(mods[..(need as usize / size_of::<usize>()).min(mods.len())].iter().map(|&m| m as u64));
    }
    let mut at = 0x1_0000u64;
    while at < 0x7fff_ffff_0000 {
        let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { VirtualQuery(at as *const _, &mut mbi, size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
            break;
        }
        let b = mbi.BaseAddress as u64;
        if mbi.State == MEM_COMMIT && mbi.Protect & (PAGE_NOACCESS | PAGE_GUARD) == 0 && b % 0x1_0000 == 0 {
            cands.push(b);
        }
        at = b + (mbi.RegionSize as u64).max(0x1000);
    }
    cands.into_iter().find(|&b| is_game(b))
}

fn text_range(base: u64) -> Option<(u64, u64)> {
    let pe = u64::from(read::<u32>(base + 0x3c)?);
    let nsec = read::<u16>(base + pe + 6)?;
    let optsz = u64::from(read::<u16>(base + pe + 20)?);
    for i in 0..u64::from(nsec) {
        let o = base + pe + 24 + optsz + i * 40;
        if &read::<[u8; 8]>(o)?[..5] == b".text" {
            let (vsize, rva) = (read::<u32>(o + 8)?, read::<u32>(o + 12)?);
            return Some((base + u64::from(rva), base + u64::from(rva) + u64::from(vsize)));
        }
    }
    None
}

/// Script command id -> handler address, read from each handler's own error path (ported from worldsmith).
fn scan(base: u64) -> HashMap<u64, u64> {
    let mut ids: HashMap<u64, u64> = HashMap::new();
    let mut dup = std::collections::HashSet::new();
    let Some((t0, t1)) = text_range(base) else { return ids };
    let Some(pe) = read::<u32>(base + 0x3c).map(u64::from) else { return ids };
    let (Some(pd), Some(size)) = (read::<u32>(base + pe + 24 + 112 + 24), read::<u32>(base + pe + 24 + 112 + 28)) else { return ids };
    let Some(table) = read_bytes(base + u64::from(pd), size as usize) else { return ids };
    for e in table.chunks_exact(12) {
        let (b, end) = (base + u64::from(u32::from_le_bytes(e[0..4].try_into().unwrap())), base + u64::from(u32::from_le_bytes(e[4..8].try_into().unwrap())));
        if b < t0 || end > t1 || end - b < 0x10 {
            continue;
        }
        let Some(f) = read_bytes(b, (end - b).min(0x50) as usize) else { continue };
        let Some(q) = f.windows(4).position(|w| w == [0x83, 0x79, 0x10, 0x00]) else { continue };
        let mut tgt = None;
        for k in q + 4..(q + 16).min(f.len().saturating_sub(6)) {
            if f[k] == 0x78 {
                tgt = Some((b + k as u64 + 2).wrapping_add(f[k + 1] as i8 as i64 as u64));
                break;
            }
            if f[k] == 0x0f && f[k + 1] == 0x88 {
                tgt = Some((b + k as u64 + 6).wrapping_add(i32::from_le_bytes(f[k + 2..k + 6].try_into().unwrap()) as i64 as u64));
                break;
            }
        }
        let Some(t) = tgt.filter(|&t| t >= t0 && t + 24 <= t1) else { continue };
        let Some(c) = read_bytes(t, 24) else { continue };
        if let Some(k) = (0..14).find(|&k| (c[k] == 0x48 || c[k] == 0x49) && (0xb8..=0xbf).contains(&c[k + 1])) {
            let id = u64::from_le_bytes(c[k + 2..k + 10].try_into().unwrap());
            if ids.insert(id, b).is_some() {
                dup.insert(id);
            }
        }
    }
    for d in dup {
        ids.remove(&d);
    }
    ids
}

// ---- calling script commands ----
#[repr(C)]
struct Ctx {
    args: *mut u64,
    ret: *mut u64,
    argc: i32,
    retc: i32,
}

/// Run a script command by id. Only call from the game script thread (inside `on_tick`).
pub fn native(id: u64, args: &[u64]) -> Option<[u64; 4]> {
    // our own calls to a command we filter go straight to the game's original code
    let h = match FILTERS.iter().position(|f| f.0 == id).map(|k| FILTER_ORIG[k].load(Ordering::SeqCst)) {
        Some(o) if o != 0 => o,
        _ => *HANDLERS.get()?.get(&id)?,
    };
    let mut a = [0u64; 32];
    a[..args.len()].copy_from_slice(args);
    let mut ret = [0u64; 16];
    let mut ctx = Ctx { args: a.as_mut_ptr(), ret: ret.as_mut_ptr(), argc: args.len() as i32, retc: 4 };
    let f: unsafe extern "system" fn(*mut Ctx) = unsafe { std::mem::transmute(h) };
    unsafe { f(&mut ctx) };
    Some([ret[0], ret[1], ret[2], ret[3]])
}

pub fn joaat(s: &str) -> u32 {
    let mut h: u32 = 0;
    // The game hashes names in lowercase (input_jump = 0xD9D0E1C0, seen pressed in the probe log).
    for &c in s.as_bytes() {
        h = h.wrapping_add(u32::from(c.to_ascii_lowercase()));
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

// ---- the per-frame hook ----
extern "system" fn on_tick() {
    if !OPEN.load(Ordering::SeqCst) || BUSY.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        return;
    }
    // Several script threads call GET_FRAME_COUNT each frame: run at most once per ~12 ms.
    let due = LAST.try_lock().is_ok_and(|mut l| {
        let now = Instant::now();
        if l.is_none_or(|t| now - t >= Duration::from_millis(12)) {
            *l = Some(now);
            true
        } else {
            false
        }
    });
    if due && std::panic::catch_unwind(radio::tick).is_err() {
        OPEN.store(false, Ordering::SeqCst);
        keys::set(0);
        radio::BLOCKING.store(false, Ordering::SeqCst);
        overlay::hide();
        log("error: the radio code panicked; switched off until the next game start");
    }
    BUSY.store(false, Ordering::SeqCst);
}

/// `moved`: the instructions that made room for the jump; then on to `back`.
fn trampoline(moved: &[u8], back: u64) -> Vec<u8> {
    // save rax rcx rdx r8-r11 and xmm0-5, call on_tick, restore, run the moved prologue, jump back.
    let mut c = vec![0x50, 0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x41, 0x52, 0x41, 0x53];
    c.extend([0x48, 0x83, 0xec, 0x60]);
    for n in 0..6u8 {
        c.extend([0xf3, 0x0f, 0x7f, 0x44 | (n << 3), 0x24, n * 0x10]);
    }
    c.extend([0x48, 0x83, 0xec, 0x20]);
    c.extend([0x48, 0xb8]);
    c.extend((on_tick as extern "system" fn() as usize as u64).to_le_bytes());
    c.extend([0xff, 0xd0]);
    c.extend([0x48, 0x83, 0xc4, 0x20]);
    for n in 0..6u8 {
        c.extend([0xf3, 0x0f, 0x6f, 0x44 | (n << 3), 0x24, n * 0x10]);
    }
    c.extend([0x48, 0x83, 0xc4, 0x60]);
    c.extend([0x41, 0x5b, 0x41, 0x5a, 0x41, 0x59, 0x41, 0x58, 0x5a, 0x59, 0x58]);
    c.extend(moved);
    c.extend([0xff, 0x25, 0, 0, 0, 0]);
    c.extend(back.to_le_bytes());
    c
}

fn alloc_near(target: u64) -> Option<u64> {
    let start = target & !0xffff;
    for k in 1..16_000u64 {
        let at = start.checked_sub(k * 0x1_0000)?;
        let p = unsafe { VirtualAlloc(at as *const _, 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) };
        if !p.is_null() {
            return Some(p as u64);
        }
    }
    None
}

/// Puts a call to `code` over the first `moved` bytes at `site`, all at once, if the code there is `expect`.
fn place_call(site: u64, expect: &[u8], moved: usize, code: &[u8]) -> Result<(), String> {
    let now = read_bytes(site, expect.len()).ok_or("cannot read the code")?;
    if now != expect {
        return Err(format!("different code there ({:02x?}): another mod, or changed by the launcher", &now[..8]));
    }
    // one write of 8 bytes is seen whole only inside a cache line
    if !(5..=8).contains(&moved) || site % 64 > 56 {
        return Err("does not fit".into());
    }
    let t = alloc_near(site).ok_or("no memory near it")?;
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), t as *mut u8, code.len()) };
    let rel = i32::try_from(t as i64 - (site as i64 + 5)).map_err(|_| "too far away")?;
    let mut b: [u8; 8] = expect[..8].try_into().unwrap();
    b[0] = 0xe8;
    b[1..5].copy_from_slice(&rel.to_le_bytes());
    b[5..moved].fill(0x90);
    let mut old = 0;
    unsafe {
        if VirtualProtect(site as *const _, 8, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return Err("VirtualProtect failed".into());
        }
        std::arch::asm!("xchg [{at}], {new}", at = in(reg) site, new = inout(reg) u64::from_le_bytes(b) => _);
        VirtualProtect(site as *const _, 8, old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), site as *const _, 8);
    }
    Ok(())
}

fn hook(site: u64) -> Result<(), String> {
    let now = read::<[u8; 8]>(site).ok_or("cannot read the hook site")?;
    // another mod's jump is already here (e9 rel32): run first, then go where it goes
    let theirs = (now[0] == 0xe9 && now[5..] == EXPECT[5..]).then(|| (site + 5).wrapping_add(i32::from_le_bytes([now[1], now[2], now[3], now[4]]) as i64 as u64));
    if now != EXPECT && theirs.is_none() {
        return Err(format!("unexpected bytes at GET_FRAME_COUNT ({:02x?}): a different build; not hooking", now));
    }
    let t = alloc_near(site).ok_or("no memory near the hook site")?;
    let code = theirs.map_or_else(|| trampoline(&EXPECT[..5], site + 5), |t| trampoline(&[], t));
    if theirs.is_some() {
        log("another mod is on GET_FRAME_COUNT too: sharing it");
    }
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), t as *mut u8, code.len()) };
    let rel = i32::try_from(t as i64 - (site as i64 + 5)).map_err(|_| "trampoline too far away")?;
    let mut b = EXPECT;
    b[0] = 0xe9;
    b[1..5].copy_from_slice(&rel.to_le_bytes());
    let mut old = 0;
    unsafe {
        if VirtualProtect(site as *const _, 8, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return Err("VirtualProtect failed".into());
        }
        // two mods can get here at the same moment: only write over what was read, or look again
        let mine = (*(site as *const std::sync::atomic::AtomicU64)).compare_exchange(u64::from_le_bytes(now), u64::from_le_bytes(b), Ordering::SeqCst, Ordering::SeqCst).is_ok();
        VirtualProtect(site as *const _, 8, old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), site as *const _, 8);
        if !mine {
            return hook(site);
        }
    }
    Ok(())
}

// ---- filters on the game's control checks ----
// Scripts ask these many times every frame, so hooking them (1) runs the radio code every frame instead
// of ~11 times a second and (2) lets the open menu answer "not pressed" to all of them.
const FILTERS: [(u64, &str); 4] = [
    (0x6A8D_A5B5_0C5D_E432, "IS_CONTROL_PRESSED"),
    (0xE224_B6D0_A7FB_E8EF, "IS_CONTROL_JUST_PRESSED"),
    (0x62C7_BE19_AF06_BFDA, "IS_CONTROL_JUST_RELEASED"),
    (0xACD8_4A9C_13C3_6472, "GET_CONTROL_NORMAL"),
];
static FILTER_ORIG: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];
/// push rsi; push rdi; sub rsp,28h | cmp dword ptr [rcx+10h],0  -- the first 6 bytes move into the trampoline.
const FILTER_EXPECT: [u8; 10] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x83, 0x79, 0x10, 0x00];

fn filtered(k: usize, ctx: *mut Ctx) {
    on_tick();
    let o = FILTER_ORIG[k].load(Ordering::SeqCst);
    let f: unsafe extern "system" fn(*mut Ctx) = unsafe { std::mem::transmute(o) };
    unsafe { f(ctx) };
    // BLOCKING first: it costs nothing, and this is asked very often
    if !radio::BLOCKING.load(Ordering::Relaxed) || keys::mode_now() == 0 {
        return;
    }
    unsafe {
        let c = &*ctx;
        if !c.ret.is_null() {
            *c.ret = 0;
        }
    }
}
extern "system" fn filter0(ctx: *mut Ctx) {
    filtered(0, ctx)
}
extern "system" fn filter1(ctx: *mut Ctx) {
    filtered(1, ctx)
}
extern "system" fn filter2(ctx: *mut Ctx) {
    filtered(2, ctx)
}
extern "system" fn filter3(ctx: *mut Ctx) {
    filtered(3, ctx)
}

fn install_filter(k: usize, site: u64) -> Result<(), String> {
    let now = read::<[u8; 10]>(site).ok_or("cannot read")?;
    let theirs = (now[0] == 0xe9 && now[6..] == FILTER_EXPECT[6..]).then(|| (site + 5).wrapping_add(i32::from_le_bytes([now[1], now[2], now[3], now[4]]) as i64 as u64));
    if now != FILTER_EXPECT && theirs.is_none() {
        return Err(format!("unexpected bytes {now:02x?}: another mod or a different build"));
    }
    let fns: [extern "system" fn(*mut Ctx); 4] = [filter0, filter1, filter2, filter3];
    let t = alloc_near(site).ok_or("no memory near the command")?;
    // t: mov rax, filter; jmp rax      t+16: the moved prologue, then jmp back to site+6
    let mut code = vec![0x48, 0xb8];
    code.extend((fns[k] as usize as u64).to_le_bytes());
    code.extend([0xff, 0xe0, 0xcc, 0xcc, 0xcc, 0xcc]);
    if theirs.is_none() {
        code.extend(&FILTER_EXPECT[..6]);
    }
    code.extend([0xff, 0x25, 0, 0, 0, 0]);
    code.extend(theirs.unwrap_or(site + 6).to_le_bytes());
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), t as *mut u8, code.len()) };
    FILTER_ORIG[k].store(t + 16, Ordering::SeqCst);
    let rel = i32::try_from(t as i64 - (site as i64 + 5)).map_err(|_| "trampoline too far away")?;
    let mut b = [0u8; 8];
    b.copy_from_slice(&FILTER_EXPECT[..8]);
    b[0] = 0xe9;
    b[1..5].copy_from_slice(&rel.to_le_bytes());
    b[5] = 0x90;
    let mut old = 0;
    unsafe {
        if VirtualProtect(site as *const _, 8, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            FILTER_ORIG[k].store(0, Ordering::SeqCst);
            return Err("VirtualProtect failed".into());
        }
        (*(site as *const std::sync::atomic::AtomicU64)).store(u64::from_le_bytes(b), Ordering::SeqCst);
        VirtualProtect(site as *const _, 8, old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), site as *const _, 8);
    }
    Ok(())
}

fn run() {
    log("radio mod 16.1.1 for Windows loaded: waiting for the game");
    let started = Instant::now();
    let base = loop {
        if let Some(b) = find_game() {
            break b;
        }
        if started.elapsed() > Duration::from_secs(300) {
            return log("error: game build 1.0.2.1 not found in this process after 5 minutes; staying off");
        }
        std::thread::sleep(Duration::from_secs(2));
    };
    // Give the game a moment to finish mapping and starting its scripts.
    std::thread::sleep(Duration::from_secs(5));
    GAME_BASE.store(base, Ordering::SeqCst);
    let h = HANDLERS.get_or_init(|| scan(base));
    let Some(&site) = h.get(&GET_FRAME_COUNT) else { return log(&format!("error: {} commands bound, GET_FRAME_COUNT not among them; staying off", h.len())) };
    match hook(site) {
        Ok(()) => {
            OPEN.store(true, Ordering::SeqCst);
            std::thread::spawn(overlay::run);
            std::thread::spawn(window::run);
            log(&format!("ready: game at {base:#x}, {} commands bound, hooked GET_FRAME_COUNT", h.len()));
            log(&format!("  keys: {}", swallow::install()));
            std::thread::spawn(keyboard::run);
            log(&format!("  {}", pad::install(base)));
            log(&format!("  {}", radio::check_game()));
            for (name, id) in radio::NEEDED {
                log(&format!("  {name}: {}", if h.contains_key(&id) { "bound" } else { "MISSING" }));
            }
            for (k, (id, name)) in FILTERS.iter().enumerate() {
                match h.get(id).ok_or_else(|| "not bound".to_string()).and_then(|&s| install_filter(k, s)) {
                    Ok(()) => log(&format!("  filtering {name}")),
                    Err(e) => log(&format!("  not filtering {name}: {e}")),
                }
            }
        }
        Err(e) => log(&format!("error: {e}")),
    }
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
extern "system" fn DllMain(module: HINSTANCE, reason: u32, _: *mut core::ffi::c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        let mut buf = [0u16; 1024];
        let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
        let me = PathBuf::from(String::from_utf16_lossy(&buf[..n]));
        let _ = LOG.set(me.with_file_name("radio.log"));
        std::thread::spawn(run);
    }
    1
}
