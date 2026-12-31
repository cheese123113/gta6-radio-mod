// Draws the radio menu and the now-playing pop-up into a picture. `View` is what to show, `Anim` is where the
// moving parts are. Nothing here knows about the game, so the tests can draw the menu to a picture file.

use crate::paint::{Art, Canvas, Face, Painter, Side, on_canvas};
use std::sync::Arc;

/// What the pad can type.
pub const LETTERS: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz0123456789";

/// Sizes below are for a game window 1080 pixels high; everything is multiplied by the scale.
pub const W: f32 = 460.0;
pub const H: f32 = 690.0;
pub const POP_W: f32 = 400.0;
pub const POP_H: f32 = 88.0;
/// Empty edge around the panel in the picture, for the shadow.
pub const EDGE: f32 = 18.0;

const PAD: f32 = 20.0;
const CARD_H: f32 = 132.0;
const DIAL_H: f32 = 44.0;
const HEAD_H: f32 = 46.0;
const FOOT_H: f32 = 36.0;
pub const ROW_H: f32 = 48.0;
const LIST_Y: f32 = CARD_H + DIAL_H + HEAD_H;
const LIST_H: f32 = H - LIST_Y - FOOT_H;

pub type Rgb = u32;

#[derive(Clone, PartialEq)]
pub enum Lead {
    /// a coloured tile with a station's initials
    Tile(Arc<str>),
    Heart,
    Queue,
    Clock,
    Gear,
    Note,
    Play,
    Pause,
    Next,
    Back,
    Shuffle,
    Repeat,
    Volume,
    /// an album cover
    Cover(Art),
    None,
}

#[derive(Clone, PartialEq)]
pub struct Row {
    pub lead: Lead,
    pub title: Arc<str>,
    pub sub: Arc<str>,
    pub right: Arc<str>,
    pub accent: Rgb,
    pub fav: bool,
}

#[derive(Clone, PartialEq)]
pub struct Now {
    pub title: Arc<str>,
    pub artist: Arc<str>,
    pub station: Arc<str>,
    pub initials: Arc<str>,
    pub accent: Rgb,
    pub pos: f32,
    pub len: f32,
    pub fav: bool,
    pub art: Option<Art>,
    pub paused: bool,
}

#[derive(Clone)]
pub struct View {
    pub open: bool,
    /// changes when another page is shown; `forward` is the way it slides
    pub page: u64,
    pub forward: bool,
    pub title: Arc<str>,
    pub sub: Arc<str>,
    pub accent: Rgb,
    pub rows: Arc<Vec<Row>>,
    pub selected: usize,
    pub playing: Option<usize>,
    pub empty: &'static str,
    /// the text typed in the search, while searching
    pub search: Option<Arc<str>>,
    /// while searching with the pad: its letter, and whether the D-pad moves there
    pub letter: Option<(usize, bool)>,
    pub now: Option<Now>,
    /// what to call it when no known song is on
    pub no_song: &'static str,
    /// one colour per station on the tuner dial, where the needle goes, and the station playing
    pub dial: Arc<Vec<Rgb>>,
    pub dial_at: usize,
    pub dial_playing: Option<usize>,
    pub repeat: bool,
    pub shuffle: bool,
    pub queued: usize,
    pub notice: Option<(u64, Arc<str>)>,
    pub popup: Option<(u64, Now)>,
    pub keys: Arc<Vec<(&'static str, &'static str)>>,
    pub right_side: bool,
    pub size: f32,
}

impl Default for View {
    fn default() -> Self {
        View {
            open: false,
            page: 0,
            forward: true,
            title: "".into(),
            sub: "".into(),
            accent: 0xff5a8c,
            rows: Arc::new(Vec::new()),
            selected: 0,
            playing: None,
            empty: "",
            search: None,
            letter: None,
            now: None,
            no_song: "",
            dial: Arc::new(Vec::new()),
            dial_at: 0,
            dial_playing: None,
            repeat: false,
            shuffle: false,
            queued: 0,
            notice: None,
            popup: None,
            keys: Arc::new(Vec::new()),
            right_side: false,
            size: 1.0,
        }
    }
}

/// Old page on its way out.
#[derive(Clone)]
pub struct Leaving {
    pub title: Arc<str>,
    pub sub: Arc<str>,
    pub rows: Arc<Vec<Row>>,
    pub playing: Option<usize>,
    pub scroll: f32,
    pub mark: f32,
    pub accent: Rgb,
}

