// Keeps the keyboard and mouse away from the game while the menu is open.
//
// The launcher turns keyboard keys into controller buttons (the arrow keys are the D-pad, and D-pad up
// opens the phone), reading them with GetAsyncKeyState: Larp More Better in larp_runtime.dll, Suspect in
// suspect_native.dll, VODKA in its main program. So while the menu is open this answers "not held" there for
// every key and mouse button, by pointing the GetAsyncKeyState entry of that module's import table at `fake`.
// The mod's own key reading (keyboard.rs) calls Windows directly and still sees every key.
//
// Suspect also counts key presses from its window's messages; those are watched too, and the mouse wheel
// comes from there.
//
// A key that was held when the menu closed stays hidden until it is let go, so closing the menu with Esc does
// not also pause the game. If the menu code stops running (a game pause, a crash in the mod) everything goes
// back to the game after half a second.

use crate::{keyboard, keys};
use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetWindowThreadProcessId, MSG, PM_REMOVE, SetWindowsHookExW, WH_GETMESSAGE, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_MBUTTONDBLCLK, WM_MBUTTONDOWN, WM_MOUSEWHEEL, WM_NULL, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDBLCLK, WM_XBUTTONDOWN,
};

/// What each patched module called before (Windows, or another mod's hook).
static REAL: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

/// One bit per key.
struct Keys([AtomicU64; 4]);

impl Keys {
    const fn new() -> Keys {
        Keys([const { AtomicU64::new(0) }; 4])
    }
    fn has(&self, k: usize) -> bool {
        self.0[k / 64].load(Ordering::Relaxed) & 1 << (k % 64) != 0
    }
    fn add(&self, k: usize) {
        self.0[k / 64].fetch_or(1 << (k % 64), Ordering::Relaxed);
    }
    fn remove(&self, k: usize) {
        self.0[k / 64].fetch_and(!(1 << (k % 64)), Ordering::Relaxed);
    }
}

/// Keys hidden while they were held: kept hidden until let go. In the key states, and in the messages.
static STICKY: Keys = Keys::new();
static STICKY_MESSAGES: Keys = Keys::new();

type KeyState = extern "system" fn(i32) -> i16;

/// Insert and F4 open VISE's menu, and Alt+F4 closes the game: never hidden.
const NOT_OURS: [usize; 2] = [0x2d, 0x73];

/// Whether a message is kept from the game. Letting go always passes, so that nothing stays held.
pub fn hides_message(message: u32, key: usize, open: bool) -> bool {
    match message {
        WM_KEYDOWN | WM_SYSKEYDOWN if NOT_OURS.contains(&key) => false,
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if open {
                STICKY_MESSAGES.add(key);
            }
            // a key held since the menu closed goes on sending
            open || STICKY_MESSAGES.has(key)
        }
        WM_KEYUP | WM_SYSKEYUP => {
            STICKY_MESSAGES.remove(key);
            false
        }
        WM_MOUSEWHEEL | WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONDBLCLK | WM_MBUTTONDOWN | WM_MBUTTONDBLCLK | WM_XBUTTONDOWN | WM_XBUTTONDBLCLK => open,
        _ => false,
    }
}

/// Runs on the game window's thread for each message it takes.
unsafe extern "system" fn message(code: i32, removed: WPARAM, at: LPARAM) -> LRESULT {
    if code >= 0 && at != 0 {
        let m = unsafe { &mut *(at as *mut MSG) };
        if hides_message(m.message, m.wParam & 0xff, keys::mode_now() != 0) {
            // not when it is only looked at: it comes again
            if m.message == WM_MOUSEWHEEL && removed == PM_REMOVE as usize {
                keys::on_mouse(i32::from((m.wParam >> 16) as i16));
            }
            m.message = WM_NULL;
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, removed, at) }
}

/// 0 not tried yet, 1 in place, 2 refused.
static MESSAGES: AtomicU8 = AtomicU8::new(0);

/// Once, at the first opening: then the window in front is the game's.
pub fn watch_messages() {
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
    crate::log(if hook.is_null() { "keys: could not watch the window's messages; quick presses may reach the game, and no mouse wheel" } else { "keys: the window's messages are watched too" });
}

/// `state` is what Windows says; the answer is what the launcher gets to see.
pub fn answer(vk: i32, state: i16, open: bool) -> i16 {
    let v = (vk & 0xff) as usize;
    if open {
        if state < 0 {
            STICKY.add(v);
        }
        return 0;
    }
    if STICKY.has(v) {
        if state < 0 {
            return 0;
        }
        STICKY.remove(v);
    }
    state
}

extern "system" fn fake<const N: usize>(vk: i32) -> i16 {
    let real: KeyState = unsafe { std::mem::transmute(REAL[N].load(Ordering::Relaxed)) };
    answer(vk, real(vk), keys::mode_now() != 0)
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

/// Sets the menu's key and hooks the launcher's key reading. Returns what it did, for the log.
pub fn install() -> String {
    let suspect = unsafe { GetModuleHandleW(windows_sys::w!("suspect_native.dll")) } as u64;
    keys::TOGGLE.store(if suspect != 0 { keyboard::U } else { keyboard::F3 }, Ordering::SeqCst);
    let Some(w) = windows_fn() else { return "no GetAsyncKeyState in user32; the launcher still sees the keys".into() };
    let modules = [("main program", unsafe { GetModuleHandleW(std::ptr::null()) } as u64), ("larp_runtime.dll", unsafe { GetModuleHandleW(windows_sys::w!("larp_runtime.dll")) } as u64), ("suspect_native.dll", suspect)];
    let done: Vec<&str> = modules.iter().enumerate().filter(|(n, m)| m.1 != 0 && import_slot(m.1, w).is_some_and(|slot| patch(slot, *n))).map(|(_, m)| m.0).collect();
    if done.is_empty() {
        format!("no launcher here that reads keys the known way; {} opens the menu", keyboard::toggle_name())
    } else {
        format!("hidden from the launcher while the menu is open ({}); {} opens it", done.join(", "), keyboard::toggle_name())
    }
}
