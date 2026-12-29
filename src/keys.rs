// Reads the menu keys on its own thread at ~125 Hz and hands them to the menu in order. Keys only count
// while the game's window is in front. This only reads key state (GetAsyncKeyState, straight from
// Windows); swallow.rs is what keeps the menu's keys away from the game.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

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
}

/// 0 closed, 1 open, 2 typing a search (set by radio.rs).
pub static MODE: AtomicU8 = AtomicU8::new(0);
static PRESSED: Mutex<Vec<(Instant, Key)>> = Mutex::new(Vec::new());
/// Presses older than this were made while the game stood still (paused, loading): not meant for the menu.
const TOO_OLD: Duration = Duration::from_millis(500);

/// The one-letter commands of the open menu: favourite, queue, next, back, repeat, shuffle.
pub const LETTERS: [u8; 6] = *b"FQNBRX";
const F3: usize = 0x72;
const U: usize = b'U' as usize;
/// The key that opens the menu: F3, or U in Suspect, which has F1 to F12 for itself (F3 its stats panel,
/// F12 its screenshot). U does nothing in the game, in Suspect or in VISE, and small keyboards have it.
static TOGGLE: AtomicUsize = AtomicUsize::new(F3);

pub fn use_suspects_key() {
    TOGGLE.store(U, Ordering::SeqCst);
}

#[cfg(test)]
pub fn use_f3() {
    TOGGLE.store(F3, Ordering::SeqCst);
}

pub fn toggle_name() -> &'static str {
    if TOGGLE.load(Ordering::Relaxed) == U { "U" } else { "F3" }
}
const COMMA: usize = 0xbc;
const PERIOD: usize = 0xbe;

pub fn take() -> Vec<Key> {
    let all = PRESSED.lock().map(|mut p| std::mem::take(&mut *p)).unwrap_or_default();
    recent(all, Instant::now())
}

pub fn recent(all: Vec<(Instant, Key)>, now: Instant) -> Vec<Key> {
    all.into_iter().filter(|(at, _)| now.saturating_duration_since(*at) < TOO_OLD).map(|(_, k)| k).collect()
}

fn game_in_front() -> bool {
    let w = unsafe { GetForegroundWindow() };
    if w.is_null() {
        return false;
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(w, &mut pid) };
    pid == unsafe { GetCurrentProcessId() }
}

/// What a key means in this mode.
pub fn meaning(vk: usize, mode: u8) -> Option<Key> {
    // in a search U is a letter like any other
    if vk == TOGGLE.load(Ordering::Relaxed) && !(mode == 2 && vk == U) {
        return Some(Key::Toggle);
    }
    if mode == 0 {
        return None;
    }
    let letter = |vk: usize| Key::Char((vk as u8).to_ascii_lowercase() as char);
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
        0x60..=0x69 if mode == 2 => Key::Char((b'0' + (vk - 0x60) as u8) as char),
        0x20 if mode == 2 => Key::Char(' '),
        COMMA if mode == 1 => Key::Char(','),
        PERIOD if mode == 1 => Key::Char('.'),
        _ if mode == 1 && LETTERS.contains(&(vk as u8)) && vk < 256 => letter(vk),
        _ => return None,
    })
}

fn watched() -> Vec<usize> {
    let mut v = vec![F3, 0x08, 0x09, 0x0d, 0x1b, 0x20, 0x21, 0x22, 0x25, 0x26, 0x27, 0x28, COMMA, PERIOD];
    v.extend((0x30..=0x39).chain(0x41..=0x5a).chain(0x60..=0x69));
    v
}

/// Runs on its own thread for the life of the game.
pub fn run() {
    let watched = watched();
    let mut was = [false; 256];
    let mut toggle_was = false;
    // the held key that repeats, since when, and when it repeats next
    let mut held: Option<(usize, Instant, Instant)> = None;
    loop {
        let now = Instant::now();
        // 0 also while the game is paused: the arrows belong to the pause menu then
        let mode = crate::swallow::mode_now();
        let front = game_in_front();
        // for the log: whether the menu's key is seen at all, and whether the game counts as in front
        let toggle = TOGGLE.load(Ordering::Relaxed);
        let pressed = unsafe { GetAsyncKeyState(toggle as i32) } as u16 & 0x8000 != 0;
        if pressed && !toggle_was && mode != 2 {
            crate::log(&format!("{} pressed{}", toggle_name(), if front { "" } else { ", but the game's window is not in front" }));
        }
        toggle_was = pressed;
        let mut new = Vec::new();
        for &vk in &watched {
            let down = front && (unsafe { GetAsyncKeyState(vk as i32) } as u16) & 0x8000 != 0;
            if down && !was[vk] {
                if let Some(k) = meaning(vk, mode) {
                    new.push(k);
                    let repeats = matches!(k, Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Back) || k == Key::Char(',') || k == Key::Char('.');
                    held = repeats.then(|| (vk, now, now + Duration::from_millis(280)));
                }
            }
            was[vk] = down;
        }
        if let Some((vk, since, next)) = held {
            if !was[vk] {
                held = None;
            } else if now >= next {
                match meaning(vk, mode) {
                    Some(k) => {
                        new.push(k);
                        let scrolls = matches!(k, Key::Up | Key::Down);
                        let gap = match now - since {
                            t if !scrolls => if t > Duration::from_millis(1200) { 60 } else { 110 },
                            t if t > Duration::from_millis(1600) => 28,
                            t if t > Duration::from_millis(800) => 48,
                            _ => 78,
                        };
                        held = Some((vk, since, now + Duration::from_millis(gap)));
                    }
                    None => held = None,
                }
            }
        }
        if !new.is_empty()
            && let Ok(mut p) = PRESSED.lock()
        {
            p.retain(|(at, _)| now.saturating_duration_since(*at) < TOO_OLD);
            p.extend(new.into_iter().map(|k| (now, k)));
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}