#[derive(Clone)]
pub struct Anim {
    /// seconds, for the equaliser
    pub time: f32,
    /// highlight and first visible row, in rows
    pub mark: f32,
    pub scroll: f32,
    pub needle: f32,
    /// the letters: which is in the middle, how much they replace the dial, how much they have the D-pad
    pub letter: f32,
    pub letters: f32,
    pub typing: f32,
    pub accent: [f32; 3],
    /// 0 = page just changed, 1 = settled
    pub slide: f32,
    pub forward: bool,
    pub leaving: Option<Leaving>,
    /// how much of the notice line shows (0..1)
    pub notice: f32,
    pub notice_text: Arc<str>,
}

impl Default for Anim {
    fn default() -> Self {
        Anim { time: 0.0, mark: 0.0, scroll: 0.0, needle: 0.0, letter: 0.0, letters: 0.0, typing: 0.0, accent: [1.0, 0.35, 0.55], slide: 1.0, forward: true, leaving: None, notice: 0.0, notice_text: "".into() }
    }
}

pub fn visible_rows() -> f32 {
    LIST_H / ROW_H
}

/// The first visible row that keeps the highlighted one near the middle.
pub fn scroll_for(selected: usize, rows: usize) -> f32 {
    let max = (rows as f32 - visible_rows()).max(0.0);
    (selected as f32 - (visible_rows() - 1.0) / 2.0).clamp(0.0, max)
}

pub fn split(c: Rgb) -> [f32; 3] {
    [(c >> 16 & 0xff) as f32 / 255.0, (c >> 8 & 0xff) as f32 / 255.0, (c & 0xff) as f32 / 255.0]
}

pub fn join(c: [f32; 3]) -> Rgb {
    let b = |x: f32| (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    b(c[0]) << 16 | b(c[1]) << 8 | b(c[2])
}

pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let (a, b) = (split(a), split(b));
    join([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t])
}

const INK: Rgb = 0x100d18;
const WHITE: Rgb = 0xffffff;
const TEXT: Rgb = 0xf1edf7;
const DIM: Rgb = 0xa79fb8;
const LINE: Rgb = 0x3a3348;

