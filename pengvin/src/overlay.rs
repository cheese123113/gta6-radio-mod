// The menu and the now-playing pop-up on screen. The game side (radio.rs) fills VIEW; a thread moves the
// animated parts and draws with ui.rs; PengVIn's overlay shows the finished pictures (../../src/window.rs on Windows).

use crate::paint::{Painter, straight};
use crate::ui::{self, Anim, Leaving, View};
use crate::Overlay;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub static VIEW: Mutex<Option<View>> = Mutex::new(None);

/// Nothing on screen any more (the menu code stopped).
pub fn hide() {
    if let Ok(mut v) = VIEW.lock() {
        *v = None;
    }
}

/// Moves `x` towards `to`; `speed` is how much of the way per second (about 3/speed s to arrive).
fn glide(x: &mut f32, to: f32, speed: f32, dt: f32) {
    *x += (to - *x) * (1.0 - (-speed * dt).exp());
    if (to - *x).abs() < 0.002 {
        *x = to;
    }
}

fn towards(x: f32, to: f32, step: f32) -> f32 {
    if x < to { (x + step).min(to) } else { (x - step).max(to) }
}

fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// The moving parts, one step at a time.
pub struct Motion {
    pub a: Anim,
    /// 0 closed .. 1 open
    pub open: f32,
    slide: f32,
    page: u64,
    last: Option<View>,
    notice: u64,
    notice_left: f32,
}

impl Default for Motion {
    fn default() -> Self {
        Motion { a: Anim::default(), open: 0.0, slide: 1.0, page: 0, last: None, notice: 0, notice_left: 0.0 }
    }
}

impl Motion {
    /// Returns true while something other than the equaliser is moving.
    pub fn step(&mut self, v: &View, dt: f32) -> bool {
        let a = &mut self.a;
        a.time += dt;
        let fresh = self.open <= 0.0;
        self.open = towards(self.open, f32::from(u8::from(v.open)), dt / if v.open { 0.24 } else { 0.16 });
        let (mark, scroll) = (v.selected as f32, ui::scroll_for(v.selected, v.rows.len()));
        let colour = ui::split(v.now.as_ref().map_or(v.accent, |n| n.accent));
        if fresh {
            // just opened: everything in place at once
            (a.mark, a.scroll, a.needle, a.accent) = (mark, scroll, v.dial_at as f32, colour);
            (a.letters, a.typing) = (0.0, 0.0);
            (self.slide, a.leaving, self.page) = (1.0, None, v.page);
            (self.notice_left, a.notice) = (0.0, 0.0);
            self.notice = v.notice.as_ref().map_or(self.notice, |n| n.0);
        } else if v.page != self.page {
            self.page = v.page;
            a.leaving = self.last.as_ref().map(|l| Leaving { title: l.title.clone(), sub: l.sub.clone(), rows: l.rows.clone(), playing: l.playing, scroll: a.scroll, mark: a.mark, accent: l.accent });
            a.forward = v.forward;
            (self.slide, a.mark, a.scroll) = (0.0, mark, scroll);
        }
        if self.slide < 1.0 {
            self.slide = (self.slide + dt / 0.26).min(1.0);
            if self.slide >= 1.0 {
                a.leaving = None;
            }
        }
        a.slide = ease(self.slide);
        // a jump from one end of a long list to the other starts close by
        let far = 11.0;
        if (mark - a.mark).abs() > far {
            a.mark = mark - far * (mark - a.mark).signum();
            a.scroll = a.scroll.clamp(scroll - far, scroll + far);
        }
        glide(&mut a.mark, mark, 24.0, dt);
        glide(&mut a.scroll, scroll, 18.0, dt);
        glide(&mut a.needle, v.dial_at as f32, 13.0, dt);
        let (shown, typing) = v.letter.map_or((0.0, 0.0), |l| (1.0, f32::from(u8::from(l.1))));
        let mut turn = 0.0;
        if let Some((at, _)) = v.letter {
            let n = ui::LETTERS.len() as f32;
            if a.letters == 0.0 {
                a.letter = at as f32;
            }
            // the short way round
            turn = (at as f32 - a.letter + n / 2.0).rem_euclid(n) - n / 2.0;
            let to = a.letter + turn;
            glide(&mut a.letter, to, 22.0, dt);
            turn = to - a.letter;
            a.letter = a.letter.rem_euclid(n);
        }
        a.letters = towards(a.letters, shown, dt / 0.18);
        glide(&mut a.typing, typing, 16.0, dt);
        for k in 0..3 {
            glide(&mut a.accent[k], colour[k], 6.0, dt);
        }
        if let Some((id, text)) = &v.notice
            && *id != self.notice
        {
            self.notice = *id;
            self.notice_left = 2.6;
            a.notice_text = text.clone();
        }
        self.notice_left = (self.notice_left - dt).max(0.0);
        a.notice = towards(a.notice, f32::from(u8::from(self.notice_left > 0.0)), dt / 0.16);
        let still = self.slide >= 1.0
            && self.open == f32::from(u8::from(v.open))
            && a.mark == mark
            && a.scroll == scroll
            && a.needle == v.dial_at as f32
            && (a.letters, a.typing, turn) == (shown, typing, 0.0)
            && (a.notice == 0.0 || a.notice == 1.0)
            && (0..3).all(|k| (a.accent[k] - colour[k]).abs() < 0.004);
        self.last = Some(v.clone());
        !still
    }
}

const POP_TIME: f32 = 4.6;

/// A finished picture and where it goes, in output pixels.
#[derive(Clone)]
struct Frame {
    id: u64,
    size: (i32, i32),
    rgba: Arc<Vec<u8>>,
    at: (f32, f32),
    alpha: f32,
}

