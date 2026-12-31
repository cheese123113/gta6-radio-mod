// The menu's keys and pad buttons, from PengVIn's listeners, or on Windows from ../../src/keyboard.rs and pad.rs. While the menu is open the
// game gets no input at all. That ends by itself when the menu code stops running (mode_now), so nobody is
// locked out of the pause menu.

use crate::input::{PAD_A, PAD_B, PAD_DPAD_DOWN, PAD_DPAD_LEFT, PAD_DPAD_RIGHT, PAD_DPAD_UP, PAD_LEFT_SHOULDER, PAD_RIGHT_SHOULDER, PAD_RIGHT_THUMB, PAD_VIEW, PAD_X, PAD_Y};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Toggle,
    Up,
    Down,
    PageUp,
    PageDown,
    Left,
    Right,
    Enter,
    Esc,
    Tab,
    Back,
    /// a letter, digit or space; also the menu's one-letter commands
    Char(char),
    /// one of those commands from the pad, where nothing is typed: also '/' search and 's' the square button
    Do(char),
    /// up or down, held: this many rows
    Roll(i64),
}

/// The key that opens the menu, when it is a single key (0 otherwise).
pub static TOGGLE: AtomicU8 = AtomicU8::new(0);
/// 0 closed, 1 open, 2 typing a search, 3 typing one with the pad's letters, and when the menu code last ran.
static MODE: Mutex<(u8, Option<Instant>)> = Mutex::new((0, None));
static PRESSED: Mutex<Vec<(Instant, Key)>> = Mutex::new(Vec::new());
/// The held key or D-pad direction that repeats, since when, and when it repeats next.
static HELD: Mutex<Option<(u32, Key, Instant, Instant)>> = Mutex::new(None);
/// Presses older than this were made while the game stood still (paused, loading): not meant for the menu.
const TOO_OLD: Duration = Duration::from_millis(500);
/// The one-letter commands of the open menu: favourite, queue, next, back, repeat, shuffle, pause.
const LETTERS: [u8; 7] = *b"FQNBRXP";

/// What the pad's buttons do in the menu. R1 is apart: it also closes the menu.
const PAD_KEYS: [(u32, Key); 11] = [
    (PAD_DPAD_UP, Key::Up),
    (PAD_DPAD_DOWN, Key::Down),
    (PAD_DPAD_LEFT, Key::Left),
    (PAD_DPAD_RIGHT, Key::Right),
    (PAD_A, Key::Enter),
    (PAD_B, Key::Esc),
    (PAD_X, Key::Do('s')),
    (PAD_Y, Key::Do('f')),
    (PAD_LEFT_SHOULDER, Key::Do('b')),
    (PAD_RIGHT_THUMB, Key::Do('x')),
    (PAD_VIEW, Key::Do('/')),
];
/// Kept from the game: the whole pad, sticks and triggers as well.
pub const PAD_ALL: u32 = u32::MAX;
/// The buttons that open and close the menu, unless changed in PengVIn's Hotkeys.
pub const PAD_MENU_KEY: u32 = PAD_RIGHT_SHOULDER | PAD_DPAD_DOWN;
const PAD_CODE: u32 = 0x1_0000;
/// Buttons each pad held last time, and those kept from the game until they are let go.
static PADS: [(AtomicU32, AtomicU32); 8] = [const { (AtomicU32::new(0), AtomicU32::new(0)) }; 8];
/// R1 went down in the menu and has done nothing else: the next song when it is let go.
static R1: AtomicBool = AtomicBool::new(false);
/// The menu was used with the pad last, not the keyboard.
static PAD: AtomicBool = AtomicBool::new(false);

/// On the radio wheel: another song on the Spotify station. Next (true) or previous, and when.
static WHEEL: Mutex<Vec<(Instant, bool)>> = Mutex::new(Vec::new());

fn wheel_press(next: bool) {
    let mut w = lock(&WHEEL);
    if w.len() < 16 {
        w.push((Instant::now(), next));
    }
}

