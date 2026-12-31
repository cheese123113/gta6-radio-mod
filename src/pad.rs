// Reads the pad where the game does, and keeps it from the game while the menu is open.
//
// Once a frame the game puts all pads together (buttons in edi, triggers in xmm6 and xmm7, sticks in xmm9) and
// then sets its controls from that. A call placed between the two hands the values to `on_pad`, which gives back
// what the game may see. The game's own keyboard reading gets the same: `on_keys` sees each list of held keys.
//
// Both places are only changed when the code there is exactly that of build 1.0.2.1.

use crate::input::Pad;
use crate::{keyboard, keys};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Instant;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::Input::{GetRawInputDeviceInfoW, GetRawInputDeviceList, RAWINPUTDEVICELIST, RID_DEVICE_INFO, RIDI_DEVICEINFO, RIM_TYPEHID};

/// mov r8d, edi; mov rcx, rsi  -- where the pads have been put together
pub const PAD_SITE: (u64, &[u8]) = (0x007a_4327, &[0x41, 0x89, 0xf8, 0x48, 0x89, 0xf1, 0xba, 0x02, 0x00, 0x00, 0x00, 0x41, 0x81, 0xe0, 0x00, 0x04, 0x00, 0x00]);
/// call [rax+78h]; test eax, eax  -- asks a keyboard for its held keys
pub const KEY_SITE: (u64, &[u8]) = (0x043a_1dd5, &[0xff, 0x50, 0x78, 0x85, 0xc0, 0x74, 0x3b, 0x89, 0xd8, 0x48, 0x8b, 0x5c, 0x24, 0x40]);
/// How much of each makes room for the call.
pub const PAD_MOVED: usize = 6;
pub const KEY_MOVED: usize = 5;

pub fn pad_stub(to: u64) -> Vec<u8> {
    let mut c = vec![
        0x48, 0x83, 0xec, 0x48, // sub rsp, 48h
        0x89, 0x7c, 0x24, 0x20, // mov [rsp+20h], edi
        0xf2, 0x0f, 0x11, 0x74, 0x24, 0x24, // movsd [rsp+24h], xmm6
        0x44, 0x0f, 0x11, 0x4c, 0x24, 0x2c, // movups [rsp+2ch], xmm9
        0x48, 0x8d, 0x4c, 0x24, 0x20, // lea rcx, [rsp+20h]
        0x48, 0xb8,
    ];
    c.extend(to.to_le_bytes()); // mov rax, to
    c.extend([
        0xff, 0xd0, // call rax
        0x8b, 0x7c, 0x24, 0x20, // mov edi, [rsp+20h]
        0xf2, 0x0f, 0x10, 0x74, 0x24, 0x24, // movsd xmm6, [rsp+24h]
        0xf3, 0x0f, 0x10, 0x7c, 0x24, 0x28, // movss xmm7, [rsp+28h]
        0x44, 0x0f, 0x10, 0x4c, 0x24, 0x2c, // movups xmm9, [rsp+2ch]
        0x48, 0x83, 0xc4, 0x48, // add rsp, 48h
    ]);
    c.extend(&PAD_SITE.1[..PAD_MOVED]);
    c.push(0xc3);
    c
}

pub fn key_stub(to: u64) -> Vec<u8> {
    let mut c = vec![0x48, 0x83, 0xec, 0x28, 0x48, 0xb8]; // sub rsp, 28h; mov rax, to
    c.extend(to.to_le_bytes());
    // call rax; add rsp, 28h; test eax, eax; ret
    c.extend([0xff, 0xd0, 0x48, 0x83, 0xc4, 0x28, 0x85, 0xc0, 0xc3]);
    c
}

/// Returns what it did, for the log.
pub fn install(base: u64) -> String {
    let say = |what: &str, done: Result<(), String>| match done {
        Ok(()) => format!("{what}: ready"),
        Err(e) => format!("{what}: error: {e}"),
    };
    let pad = crate::place_call(base + PAD_SITE.0, PAD_SITE.1, PAD_MOVED, &pad_stub(on_pad as *const () as usize as u64));
    let keys = crate::place_call(base + KEY_SITE.0, KEY_SITE.1, KEY_MOVED, &key_stub(on_keys as *const () as usize as u64));
    format!("{}; {}", say("pad", pad), say("the game's keyboard", keys))
}

// ---- the pad ----
static CHORD: AtomicBool = AtomicBool::new(false);
/// The menu's buttons, from when they opened or closed it until they are let go.
static CHORD_KEPT: AtomicU32 = AtomicU32::new(0);

