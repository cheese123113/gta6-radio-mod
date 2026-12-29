// Whether VISE's menu is open. Its menu tells vise_core.dll so through vise_core_set_menu_open, which keeps
// the answer in one byte; this finds that byte from the function's own code and only reads it.

use std::sync::atomic::{AtomicU64, Ordering};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;

/// 0 not found (yet), 1 not there in the known form, else the address of the byte.
static AT: AtomicU64 = AtomicU64::new(0);
static LOOK_AGAIN: AtomicU64 = AtomicU64::new(0);

/// `mov byte [rip+x], bl` straight after `setne bl` in the function: the address it writes.
pub fn flag_in(code: &[u8], at: u64) -> Option<u64> {
    let i = code.windows(5).position(|w| w == [0x0f, 0x95, 0xc3, 0x88, 0x1d])? + 5;
    let x = i32::from_le_bytes(code.get(i..i + 4)?.try_into().ok()?);
    Some((at + i as u64 + 4).wrapping_add_signed(i64::from(x)))
}

fn find() -> u64 {
    let core = unsafe { GetModuleHandleW(windows_sys::w!("vise_core.dll")) };
    if core.is_null() {
        return 0;
    }
    let found = unsafe { GetProcAddress(core, windows_sys::s!("vise_core_set_menu_open")) }
        .map(|f| f as usize as u64)
        .and_then(|f| flag_in(&crate::read_bytes(f, 48)?, f))
        .filter(|&f| crate::read::<u8>(f).is_some_and(|b| b < 2));
    crate::log(if found.is_some() { "VISE is here: only one of the two menus is open at a time" } else { "VISE is here in an unknown version: cannot tell when its menu is open" });
    found.unwrap_or(1)
}

pub fn menu_open() -> bool {
    let mut at = AT.load(Ordering::Relaxed);
    if at == 0 {
        // it may load later than this mod
        let now = unsafe { GetTickCount64() };
        if now < LOOK_AGAIN.load(Ordering::Relaxed) {
            return false;
        }
        LOOK_AGAIN.store(now + 2000, Ordering::Relaxed);
        at = find();
        AT.store(at, Ordering::Relaxed);
    }
    at > 1 && crate::read::<u8>(at) == Some(1)
}
