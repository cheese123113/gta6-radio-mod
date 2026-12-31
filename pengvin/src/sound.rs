// SPDX-License-Identifier: GPL-3.0-or-later
// Spotifast's sound, played by the game. While Spotify is the radio's station, the app's PipeWire stream is
// led into a silent output of our own, and what arrives there goes through the car's speakers: the game's
// volume sliders, muffled and from the car's direction outside it, lower under talk, gone in the pause menu.
// Afterwards the stream goes back to where it was; a note on disk does that even after a crash.
//
// sound/ does the work (from PengVIn's Spotify Radio by Dot). This file gives it the game's state and a
// thread, and touches nothing of the game but the guarded read behind `Speaker::silent`.

use crate::spotify::lock;
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

/// `sr_state` in sound/spotify_radio.h.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct State {
    pub size: u32,
    pub abi: u32,
    pub flags: u32,
    pub reserved: u32,
    pub timestamp_ns: u64,
    pub source: Vec3,
    pub listener: Vec3,
    pub camera: Vec3,
    pub camera_right: Vec3,
    pub receiver_volume: f32,
    pub radio_volume: f32,
}

pub const VALID: u32 = 1;
pub const SELECTED: u32 = 2;
pub const POWERED: u32 = 4;
pub const PAUSED: u32 = 8;
pub const INTERIOR: u32 = 16;
pub const HEADPHONES: u32 = 32;
pub const DIALOGUE: u32 = 128;
pub const CINEMATIC: u32 = 256;
pub const FOCUSED: u32 = 512;
pub const WHEEL: u32 = 1024;

/// The station is chosen and its radio is on.
pub fn radio_on(flags: u32) -> bool {
    flags & (VALID | SELECTED | POWERED) == VALID | SELECTED | POWERED
}

impl State {
    pub fn new() -> Self {
        let zero = Vec3 { x: 0.0, y: 0.0, z: 0.0 };
        Self { size: size_of::<Self>() as u32, abi: 2, flags: 0, reserved: 0, timestamp_ns: now(), source: zero, listener: zero, camera: zero, camera_right: zero, receiver_volume: 1.0, radio_volume: 1.0 }
    }

    /// Nothing the sound could trip over.
    fn sound(&self) -> bool {
        let fine = |v: Vec3| v.x.is_finite() && v.y.is_finite() && v.z.is_finite();
        let part = |v: f32| (0.0..=1.0).contains(&v);
        fine(self.source) && fine(self.listener) && fine(self.camera) && fine(self.camera_right) && part(self.receiver_volume) && part(self.radio_volume)
    }
}

#[repr(C)]
struct Output {
    context: *mut c_void,
    write: unsafe extern "C" fn(*mut c_void, *const f32, usize) -> usize,
    flush: unsafe extern "C" fn(*mut c_void),
    silent: unsafe extern "C" fn(*mut c_void) -> i32,
}

#[repr(C)]
#[derive(Default, Clone, Copy, Debug)]
pub struct Stats {
    pub captured: u64,
    pub rendered: u64,
    pub overruns: u64,
    pub ready: u32,
    pub waiting: u32,
}

unsafe extern "C" {
    fn radio_now() -> u64;
    fn tap_new(folder: *const c_char, app: *const c_char, output: *const Output, text: *mut c_char, size: u32) -> *mut c_void;
    fn tap_round(tap: *mut c_void, state: *const State, player: f32, stats: *mut Stats, text: *mut c_char, size: u32) -> i32;
    fn tap_free(tap: *mut c_void);
}

/// The clock of `State::timestamp_ns`.
pub fn now() -> u64 {
    // SAFETY: reads the clock.
    unsafe { radio_now() }
}

/// Where captured sound goes: 48 kHz stereo. Called from the capture's own thread.
pub trait Speaker: Send + Sync {
    fn write(&self, samples: &[f32]) -> usize;
    fn flush(&self);
    /// No sound now.
    fn silent(&self) -> bool;
}

pub struct Tap {
    raw: *mut c_void,
    // the C++ side holds a pointer to the box until it is freed
    speaker: Box<Box<dyn Speaker>>,
    pub stats: Stats,
    pub status: String,
}

fn words(text: &[c_char]) -> String {
    // SAFETY: made zeroed, and the C++ side always ends what it writes.
    unsafe { CStr::from_ptr(text.as_ptr()) }.to_string_lossy().into_owned()
}