impl Canvas<'_> {
    /// The square tile with a station's initials.
    fn tile(&self, x: f32, y: f32, size: f32, initials: &str, accent: Rgb, a: f32) {
        let r = size * 0.24;
        self.fill_fade(self.round_path(x, y, size, size, r), (x, y), (x + size, y + size), mix(accent, WHITE, 0.10), a, mix(accent, INK, 0.52), a);
        let px = if initials.chars().count() > 2 { size * 0.34 } else { size * 0.43 };
        self.text(initials, x, y + size * 0.02, size, size, Face::Dial, px, Side::Middle, WHITE, a);
    }

    /// Small moving bars next to the playing song.
    pub fn bars(&self, x: f32, mid: f32, h: f32, time: f32, c: Rgb, a: f32) {
        for k in 0..4 {
            let t = time * (5.1 + k as f32 * 1.35) + k as f32 * 1.9;
            let v = 0.32 + 0.68 * (0.5 + 0.5 * t.sin()) * (0.65 + 0.35 * (time * 2.3 + k as f32).cos().abs());
            let bh = (h * v).max(2.5);
            self.rrect(x + k as f32 * 4.6, mid + h / 2.0 - bh, 3.0, bh, 1.5, c, a);
        }
    }

    fn lead_icon(&self, lead: &Lead, x: f32, y: f32, size: f32, accent: Rgb, a: f32) {
        if let Lead::Tile(t) = lead {
            return self.tile(x, y, size, t, accent, a);
        }
        if let Lead::Cover(art) = lead {
            return self.picture(&art.0.pixels, x, y, size, size * 0.18, a);
        }
        self.rrect(x, y, size, size, size * 0.24, accent, 0.18 * a);
        self.glyph(lead, x + size / 2.0, y + size / 2.0, size, accent, a);
    }

    /// An icon about 16 wide; the heart and the clock follow `size`.
    pub fn glyph(&self, lead: &Lead, cx: f32, cy: f32, size: f32, accent: Rgb, a: f32) {
        match lead {
            Lead::Heart => self.heart(cx, cy + 0.5, size * 0.5, accent, a, true),
            Lead::Queue => {
                for (k, w) in [15.0, 15.0, 9.0].into_iter().enumerate() {
                    self.rrect(cx - 7.5, cy - 7.0 + k as f32 * 5.8, w, 2.4, 1.2, accent, a);
                }
            }
            Lead::Clock => {
                let r = size * 0.24;
                self.outline(self.circle(cx, cy, r), accent, a, 2.0);
                self.line(cx, cy, cx, cy - r * 0.55, accent, a, 2.0);
                self.line(cx, cy, cx + r * 0.45, cy + r * 0.2, accent, a, 2.0);
            }
            Lead::Gear => {
                for (k, at) in [4.0, -4.0, 1.5].into_iter().enumerate() {
                    let ly = cy - 6.0 + k as f32 * 6.0;
                    self.line(cx - 7.5, ly, cx + 7.5, ly, accent, 0.55 * a, 2.0);
                    self.dot(cx + at, ly, 2.8, accent, a);
                }
            }
            Lead::Note => {
                self.dot(cx - 4.2, cy + 5.6, 3.3, accent, a);
                self.dot(cx + 5.0, cy + 3.6, 3.3, accent, a);
                self.line(cx - 1.9, cy + 5.2, cx - 1.9, cy - 6.0, accent, a, 2.0);
                self.line(cx + 7.3, cy + 3.2, cx + 7.3, cy - 8.0, accent, a, 2.0);
                self.line(cx - 1.9, cy - 6.0, cx + 7.3, cy - 8.0, accent, a, 3.0);
            }
            Lead::Play => self.fill(self.polygon(&[(cx - 4.5, cy - 7.0), (cx + 7.5, cy), (cx - 4.5, cy + 7.0)]), accent, a),
            Lead::Pause => {
                self.rrect(cx - 6.0, cy - 7.0, 4.2, 14.0, 1.4, accent, a);
                self.rrect(cx + 1.8, cy - 7.0, 4.2, 14.0, 1.4, accent, a);
            }
            Lead::Next | Lead::Back => {
                let d = if *lead == Lead::Next { 1.0 } else { -1.0 };
                self.fill(self.polygon(&[(cx - 6.5 * d, cy - 6.5), (cx + 4.0 * d, cy), (cx - 6.5 * d, cy + 6.5)]), accent, a);
                self.rrect(cx + 5.4 * d - 1.4, cy - 6.5, 2.8, 13.0, 1.2, accent, a);
            }
            Lead::Shuffle => {
                for d in [1.0, -1.0] {
                    self.line(cx - 8.0, cy - 4.5 * d, cx - 4.0, cy - 4.5 * d, accent, a, 2.0);
                    self.line(cx - 4.0, cy - 4.5 * d, cx + 3.0, cy + 4.5 * d, accent, a, 2.0);
                    self.line(cx + 3.0, cy + 4.5 * d, cx + 7.0, cy + 4.5 * d, accent, a, 2.0);
                    self.line(cx + 4.6, cy + 4.5 * d - 2.6, cx + 7.4, cy + 4.5 * d, accent, a, 2.0);
                    self.line(cx + 4.6, cy + 4.5 * d + 2.6, cx + 7.4, cy + 4.5 * d, accent, a, 2.0);
                }
            }
            Lead::Repeat => {
                for d in [1.0, -1.0] {
                    self.line(cx - 7.5 * d, cy + 1.0 * d, cx - 7.5 * d, cy - 4.5 * d, accent, a, 2.0);
                    self.line(cx - 7.5 * d, cy - 4.5 * d, cx + 6.5 * d, cy - 4.5 * d, accent, a, 2.0);
                    self.line(cx + 4.0 * d, cy - 7.2 * d, cx + 7.0 * d, cy - 4.5 * d, accent, a, 2.0);
                    self.line(cx + 4.0 * d, cy - 1.8 * d, cx + 7.0 * d, cy - 4.5 * d, accent, a, 2.0);
                }
            }
            Lead::Volume => {
                self.fill(self.polygon(&[(cx - 8.0, cy - 2.6), (cx - 4.6, cy - 2.6), (cx - 0.4, cy - 6.6), (cx - 0.4, cy + 6.6), (cx - 4.6, cy + 2.6), (cx - 8.0, cy + 2.6)]), accent, a);
                self.line(cx + 3.2, cy - 3.0, cx + 3.2, cy + 3.0, accent, a, 2.0);
                self.line(cx + 6.8, cy - 5.6, cx + 6.8, cy + 5.6, accent, a, 2.0);
            }
            _ => {}
        }
    }

    /// The cover, or the station's tile.
    fn face(&self, n: &Now, x: f32, y: f32, size: f32) {
        match &n.art {
            Some(art) => self.picture(&art.0.pixels, x, y, size, size * 0.15, 1.0),
            None => self.tile(x, y, size, &n.initials, n.accent, 1.0),
        }
    }

    /// The moving bars, or two still ones while paused.
    fn beat(&self, n: &Now, x: f32, mid: f32, h: f32, time: f32, c: Rgb, a: f32) {
        if n.paused {
            self.rrect(x + 4.0, mid - h / 2.0, 3.4, h, 1.4, c, a);
            self.rrect(x + 10.4, mid - h / 2.0, 3.4, h, 1.4, c, a);
        } else {
            self.bars(x, mid, h, time, c, a);
        }
    }
}