/// The buttons held now. Returns those to keep from the game; `keys::PAD_ALL` is the whole pad.
pub fn step(buttons: u32, menu_runs: bool) -> u32 {
    let hide = keys::on_pad(0, buttons);
    let chord = buttons & keys::PAD_MENU_KEY == keys::PAD_MENU_KEY;
    if chord && !CHORD.swap(chord, Ordering::Relaxed) && menu_runs {
        keys::menu_key(false);
        CHORD_KEPT.store(keys::PAD_MENU_KEY, Ordering::Relaxed);
    }
    CHORD.store(chord, Ordering::Relaxed);
    let kept = CHORD_KEPT.load(Ordering::Relaxed) & buttons;
    CHORD_KEPT.store(kept, Ordering::Relaxed);
    hide | kept
}

extern "system" fn on_pad(p: *mut Pad) {
    static SEEN: AtomicBool = AtomicBool::new(false);
    let _ = std::panic::catch_unwind(|| {
        if !SEEN.swap(true, Ordering::Relaxed) {
            crate::log("the game reads a pad");
        }
        // SAFETY: the stub's own copy of the values.
        let p = unsafe { &mut *p };
        // a launcher that turns keys into pad buttons: those keys are read as keys (keyboard.rs)
        let buttons = if keyboard::busy() { 0 } else { p.buttons };
        let hide = step(buttons, crate::menu_runs());
        if hide == keys::PAD_ALL {
            *p = Pad::default();
        } else {
            p.buttons &= !hide;
        }
    });
}

/// A PlayStation pad is plugged in: its signs are shown, else Xbox's.
pub fn is_playstation() -> bool {
    const SONY: u32 = 0x054c;
    let mut n = 0;
    let each = size_of::<RAWINPUTDEVICELIST>() as u32;
    unsafe {
        GetRawInputDeviceList(std::ptr::null_mut(), &mut n, each);
        let mut list = vec![std::mem::zeroed::<RAWINPUTDEVICELIST>(); n as usize + 8];
        n = list.len() as u32;
        let got = GetRawInputDeviceList(list.as_mut_ptr(), &mut n, each);
        if got == u32::MAX {
            return false;
        }
        list[..got as usize].iter().filter(|d| d.dwType == RIM_TYPEHID).any(|d| {
            let mut info: RID_DEVICE_INFO = std::mem::zeroed();
            let mut size = size_of::<RID_DEVICE_INFO>() as u32;
            info.cbSize = size;
            let ok = GetRawInputDeviceInfoW(d.hDevice, RIDI_DEVICEINFO, (&raw mut info).cast(), &mut size) != u32::MAX;
            let hid = info.Anonymous.hid;
            // a joystick or gamepad
            ok && hid.dwVendorId == SONY && hid.usUsagePage == 1 && matches!(hid.usUsage, 4 | 5)
        })
    }
}

// ---- the game's keyboard ----
/// A held key in the game's list: scan code, character, then the key's number.
pub type Held = [u8; 12];
/// Until when each key stays hidden; MAX while it is held.
static HIDDEN: [AtomicU64; 256] = [const { AtomicU64::new(0) }; 256];
/// The list can be a little older than the key: one let go is hidden this much longer.
const LATE: u64 = 150;

/// Takes the keys the game may not see out of the list. Returns how many are left.
pub fn filter_keys(list: &mut [Held], open: bool, now: u64, down: impl Fn(u8) -> bool) -> usize {
    let mut left = 0;
    for k in 0..list.len() {
        let vk = list[k][8];
        let h = &HIDDEN[usize::from(vk)];
        let until = h.load(Ordering::Relaxed);
        let hide = if open || until == u64::MAX && down(vk) {
            h.store(u64::MAX, Ordering::Relaxed);
            true
        } else if until == u64::MAX {
            h.store(now + LATE, Ordering::Relaxed);
            true
        } else {
            now < until
        };
        if !hide {
            list[left] = list[k];
            left += 1;
        }
    }
    // the game goes through the length it asked for, up to an empty one
    list[left..].fill([0; 12]);
    left
}

type GetKeys = unsafe extern "system" fn(*mut c_void, u32, *mut Held) -> u32;

unsafe extern "system" fn on_keys(reading: *mut c_void, room: u32, out: *mut Held) -> u32 {
    // SAFETY: what the game's own code does here: entry 78h of the reading's table.
    let got = unsafe {
        let table = *reading.cast::<*const GetKeys>();
        (*table.add(0x78 / 8))(reading, room, out)
    };
    if got == 0 || out.is_null() {
        return got;
    }
    std::panic::catch_unwind(|| {
        // SAFETY: the game has made room for this many.
        let list = unsafe { std::slice::from_raw_parts_mut(out, got.min(room) as usize) };
        let down = |vk: u8| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0;
        filter_keys(list, keys::mode_now() != 0, unsafe { GetTickCount64() }, down) as u32
    })
    .unwrap_or(got)
}

#[cfg(test)]
pub fn on_keys_address() -> u64 {
    on_keys as *const () as usize as u64
}

/// Of the menu code's last run.
pub fn lately(at: Option<Instant>) -> bool {
    at.is_some_and(|t| t.elapsed().as_millis() < 500)
}
