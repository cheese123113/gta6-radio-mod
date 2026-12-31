// Draws the phone app. The phone's screen has 512 x 1024 pixels that are higher than wide, so the picture is
// drawn 512 x 896 units large at one scale and then squeezed to the screen's width.

use super::model::{COLUMNS, Control, Entry, LAST, LETTERS, Model, Row, Tab, Zone, home_rows, library_rows};
use crate::covers::Covers;
use crate::paint::Art;
use crate::paint::{Canvas, Face, Painter, Side, on_canvas};
use crate::spotify::{List, Repeat, lock};
use crate::ui::{Lead, Rgb, clock, join, mix, split};
use std::sync::Mutex;
use std::time::Instant;
use tiny_skia::Pixmap;

pub const SCREEN: (usize, usize) = (512, 1024);
const W: f32 = 512.0;
const H: f32 = 896.0;
const S: f32 = 1024.0 / 896.0;
const WIDE: usize = 585;

const GROUND: Rgb = 0x121212;
const WHITE: Rgb = 0xffffff;
const DIM: Rgb = 0xb3b3b3;
const GREEN: Rgb = 0x1ed760;

const LEFT: f32 = 22.0;
const BAR: f32 = 806.0;
const MINI_H: f32 = 68.0;
const TOP: f32 = 48.0;
/// Rows of a list.
const ROW: f32 = 70.0;
const CARD: f32 = 138.0;
const SHELF: f32 = 252.0;
const QUICK: f32 = 74.0;
const LIST_HEAD: f32 = 210.0;
const KEYS_H: f32 = 330.0;

type Spot = [f32; 5];

/// Where the moving parts are.
pub struct Anim {
    pub first: bool,
    /// seconds since the app was opened, for what moves all the time
    pub time: f32,
    appear: f32,
    tab: Tab,
    tab_in: f32,
    list: Option<List>,
    list_in: f32,
    play_in: f32,
    keys_in: f32,
    /// what has the focus, eased, and what kind of place it is in
    focus: Spot,
    place: (u8, u8),
    focus_in: f32,
    scroll: [f32; 4],
    shelves: [f32; 12],
    accent: [f32; 3],
    cover: f32,
    play: f32,
    /// the title of the song and how long it has been shown
    song: (String, f32),
    toast: u64,
    toast_left: f32,
    toast_in: f32,
}

impl Default for Anim {
    fn default() -> Self {
        Anim { first: true, time: 0.0, appear: 0.0, tab: Tab::Home, tab_in: 1.0, list: None, list_in: 0.0, play_in: 0.0, keys_in: 0.0, focus: [0.0; 5], place: (255, 0), focus_in: 0.0, scroll: [0.0; 4], shelves: [0.0; 12], accent: split(0x404040), cover: 1.0, play: 0.0, song: (String::new(), 0.0), toast: 0, toast_left: 0.0, toast_in: 0.0 }
    }
}

/// Moves `v` to `to`; whether it still moves.
fn glide(v: &mut f32, to: f32, speed: f32, dt: f32) -> bool {
    *v += (to - *v) * (1.0 - (-speed * dt).exp());
    if (*v - to).abs() < 0.004 * to.abs().clamp(1.0, 60.0) {
        *v = to;
    }
    *v != to
}

fn linear(v: &mut f32, on: bool, seconds: f32, dt: f32) -> bool {
    let to = f32::from(u8::from(on));
    let step = dt / seconds;
    *v = if *v < to { (*v + step).min(to) } else { (*v - step).max(to) };
    *v != to
}

fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

fn home_tops(rows: &[Row]) -> Vec<f32> {
    let mut y = 108.0;
    let mut out = Vec::new();
    let mut quick = true;
    for r in rows {
        if quick && matches!(r, Row::Shelf(_)) {
            quick = false;
            y += 14.0;
        }
        out.push(y);
        y += if matches!(r, Row::Quick(_)) { QUICK } else { SHELF };
    }
    out.push(y);
    out
}

/// Lowest place a page's content may be seen at.
fn floor(m: &Model) -> f32 {
    if m.track.is_some() { BAR - MINI_H - 14.0 } else { BAR }
}

fn list_row(k: usize) -> f32 {
    LIST_HEAD + (k as f32 - 1.0) * ROW
}

/// Keeps `top..bottom` on a page between the status bar and `floor`.
fn scroll_to(top: f32, bottom: f32, floor: f32, end: f32) -> f32 {
    // some of what comes before and after it, too
    let room = floor - TOP;
    let middle = (top + bottom) / 2.0 - room * 0.42;
    middle.clamp(0.0, (end + 16.0 - floor).max(0.0))
}