pub fn clock(s: f32) -> String {
    let s = s.max(0.0) as u32;
    format!("{}:{:02}", s / 60, s % 60)
}

pub fn menu_size(s: f32) -> (i32, i32) {
    (((W + 2.0 * EDGE) * s).ceil() as i32, ((H + 2.0 * EDGE) * s).ceil() as i32)
}

pub fn popup_size(s: f32) -> (i32, i32) {
    (((POP_W + 2.0 * EDGE) * s).ceil() as i32, ((POP_H + 2.0 * EDGE) * s).ceil() as i32)
}

fn backdrop(c: &Canvas, w: f32, h: f32, r: f32, accent: Rgb) {
    for k in 0..6 {
        let o = 14.0 - k as f32 * 2.4;
        c.rrect(-o, -o + 4.0, w + 2.0 * o, h + 2.0 * o, r + o, 0, 0.045);
    }
    c.rrect(0.0, 0.0, w, h, r, INK, 0.94);
    // the playing station's colour, washed in from the top
    c.fill_fade(c.round_path(0.0, 0.0, w, h, r), (0.0, 0.0), (0.0, h), accent, 0.24, accent, 0.0);
    c.outline(c.round_path(0.5, 0.5, w - 1.0, h - 1.0, r - 0.5), WHITE, 0.09, 1.0);
}

pub fn draw_menu(p: &Painter, pixels: &mut [u8], s: f32, v: &View, a: &Anim) {
    let (w, h) = menu_size(s);
    let accent = join(a.accent);
    let len = (w * h * 4) as usize;
    {
        let mut panel = p.panel.borrow_mut();
        if panel.0 != (w, h, accent) || panel.1.len() != len {
            panel.0 = (w, h, accent);
            panel.1.resize(len, 0);
            on_canvas(p, &mut panel.1, (w, h), s, true, |c| backdrop(c, W, H, 20.0, accent));
        }
        pixels.copy_from_slice(&panel.1);
    }
    on_canvas(p, pixels, (w, h), s, false, |c| {
        now_card(c, v, a, accent);
        if a.letters < 1.0 {
            c.alpha = 1.0 - a.letters;
            dial(c, v, a);
        }
        if a.letters > 0.0 {
            c.alpha = a.letters;
            letters(c, v, a);
        }
        c.alpha = 1.0;
        page(c, v, a);
        footer(c, v, a);
    });
}