impl Tap {
    /// `app`: the player's name in the mixer, in lower case. `folder`: for the note that undoes a crash.
    pub fn new(folder: &Path, app: &str, speaker: Box<dyn Speaker>) -> Result<Tap, String> {
        use std::os::unix::ffi::OsStrExt;
        let folder = CString::new(folder.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let app = CString::new(app).map_err(|e| e.to_string())?;
        let speaker = Box::new(speaker);
        let out = Output { context: (&raw const *speaker).cast_mut().cast(), write, flush, silent };
        let mut text = [0; 256];
        // SAFETY: the strings live through the call, the speaker until `drop` has freed the capture.
        let raw = unsafe { tap_new(folder.as_ptr(), app.as_ptr(), &out, text.as_mut_ptr(), 256) };
        if raw.is_null() { Err(words(&text)) } else { Ok(Tap { raw, speaker, stats: Stats::default(), status: String::new() }) }
    }

    /// Every 20 ms. `player`: how much the app turns its own sound down (1: not at all). False: it failed.
    pub fn round(&mut self, state: &State, player: f32) -> bool {
        let mut text = [0; 256];
        // SAFETY: `raw` is from `tap_new`; only this thread uses it.
        let ok = unsafe { tap_round(self.raw, state, player, &mut self.stats, text.as_mut_ptr(), 256) } != 0;
        self.status = words(&text);
        ok
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        // SAFETY: freed once; afterwards nothing calls the speaker.
        unsafe { tap_free(self.raw) };
        self.speaker.flush();
    }
}

unsafe fn speaker<'a>(context: *mut c_void) -> &'a dyn Speaker {
    // SAFETY: `Tap::new` passes its box, which outlives the capture.
    unsafe { &**context.cast::<Box<dyn Speaker>>() }
}

unsafe extern "C" fn write(context: *mut c_void, data: *const f32, len: usize) -> usize {
    if data.is_null() || len > 16384 {
        return 0;
    }
    // SAFETY: the C++ side passes its own buffer of `len` samples.
    unsafe { speaker(context).write(std::slice::from_raw_parts(data, len)) }
}

unsafe extern "C" fn flush(context: *mut c_void) {
    unsafe { speaker(context) }.flush();
}

unsafe extern "C" fn silent(context: *mut c_void) -> i32 {
    unsafe { speaker(context) }.silent().into()
}

// ---- in the game ----

/// The radio is off or on another station: silent at once, before the next round.
pub static QUIET: AtomicBool = AtomicBool::new(true);
/// Spotify's sound belongs to the game now.
pub static WANT: AtomicBool = AtomicBool::new(false);
/// How much Spotifast turns its own sound down, as f32 bits.
static PLAYER: AtomicU32 = AtomicU32::new(0x3f80_0000);
static LATEST: Mutex<Option<State>> = Mutex::new(None);
static THREAD: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
static STOP: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(u8)]
pub enum Route {
    /// not asked for
    Off,
    /// being led over
    Settling,
    /// Spotifast makes no sound there is to lead anywhere
    NoSound,
    Ready,
    /// it plays through its own output instead
    Failed,
}
static ROUTE: AtomicU8 = AtomicU8::new(0);

pub fn route() -> Route {
    [Route::Off, Route::Settling, Route::NoSound, Route::Ready, Route::Failed][ROUTE.load(Ordering::Acquire).min(4) as usize]
}

/// The game side, each frame.
pub fn publish(state: Option<&State>) {
    let state = state.filter(|s| s.sound());
    let on = state.is_some_and(|s| radio_on(s.flags) && s.flags & PAUSED == 0 && s.radio_volume > 0.0);
    QUIET.store(!on, Ordering::Release);
    *lock(&LATEST) = state.copied();
}

/// Spotifast's volume, 0 to 100. Its own curve is the cube.
pub fn player_volume(percent: u8) {
    let v = f32::from(percent.min(100)) / 100.0;
    PLAYER.store((v * v * v).to_bits(), Ordering::Relaxed);
}

/// PengVIn's sound output, next to the game's.
struct GameSpeaker {
    audio: pengvin_mod::audio::Audio,
    stream: u32,
    one: Mutex<()>,
}

impl GameSpeaker {
    fn open() -> Option<GameSpeaker> {
        let audio = crate::host()?.audio();
        Some(GameSpeaker { stream: audio.stream_open(48000, 2, 1.0)?, audio, one: Mutex::new(()) })
    }
}

impl Drop for GameSpeaker {
    fn drop(&mut self) {
        self.audio.stream_close(self.stream);
    }
}