impl Anim {
    pub fn step(&mut self, m: &Model, art: Option<Rgb>, dt: f32) -> bool {
        let first = std::mem::take(&mut self.first);
        let mut moving = first;
        self.time += dt;
        moving |= linear(&mut self.appear, true, 0.22, dt);
        if self.tab != m.tab {
            (self.tab, self.tab_in) = (m.tab, 0.0);
        }
        moving |= linear(&mut self.tab_in, true, 0.2, dt);
        if m.list.is_some() && m.list != self.list {
            self.list = m.list;
            self.scroll[3] = 0.0;
        }
        moving |= linear(&mut self.list_in, m.list.is_some(), 0.24, dt);
        moving |= linear(&mut self.play_in, m.playing, 0.3, dt);
        moving |= linear(&mut self.keys_in, m.letters, 0.2, dt);
        if first {
            (self.list_in, self.play_in, self.tab_in) = (f32::from(u8::from(m.list.is_some())), f32::from(u8::from(m.playing)), 1.0);
        }
        for (v, to) in self.accent.iter_mut().zip(split(art.unwrap_or(0x505050))) {
            moving |= glide(v, to, 7.0, dt);
        }
        let plays = m.track.as_ref().is_some_and(|t| t.playing);
        moving |= glide(&mut self.cover, if plays { 1.0 } else { 0.86 }, 11.0, dt);
        moving |= linear(&mut self.play, plays, 0.16, dt);

        if let Some(t) = &m.track {
            self.song.1 += dt;
            if t.title != self.song.0 || !m.playing {
                self.song = (t.title.clone(), 0.0);
            }
            // long enough to move
            moving |= m.playing && t.title.len() > 18;
        }

        let rows = home_rows(&m.library);
        let tops = home_tops(&rows);
        let floor = floor(m);
        if !rows.is_empty() {
            let k = m.home_row;
            let to = if k == 0 { 0.0 } else { scroll_to(tops[k], tops[k + 1], floor, tops[rows.len()]) };
            moving |= glide(&mut self.scroll[0], to, 16.0, dt);
            for (k, r) in rows.iter().enumerate() {
                if let Row::Shelf(l) = r {
                    let most = (m.library.get(*l).len() as f32 * (CARD + 16.0) - 16.0 + 2.0 * LEFT - W).max(0.0);
                    let to = (m.home_at[k] as f32 * (CARD + 16.0) - 90.0).clamp(0.0, most);
                    moving |= glide(&mut self.shelves[k], to, 16.0, dt);
                }
            }
        }
        let below = |top: f32, n: usize| top + n as f32 * ROW;
        let top = found_top(m);
        let found = if m.found_at == 0 { 0.0 } else { scroll_to(below(top, m.found_at - 1), below(top, m.found_at), if m.letters { H - KEYS_H } else { floor }, below(top, m.found.len())) };
        moving |= glide(&mut self.scroll[1], found, 16.0, dt);
        let shelf = library_rows(&m.library).len();
        moving |= glide(&mut self.scroll[2], if m.shelf_at == 0 { 0.0 } else { scroll_to(below(SHELVES, m.shelf_at), below(SHELVES, m.shelf_at + 1), floor, below(SHELVES, shelf)) }, 16.0, dt);
        if let Some(l) = m.list {
            let n = m.library.get(l).len();
            moving |= glide(&mut self.scroll[3], if m.list_at < 2 { 0.0 } else { scroll_to(list_row(m.list_at), list_row(m.list_at + 1), floor, list_row(n + 1)) }, 16.0, dt);
        }

        let (place, spot) = target(m, &rows, &tops);
        if place == self.place {
            for (v, to) in self.focus.iter_mut().zip(spot) {
                moving |= glide(v, to, 24.0, dt);
            }
        } else {
            (self.place, self.focus, self.focus_in) = (place, spot, 0.0);
        }
        moving |= linear(&mut self.focus_in, true, 0.12, dt);

        if m.toast.0 != self.toast {
            (self.toast, self.toast_left) = (m.toast.0, if first { 0.0 } else { 2.8 });
        }
        self.toast_left = (self.toast_left - dt).max(0.0);
        moving |= linear(&mut self.toast_in, self.toast_left > 0.0, 0.18, dt) || self.toast_left > 0.0;
        moving
    }
}

/// The first thing found; before anything is typed there is a heading over it.
fn found_top(m: &Model) -> f32 {
    if m.typed.trim().is_empty() { 214.0 } else { 178.0 }
}
const SHELVES: f32 = 108.0;

/// What has the focus: its place and its left, top, width, height and corner, before scrolling.
fn target(m: &Model, rows: &[Row], tops: &[f32]) -> ((u8, u8), Spot) {
    let row = |y: f32| [10.0, y, W - 20.0, ROW, 10.0];
    if m.playing {
        return match m.control() {
            Control::Heart => ((10, 0), round(454.0, 556.0, 28.0)),
            Control::Seek => ((10, 1), [40.0, 612.0, 432.0, 42.0, 12.0]),
            Control::Buttons => ((10, 2), round(BUTTONS[m.button], 712.0, if m.button == 2 { 46.0 } else { 34.0 })),
            Control::Volume => ((10, 3), [40.0, 785.0, 432.0, 42.0, 12.0]),
        };
    }
    if m.list.is_some() {
        return match (m.list_at, m.list_button) {
            (0, 0) => ((11, 0), round(384.0, 158.0, 28.0)),
            (0, _) => ((11, 0), round(452.0, 158.0, 34.0)),
            (k, _) => ((11, 1), row(list_row(k))),
        };
    }
    match (m.zone, m.tab) {
        (Zone::Mini, _) => ((1, 0), [8.0, BAR - MINI_H - 6.0, W - 16.0, MINI_H, 12.0]),
        (Zone::Bar, t) => ((2, 0), [Tab::ALL.iter().position(|x| *x == t).unwrap_or(0) as f32 * 158.0 + 31.0, BAR + 6.0, 134.0, 64.0, 16.0]),
        (_, Tab::Home) => match rows.get(m.home_row) {
            Some(Row::Quick(_)) => ((3, 0), [LEFT + m.home_at[m.home_row] as f32 * 239.0, tops[m.home_row], 229.0, 64.0, 8.0]),
            // moved with its shelf, too
            Some(Row::Shelf(_)) => ((3, 1 + m.home_row as u8), [LEFT + m.home_at[m.home_row] as f32 * (CARD + 16.0), tops[m.home_row] + 46.0, CARD, CARD, 8.0]),
            None => ((3, 100), [0.0; 5]),
        },
        (_, Tab::Search) if m.found_at == 0 => ((4, 0), [LEFT, 106.0, W - 2.0 * LEFT, 58.0, 10.0]),
        (_, Tab::Search) => ((4, 1), row(found_top(m) + (m.found_at - 1) as f32 * ROW)),
        (_, Tab::Library) => ((5, 0), row(SHELVES + m.shelf_at as f32 * ROW)),
    }
}