fn now_card(c: &Canvas, v: &View, a: &Anim, accent: Rgb) {
    let size = 62.0;
    let (x, y) = (PAD, 18.0);
    let tx = x + size + 16.0;
    let tw = W - PAD - tx;
    match &v.now {
        Some(n) => {
            c.face(n, x, y, size);
            let heart = if n.fav { 26.0 } else { 0.0 };
            c.text(&n.title, tx, y - 2.0, tw - heart, 28.0, Face::Strong, 20.0, Side::Left, WHITE, 1.0);
            if n.fav {
                c.heart(W - PAD - 8.0, y + 13.0, 15.0, mix(accent, WHITE, 0.25), 1.0, true);
            }
            c.text(&n.artist, tx, y + 24.0, tw, 20.0, Face::Text, 14.0, Side::Left, TEXT, 0.86);
            c.text(&n.station, tx, y + 43.0, tw - 30.0, 19.0, Face::Dial, 13.0, Side::Left, mix(accent, WHITE, 0.45), 1.0);
            c.beat(n, W - PAD - 17.0, y + 53.0, 14.0, a.time, mix(accent, WHITE, 0.35), 0.95);
        }
        None => {
            c.rrect(x, y, size, size, 15.0, WHITE, 0.07);
            c.bars(x + 22.5, y + size / 2.0, 20.0, a.time, WHITE, 0.55);
            c.text(v.no_song, tx, y, tw, size, Face::Strong, 18.0, Side::Left, TEXT, 0.92);
        }
    }
    // progress
    let by = y + size + 16.0;
    let full = W - 2.0 * PAD;
    c.rrect(PAD, by, full, 4.0, 2.0, WHITE, 0.14);
    if let Some(n) = v.now.as_ref().filter(|n| n.len > 1.0) {
        let done = (n.pos / n.len).clamp(0.0, 1.0) * full;
        c.rrect(PAD, by, done.max(4.0), 4.0, 2.0, mix(accent, WHITE, 0.2), 1.0);
        c.dot(PAD + done, by + 2.0, 5.0, WHITE, 1.0);
        c.text(&clock(n.pos), PAD, by + 8.0, 60.0, 18.0, Face::Dial, 12.5, Side::Left, DIM, 1.0);
        c.text(&clock(n.len), W - PAD - 60.0, by + 8.0, 60.0, 18.0, Face::Dial, 12.5, Side::Right, DIM, 1.0);
    }
    // what is switched on
    let mut on: Vec<String> = Vec::new();
    if v.repeat {
        on.push("Repeat".into());
    }
    if v.shuffle {
        on.push("Shuffle".into());
    }
    if v.queued > 0 {
        on.push(format!("{} in queue", v.queued));
    }
    let widths: Vec<f32> = on.iter().map(|t| c.width(t, Face::Dial, 12.0) + 16.0).collect();
    let mut cx = (W - widths.iter().sum::<f32>() - 6.0 * (on.len().max(1) - 1) as f32) / 2.0;
    for (t, tw) in on.iter().zip(widths) {
        c.rrect(cx, by + 10.0, tw, 18.0, 9.0, accent, 0.28);
        c.text(t, cx, by + 10.5, tw, 18.0, Face::Dial, 12.0, Side::Middle, mix(accent, WHITE, 0.6), 1.0);
        cx += tw + 6.0;
    }
}

/// The tuner: one tall mark per station, a needle on the highlighted one.
fn dial(c: &Canvas, v: &View, a: &Anim) {
    let n = v.dial.len();
    if n == 0 {
        return;
    }
    let (y0, h) = (CARD_H + 6.0, 24.0);
    let (x0, full) = (PAD + 6.0, W - 2.0 * PAD - 12.0);
    let step = full / (n.max(2) - 1) as f32;
    let at = |k: f32| x0 + k * step;
    for k in 0..n {
        if k + 1 < n {
            for j in 1..4 {
                let x = at(k as f32 + j as f32 / 4.0);
                c.line(x, y0 + h - 5.0, x, y0 + h, DIM, 0.28, 1.0);
            }
        }
        let near = (1.0 - (a.needle - k as f32).abs() / 2.2).clamp(0.0, 1.0);
        let top = y0 + h - 11.0 - 7.0 * near;
        c.line(at(k as f32), top, at(k as f32), y0 + h, mix(v.dial[k], WHITE, 0.15), 0.55 + 0.45 * near, 2.0);
        if v.dial_playing == Some(k) {
            c.dot(at(k as f32), y0 + h + 7.0, 2.6, mix(v.dial[k], WHITE, 0.35), 1.0);
        }
    }
    let x = at(a.needle.clamp(0.0, (n - 1) as f32));
    let col = mix(v.dial[(a.needle.round().max(0.0) as usize).min(n - 1)], WHITE, 0.25);
    for (w, al) in [(13.0, 0.10), (8.0, 0.16), (4.5, 0.25)] {
        c.line(x, y0 - 1.0, x, y0 + h + 1.0, col, al, w);
    }
    c.line(x, y0 - 3.0, x, y0 + h + 2.0, WHITE, 1.0, 2.2);
}