/// The presses since the last frame. Every frame, so none is kept for later.
pub fn wheel_presses() -> Vec<bool> {
    std::mem::take(&mut *lock(&WHEEL)).into_iter().filter(|p| p.0.elapsed() < Duration::from_millis(250)).map(|p| p.1).collect()
}

/// The button that switches a portable radio on and off is held.
pub fn power_held() -> bool {
    mode_now() == 0 && PADS.iter().any(|b| b.0.load(Ordering::Relaxed) & PAD_A != 0)
}

fn lock<T>(m: &'static Mutex<T>) -> MutexGuard<'static, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Called by the menu code every time it runs.
pub fn set(mode: u8) {
    *lock(&MODE) = (mode, Some(Instant::now()));
}

/// 0 also when the menu code has not run for half a second: paused or loading.
pub fn mode_now() -> u8 {
    let (mode, at) = *lock(&MODE);
    if at.is_some_and(|t| t.elapsed() < TOO_OLD) { mode } else { 0 }
}

pub fn with_pad() -> bool {
    PAD.load(Ordering::Relaxed)
}

/// The mouse: its wheel moves through the menu while that is open. True keeps it all from the game.
pub fn on_mouse(wheel: i32) -> bool {
    let open = mode_now() != 0;
    if open && wheel != 0 {
        push(Key::Roll(if wheel > 0 { -1 } else { 1 }));
    }
    open
}

pub fn recent(all: Vec<(Instant, Key)>, now: Instant) -> Vec<Key> {
    all.into_iter().filter(|(at, _)| now.saturating_duration_since(*at) < TOO_OLD).map(|(_, k)| k).collect()
}

fn push(k: Key) {
    let now = Instant::now();
    let mut p = lock(&PRESSED);
    p.retain(|(at, _)| now.saturating_duration_since(*at) < TOO_OLD);
    p.push((now, k));
}

/// The presses since the last call, with repeats of a held key.
pub fn take() -> Vec<Key> {
    let now = Instant::now();
    if mode_now() == 0 {
        *lock(&HELD) = None;
    }
    let again = lock(&HELD).as_mut().and_then(|(_, k, since, next)| {
        (now >= *next).then(|| {
            let scrolls = matches!(k, Key::Up | Key::Down);
            let long = now - *since;
            let gap = match long {
                t if !scrolls => if t > Duration::from_millis(1200) { 60 } else { 110 },
                t if t > Duration::from_millis(1600) => 28,
                t if t > Duration::from_millis(800) => 48,
                _ => 78,
            };
            *next = now + Duration::from_millis(gap);
            // a held one stops at the ends, and gets through a long list in a few seconds
            let far = if long > Duration::from_millis(2600) { 3 } else { 1 };
            match k {
                Key::Up => Key::Roll(-far),
                Key::Down => Key::Roll(far),
                k => *k,
            }
        })
    });
    let all = std::mem::take(&mut *lock(&PRESSED));
    let mut out = recent(all, now);
    out.extend(again);
    out
}

/// What a key means in this mode.
pub fn meaning(vk: u8, mode: u8) -> Option<Key> {
    if mode == 0 {
        return None;
    }
    let mode = mode.min(2);
    let letter = |vk: u8| Key::Char(vk.to_ascii_lowercase() as char);
    Some(match vk {
        0x26 => Key::Up,
        0x28 => Key::Down,
        0x25 => Key::Left,
        0x27 => Key::Right,
        0x21 => Key::PageUp,
        0x22 => Key::PageDown,
        0x0d => Key::Enter,
        0x1b => Key::Esc,
        0x09 => Key::Tab,
        0x08 if mode == 2 => Key::Back,
        0x41..=0x5a | 0x30..=0x39 if mode == 2 => letter(vk),
        0x60..=0x69 if mode == 2 => Key::Char((b'0' + (vk - 0x60)) as char),
        0x20 if mode == 2 => Key::Char(' '),
        0xbc if mode == 1 => Key::Char(','),
        0xbe if mode == 1 => Key::Char('.'),
        0xbb | 0x6b if mode == 1 => Key::Char('+'),
        0xbd | 0x6d if mode == 1 => Key::Char('-'),
        _ if mode == 1 && LETTERS.contains(&vk) => letter(vk),
        _ => return None,
    })
}

fn hold(code: u32, k: Key) {
    // along the letters sideways, too
    let repeats = matches!(k, Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Back | Key::Char(',' | '.' | '+' | '-')) || matches!(k, Key::Left | Key::Right) && mode_now() == 3;
    let now = Instant::now();
    *lock(&HELD) = repeats.then(|| (code, k, now, now + Duration::from_millis(280)));
}

fn let_go(code: u32) {
    let mut h = lock(&HELD);
    if h.is_some_and(|h| h.0 == code) {
        *h = None;
    }
}

/// A key went down or up. True keeps it from the game.
pub fn on_key(vk: u8, down: bool, repeats: u16) -> bool {
    if !down {
        let_go(u32::from(vk));
        return false;
    }
    let mode = mode_now();
    if mode == 0 && repeats == 0 && matches!(vk, b'L' | b'J') {
        wheel_press(vk == b'L');
    }
    // the menu key arrives through its hotkey (menu_key), also as a letter
    if mode != 0 && vk == TOGGLE.load(Ordering::Relaxed) {
        return true;
    }
    if repeats == 0 && let Some(k) = meaning(vk, mode) {
        PAD.store(false, Ordering::Relaxed);
        push(k);
        hold(u32::from(vk), k);
    }
    // also one held since before the menu opened: its repeats come here
    mode != 0
}

/// The hotkey fired. While typing a search on the keyboard it is a letter like any other.
pub fn menu_key(from_keyboard: bool) {
    PAD.store(!from_keyboard, Ordering::Relaxed);
    let typed = if from_keyboard && mode_now() >= 2 { meaning(TOGGLE.load(Ordering::Relaxed), 2) } else { None };
    push(typed.unwrap_or(Key::Toggle));
}

/// The buttons a pad holds now. Returns those to keep from the game.
pub fn on_pad(slot: usize, buttons: u32) -> u32 {
    let Some((last, kept)) = PADS.get(slot) else { return 0 };
    let before = last.swap(buttons, Ordering::Relaxed);
    let (pressed, released) = (buttons & !before, before & !buttons);
    let open = mode_now() != 0;
    if !open {
        for (bit, next) in [(PAD_B, true), (PAD_X, false)] {
            if pressed & bit != 0 {
                wheel_press(next);
            }
        }
    }
    let closes = buttons & PAD_MENU_KEY == PAD_MENU_KEY;
    if pressed & PAD_RIGHT_SHOULDER != 0 {
        R1.store(open, Ordering::Relaxed);
    }
    if closes {
        R1.store(false, Ordering::Relaxed);
    }
    if released & PAD_RIGHT_SHOULDER != 0 && R1.swap(false, Ordering::Relaxed) && open {
        push(Key::Do('n'));
    }
    if open && pressed != 0 {
        PAD.store(true, Ordering::Relaxed);
    }
    for (bit, k) in PAD_KEYS {
        if released & bit != 0 {
            let_go(PAD_CODE | bit);
        }
        // closing the menu does not also move down in it
        if open && pressed & bit != 0 && !(closes && bit == PAD_DPAD_DOWN) {
            push(k);
            hold(PAD_CODE | bit, k);
        }
    }
    // what was pressed in the menu stays hidden until it is let go, also when the menu closes meanwhile
    let hide = kept.load(Ordering::Relaxed) & buttons | if open { pressed } else { 0 };
    kept.store(hide, Ordering::Relaxed);
    if open { PAD_ALL } else { hide }
}
