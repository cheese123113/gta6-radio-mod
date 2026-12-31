// Reads the menu's keys straight from Windows at ~125 Hz and hands them to keys.rs. Keys only count while the game's
// window is in front. swallow.rs and pad.rs are what keeps them away from the game.

use crate::keys;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

/// The key that opens the menu: F3, or U in Suspect, which has F1 to F12 for itself (F3 its stats panel,
/// F12 its screenshot). U does nothing in the game, in Suspect or in VISE, and small keyboards have it.
pub const F3: u8 = 0x72;
pub const U: u8 = b'U';

pub fn toggle_name() -> &'static str {
    if keys::TOGGLE.load(Ordering::Relaxed) == U { "U" } else { "F3" }
}

/// GetTickCount64 of when one of these keys was last held.
static LAST: AtomicU64 = AtomicU64::new(0);

/// A key is held, or was until just now.
pub fn busy() -> bool {
    let last = LAST.load(Ordering::Relaxed);
    last != 0 && unsafe { GetTickCount64() }.saturating_sub(last) < 120
}

pub fn game_in_front() -> bool {
    let w = unsafe { GetForegroundWindow() };
    let mut pid = 0;
    !w.is_null() && unsafe { GetWindowThreadProcessId(w, &mut pid) } != 0 && pid == unsafe { GetCurrentProcessId() }
}

fn watched() -> Vec<u8> {
    let mut v = vec![0x08, 0x09, 0x0d, 0x1b, 0x20, 0x21, 0x22, 0x25, 0x26, 0x27, 0x28, 0xbc, 0xbe, F3];
    v.extend((0x30..=0x39).chain(0x41..=0x5a).chain(0x60..=0x69));
    v
}

/// Runs on its own thread for the life of the game.
pub fn run() {
    let watched = watched();
    let mut was = [false; 256];
    loop {
        let front = game_in_front();
        let toggle = keys::TOGGLE.load(Ordering::Relaxed);
        for &vk in &watched {
            let down = front && unsafe { GetAsyncKeyState(i32::from(vk)) } < 0;
            if down {
                LAST.store(unsafe { GetTickCount64() }, Ordering::Relaxed);
            }
            if down == std::mem::replace(&mut was[usize::from(vk)], down) {
                continue;
            }
            if vk != toggle {
                keys::on_key(vk, down, 0);
            } else if down {
                if keys::mode_now() < 2 {
                    crate::log(&format!("{} pressed", toggle_name()));
                }
                keys::menu_key(true);
            }
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}