/// The pad's letters turn like the tuner: the one in the middle is typed.
fn letters(c: &mut Canvas, v: &View, a: &Anim) {
    let n = LETTERS.len() as f32;
    let (mid, y, step, base) = (W / 2.0, CARD_H + 3.0, 31.0, c.alpha);
    let live = 0.4 + 0.6 * a.typing;
    c.rrect(mid - 17.0, y, 34.0, 34.0, 10.0, v.accent, (0.22 + 0.5 * a.typing) * base);
    for (k, l) in LETTERS.iter().enumerate() {
        // the short way round
        let off = (k as f32 - a.letter + n / 2.0).rem_euclid(n) - n / 2.0;
        let far = off.abs();
        if far > 6.6 {
            continue;
        }
        let near = (1.0 - far).clamp(0.0, 1.0);
        c.alpha = base * live * (1.0 - (far / 6.8).powi(2)).clamp(0.0, 1.0);
        let sign = char::from(l.to_ascii_uppercase()).to_string();
        c.text(&sign, mid + off * step - 16.0, y, 32.0, 34.0, Face::Dial, 15.0 + 6.0 * near, Side::Middle, mix(DIM, WHITE, near), 1.0);
    }
    c.alpha = base;
}

fn page(c: &mut Canvas, v: &View, a: &Anim) {
    let t = a.slide.clamp(0.0, 1.0);
    let way = if a.forward { 1.0 } else { -1.0 };
    // (window corner + panel edge) in picture units
    c.clip(EDGE + 1.0, EDGE + CARD_H + DIAL_H, W - 2.0, H - CARD_H - DIAL_H - FOOT_H);
    let dx = c.dx;
    if t < 1.0
        && let Some(l) = &a.leaving
    {
        c.dx = dx - way * 60.0 * t;
        c.alpha = (1.0 - t * 1.6).clamp(0.0, 1.0);
        if c.alpha > 0.0 {
            heading(c, &l.title, &l.sub, l.accent, None, a.time);
            rows(c, &l.rows, l.playing, l.scroll, l.mark, 1.0, a.time);
        }
    }
    c.dx = dx + way * 60.0 * (1.0 - t);
    c.alpha = if a.leaving.is_some() { ((t - 0.15) / 0.85).clamp(0.0, 1.0) } else { 1.0 };
    heading(c, &v.title, &v.sub, v.accent, v.search.as_deref(), a.time);
    if v.rows.is_empty() {
        c.text(v.empty, PAD, LIST_Y + LIST_H * 0.5 - 40.0, W - 2.0 * PAD, 24.0, Face::Text, 15.0, Side::Middle, DIM, 1.0);
    }
    // nothing in the list is chosen while the pad's letters are used
    rows(c, &v.rows, v.playing, a.scroll, a.mark, 1.0 - a.typing, a.time);
    c.dx = dx;
    c.alpha = 1.0;
    c.unclip();
}

fn heading(c: &Canvas, title: &str, sub: &str, accent: Rgb, search: Option<&str>, time: f32) {
    let y = CARD_H + DIAL_H + 4.0;
    let right = c.width(sub, Face::Dial, 13.0) + 4.0;
    if let Some(q) = search {
        // a lens and the typed text
        c.rrect(PAD - 6.0, y, W - 2.0 * PAD + 12.0, 34.0, 11.0, WHITE, 0.08);
        let (lx, ly) = (PAD + 11.0, y + 16.0);
        c.outline(c.circle(lx, ly, 5.0), accent, 1.0, 2.0);
        c.line(lx + 4.2, ly + 4.2, lx + 8.0, ly + 8.0, accent, 1.0, 2.0);
        let tx = PAD + 28.0;
        let room = W - PAD - tx - right - 12.0;
        let tw = if q.is_empty() { 0.0 } else { c.width(&q.replace(' ', "\u{a0}"), Face::Strong, 17.0).min(room) };
        if q.is_empty() {
            c.text("Song, artist or station", tx + 6.0, y, room, 34.0, Face::Text, 16.0, Side::Left, DIM, 0.8);
        } else {
            c.text(q, tx, y, room, 34.0, Face::Strong, 17.0, Side::Left, WHITE, 1.0);
        }
        let blink = if (time * 1.1).fract() < 0.55 { 1.0 } else { 0.15 };
        c.rrect(tx + tw + 1.0, y + 8.0, 2.0, 18.0, 1.0, accent, blink);
        c.text(sub, W - PAD - right - 2.0, y, right, 34.0, Face::Dial, 13.0, Side::Right, DIM, 1.0);
        return;
    }
    c.text(title, PAD, y, W - 2.0 * PAD - right - 10.0, 34.0, Face::Dial, 23.0, Side::Left, WHITE, 1.0);
    c.text(sub, W - PAD - right, y + 2.0, right, 34.0, Face::Dial, 13.0, Side::Right, DIM, 1.0);
}