fn round(cx: f32, cy: f32, r: f32) -> Spot {
    [cx - r, cy - r, 2.0 * r, 2.0 * r, r]
}

const BUTTONS: [f32; 5] = [66.0, 160.0, 256.0, 352.0, 446.0];

/// An icon `k` times its usual size.
fn icon(c: &mut Canvas, lead: &Lead, cx: f32, cy: f32, k: f32, colour: Rgb, a: f32) {
    let was = (c.s, c.dx, c.dy);
    (c.s, c.dx, c.dy) = (was.0 * k, was.1 / k, was.2 / k);
    c.glyph(lead, cx / k, cy / k, 32.0, colour, a);
    (c.s, c.dx, c.dy) = was;
}

/// A cover, or a note where there is none.
fn cover(c: &mut Canvas, art: Option<&Art>, lead: &Lead, x: f32, y: f32, size: f32, r: f32) {
    match art {
        Some(a) => c.picture(&a.0.pixels, x, y, size, r, 1.0),
        None => {
            c.rrect(x, y, size, size, r, 0x333333, 1.0);
            icon(c, lead, x + size / 2.0, y + size / 2.0, size / 40.0, 0x8a8a8a, 1.0);
        }
    }
}

/// The tile of a list that has no cover of its own.
fn emblem(c: &mut Canvas, l: List, x: f32, y: f32, size: f32, r: f32) {
    let (lead, from, to) = match l {
        List::Liked => (Lead::Heart, 0x4b2fd6, 0xb9d9cf),
        List::Top => (Lead::Note, 0xe0563b, 0x6d1f3f),
        List::Recent => (Lead::Clock, 0x1f7a8c, 0x173a4a),
        _ => (Lead::Queue, 0x3a7d5a, 0x1d3b2c),
    };
    c.fill_fade(c.round_path(x, y, size, size, r), (x, y), (x + size, y + size), from, 1.0, to, 1.0);
    icon(c, &lead, x + size / 2.0, y + size / 2.0, size / 36.0, WHITE, 1.0);
}

struct Frame<'a> {
    m: &'a Model,
    a: &'a Anim,
    covers: &'a Mutex<Covers>,
    logo: &'a Pixmap,
    now: Instant,
}