impl Speaker for GameSpeaker {
    fn write(&self, samples: &[f32]) -> usize {
        let _one = lock(&self.one);
        // never more than 20 ms behind
        if self.audio.stream_queued(self.stream) > 1920 {
            self.audio.stream_flush(self.stream);
        }
        self.audio.stream_write(self.stream, samples)
    }
    fn flush(&self) {
        let _one = lock(&self.one);
        self.audio.stream_flush(self.stream);
    }
    fn silent(&self) -> bool {
        // read here as well as in the frame: in the pause menu no frames come
        QUIET.load(Ordering::Acquire) || crate::station::Game.paused() != Some(false)
    }
}

/// A note of a changed route was left behind: the game crashed.
fn left_behind(folder: &Path) -> bool {
    std::fs::read_to_string(folder.join("routes")).is_ok_and(|t| t.lines().count() > 1)
}

fn run(folder: &Path) {
    static OPENED: OnceLock<()> = OnceLock::new();
    let mut tap: Option<Tap> = None;
    let mut retry = Instant::now();
    let mut said = String::new();
    let mut heal = left_behind(folder);
    let mut before = Stats::default();
    let mut told = Instant::now();
    while !STOP.load(Ordering::Acquire) {
        if !WANT.load(Ordering::Acquire) && !heal {
            if tap.take().is_some() {
                crate::log("sound: Spotifast has its own output again");
                said.clear();
            }
            ROUTE.store(Route::Off as u8, Ordering::Release);
            std::thread::sleep(Duration::from_millis(40));
            continue;
        }
        if tap.is_none() && Instant::now() >= retry {
            let made = GameSpeaker::open().ok_or_else(|| "PengVIn gave no sound output".to_owned()).and_then(|s| Tap::new(folder, "spotifast", Box::new(s)));
            match made {
                Ok(t) => {
                    tap = Some(t);
                    ROUTE.store(Route::Settling as u8, Ordering::Release);
                    (before, told) = (Stats::default(), Instant::now());
                    if OPENED.set(()).is_ok() {
                        crate::log("sound: connected to PipeWire");
                    }
                }
                Err(e) => {
                    if e != said {
                        crate::log(&format!("error: sound: {e}"));
                        said = e;
                    }
                    ROUTE.store(Route::Failed as u8, Ordering::Release);
                    retry = Instant::now() + Duration::from_secs(2);
                }
            }
        }
        if let Some(t) = &mut tap {
            let state = lock(&LATEST).unwrap_or_else(State::new);
            let ok = t.round(&state, f32::from_bits(PLAYER.load(Ordering::Relaxed)));
            if t.status != said {
                crate::log(&format!("sound: {}", t.status));
                said.clone_from(&t.status);
            }
            let r = match () {
                () if !ok => Route::Failed,
                () if t.stats.ready != 0 => Route::Ready,
                () if t.stats.waiting != 0 => Route::NoSound,
                () => Route::Settling,
            };
            ROUTE.store(r as u8, Ordering::Release);
            if told.elapsed() > Duration::from_secs(60) {
                let s = t.stats;
                crate::log(&format!("sound: {:.0} s came in, {:.0} s went out in the last minute, {} samples dropped", (s.captured - before.captured) as f32 / 48000.0, (s.rendered - before.rendered) as f32 / 48000.0, s.overruns - before.overruns));
                (before, told) = (s, Instant::now());
            }
            if !ok {
                tap = None;
                retry = Instant::now() + Duration::from_secs(2);
            }
        }
        if heal {
            // making the capture and one round has put the old route back
            heal = false;
            crate::log("sound: Spotifast's output was put right after a crash");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(tap);
    ROUTE.store(Route::Off as u8, Ordering::Release);
}

pub fn start() {
    let Some(folder) = crate::beside("sound") else { return };
    let work = move || {
        let folder: PathBuf = folder;
        if std::panic::catch_unwind(|| run(&folder)).is_err() {
            ROUTE.store(Route::Failed as u8, Ordering::Release);
            crate::log("error: the sound code panicked; Spotify plays through its own output until the next start");
        }
    };
    match std::thread::Builder::new().name("radio-sound".into()).spawn(work) {
        Ok(t) => *lock(&THREAD) = Some(t),
        Err(e) => crate::log(&format!("error: sound: {e}")),
    }
}

pub fn join() {
    STOP.store(true, Ordering::Release);
    if let Some(t) = lock(&THREAD).take() {
        let _ = t.join();
    }
}
