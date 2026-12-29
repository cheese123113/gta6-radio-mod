// Keeps the menu's keys away from the game while the menu is open.
//
// The launcher turns keyboard keys into controller buttons (the arrow keys are the D-pad, and D-pad up
// opens the phone), reading them with GetAsyncKeyState: Larp More Better in larp_runtime.dll, Suspect in
// suspect_native.dll, VODKA in its main program. So while the menu is open this answers "not held" there for the menu's keys (and, while
// typing a search, for every keyboard key), by pointing the GetAsyncKeyState entry of that module's import
// table at `fake`. The mod's own key reading (keys.rs) calls Windows directly and still sees every key.
//
// A key that was held when the menu closed stays hidden until it is let go, so closing the menu with
// the left arrow does not also press D-pad left. If the menu code stops running (a game pause, a
// crash in the mod) the keys go back to the game after half a second.

use crate::keys;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetWindowThreadProcessId, MSG, SetWindowsHookExW, WH_GETMESSAGE, WM_KEYDOWN, WM_NULL, WM_SYSKEYDOWN,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;

/// GetTickCount64 of the last time the menu code ran.
static FRESH: AtomicU64 = AtomicU64::new(0);
/// What each patched module called before (Windows, or another mod's hook).
static REAL: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
/// Keys hidden while they were held: kept hidden until let go.
static STICKY: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

type KeyState = extern "system" fn(i32) -> i16;

/// Called by the menu code every time it runs: 0 closed, 1 open, 2 typing.
pub fn set(mode: u8) {
    FRESH.store(unsafe { GetTickCount64() }, Ordering::Relaxed);
    keys::MODE.store(mode, Ordering::SeqCst);
    if mode != 0 && SUSPECT.load(Ordering::Relaxed) {
        watch_messages();
    }
}

/// Running in Suspect, which also counts key presses from its window's messages.
static SUSPECT: AtomicBool = AtomicBool::new(false);
/// 0 not tried yet, 1 in place, 2 refused.
static MESSAGES: AtomicU8 = AtomicU8::new(0);

/// Whether a key-down message is one of the menu's.
pub fn hides_message(message: u32, vk: usize, mode: u8) -> bool {
    matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN) && mode != 0 && (mode == 2 || keys::meaning(vk, mode).is_some())
}

/// Runs on the game window's thread for each message it takes: the menu's key presses become nothing.
unsafe extern "system" fn message(code: i32, removed: WPARAM, at: LPARAM) -> LRESULT {
    if code >= 0 && at != 0 {
        let m = unsafe { &mut *(at as *mut MSG) };
        if hides_message(m.message, m.wParam & 0xff, mode_now()) {
            m.message = WM_NULL;
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, removed, at) }
}

/// Once, at the first opening: then the window in front is the game's.
fn watch_messages() {
    if MESSAGES.load(Ordering::Relaxed) != 0 {
        return;
    }
    let mut process = 0;
    let thread = unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut process) };
    if thread == 0 || process != unsafe { GetCurrentProcessId() } {
        return;
    }
    let hook = unsafe { SetWindowsHookExW(WH_GETMESSAGE, Some(message), std::ptr::null_mut(), thread) };
    MESSAGES.store(if hook.is_null() { 2 } else { 1 }, Ordering::Relaxed);
    crate::log(if hook.is_null() { "keys: could not watch the window's messages; quick presses may reach the game" } else { "keys: the window's key messages are watched too" });
}

/// 0 closed, 1 open, 2 typing; also 0 when the menu code has not run for half a second (a paused game).
pub fn mode_now() -> u8 {
    let m = keys::MODE.load(Ordering::Relaxed);
    if m != 0 && unsafe { GetTickCount64() }.saturating_sub(FRESH.load(Ordering::Relaxed)) > 500 {
        return 0;
    }
    m
}

/// `state` is what Windows says; the answer is what the launcher gets to see.
pub fn answer(vk: i32, state: i16, mode: u8) -> i16 {
    let v = (vk & 0xff) as usize;
    // mouse buttons always go through
    if v < 0x08 {
        return state;
    }
    let (word, bit) = (v / 64, 1u64 << (v % 64));
    let hide = match mode {
        0 => false,
        2 => true,
        _ => keys::meaning(v, mode).is_some(),
    };
    if hide {
        if state < 0 {
            STICKY[word].fetch_or(bit, Ordering::Relaxed);
        }
        return 0;
    }
    if STICKY[word].load(Ordering::Relaxed) & bit != 0 {
        if state < 0 {
            return 0;
        }
        STICKY[word].fetch_and(!bit, Ordering::Relaxed);
    }
    state
}

