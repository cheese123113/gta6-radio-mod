// Radio song picker for PengVIn (GTA 6 1.0.2.1). The Windows version (no Spotify) is in ../src; the song
// logic, the catalogue, the settings file, the keys and the drawing are shared with it. Here PengVIn gives the script thread, script commands,
// guarded memory, keys, pad and drawing. Only Spotify as a station (station/) hooks the game: the radio wheel's texts.

#[path = "../../src/catalog.rs"]
mod catalog;
mod covers;
mod keys;
mod overlay;
mod paint;
mod phone;
#[path = "../../src/player.rs"]
mod player;
mod radio;
#[path = "../../src/songs.rs"]
mod songs;
mod sound;
mod spotify;
mod station;
#[path = "../../src/store.rs"]
mod store;
#[cfg(test)]
mod sound_tests;
#[cfg(test)]
mod spotify_tests;
#[cfg(test)]
mod tests;
mod ui;

use pengvin_mod::actions::{ActionId, KeyChord, PadChord};
use pengvin_mod::input::{self, Pad, VK_U};
use pengvin_mod::overlay::Overlay;
use pengvin_mod::{Host, LogLevel, NativeMod, declare_mod};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;

static HOST: OnceLock<Host> = OnceLock::new();
static STOP: AtomicBool = AtomicBool::new(false);
/// The menu code failed; off until the next start.
static DEAD: AtomicBool = AtomicBool::new(false);

pub fn host() -> Option<&'static Host> {
    HOST.get()
}

pub fn log(text: &str) {
    if let Some(h) = host() {
        h.log(if text.starts_with("error") { LogLevel::Error } else { LogLevel::Info }, text);
    }
}

/// A file in the mod's own data folder.
pub fn beside(name: &str) -> Option<PathBuf> {
    host().map(|h| PathBuf::from(h.data_dir()).join(name))
}

pub fn game_base() -> u64 {
    host().map_or(0, |h| h.title_base() as u64)
}

pub fn read_bytes(at: u64, len: usize) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; len];
    host()?.memory().read(at as usize, &mut buf).then_some(buf)
}

pub fn read_u32(at: u64) -> Option<u32> {
    let mut b = [0u8; 4];
    host()?.memory().read(at as usize, &mut b).then(|| u32::from_le_bytes(b))
}

pub fn read_u64(at: u64) -> Option<u64> {
    let mut b = [0u8; 8];
    host()?.memory().read(at as usize, &mut b).then(|| u64::from_le_bytes(b))
}

pub fn write_u32(at: u64, v: u32) -> bool {
    // SAFETY: only used for a station's next-song field, which takes any song's id, and the radio slider's
    // working copy, which takes 0 to 10.
    host().is_some_and(|h| unsafe { h.memory().write(at as usize, &v.to_le_bytes()) })
}

/// Calls a function of the game; None if it faulted. Only from the script thread.
pub fn call(rva: u64, args: &[u64]) -> Option<u64> {
    let h = host()?;
    // SAFETY: radio.rs passes what each function takes, after `check_game` looked at the code.
    match unsafe { h.memory().call_win64((game_base() + rva) as usize, args) } {
        Ok(v) => Some(v),
        Err(signal) => {
            log(&format!("error: the game function at +{rva:#x} failed (signal {signal})"));
            None
        }
    }
}

/// Runs a script command. Only from the script thread.
pub fn native(id: u64, args: &[u64]) -> Option<[u64; 4]> {
    // SAFETY: called from `tick`; the arguments are those the command takes.
    unsafe { host()?.natives().call::<4>(id, args) }
}

/// While the menu is open its keys are for no other mod (VISE's menu uses the same ones).
fn keep_keys(menu: bool) {
    static KEPT: AtomicBool = AtomicBool::new(false);
    let keep = !STOP.load(Ordering::Acquire) && (menu || phone::typing());
    if keep || KEPT.load(Ordering::Relaxed) {
        KEPT.store(host().is_some_and(|h| h.input().focus(keep)) && keep, Ordering::Relaxed);
    }
}

struct Radio {
    drawing: Mutex<Option<JoinHandle<()>>>,
    action: AtomicU32,
    canvases: Mutex<overlay::Canvases>,
}