impl Frame<'_> {
    fn art(&self, e: Entry, big: bool) -> Option<Art> {
        let i = self.m.item(e)?;
        lock(self.covers).get(&i.art, big)
    }

    fn accent(&self) -> Rgb {
        join(self.a.accent)
    }

    fn focus(&self, c: &Canvas, dx: f32, dy: f32) {
        let [x, y, w, h, r] = self.a.focus;
        let a = self.a.focus_in;
        c.rrect(x + dx, y + dy, w, h, r, WHITE, 0.13 * a);
        c.outline(c.round_path(x + dx + 1.0, y + dy + 1.0, w - 2.0, h - 2.0, r - 1.0), WHITE, 0.9 * a, 2.4);
    }

    /// A song, playlist or list in a row.
    fn row(&self, c: &mut Canvas, e: Entry, y: f32) {
        if y > H || y + ROW < TOP {
            return;
        }
        let (title, sub, secs) = match e {
            Entry::Item(..) => match self.m.item(e) {
                Some(i) => (i.title.to_string(), if i.uri.starts_with("spotify:artist:") { "Artist".into() } else { i.sub.to_string() }, i.secs),
                None => return,
            },
            Entry::Open(l) => (l.name().to_owned(), format!("{} songs", self.m.library.get(l).len()), 0),
            Entry::Song => (self.m.typed.trim().to_owned(), "Play the song from Spotify".into(), 0),
            Entry::Artist => (self.m.typed.trim().to_owned(), "Play the artist from Spotify".into(), 0),
        };
        let x = LEFT;
        let mid = y + ROW / 2.0;
        match e {
            Entry::Open(l) => emblem(c, l, x, mid - 27.0, 54.0, 5.0),
            Entry::Item(l, _) => cover(c, self.art(e, false).as_ref(), if l == List::Artists { &Lead::Queue } else { &Lead::Note }, x, mid - 27.0, 54.0, if l == List::Artists { 27.0 } else { 5.0 }),
            _ => {
                c.rrect(x, mid - 27.0, 54.0, 54.0, if e == Entry::Artist { 27.0 } else { 5.0 }, GREEN, 0.18);
                if e == Entry::Song { icon(c, &Lead::Note, x + 27.0, mid, 1.5, GREEN, 1.0) } else { person(c, x + 27.0, mid, GREEN) }
            }
        }
        let on = self.m.is_on(e);
        let mut tx = x + 68.0;
        let right = if secs > 0 { 58.0 } else { 0.0 };
        if secs > 0 {
            c.text(&clock(secs as f32), W - LEFT - 58.0, y, 58.0, ROW, Face::Text, 19.0, Side::Right, DIM, 1.0);
        }
        let mut wide = W - LEFT - right - 8.0 - tx;
        if on {
            self.beat(c, tx, mid - 12.0, 15.0);
            (tx, wide) = (tx + 24.0, wide - 24.0);
        }
        c.text(&title, tx, y + 9.0, wide, 28.0, Face::Strong, 22.5, Side::Left, if on { GREEN } else { WHITE }, 1.0);
        c.text(&sub, x + 68.0, y + 37.0, W - LEFT - right - 8.0 - x - 68.0, 24.0, Face::Text, 18.5, Side::Left, DIM, 1.0);
    }

    fn beat(&self, c: &Canvas, x: f32, mid: f32, h: f32) {
        if self.m.track.as_ref().is_some_and(|t| t.playing) {
            c.bars(x, mid, h, self.a.time, GREEN, 1.0);
        } else {
            for k in 0..4 {
                c.rrect(x + k as f32 * 4.6, mid + h / 2.0 - 3.0, 3.0, 3.0, 1.5, GREEN, 1.0);
            }
        }
    }

    fn page(&self, c: &mut Canvas) {
        let t = ease(self.a.tab_in);
        c.alpha = t;
        c.dy = (1.0 - t) * 14.0;
        match self.m.tab {
            Tab::Home => self.home(c),
            Tab::Search => self.search(c),
            Tab::Library => self.library(c),
        }
        c.unclip();
        (c.alpha, c.dy) = (1.0, 0.0);
    }

    fn heading(&self, c: &Canvas, text: &str, y: f32) {
        c.text(text, LEFT, y, W - 2.0 * LEFT, 44.0, Face::Strong, 33.0, Side::Left, WHITE, 1.0);
    }

    fn home(&self, c: &mut Canvas) {
        let hour = self.m.clock.map_or(12, |t| t.0);
        c.fill_fade(c.round_path(0.0, 0.0, W, 260.0, 0.0), (0.0, 0.0), (0.0, 260.0), self.accent(), 0.42, self.accent(), 0.0);
        c.clip(0.0, TOP, W, BAR - TOP);
        let up = -self.a.scroll[0];
        self.heading(c, if (5..12).contains(&hour) { "Good morning" } else if (12..18).contains(&hour) { "Good afternoon" } else { "Good evening" }, 54.0 + up);
        let rows = home_rows(&self.m.library);
        let tops = home_tops(&rows);
        if rows.is_empty() {
            c.text("Spotifast has no songs saved yet", LEFT, 380.0, W - 2.0 * LEFT, 40.0, Face::Text, 21.0, Side::Middle, DIM, 1.0);
        }
        for (k, r) in rows.iter().enumerate() {
            let y = tops[k] + up;
            if y > BAR || tops[k + 1] + up < TOP {
                continue;
            }
            match r {
                Row::Quick(entries) => {
                    for (n, e) in entries.iter().enumerate() {
                        let x = LEFT + n as f32 * 239.0;
                        c.rrect(x, y, 229.0, 64.0, 8.0, WHITE, 0.1);
                        match e {
                            Entry::Open(l) => emblem(c, *l, x, y, 64.0, 8.0),
                            e => cover(c, self.art(*e, false).as_ref(), &Lead::Note, x, y, 64.0, 8.0),
                        }
                        let name = match e {
                            Entry::Open(l) => l.name().into(),
                            e => self.m.item(*e).map_or(String::new(), |i| i.title.to_string()),
                        };
                        c.text(&name, x + 74.0, y, 148.0, 64.0, Face::Strong, 19.5, Side::Left, WHITE, 1.0);
                    }
                }
                Row::Shelf(l) => {
                    c.text(l.name(), LEFT, y, W - 2.0 * LEFT, 40.0, Face::Strong, 25.0, Side::Left, WHITE, 1.0);
                    let round = *l == List::Artists;
                    for n in 0..self.m.library.get(*l).len() {
                        let x = LEFT + n as f32 * (CARD + 16.0) - self.a.shelves[k];
                        if x > W || x + CARD < 0.0 {
                            continue;
                        }
                        let e = Entry::Item(*l, n);
                        cover(c, self.art(e, true).as_ref(), if round { &Lead::Queue } else { &Lead::Note }, x, y + 46.0, CARD, if round { CARD / 2.0 } else { 8.0 });
                        let Some(i) = self.m.item(e) else { continue };
                        let side = if round { Side::Middle } else { Side::Left };
                        c.text(&i.title, x, y + 50.0 + CARD, CARD, 26.0, Face::Strong, 19.0, side, if self.m.is_on(e) { GREEN } else { WHITE }, 1.0);
                        c.text(if round { "Artist" } else { &i.sub }, x, y + 75.0 + CARD, CARD, 22.0, Face::Text, 16.5, side, DIM, 1.0);
                    }
                }
            }
        }
        if self.shows((3, 0)) || (self.a.place.0 == 3 && self.a.place.1 < 100 && self.uncovered()) {
            let k = self.a.place.1 as usize;
            self.focus(c, if k > 0 { -self.a.shelves[k - 1] } else { 0.0 }, up);
        }
    }

    /// The focus is drawn on this kind of place, and nothing lies over the tabs.
    fn shows(&self, place: (u8, u8)) -> bool {
        self.a.place == place && self.uncovered()
    }

    fn uncovered(&self) -> bool {
        self.m.up && !self.m.playing && self.m.list.is_none()
    }

    fn search(&self, c: &mut Canvas) {
        let floor = if self.a.keys_in > 0.0 { BAR - (KEYS_H - (H - BAR)) * ease(self.a.keys_in) } else { BAR };
        c.clip(0.0, 172.0, W, (floor - 172.0).max(1.0));
        let up = -self.a.scroll[1];
        if self.m.typed.trim().is_empty() && !self.m.found.is_empty() {
            c.text("Played lately", LEFT, 176.0 + up, W - 2.0 * LEFT, 34.0, Face::Strong, 22.0, Side::Left, WHITE, 1.0);
        }
        for (k, e) in self.m.found.iter().enumerate() {
            self.row(c, *e, found_top(self.m) + k as f32 * ROW + up);
        }
        if self.shows((4, 1)) && !self.m.letters {
            self.focus(c, 0.0, up);
        }
        c.unclip();
        self.heading(c, "Search", 54.0);
        c.rrect(LEFT, 106.0, W - 2.0 * LEFT, 58.0, 10.0, WHITE, 1.0);
        glass(c, LEFT + 30.0, 134.0, 10.0, 0x121212, 1.0, 3.0);
        let typed = &self.m.typed;
        let room = W - 2.0 * LEFT - 76.0;
        if typed.is_empty() {
            c.text("Songs, artists and playlists", LEFT + 68.0, 106.0, room, 58.0, Face::Text, 22.0, Side::Left, 0x5a5a5a, 1.0);
        }
        // the end of a long text stays in view
        let mut from = 0;
        while c.width(&typed[from..], Face::Strong, 23.0) > room {
            from += typed[from..].chars().next().map_or(1, char::len_utf8);
        }
        c.text(&typed[from..], LEFT + 60.0, 106.0, room + 8.0, 58.0, Face::Strong, 23.0, Side::Left, 0x121212, 1.0);
        if (self.m.typing() && self.m.found_at == 0 || self.m.letters) && self.a.time % 1.0 < 0.55 {
            let end = c.width(&typed[from..], Face::Strong, 23.0);
            c.rrect(LEFT + 61.0 + end, 121.0, 2.4, 28.0, 1.2, GREEN, 1.0);
        }
        if self.shows((4, 0)) {
            let [x, y, w, h, r] = self.a.focus;
            c.outline(c.round_path(x - 3.5, y - 3.5, w + 7.0, h + 7.0, r + 3.0), GREEN, self.a.focus_in, 3.0);
        }
    }

    fn library(&self, c: &mut Canvas) {
        let up = -self.a.scroll[2];
        c.clip(0.0, TOP, W, BAR - TOP);
        self.heading(c, "Your library", 54.0 + up);
        for (k, e) in library_rows(&self.m.library).into_iter().enumerate() {
            self.row(c, e, SHELVES + k as f32 * ROW + up);
        }
        if self.shows((5, 0)) {
            self.focus(c, 0.0, up);
        }
    }

    fn list(&self, c: &mut Canvas, l: List) {
        let t = ease(self.a.list_in);
        c.rrect(0.0, 0.0, W, H, 0.0, 0, 0.5 * t);
        c.dx = (1.0 - t) * W;
        c.rrect(0.0, 0.0, W, H, 0.0, GROUND, 1.0);
        let tint = match l {
            List::Liked => 0x4b38b8,
            List::Top => 0xa8412f,
            _ => 0x1f6a7a,
        };
        let up = -self.a.scroll[3];
        c.fill_fade(c.round_path(0.0, up, W, 300.0, 0.0), (0.0, up), (0.0, 300.0 + up), tint, 0.85, tint, 0.0);
        c.clip(0.0, TOP, W, BAR - TOP);
        let items = self.m.library.get(l);
        emblem(c, l, LEFT, 64.0 + up, 72.0, 8.0);
        c.text(l.name(), LEFT + 90.0, 64.0 + up, W - 2.0 * LEFT - 90.0, 44.0, Face::Strong, 31.0, Side::Left, WHITE, 1.0);
        let secs: u32 = items.iter().map(|i| i.secs).sum();
        let long = if secs >= 3600 { format!("{} h {} min", secs / 3600, secs / 60 % 60) } else { format!("{} min", secs / 60) };
        c.text(&format!("{} songs, {long}", items.len()), LEFT + 90.0, 106.0 + up, W - 2.0 * LEFT - 90.0, 26.0, Face::Text, 19.0, Side::Left, DIM, 1.0);
        let shuffle = self.m.track.as_ref().is_some_and(|t| t.shuffle);
        icon(c, &Lead::Shuffle, 384.0, 158.0 + up, 1.7, if shuffle { GREEN } else { DIM }, 1.0);
        if shuffle {
            c.dot(384.0, 178.0 + up, 2.4, GREEN, 1.0);
        }
        c.dot(452.0, 158.0 + up, 29.0, GREEN, 1.0);
        let here = (0..items.len()).any(|k| self.m.is_on(Entry::Item(l, k))) && self.m.track.as_ref().is_some_and(|t| t.playing);
        icon(c, if here { &Lead::Pause } else { &Lead::Play }, 452.0, 158.0 + up, 1.6, 0x000000, 1.0);
        for k in 0..items.len() {
            self.row(c, Entry::Item(l, k), list_row(k + 1) + up);
        }
        if self.a.place.0 == 11 && !self.m.playing {
            self.focus(c, 0.0, up);
        }
        c.unclip();
        c.dx = 0.0;
    }

    fn song_art(&self, big: bool) -> Option<Art> {
        let t = self.m.track.as_ref()?;
        let one = std::slice::from_ref(&t.art);
        let mut covers = lock(self.covers);
        if big { covers.huge(one).or_else(|| covers.get(one, true)) } else { covers.get(one, true) }
    }

    /// The small player and the bar with the tabs.
    fn bottom(&self, c: &mut Canvas) {
        c.fill_fade(c.round_path(0.0, BAR - 100.0, W, 190.0, 0.0), (0.0, BAR - 100.0), (0.0, BAR + 4.0), GROUND, 0.0, GROUND, 1.0);
        if let Some(t) = &self.m.track {
            let y = BAR - MINI_H - 6.0;
            c.rrect(8.0, y, W - 16.0, MINI_H, 12.0, mix(self.accent(), 0x141414, 0.62), 1.0);
            cover(c, self.song_art(false).as_ref(), &Lead::Note, 17.0, y + 9.0, 50.0, 6.0);
            c.text(&t.title, 79.0, y + 7.0, 296.0, 28.0, Face::Strong, 20.5, Side::Left, WHITE, 1.0);
            c.text(&t.artist, 79.0, y + 33.0, 296.0, 24.0, Face::Text, 17.5, Side::Left, 0xd0d0d0, 1.0);
            c.heart(406.0, y + 33.0, 25.0, if t.liked { GREEN } else { WHITE }, 1.0, t.liked);
            icon(c, if t.playing { &Lead::Pause } else { &Lead::Play }, 462.0, y + 33.0, 1.5, WHITE, 1.0);
            let part = (t.pos_now(self.now) / t.len.max(1.0)).clamp(0.0, 1.0);
            c.rrect(18.0, y + MINI_H - 4.0, W - 36.0, 2.6, 1.3, WHITE, 0.25);
            c.rrect(18.0, y + MINI_H - 4.0, (W - 36.0) * part, 2.6, 1.3, WHITE, 1.0);
            if self.shows((1, 0)) {
                self.focus(c, 0.0, 0.0);
            }
        }
        if self.shows((2, 0)) {
            self.focus(c, 0.0, 0.0);
        }
        for (k, (tab, name)) in Tab::ALL.into_iter().zip(["Home", "Search", "Library"]).enumerate() {
            let cx = 98.0 + k as f32 * 158.0;
            let on = tab == self.m.tab && self.m.list.is_none();
            let colour = if on { WHITE } else { 0x9a9a9a };
            let y = BAR + 28.0;
            match tab {
                Tab::Home => {
                    let house = c.polygon(&[(cx - 12.0, y - 2.0), (cx, y - 12.0), (cx + 12.0, y - 2.0), (cx + 12.0, y + 12.0), (cx + 4.0, y + 12.0), (cx + 4.0, y + 3.0), (cx - 4.0, y + 3.0), (cx - 4.0, y + 12.0), (cx - 12.0, y + 12.0)]);
                    if on { c.fill(house, colour, 1.0) } else { c.outline(house, colour, 1.0, 2.4) }
                }
                Tab::Search => glass(c, cx - 2.0, y - 2.0, 9.5, colour, 1.0, if on { 4.0 } else { 2.6 }),
                Tab::Library => {
                    let wide = if on { 4.4 } else { 2.8 };
                    c.line(cx - 10.0, y - 11.0, cx - 10.0, y + 11.0, colour, 1.0, wide);
                    c.line(cx - 2.0, y - 11.0, cx - 2.0, y + 11.0, colour, 1.0, wide);
                    c.line(cx + 5.0, y - 10.0, cx + 11.0, y + 11.0, colour, 1.0, wide);
                }
            }
            c.text(name, cx - 70.0, BAR + 44.0, 140.0, 24.0, if on { Face::Strong } else { Face::Text }, 16.5, Side::Middle, colour, 1.0);
        }
    }

    fn letters(&self, c: &mut Canvas) {
        let t = ease(self.a.keys_in);
        let y = H - KEYS_H * t;
        c.rrect(0.0, y, W, KEYS_H + 20.0, 18.0, 0x1f1f1f, 1.0);
        let (kw, kh, gap) = (44.0, 50.0, 5.4);
        let x0 = (W - COLUMNS as f32 * kw - (COLUMNS as f32 - 1.0) * gap) / 2.0;
        let key = |c: &mut Canvas, x: f32, y: f32, w: f32, on: bool, text: &str| {
            c.rrect(x, y, w, kh, 8.0, if on { GREEN } else { 0x3a3a3a }, 1.0);
            c.text(text, x, y, w, kh, Face::Strong, 23.0, Side::Middle, if on { 0x000000 } else { WHITE }, 1.0);
        };
        for (r, row) in LETTERS.iter().enumerate() {
            for (k, l) in row.chars().enumerate() {
                key(c, x0 + k as f32 * (kw + gap), y + 18.0 + r as f32 * (kh + 7.0), kw, self.m.letter == (r, k), &l.to_string());
            }
        }
        let mut first = 0;
        for (k, n) in LAST.into_iter().enumerate() {
            let on = self.m.letter.0 == LETTERS.len() && (first..first + n).contains(&self.m.letter.1);
            let w = n as f32 * (kw + gap) - gap;
            key(c, x0 + first as f32 * (kw + gap), y + 18.0 + 4.0 * (kh + 7.0), w, on, ["Space", "Delete", "Done"][k]);
            first += n;
        }
    }

    fn player(&self, c: &mut Canvas) {
        let t = ease(self.a.play_in);
        c.dy = (1.0 - t) * H;
        let accent = self.accent();
        c.rrect(0.0, 0.0, W, H, 0.0, GROUND, 1.0);
        c.fill_fade(c.round_path(0.0, 0.0, W, H, 0.0), (0.0, 0.0), (0.0, H * 0.86), mix(accent, 0x101010, 0.12), 1.0, GROUND, 1.0);
        let Some(track) = &self.m.track else {
            c.dy = 0.0;
            return;
        };
        c.line(34.0, 66.0, 44.0, 76.0, WHITE, 1.0, 3.0);
        c.line(44.0, 76.0, 54.0, 66.0, WHITE, 1.0, 3.0);
        c.text(self.m.output, 80.0, 52.0, W - 160.0, 36.0, Face::Strong, 19.0, Side::Middle, WHITE, 0.92);
        let side = 408.0 * self.a.cover;
        let (cx, cy) = (W / 2.0, 312.0);
        for k in 0..5 {
            let o = 16.0 - k as f32 * 3.0;
            c.rrect(cx - side / 2.0 - o, cy - side / 2.0 - o + 10.0, side + 2.0 * o, side + 2.0 * o, 12.0 + o, 0, 0.055);
        }
        cover(c, self.song_art(true).as_ref(), &Lead::Note, cx - side / 2.0, cy - side / 2.0, side, 12.0);
        let over = c.width(&track.title, Face::Strong, 29.0) - 364.0;
        if over > 0.0 && self.a.play_in >= 1.0 {
            // to its end and back, resting at both
            let way = over / 38.0;
            let at = self.a.song.1 % (2.0 * way + 5.0);
            let gone = if at < 2.5 { 0.0 } else if at < 2.5 + way { at - 2.5 } else if at < 5.0 + way { way } else { 5.0 + 2.0 * way - at };
            c.clip(50.0, 526.0, 368.0, 46.0);
            c.text(&track.title, 52.0 - gone * 38.0, 530.0, 380.0 + over, 38.0, Face::Strong, 29.0, Side::Left, WHITE, 1.0);
            c.unclip();
        } else {
            c.text(&track.title, 52.0, 530.0, 364.0, 38.0, Face::Strong, 29.0, Side::Left, WHITE, 1.0);
        }
        c.text(&track.artist, 52.0, 567.0, 364.0, 28.0, Face::Text, 21.0, Side::Left, 0xcfcfcf, 1.0);
        c.heart(454.0, 556.0, 32.0, if track.liked { GREEN } else { WHITE }, 1.0, track.liked);

        let at = self.m.control();
        let pos = track.pos_now(self.now);
        let slide = |c: &Canvas, x: f32, y: f32, w: f32, part: f32, on: bool| {
            let part = part.clamp(0.0, 1.0);
            c.rrect(x, y - 2.5, w, 5.0, 2.5, WHITE, 0.28);
            c.rrect(x, y - 2.5, w * part, 5.0, 2.5, if on { GREEN } else { WHITE }, 1.0);
            c.dot(x + w * part, y, if on { 9.0 } else { 6.0 }, WHITE, 1.0);
        };
        slide(c, 54.0, 633.0, 404.0, pos / track.len.max(1.0), at == Control::Seek);
        c.text(&clock(pos), 52.0, 654.0, 90.0, 22.0, Face::Text, 16.5, Side::Left, DIM, 1.0);
        c.text(&clock(track.len), W - 142.0, 654.0, 90.0, 22.0, Face::Text, 16.5, Side::Right, DIM, 1.0);

        let y = 712.0;
        let lit = |on: bool| if on { GREEN } else { WHITE };
        icon(c, &Lead::Shuffle, BUTTONS[0], y, 1.65, lit(track.shuffle), 1.0);
        icon(c, &Lead::Back, BUTTONS[1], y, 2.0, WHITE, 1.0);
        c.dot(BUTTONS[2], y, 38.0, WHITE, 1.0);
        icon(c, &Lead::Play, BUTTONS[2], y, 2.1, 0x000000, 1.0 - self.a.play);
        icon(c, &Lead::Pause, BUTTONS[2], y, 2.1, 0x000000, self.a.play);
        icon(c, &Lead::Next, BUTTONS[3], y, 2.0, WHITE, 1.0);
        icon(c, &Lead::Repeat, BUTTONS[4], y, 1.65, lit(track.repeat != Repeat::Off), 1.0);
        for (on, x) in [(track.shuffle, BUTTONS[0]), (track.repeat != Repeat::Off, BUTTONS[4])] {
            if on {
                c.dot(x, y + 22.0, 2.6, GREEN, 1.0);
            }
        }
        if track.repeat == Repeat::One {
            c.dot(BUTTONS[4] + 13.0, y - 13.0, 9.0, GREEN, 1.0);
            c.text("1", BUTTONS[4] + 3.0, y - 23.5, 20.0, 20.0, Face::Strong, 14.0, Side::Middle, 0x000000, 1.0);
        }
        icon(c, &Lead::Volume, 66.0, 806.0, 1.35, DIM, 1.0);
        slide(c, 94.0, 806.0, 364.0, f32::from(self.m.volume) / 100.0, at == Control::Volume);
        if self.a.place.0 == 10 && matches!(at, Control::Heart | Control::Buttons) {
            self.focus(c, 0.0, 0.0);
        }
        c.dy = 0.0;
    }

    fn closed(&self, c: &mut Canvas) {
        c.picture(self.logo, W / 2.0 - 70.0, 250.0, 140.0, 0.0, 1.0);
        if !self.m.known {
            return;
        }
        c.text(if self.m.starting { "Opening Spotify\u{2026}" } else { "Spotify is closed" }, LEFT, 420.0, W - 2.0 * LEFT, 44.0, Face::Strong, 29.0, Side::Middle, WHITE, 1.0);
        if self.m.starting {
            for k in 0..3 {
                let a = 0.3 + 0.7 * (0.5 + 0.5 * (self.a.time * 6.0 - k as f32 * 0.9).sin());
                c.dot(W / 2.0 - 22.0 + k as f32 * 22.0, 510.0, 5.5, GREEN, a);
            }
        } else {
            c.rrect(W / 2.0 - 110.0, 490.0, 220.0, 62.0, 31.0, GREEN, 1.0);
            c.text("Open", W / 2.0 - 110.0, 490.0, 220.0, 62.0, Face::Strong, 24.0, Side::Middle, 0x000000, 1.0);
            c.outline(c.round_path(W / 2.0 - 115.0, 485.0, 230.0, 72.0, 36.0), WHITE, 0.9, 2.4);
        }
    }

    fn all(&self, c: &mut Canvas) {
        (c.dx, c.dy) = (0.0, 0.0);
        c.rrect(0.0, 0.0, W + 1.0, H, 0.0, GROUND, 1.0);
        if self.m.up {
            if self.a.play_in < 1.0 {
                if self.a.list_in < 1.0 {
                    self.page(c);
                }
                if let Some(l) = self.a.list.filter(|_| self.a.list_in > 0.0) {
                    self.list(c, l);
                }
                self.bottom(c);
                if self.a.keys_in > 0.0 {
                    self.letters(c);
                }
            }
            if self.a.play_in > 0.0 {
                self.player(c);
            }
        } else {
            self.closed(c);
        }
        if let Some((h, min, whole)) = self.m.clock {
            let text = if whole { format!("{h:02}:{min:02}") } else { format!("{}:{min:02}", (h + 11) % 12 + 1) };
            c.text(&text, 34.0, 12.0, 100.0, 28.0, Face::Strong, 18.5, Side::Left, WHITE, 1.0);
        }
        if self.a.toast_in > 0.0 {
            let w = (c.width(&self.m.toast.1, Face::Strong, 19.0) + 44.0).min(W - 40.0);
            let y = 690.0 + (1.0 - ease(self.a.toast_in)) * 16.0;
            c.rrect((W - w) / 2.0, y - 50.0, w, 46.0, 23.0, WHITE, self.a.toast_in);
            c.text(&self.m.toast.1, (W - w) / 2.0 + 20.0, y - 50.0, w - 40.0, 46.0, Face::Strong, 19.0, Side::Middle, 0x121212, self.a.toast_in);
        }
        let dark = 1.0 - ease(self.a.appear);
        c.rrect(0.0, 0.0, W + 1.0, H, 0.0, 0, dark);
    }
}

