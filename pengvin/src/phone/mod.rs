// The Spotify app on the in-game phone. It shows what Spotifast has and plays it as the radio does: in the
// headphones or on the vehicle's radio (link.rs). PengVIn puts the app on the home screen, gives it the
// presses and shows its pictures; those are drawn on a thread of their own, only while the app is open.

pub mod draw;
pub mod link;
pub mod model;
#[cfg(test)]
mod tests;

use crate::covers::Covers;
use crate::spotify::lock;
use draw::{Anim, Artist};
use model::{Model, Want};
use pengvin_mod::input::{MOD_ALT, MOD_CTRL, MOD_SHIFT, PAD_LEFT_SHOULDER, PAD_RIGHT_SHOULDER, VK_BACK};
use pengvin_mod::phone::{App, Listing};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

static MODEL: Mutex<Option<Model>> = Mutex::new(None);
static WAKE: Condvar = Condvar::new();
/// The app has the phone's screen.
static OPEN: AtomicBool = AtomicBool::new(false);
static ID: AtomicU32 = AtomicU32::new(0);

fn with<T>(f: impl FnOnce(&mut Model) -> T) -> T {
    let mut g = lock(&MODEL);
    f(g.get_or_insert_with(Model::default))
}

pub fn is_open() -> bool {
    OPEN.load(Ordering::Acquire)
}

/// The keyboard's letters belong to the app's search.
pub fn typing() -> bool {
    is_open() && with(|m| m.typing())
}

struct Spotify;

impl App for Spotify {
    fn opened(&self) {
        with(|m| {
            m.opened();
            OPEN.store(true, Ordering::Release);
        });
        crate::log("phone: Spotify opened");
        WAKE.notify_all();
    }
    fn press(&self, press: u32, again: bool) -> bool {
        with(|m| m.press(press, again))
    }
    fn wheel(&self, notches: i32) {
        with(|m| m.wheel(notches));
    }
    fn closed(&self, why: u32) {
        OPEN.store(false, Ordering::Release);
        crate::log(&format!("phone: Spotify closed ({why})"));
    }
}

/// Puts the app on the phone; only while the mod loads.
pub fn add() {
    let Some(h) = crate::host() else { return };
    let id = draw::logo().and_then(|l| {
        let icon = tile(&l)?;
        h.phone().add(&Listing { key: "spotify", name: "Spotify", icon: Some((icon.width(), icon.height(), &crate::paint::straight(icon.data()))), ..Listing::default() }, Arc::new(Spotify))
    });
    ID.store(id.unwrap_or(0), Ordering::Release);
    crate::log(if id.is_some() { "phone: Spotify is on the phone" } else { "error: the phone takes no apps here" });
}

/// The app's icon: the logo's green disc from edge to edge, with black behind its waves. The phone shows it as it is.
pub fn tile(logo: &tiny_skia::Pixmap) -> Option<tiny_skia::Pixmap> {
    use tiny_skia::{Color, FillRule, FilterQuality, Paint, PathBuilder, Pixmap, PixmapPaint, Shader, Transform};
    const SIDE: u32 = 256;
    let mut out = Pixmap::new(SIDE, SIDE)?;
    // the disc in the picture, which has an empty edge
    let w = logo.width();
    let seen = |k: u32| logo.pixel(k, logo.height() / 2).is_some_and(|p| p.alpha() > 127);
    let (from, to) = ((0..w).find(|k| seen(*k))?, (0..w).rev().find(|k| seen(*k))? + 1);
    let k = SIDE as f32 / (to - from) as f32;
    let half = SIDE as f32 / 2.0;
    let black = Paint { shader: Shader::SolidColor(Color::from_rgba8(18, 18, 18, 255)), anti_alias: true, ..Paint::default() };
    out.fill_path(&PathBuilder::from_circle(half, half, half - 3.0)?, &black, FillRule::Winding, Transform::identity(), None);
    let place = Transform::from_row(k, 0.0, 0.0, k, half - k * (from + to) as f32 / 2.0, half - k * logo.height() as f32 / 2.0);
    out.draw_pixmap(0, 0, logo.as_ref(), &PixmapPaint { quality: FilterQuality::Bicubic, ..PixmapPaint::default() }, place, None);
    Some(out)
}

/// What the player asked for since the last frame.
pub fn wants() -> Vec<Want> {
    with(|m| std::mem::take(&mut m.wants))
}

pub fn tell(f: impl FnOnce(&mut Model)) {
    with(f);
}

// ---- keys and pad, before PengVIn's phone sees them ----

fn text_of(vk: u8, modifiers: u8) -> Option<String> {
    let k = &crate::host()?.raw().keyboard;
    let mut out = [0u8; 16];
    // SAFETY: the host writes at most the length given.
    let n = unsafe { (k.key_text)(k.ctx, vk, modifiers, out.as_mut_ptr(), out.len()) };
    let text = std::str::from_utf8(out.get(..n)?).ok()?;
    text.chars().next().is_some_and(|c| !c.is_control()).then(|| text.to_owned())
}