/// The menu and the pop-up.
static FRAMES: Mutex<[Option<Frame>; 2]> = Mutex::new([None, None]);
/// Width and height of the game's picture, once PengVIn has drawn one.
static OUTPUT: Mutex<(f32, f32)> = Mutex::new((0.0, 0.0));

pub fn clear() {
    *FRAMES.lock().unwrap_or_else(|e| e.into_inner()) = [None, None];
}

fn give(slot: usize, frame: Option<Frame>) {
    FRAMES.lock().unwrap_or_else(|e| e.into_inner())[slot] = frame;
}

#[derive(Default)]
pub struct Canvases([Option<(u32, (i32, i32), u64)>; 2]);

/// On PengVIn's drawing thread: hands over new pictures and shows them.
pub fn show(o: &Overlay, canvases: &mut Canvases) {
    *OUTPUT.lock().unwrap_or_else(|e| e.into_inner()) = (o.width, o.height);
    let frames = FRAMES.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for (frame, slot) in frames.into_iter().zip(&mut canvases.0) {
        let Some(f) = frame else { continue };
        if slot.is_some_and(|s| s.1 != f.size)
            && let Some((id, ..)) = slot.take()
        {
            o.canvas_destroy(id);
        }
        if slot.is_none() {
            *slot = o.canvas_create(f.size.0 as u32, f.size.1 as u32).map(|id| (id, f.size, 0));
        }
        let Some((id, _, shown)) = slot else { continue };
        if *shown != f.id && o.canvas_update(*id, &f.rgba, f.size.0 as u32 * 4) {
            *shown = f.id;
        }
        if *shown != 0 {
            o.canvas_draw(*id, f.at.0.round(), f.at.1.round(), f.size.0 as f32, f.size.1 as f32, [1.0, 1.0, 1.0, f.alpha]);
        }
    }
}

/// Runs on its own thread for the life of the game.
pub fn run() {
    let Some(paint) = Painter::new() else { return crate::log("error: the menu's fonts could not be read") };
    let mut motion = Motion::default();
    // the last view while open, still shown while the menu slides out
    let mut open_view = View::default();
    let mut before = Instant::now();
    let mut popup: Option<(ui::Now, f32)> = None;
    let mut popup_id = 0;
    let mut pixels = Vec::new();
    let mut count = 0;
    let mut slowest = Duration::ZERO;
    let mut told = false;
    while !crate::STOP.load(Ordering::Acquire) {
        let now = Instant::now();
        let dt = (now - before).as_secs_f32().min(0.1);
        before = now;
        let mut v = VIEW.lock().ok().and_then(|g| g.clone()).unwrap_or_default();
        // not over the pause menu
        v.open &= crate::keys::mode_now() != 0;
        crate::keep_keys(v.open);
        if let Some((id, song)) = &v.popup
            && *id != popup_id
        {
            popup_id = *id;
            popup = Some((song.clone(), 0.0));
        }
        if v.open {
            popup = None;
            open_view = v.clone();
        } else {
            open_view.open = false;
        }
        let (gw, gh) = *OUTPUT.lock().unwrap_or_else(|e| e.into_inner());
        if gh < 100.0 || !(v.open || motion.open > 0.0 || popup.is_some()) {
            clear();
            std::thread::sleep(Duration::from_millis(25));
            continue;
        }
        // whole menu always fits: 1080 lines = 1
        let s = (gh / 1080.0 * v.size).min(gh * 0.96 / ui::H).clamp(0.5, 3.0);
        let place = |w: i32, away: f32| -> f32 {
            let margin = gw * 0.035 - ui::EDGE * s;
            if v.right_side { gw - w as f32 - margin + away } else { margin - away }
        };
        let mut picture = |size: (i32, i32), at: (f32, f32), alpha: f32, draw: &mut dyn FnMut(&mut [u8])| {
            pixels.resize((size.0 * size.1 * 4) as usize, 0);
            draw(&mut pixels);
            count += 1;
            Some(Frame { id: count, size, rgba: Arc::new(straight(&pixels)), at, alpha })
        };
        let mut moving = false;
        if v.open || motion.open > 0.0 {
            moving |= motion.step(&open_view, dt);
        }
        if motion.open > 0.0 {
            let size = ui::menu_size(s);
            let t = ease(motion.open);
            let at = (place(size.0, (1.0 - t) * 36.0 * s), (gh - size.1 as f32) / 2.0);
            give(0, picture(size, at, t, &mut |p| ui::draw_menu(&paint, p, s, &open_view, &motion.a)));
        } else {
            give(0, None);
        }
        if let Some((song, t)) = &mut popup {
            *t += dt;
            let k = ease(*t / 0.35).min(ease((POP_TIME - *t) / 0.3));
            moving |= k < 1.0;
            let size = ui::popup_size(s);
            let at = (place(size.0, (1.0 - k) * 50.0 * s), gh * 0.16);
            give(1, picture(size, at, k, &mut |p| ui::draw_popup(&paint, p, s, song, *t)));
            if *t >= POP_TIME {
                popup = None;
            }
        }
        if popup.is_none() {
            give(1, None);
        }
        let took = now.elapsed();
        slowest = slowest.max(took);
        if !told && motion.open >= 1.0 && !moving {
            told = true;
            crate::log(&format!("menu drawn at {:.0} % size for a {gw:.0}x{gh:.0} picture, slowest {:.1} ms", s * 100.0, slowest.as_secs_f32() * 1000.0));
        }
        let frame = Duration::from_millis(if moving { 12 } else { 33 });
        std::thread::sleep(frame.saturating_sub(took).max(Duration::from_millis(2)));
    }
    crate::keep_keys(false);
    clear();
}