fn glass(c: &Canvas, cx: f32, cy: f32, r: f32, colour: Rgb, a: f32, wide: f32) {
    c.outline(c.circle(cx, cy, r), colour, a, wide);
    c.line(cx + r * 0.75, cy + r * 0.75, cx + r * 1.5, cy + r * 1.5, colour, a, wide);
}

fn person(c: &Canvas, cx: f32, cy: f32, colour: Rgb) {
    c.dot(cx, cy - 7.0, 7.0, colour, 1.0);
    c.fill(c.round_path(cx - 13.0, cy + 3.0, 26.0, 13.0, 10.0), colour, 1.0);
}

pub struct Artist {
    paint: Painter,
    logo: Pixmap,
    wide: Vec<u8>,
    pub screen: Vec<u8>,
}

impl Artist {
    pub fn new() -> Option<Artist> {
        Some(Artist { paint: Painter::new()?, logo: logo()?, wide: vec![0; WIDE * SCREEN.1 * 4], screen: vec![0; SCREEN.0 * SCREEN.1 * 4] })
    }

    pub fn draw(&mut self, m: &Model, a: &Anim, covers: &Mutex<Covers>, now: Instant) {
        let f = Frame { m, a, covers, logo: &self.logo, now };
        on_canvas(&self.paint, &mut self.wide, (WIDE as i32, SCREEN.1 as i32), S, false, |c| f.all(c));
        squeeze(&self.wide, &mut self.screen);
    }
}