/// True: the key was a letter of the search.
pub fn on_key(vk: u8, down: bool, repeats: u16, modifiers: u8) -> bool {
    if !down || !is_open() {
        return false;
    }
    with(|m| {
        m.pad = false;
        if !m.typing() || modifiers & (MOD_CTRL | MOD_ALT) == MOD_CTRL || modifiers & (MOD_CTRL | MOD_ALT) == MOD_ALT {
            return false;
        }
        if vk == VK_BACK {
            // held, it empties the field, and goes back only with a new press
            return m.delete() || repeats > 0;
        }
        // Enter, Esc, Tab and the arrows are the phone's
        if vk < 0x20 || matches!(vk, 0x21..=0x2f) || modifiers & MOD_SHIFT != 0 && vk == 0x20 {
            return false;
        }
        let Some(text) = text_of(vk, modifiers) else { return false };
        if repeats == 0 {
            m.type_text(&text);
        }
        true
    })
}

/// The radio menu's key, which is a letter while a search is typed. False: it is not.
pub fn menu_key(vk: u8) -> bool {
    typing() && on_key(vk, true, 0, 0)
}

/// What each pad holds.
static SHOULDERS: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];

/// The pad's shoulder buttons act when let go, so the radio menu's R1 and down does nothing here.
pub fn on_pad(slot: usize, buttons: u32) -> u32 {
    let Some(shoulders) = SHOULDERS.get(slot) else { return 0 };
    const BOTH: u32 = PAD_LEFT_SHOULDER | PAD_RIGHT_SHOULDER;
    let now = buttons & BOTH;
    if !is_open() {
        // one that was down as the app closed stays with it until it is let go
        let kept = shoulders.load(Ordering::Relaxed) & now;
        shoulders.store(kept, Ordering::Relaxed);
        return kept;
    }
    if buttons != 0 {
        tell(|m| m.pad = true);
    }
    let mut held = shoulders.load(Ordering::Relaxed);
    let let_go = held & !now;
    held = if buttons & !BOTH != 0 && let_go == 0 { 0 } else { now };
    shoulders.store(held, Ordering::Relaxed);
    if let_go != 0 && now == 0 {
        tell(|m| m.shoulder(let_go & PAD_RIGHT_SHOULDER != 0));
    }
    now
}

// ---- the picture ----

fn run(covers: &Mutex<Covers>) {
    let Some(mut artist) = Artist::new() else { return crate::log("error: the phone app's fonts or logo could not be read") };
    let mut slowest = Duration::ZERO;
    let mut told = false;
    while !crate::STOP.load(Ordering::Acquire) {
        if !is_open() {
            let g = lock(&MODEL);
            let _ = WAKE.wait_timeout(g, Duration::from_millis(250));
            continue;
        }
        let mut anim = Anim::default();
        let (mut before, mut drawn, mut seen) = (Instant::now(), Instant::now(), (u64::MAX, u64::MAX));
        while is_open() && !crate::STOP.load(Ordering::Acquire) {
            let now = Instant::now();
            let dt = (now - before).as_secs_f32().min(0.08);
            before = now;
            let m = with(|m| m.clone());
            let moving = anim.step(&m, draw::accent(&m, covers), dt);
            let look = (m.version, lock(covers).version);
            // the song's time, the small bars and the cursor
            let ticks = m.typing() || m.starting || m.track.as_ref().is_some_and(|t| t.playing);
            if moving || look != seen || ticks && now - drawn > Duration::from_millis(80) {
                (seen, drawn) = (look, now);
                artist.draw(&m, &anim, covers, now);
                if let Some(h) = crate::host() {
                    h.phone().paint(ID.load(Ordering::Acquire), &artist.screen);
                }
                slowest = slowest.max(now.elapsed());
            }
            // the phone looks for a new picture every 33 ms
            std::thread::sleep(Duration::from_millis(33).saturating_sub(now.elapsed()).max(Duration::from_millis(3)));
        }
        if !told {
            told = true;
            crate::log(&format!("phone: slowest picture {:.1} ms", slowest.as_secs_f32() * 1000.0));
        }
    }
}

static THREAD: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

pub fn start(covers: Arc<Mutex<Covers>>) {
    if ID.load(Ordering::Acquire) == 0 {
        return;
    }
    let work = move || {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&covers))).is_err() {
            crate::log("error: the phone app's drawing code panicked; no app until the next start");
            if let Some(h) = crate::host() {
                h.phone().close(ID.load(Ordering::Acquire));
                h.phone().mark(ID.load(Ordering::Acquire), pengvin_mod::phone::PhoneApp::LOCKED);
            }
        }
    };
    match std::thread::Builder::new().name("radio-phone".into()).spawn(work) {
        Ok(t) => *lock(&THREAD) = Some(t),
        Err(e) => crate::log(&format!("error: the phone app: {e}")),
    }
}

pub fn join() {
    WAKE.notify_all();
    if let Some(t) = lock(&THREAD).take() {
        let _ = t.join();
    }
}