fn rows(c: &mut Canvas, list: &[Row], playing: Option<usize>, scroll: f32, mark: f32, lit: f32, time: f32) {
    if list.is_empty() {
        return;
    }
    let base = c.alpha;
    let top = LIST_Y;
    // the highlight glides between rows
    let my = top + (mark - scroll) * ROW_H;
    let near = &list[(mark.round().max(0.0) as usize).min(list.len() - 1)];
    c.fill_fade(c.round_path(10.0, my + 1.0, W - 20.0, ROW_H - 2.0, 12.0), (10.0, 0.0), (W - 10.0, 0.0), near.accent, 0.42 * lit, near.accent, 0.10 * lit);
    c.rrect(10.0, my + 12.0, 3.5, ROW_H - 24.0, 1.75, mix(near.accent, WHITE, 0.35), lit);
    let first = scroll.floor().max(0.0) as usize;
    for (k, r) in list.iter().enumerate().skip(first).take(visible_rows().ceil() as usize + 1) {
        let y = top + (k as f32 - scroll) * ROW_H;
        // rows fade out where they run past the edge of the list
        let inside = ((y - top) / ROW_H + 1.0).min((top + LIST_H - y) / ROW_H).clamp(0.0, 1.0);
        c.alpha = base * inside * inside;
        if c.alpha <= 0.01 {
            continue;
        }
        let hot = (1.0 - (mark - k as f32).abs()).clamp(0.0, 1.0) * lit;
        let mut x = PAD + 4.0;
        if r.lead != Lead::None {
            c.lead_icon(&r.lead, x, y + 8.0, 32.0, r.accent, 1.0);
            x += 44.0;
        }
        let mut right = W - PAD - 2.0;
        if playing == Some(k) {
            right -= 17.0;
            c.bars(right, y + ROW_H / 2.0, 15.0, time, mix(r.accent, WHITE, 0.4), 1.0);
            right -= 10.0;
        }
        if r.fav {
            right -= 13.0;
            c.heart(right + 6.0, y + ROW_H / 2.0, 13.0, mix(r.accent, WHITE, 0.3), 0.95, true);
            right -= 9.0;
        }
        if !r.right.is_empty() {
            let rw = c.width(&r.right, Face::Dial, 13.0) + 3.0;
            right -= rw;
            c.text(&r.right, right, y, rw, ROW_H, Face::Dial, 13.0, Side::Right, if hot > 0.5 { TEXT } else { DIM }, 0.95);
            right -= 10.0;
        }
        let col = mix(TEXT, WHITE, hot);
        if r.sub.is_empty() {
            c.text(&r.title, x, y, right - x, ROW_H, Face::Strong, 15.5, Side::Left, col, 1.0);
        } else {
            c.text(&r.title, x, y + 5.0, right - x, 21.0, Face::Strong, 15.0, Side::Left, col, 1.0);
            c.text(&r.sub, x, y + 24.5, right - x, 17.0, Face::Text, 12.5, Side::Left, mix(DIM, TEXT, hot * 0.6), 1.0);
        }
    }
    c.alpha = base;
    // where we are in a long list
    let shown = visible_rows();
    if list.len() as f32 > shown + 0.5 {
        let track = LIST_H - 12.0;
        let size = (track * shown / list.len() as f32).max(26.0);
        let at = scroll / (list.len() as f32 - shown) * (track - size);
        c.rrect(W - 6.5, top + 6.0 + at, 2.5, size, 1.25, WHITE, 0.28);
    }
}