/// The logo for the app's tile and its start page.
pub fn logo() -> Option<Pixmap> {
    Pixmap::decode_png(include_bytes!("../../assets/spotify.png")).ok()
}

/// Every new pixel is the mean of the old ones it lies over.
fn squeeze(from: &[u8], to: &mut [u8]) {
    let n = SCREEN.0;
    // for each: the first old pixel, and 8-bit weights of it and the next two
    let parts: Vec<(usize, [u32; 3])> = (0..n)
        .map(|k| {
            let (a, b) = (k as f32 * WIDE as f32 / n as f32, (k + 1) as f32 * WIDE as f32 / n as f32);
            let first = a as usize;
            let mut w = [0u32; 3];
            for (j, w) in w.iter_mut().enumerate() {
                let over = (b.min((first + j + 1) as f32) - a.max((first + j) as f32)).max(0.0);
                *w = (over / (b - a) * 256.0).round() as u32;
            }
            w[1] = 256 - w[0].min(256) - w[2];
            (first.min(WIDE - 3), if first > WIDE - 3 { [0, w[0], w[1] + w[2]] } else { w })
        })
        .collect();
    for (row, out) in from.chunks_exact(WIDE * 4).zip(to.chunks_exact_mut(n * 4)) {
        for ((first, w), px) in parts.iter().zip(out.chunks_exact_mut(4)) {
            for (ch, v) in px[..3].iter_mut().enumerate() {
                let o = first * 4 + ch;
                *v = ((u32::from(row[o]) * w[0] + u32::from(row[o + 4]) * w[1] + u32::from(row[o + 8]) * w[2]) >> 8) as u8;
            }
            px[3] = 255;
        }
    }
}

/// The colour of the song's cover.
pub fn accent(m: &Model, covers: &Mutex<Covers>) -> Option<Rgb> {
    let t = m.track.as_ref()?;
    lock(covers).get(std::slice::from_ref(&t.art), true).map(|a| a.0.accent)
}