impl NativeMod for Radio {
    const HAS_OVERLAY: bool = true;
    const HAS_KEY_LISTENER: bool = true;
    const HAS_GAMEPAD_LISTENER: bool = true;

    fn init(host: Host) -> Result<Self, String> {
        let _ = HOST.set(host);
        // hooks can only be asked for now
        match station::Station::stage(&host.hooks()) {
            Ok(()) => radio::STAGED.store(true, Ordering::Release),
            Err(e) => log(&format!("error: Spotify is no station: {e}")),
        }
        // and only now can the phone be made ready for apps
        phone::add();
        Ok(Self { drawing: Mutex::new(None), action: AtomicU32::new(0), canvases: Mutex::default() })
    }

    fn register(&self, host: Host) -> Result<(), String> {
        let id = host
            .actions()
            .action("menu", "Open the radio menu")
            .description("Opens and closes the radio menu while a radio is playing: the game's songs and Spotify.")
            .default_key(KeyChord::key(VK_U))
            .default_pad(PadChord::new(keys::PAD_MENU_KEY))
            .on_trigger(on_menu_key, 0)
            .ok_or("the menu key could not be registered")?;
        self.action.store(id, Ordering::Release);
        let thread = std::thread::Builder::new()
            .name("radio-menu".into())
            .spawn(|| {
                if catch_unwind(overlay::run).is_err() {
                    overlay::clear();
                    log("error: the drawing code panicked; no menu until the next start");
                }
            })
            .map_err(|e| e.to_string())?;
        *self.drawing.lock().unwrap() = Some(thread);
        log(&format!("radio menu 16.1 loaded; {}", radio::check_game()));
        Ok(())
    }

    fn tick(&self, _frame: u32, _dt: f64, player_ready: bool) {
        if DEAD.load(Ordering::Relaxed) {
            return;
        }
        if !player_ready {
            radio::idle();
            return;
        }
        if let Some((key, _)) = host().and_then(|h| h.actions_ext().get_binding(self.action.load(Ordering::Acquire))) {
            keys::TOGGLE.store(if key.modifiers == 0 { key.vk } else { 0 }, Ordering::Relaxed);
        }
        if catch_unwind(AssertUnwindSafe(radio::tick)).is_err() {
            DEAD.store(true, Ordering::SeqCst);
            keys::set(0);
            radio::stop();
            overlay::hide();
            log("error: the radio code panicked; switched off until the next game start");
        }
    }

    fn overlay(&self, surface: &Overlay) {
        if let Ok(mut c) = self.canvases.try_lock() {
            overlay::show(surface, &mut c);
        }
    }

    fn on_key(&self, vk: u8, down: bool, repeats: u16, modifiers: u8) -> bool {
        keys::mode_now() == 0 && phone::on_key(vk, down, repeats, modifiers) || keys::on_key(vk, down, repeats)
    }

    fn on_mouse(&self, _buttons: u8, _dx: i32, _dy: i32, wheel: i32) -> bool {
        keys::on_mouse(wheel)
    }

    fn on_gamepad(&self, slot: u32, connected: bool, pad: &mut Pad) -> u32 {
        let buttons = if connected { pad.buttons } else { 0 };
        let menu = keys::on_pad(slot as usize, buttons);
        if menu == keys::PAD_ALL { menu } else { menu | phone::on_pad(slot as usize, buttons) }
    }

    fn shutdown(&self) {
        radio::stop();
        STOP.store(true, Ordering::Release);
        // Spotifast has paused after this one, and gets its own output back in the next
        radio::join_spotify();
        phone::join();
        sound::join();
        if let Some(t) = self.drawing.lock().ok().and_then(|mut t| t.take()) {
            let _ = t.join();
        }
    }
}

unsafe extern "C" fn on_menu_key(_user: usize, _id: ActionId) {
    let _ = catch_unwind(|| {
        let vk = keys::TOGGLE.load(Ordering::Relaxed);
        let from_keyboard = vk != 0 && host().is_some_and(|h| h.input().is_key_down(vk));
        if from_keyboard && phone::menu_key(vk) {
            return;
        }
        keys::menu_key(from_keyboard);
    });
}

declare_mod!(Radio);
