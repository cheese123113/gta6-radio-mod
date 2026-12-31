// SPDX-License-Identifier: GPL-3.0-or-later
// The station's name on the wheel, "Spotify" (from PengVIn's Spotify Radio by Dot).
// Use the title's localized text object contract, as in NativeMetadata.h. Only
// our private key is redirected; WKTT and every other label keep their objects.
use super::{Game, STATION_KEY, WKTT_KEY, base};
use pengvin_mod::hooks::{Hooks, Regs};
use std::{cell::RefCell, sync::OnceLock};
pub const LOOKUP: usize = 0x4ffe10;
pub const SIGNATURE: &[u8] = &[
    0x56, 0x48, 0x83, 0xec, 0x20, 0x89, 0xc8, 0xf7, 0xd0, 0xa9, 0xff, 0xff, 0x3f, 0,
];
thread_local! { static REQUESTS: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) }; }
#[repr(C)]
struct Text {
    vtable: usize,
    text: usize,
}
static LABEL: OnceLock<Text> = OnceLock::new();
static UTF8: &[u8] = b"Spotify\0";
static UTF16: [u16; 8] = [83, 112, 111, 116, 105, 102, 121, 0];
pub fn validate(s: &Game) -> bool {
    s.matches(LOOKUP, SIGNATURE)
}
pub fn stage(hooks: &Hooks) -> bool {
    // SAFETY: the bytes are whole instructions, checked by `validate`; the callbacks live as long as the mod.
    unsafe {
        hooks.stage_entry(
            base() + LOOKUP,
            &SIGNATURE[..5],
            Some(before),
            Some(after),
            0,
            None,
        )
    }
}
unsafe extern "C" fn before(_user: usize, regs: *mut Regs) {
    let regs = unsafe { &mut *regs };
    let ours = regs.rdx as u32 == STATION_KEY;
    REQUESTS.with(|requests| requests.borrow_mut().push(ours));
    if ours {
        regs.rdx = WKTT_KEY as u64;
    }
}
unsafe extern "C" fn after(_user: usize, regs: *mut Regs) {
    let ours = REQUESTS.with(|requests| requests.borrow_mut().pop().unwrap_or(false));
    if !ours {
        return;
    }
    let regs = unsafe { &mut *regs };
    if let Some(label) = label(&Game, regs.rax as usize) {
        regs.rax = label as *const Text as u64;
    }
}
fn label(s: &Game, object: usize) -> Option<&'static Text> {
    if let Some(label) = LABEL.get() {
        return Some(label);
    }
    let value = make_label(s, object)?;
    Some(LABEL.get_or_init(|| value))
}
fn make_label(s: &Game, object: usize) -> Option<Text> {
    let vtable = s.ptr(object)?;
    let end = base().checked_add(crate::host()?.title_image_size() as usize)?;
    if !(base()..end.checked_sub(16)?).contains(&vtable) {
        return None;
    }
    let getter = s.ptr(vtable + 8)?;
    if !(base()..end).contains(&getter) {
        return None;
    }
    let text = s.ptr(object + 8)?;
    // WKTT's localized values are known for this title build. Match the
    // complete value rather than guessing UTF-16 from the second byte (which
    // misidentifies Chinese UTF-16 as UTF-8).
    const NAMES: &[&str] = &[
        "WKTT",
        "NSLV",
        "WKTT (Sabemos la verdad)",
        "~fo|FontName=$font7~WKTT~fo~",
        "洞若观火",
        "真相大揭秘",
    ];
    let mut utf8 = Vec::new();
    for i in 0..128 {
        let b = s.u8(text + i)?;
        if b == 0 {
            break;
        }
        utf8.push(b);
    }
    let text = if NAMES.iter().any(|name| name.as_bytes() == utf8) {
        UTF8.as_ptr() as usize
    } else {
        let mut utf16 = Vec::new();
        for i in 0..128 {
            let word = s.u16(text + i * 2)?;
            if word == 0 {
                break;
            }
            utf16.push(word);
        }
        let decoded = String::from_utf16(&utf16).ok()?;
        if !NAMES.contains(&decoded.as_str()) {
            return None;
        }
        UTF16.as_ptr() as usize
    };
    Some(Text { vtable, text })
}