fn footer(c: &mut Canvas, v: &View, a: &Anim) {
    let y = H - FOOT_H;
    c.line(PAD, y + 0.5, W - PAD, y + 0.5, LINE, 0.8, 1.0);
    let n = a.notice.clamp(0.0, 1.0);
    if n < 1.0 {
        c.alpha = 1.0 - n;
        let gap = 11.0;
        let wide = |k: &str| match k {
            "cross" | "circle" | "square" | "triangle" | "xbox A" | "xbox B" | "xbox X" | "xbox Y" => 18.0,
            "pad" | "xbox view" => 24.0,
            k => (c.width(k, Face::Dial, 11.0) + 9.0).max(18.0),
        };
        let sizes: Vec<(f32, f32)> = v.keys.iter().map(|(k, l)| (wide(k), c.width(l, Face::Text, 12.0) + 2.0)).collect();
        let total: f32 = sizes.iter().map(|(a, b)| a + 5.0 + b).sum::<f32>() + gap * (sizes.len().max(1) - 1) as f32;
        let mut x = (W - total) / 2.0;
        for ((k, l), (kw, lw)) in v.keys.iter().zip(sizes) {
            let (mx, my) = (x + kw / 2.0, y + 18.5);
            // Xbox's four are round and coloured (Windows version)
            let xbox = match *k {
                "xbox A" => Some(0x6cc24a),
                "xbox B" => Some(0xf0584f),
                "xbox X" => Some(0x4ea3f5),
                "xbox Y" => Some(0xf6c12e),
                _ => None,
            };
            if let Some(colour) = xbox {
                c.fill(c.circle(mx, my, 9.0), colour, 1.0);
                c.text(&k[5..], x, y + 9.6, kw, 18.0, Face::Strong, 12.5, Side::Middle, 0x14121c, 1.0);
            } else {
                c.rrect(x, y + 9.5, kw, 18.0, 5.0, WHITE, 0.11);
            }
            match *k {
                "cross" => {
                    c.line(mx - 3.6, my - 3.6, mx + 3.6, my + 3.6, 0x9db8ff, 1.0, 1.8);
                    c.line(mx + 3.6, my - 3.6, mx - 3.6, my + 3.6, 0x9db8ff, 1.0, 1.8);
                }
                "circle" => c.outline(c.circle(mx, my, 4.4), 0xff8a93, 1.0, 1.8),
                "square" => c.outline(c.polygon(&[(mx - 4.0, my - 4.0), (mx + 4.0, my - 4.0), (mx + 4.0, my + 4.0), (mx - 4.0, my + 4.0)]), 0xf3a0dc, 1.0, 1.8),
                "triangle" => c.outline(c.polygon(&[(mx, my - 5.0), (mx + 5.0, my + 3.6), (mx - 5.0, my + 3.6)]), 0x7fe0c0, 1.0, 1.8),
                _ if xbox.is_some() => {}
                // two windows, one behind the other
                "xbox view" => {
                    c.outline(c.round_path(mx - 6.0, my - 5.0, 8.5, 6.5, 1.5), TEXT, 0.95, 1.5);
                    c.outline(c.round_path(mx - 2.5, my - 1.5, 8.5, 6.5, 1.5), TEXT, 0.95, 1.5);
                }
                // the touchpad
                "pad" => c.outline(c.round_path(mx - 7.5, my - 4.5, 15.0, 9.0, 2.5), TEXT, 0.95, 1.6),
                k => c.text(k, x, y + 10.0, kw, 18.0, Face::Dial, 11.0, Side::Middle, TEXT, 0.95),
            }
            x += kw + 5.0;
            c.text(l, x, y + 9.5, lw + 4.0, 18.0, Face::Text, 12.0, Side::Left, DIM, 1.0);
            x += lw + gap;
        }
    }
    if n > 0.0 {
        c.alpha = n;
        c.text(&a.notice_text, PAD, y + 1.0 + 8.0 * (1.0 - n), W - 2.0 * PAD, FOOT_H - 2.0, Face::Strong, 13.5, Side::Middle, WHITE, 1.0);
    }
    c.alpha = 1.0;
}

pub fn draw_popup(p: &Painter, pixels: &mut [u8], s: f32, n: &Now, time: f32) {
    let (w, h) = popup_size(s);
    on_canvas(p, pixels, (w, h), s, true, |c| {
        backdrop(c, POP_W, POP_H, 18.0, n.accent);
        let size = 60.0;
        c.face(n, 14.0, 14.0, size);
        let x = 14.0 + size + 15.0;
        let w = POP_W - x - 18.0;
        c.text(&n.title, x, 12.0, w, 25.0, Face::Strong, 17.5, Side::Left, WHITE, 1.0);
        c.text(&n.artist, x, 35.0, w, 19.0, Face::Text, 13.5, Side::Left, TEXT, 0.86);
        c.text(&n.station, x, 54.0, w - 28.0, 18.0, Face::Dial, 12.5, Side::Left, mix(n.accent, WHITE, 0.45), 1.0);
        c.beat(n, POP_W - 35.0, 63.0, 14.0, time, mix(n.accent, WHITE, 0.35), 1.0);
    });
}