extern "system" fn fake<const N: usize>(vk: i32) -> i16 {
    let real: KeyState = unsafe { std::mem::transmute(REAL[N].load(Ordering::Relaxed)) };
    answer(vk, real(vk), mode_now())
}

fn rd<T: Copy>(at: u64) -> Option<T> {
    crate::read::<T>(at)
}

fn cstr(at: u64) -> Option<String> {
    let b = crate::read_bytes(at, 64)?;
    let end = b.iter().position(|&c| c == 0)?;
    Some(String::from_utf8_lossy(&b[..end]).into_owned())
}

fn windows_fn() -> Option<u64> {
    let user32 = unsafe { GetModuleHandleW(windows_sys::w!("user32.dll")) };
    if user32.is_null() {
        return None;
    }
    unsafe { GetProcAddress(user32, windows_sys::s!("GetAsyncKeyState")) }.map(|f| f as usize as u64)
}

/// The GetAsyncKeyState entry in a module's import table.
pub fn import_slot(base: u64, windows_fn: u64) -> Option<u64> {
    let pe = base + u64::from(rd::<u32>(base + 0x3c)?);
    if rd::<u32>(pe)? != 0x4550 {
        return None;
    }
    let (imp_rva, imp_size) = (rd::<u32>(pe + 24 + 112 + 8)?, rd::<u32>(pe + 24 + 112 + 12)?);
    if imp_rva == 0 {
        return None;
    }
    for k in 0..u64::from(imp_size / 20).min(512) {
        let d = base + u64::from(imp_rva) + k * 20;
        let (oft, name, ft) = (rd::<u32>(d)?, rd::<u32>(d + 12)?, rd::<u32>(d + 16)?);
        if name == 0 && ft == 0 {
            break;
        }
        if !cstr(base + u64::from(name)).is_some_and(|n| n.eq_ignore_ascii_case("user32.dll")) {
            continue;
        }
        for i in 0..4096u64 {
            let slot = base + u64::from(ft) + i * 8;
            let now = rd::<u64>(slot)?;
            if now == 0 {
                break;
            }
            let by_name = oft != 0
                && rd::<u64>(base + u64::from(oft) + i * 8).is_some_and(|t| t >> 63 == 0 && cstr(base + (t & 0x7fff_ffff) + 2).as_deref() == Some("GetAsyncKeyState"));
            if by_name || now == windows_fn {
                return Some(slot);
            }
        }
    }
    None
}

fn patch(slot: u64, n: usize) -> bool {
    let f: KeyState = [fake::<0>, fake::<1>, fake::<2>][n];
    REAL[n].store(rd::<u64>(slot).unwrap_or(0) as usize, Ordering::SeqCst);
    let mut old = 0;
    unsafe {
        if VirtualProtect(slot as *const _, 8, PAGE_READWRITE, &mut old) == 0 {
            return false;
        }
        (*(slot as *const AtomicU64)).store(f as usize as u64, Ordering::SeqCst);
        VirtualProtect(slot as *const _, 8, old, &mut old);
    }
    true
}

/// Hooks key reading in the main program and in Larp More Better's runtime. Returns what it did, for the log.
pub fn install() -> String {
    let Some(w) = windows_fn() else { return "no GetAsyncKeyState in user32; menu keys still reach the game".into() };
    let suspect = unsafe { GetModuleHandleW(windows_sys::w!("suspect_native.dll")) } as u64;
    if suspect != 0 {
        SUSPECT.store(true, Ordering::SeqCst);
        keys::use_suspects_key();
    }
    let modules = [("main program", unsafe { GetModuleHandleW(std::ptr::null()) } as u64), ("larp_runtime.dll", unsafe { GetModuleHandleW(windows_sys::w!("larp_runtime.dll")) } as u64), ("suspect_native.dll", suspect)];
    let done: Vec<&str> = modules.iter().enumerate().filter(|(n, m)| m.1 != 0 && import_slot(m.1, w).is_some_and(|slot| patch(slot, *n))).map(|(_, m)| m.0).collect();
    if done.is_empty() {
        "nothing here reads keys the known way; menu keys still reach the game".into()
    } else {
        format!("hiding the menu's keys from the game while it is open ({}); {} opens it", done.join(", "), keys::toggle_name())
    }
}
