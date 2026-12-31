// What the phone app shows and where the player is in it. No game and no drawing here, so the tests can press on it.

use crate::spotify::{self, Item, Library, List, Track};
use pengvin_mod::phone::{PRESS_ACCEPT, PRESS_BACK, PRESS_DOWN, PRESS_FIRST, PRESS_LEFT, PRESS_RIGHT, PRESS_SECOND, PRESS_UP};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tab {
    #[default]
    Home,
    Search,
    Library,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Home, Tab::Search, Tab::Library];
}

/// What the presses go to on a tab: its page, the small player over the bar, or the bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Zone {
    #[default]
    Page,
    Mini,
    Bar,
}

/// Something that can be chosen.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Entry {
    Open(List),
    Item(List, usize),
    /// the words typed, looked up by Spotify itself
    Song,
    Artist,
}

/// A row of the home page.
#[derive(Clone, PartialEq, Debug)]
pub enum Row {
    Quick(Vec<Entry>),
    Shelf(List),
}

/// The rows of the player page, and its buttons.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Control {
    Heart,
    Seek,
    Buttons,
    Volume,
}
const CONTROLS: [Control; 4] = [Control::Heart, Control::Seek, Control::Buttons, Control::Volume];
pub const PLAY: usize = 2;

/// What the player asked for.
#[derive(Clone, PartialEq, Debug)]
pub enum Want {
    Play(List, usize),
    /// a list of songs from its start, or from anywhere when shuffled
    Whole(List),
    Search(&'static str, String),
    PlayPause,
    Next,
    Back,
    Seek(i32),
    Volume(i32),
    Shuffle,
    Repeat,
    Like,
    /// start Spotifast
    Start,
}

/// The letters for the pad.
pub const LETTERS: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjkl'", "zxcvbnmæøå"];
pub const COLUMNS: usize = 10;
/// Below them, and the columns each has: space, delete, done.
pub const LAST: [usize; 3] = [5, 2, 3];
const MOST_TYPED: usize = 48;
const MOST_FOUND: usize = 40;

#[derive(Clone, Default)]
pub struct Model {
    pub library: Library,
    pub track: Option<Arc<Track>>,
    /// Spotifast answers
    pub up: bool,
    /// it was asked at all
    pub known: bool,
    pub starting: bool,
    /// the phone's own volume, 0 to 100
    pub volume: u8,
    /// the game's: hours, minutes, and whether they go to 24
    pub clock: Option<(u8, u8, bool)>,
    /// where the music comes out
    pub output: &'static str,
    /// a short message, numbered
    pub toast: (u64, String),

    pub tab: Tab,
    pub zone: Zone,
    /// a list opened over the tab
    pub list: Option<List>,
    /// the player page is open, over everything
    pub playing: bool,
    pub home_row: usize,
    /// the chosen place in each row of the home page
    pub home_at: [usize; 12],
    pub shelf_at: usize,
    /// 0: the list's two buttons, then its songs
    pub list_at: usize,
    /// of those two: 0 shuffle, 1 play
    pub list_button: usize,
    pub typed: String,
    /// 0: the field, then what was found
    pub found_at: usize,
    pub found: Vec<Entry>,
    /// the letters for the pad are up, and the one chosen
    pub letters: bool,
    pub letter: (usize, usize),
    pub control: usize,
    pub button: usize,
    pub wants: Vec<Want>,
    /// goes up with everything that can change the picture
    pub version: u64,
    /// used with a pad last
    pub pad: bool,
}

pub fn home_rows(l: &Library) -> Vec<Row> {
    let mut quick: Vec<Entry> = [List::Liked, List::Top, List::Recent].into_iter().filter(|k| !l.get(*k).is_empty()).map(Entry::Open).collect();
    for list in [List::Playlists, List::MadeForYou, List::Mixes] {
        let room = 6usize.saturating_sub(quick.len());
        quick.extend((0..l.get(list).len().min(room)).map(|k| Entry::Item(list, k)));
    }
    let shelves = [List::Recent, List::MadeForYou, List::Mixes, List::Top, List::Artists, List::New];
    quick.chunks(2).map(|c| Row::Quick(c.to_vec())).chain(shelves.into_iter().filter(|k| !l.get(*k).is_empty()).map(Row::Shelf)).collect()
}

pub fn library_rows(l: &Library) -> Vec<Entry> {
    let lists = [List::Liked, List::Top, List::Recent].into_iter().filter(|k| !l.get(*k).is_empty()).map(Entry::Open);
    let items = [List::Playlists, List::Artists].into_iter().flat_map(|k| (0..l.get(k).len()).map(move |n| Entry::Item(k, n)));
    lists.chain(items).collect()
}

/// How well an item fits the words, smaller is better.
fn fits(i: &Item, words: &[String]) -> Option<u32> {
    let (title, sub) = (i.title.to_lowercase(), i.sub.to_lowercase());
    let mut worst = 0;
    for w in words {
        let begins = |s: &str| s.split(|c: char| !c.is_alphanumeric()).any(|p| p.starts_with(w.as_str()));
        worst = worst.max(match () {
            () if title.starts_with(w.as_str()) => 0,
            () if begins(&title) => 1,
            () if begins(&sub) => 2,
            () if title.contains(w.as_str()) => 3,
            () if sub.contains(w.as_str()) => 4,
            () => return None,
        });
    }
    Some(worst)
}

pub fn find(l: &Library, typed: &str) -> Vec<Entry> {
    let words: Vec<String> = typed.to_lowercase().split_whitespace().map(Into::into).collect();
    if words.is_empty() {
        return (0..l.get(List::Recent).len().min(MOST_FOUND)).map(|k| Entry::Item(List::Recent, k)).collect();
    }
    let mut seen = std::collections::HashSet::new();
    let mut all: Vec<(u32, usize, Entry)> = Vec::new();
    for (order, list) in [List::Playlists, List::Artists, List::Liked, List::Top, List::Recent, List::Mixes, List::MadeForYou, List::New].into_iter().enumerate() {
        for (k, i) in l.get(list).iter().enumerate() {
            if let Some(rank) = fits(i, &words)
                && seen.insert(i.uri.clone())
            {
                all.push((rank, order, Entry::Item(list, k)));
            }
        }
    }
    all.sort_by_key(|a| (a.0, a.1));
    [Entry::Song, Entry::Artist].into_iter().chain(all.into_iter().map(|a| a.2).take(MOST_FOUND)).collect()
}

fn step(at: &mut usize, by: i32, len: usize) -> bool {
    let to = at.saturating_add_signed(by as isize).min(len.saturating_sub(1));
    std::mem::replace(at, to) != to
}

impl Model {
    pub fn item(&self, e: Entry) -> Option<&Item> {
        match e {
            Entry::Item(l, k) => self.library.get(l).get(k),
            _ => None,
        }
    }

    /// This one is playing now.
    pub fn is_on(&self, e: Entry) -> bool {
        self.item(e).zip(self.track.as_ref()).is_some_and(|(i, t)| i.uri.starts_with("spotify:track:") && spotify::is(t, i))
    }

    pub fn say(&mut self, text: &str) {
        self.toast = (self.toast.0 + 1, text.into());
        self.version += 1;
    }

    /// What the game and Spotifast say now.
    #[allow(clippy::too_many_arguments)]
    pub fn news(&mut self, library: &Library, track: Option<&Arc<Track>>, up: bool, starting: bool, volume: u8, clock: Option<(u8, u8, bool)>, output: &'static str) {
        let same_track = match (&self.track, track) {
            // it is read again and again; only a jump in the song is news
            (Some(a), Some(b)) => {
                let look = |t: &Track| (t.playing, t.volume, t.shuffle, t.repeat, t.liked, t.len);
                a.same_song(b) && look(a) == look(b) && a.art == b.art && (a.pos_now(b.at) - b.pos).abs() < 1.0
            }
            (None, None) => true,
            _ => false,
        };
        if same_track {
            self.track = track.cloned();
        }
        if same_track && self.library.same(library) && (self.up, self.starting, self.volume, self.clock, self.output) == (up, starting, volume, clock, output) {
            return;
        }
        if !self.library.same(library) {
            self.library = library.clone();
            self.found = find(&self.library, &self.typed);
            self.settle();
        }
        self.track = track.cloned();
        (self.up, self.starting, self.volume, self.clock, self.output) = (up, starting, volume, clock, output);
        if self.track.is_none() {
            self.playing = false;
            if self.zone == Zone::Mini {
                self.zone = Zone::Bar;
            }
        }
        self.version += 1;
    }

    /// Nothing chosen that is no longer there.
    fn settle(&mut self) {
        let rows = home_rows(&self.library);
        self.home_row = self.home_row.min(rows.len().saturating_sub(1));
        for (k, row) in rows.iter().enumerate() {
            self.home_at[k] = self.home_at[k].min(self.width(row).saturating_sub(1));
        }
        self.shelf_at = self.shelf_at.min(library_rows(&self.library).len().saturating_sub(1));
        self.found_at = self.found_at.min(self.found.len());
        if let Some(l) = self.list {
            self.list_at = self.list_at.min(self.library.get(l).len());
        }
    }

    fn width(&self, row: &Row) -> usize {
        match row {
            Row::Quick(e) => e.len(),
            Row::Shelf(l) => self.library.get(*l).len(),
        }
    }

    pub fn opened(&mut self) {
        self.letters = false;
        self.version += 1;
    }

    /// Keys of a keyboard are letters now.
    pub fn typing(&self) -> bool {
        self.up && self.tab == Tab::Search && self.zone == Zone::Page && self.list.is_none() && !self.playing
    }

    fn retype(&mut self) {
        self.found = find(&self.library, &self.typed);
        self.found_at = 0;
        self.zone = Zone::Page;
        self.version += 1;
    }

    pub fn type_text(&mut self, text: &str) {
        let had = self.typed.chars().count();
        for c in text.chars().filter(|c| !c.is_control()).take(MOST_TYPED.saturating_sub(had)) {
            if c != ' ' || !self.typed.is_empty() && !self.typed.ends_with(' ') {
                self.typed.push(c);
            }
        }
        self.retype();
    }

    /// False: there was nothing to delete.
    pub fn delete(&mut self) -> bool {
        let had = self.typed.pop().is_some();
        if had {
            self.retype();
        }
        had
    }

    fn choose(&mut self, e: Entry) {
        match e {
            Entry::Open(l) => (self.list, self.list_at, self.list_button) = (Some(l), 0, 1),
            Entry::Item(l, k) => {
                if self.is_on(e) {
                    self.playing = true;
                    self.focus_play();
                } else {
                    self.wants.push(Want::Play(l, k));
                }
            }
            Entry::Song | Entry::Artist => {
                let words = self.typed.trim().to_owned();
                if !words.is_empty() {
                    self.wants.push(Want::Search(if e == Entry::Song { "track" } else { "artist" }, words));
                }
            }
        }
    }

    fn focus_play(&mut self) {
        (self.control, self.button) = (2, PLAY);
    }

    pub fn control(&self) -> Control {
        CONTROLS[self.control.min(3)]
    }

    pub fn go_tab(&mut self, by: i32) {
        let at = Tab::ALL.iter().position(|t| *t == self.tab).unwrap_or(0) as i32;
        self.set_tab(Tab::ALL[(at + by).rem_euclid(3) as usize]);
    }

    fn set_tab(&mut self, t: Tab) {
        if t != self.tab {
            (self.tab, self.letters) = (t, false);
            self.version += 1;
        }
    }

    /// The pad's shoulder buttons: between the tabs, or between songs on the pages over them.
    pub fn shoulder(&mut self, right: bool) {
        if !self.up {
            return;
        }
        if self.playing || self.list.is_some() {
            self.wants.push(if right { Want::Next } else { Want::Back });
        } else {
            self.go_tab(if right { 1 } else { -1 });
            self.zone = Zone::Page;
        }
        self.version += 1;
    }

    pub fn wheel(&mut self, notches: i32) {
        for _ in 0..notches.unsigned_abs().min(8) {
            if self.playing {
                self.wants.push(Want::Volume(if notches > 0 { 5 } else { -5 }));
            } else if self.zone == Zone::Page && !self.letters {
                self.press(if notches > 0 { PRESS_UP } else { PRESS_DOWN }, true);
                // the wheel stays on the page
                self.zone = Zone::Page;
            }
        }
        self.version += 1;
    }

    /// One press. False: a Back there is nothing left to go back from.
    pub fn press(&mut self, p: u32, again: bool) -> bool {
        self.version += 1;
        if !self.up {
            if p == PRESS_ACCEPT && self.known && !self.starting {
                self.wants.push(Want::Start);
            }
            return p != PRESS_BACK;
        }
        if again && p & (PRESS_UP | PRESS_DOWN | PRESS_LEFT | PRESS_RIGHT) == 0 {
            return true;
        }
        match p {
            PRESS_BACK => return self.back(),
            PRESS_FIRST if self.letters => {
                self.delete();
            }
            PRESS_SECOND if self.letters => self.type_text(" "),
            PRESS_FIRST => self.wants.push(Want::PlayPause),
            PRESS_SECOND if self.playing => self.wants.push(Want::Like),
            PRESS_SECOND => self.open_player(),
            _ if self.playing => self.on_player(p),
            _ if self.list.is_some() => self.on_list(p, again),
            _ if self.letters => self.on_letters(p),
            _ => match self.zone {
                Zone::Mini => self.on_mini(p),
                Zone::Bar => self.on_bar(p),
                Zone::Page => match self.tab {
                    Tab::Home => self.on_home(p, again),
                    Tab::Search => self.on_search(p, again),
                    Tab::Library => self.on_library(p, again),
                },
            },
        }
        true
    }

    fn back(&mut self) -> bool {
        if self.playing {
            self.playing = false;
        } else if self.list.is_some() {
            self.list = None;
        } else if self.letters {
            self.letters = false;
        } else if self.tab != Tab::Home {
            self.set_tab(Tab::Home);
            self.zone = Zone::Page;
        } else {
            return false;
        }
        true
    }

    fn open_player(&mut self) {
        if self.track.is_some() {
            self.playing = true;
            self.focus_play();
        }
    }

    /// Past the end of a page: the small player if there is one, else the bar. Not by holding the arrow.
    fn leave_down(&mut self, again: bool) {
        if !again {
            self.zone = if self.track.is_some() { Zone::Mini } else { Zone::Bar };
        }
    }

    fn on_mini(&mut self, p: u32) {
        match p {
            PRESS_UP => self.zone = Zone::Page,
            PRESS_DOWN => self.zone = Zone::Bar,
            PRESS_LEFT => self.wants.push(Want::Back),
            PRESS_RIGHT => self.wants.push(Want::Next),
            PRESS_ACCEPT => self.open_player(),
            _ => {}
        }
    }

    fn on_bar(&mut self, p: u32) {
        match p {
            PRESS_LEFT if self.tab != Tab::Home => self.go_tab(-1),
            PRESS_RIGHT if self.tab != Tab::Library => self.go_tab(1),
            PRESS_UP => self.zone = if self.track.is_some() { Zone::Mini } else { Zone::Page },
            PRESS_ACCEPT => {
                self.zone = Zone::Page;
                if self.tab == Tab::Search {
                    self.found_at = 0;
                    self.letters = self.pad;
                }
            }
            _ => {}
        }
    }

    fn on_home(&mut self, p: u32, again: bool) {
        let rows = home_rows(&self.library);
        let Some(row) = rows.get(self.home_row) else {
            return self.leave_down(again);
        };
        let wide = self.width(row);
        let at = self.home_at[self.home_row];
        match p {
            PRESS_UP if self.home_row == 0 => {
                if !again {
                    self.zone = Zone::Bar;
                }
            }
            PRESS_DOWN if self.home_row + 1 == rows.len() => self.leave_down(again),
            PRESS_UP | PRESS_DOWN => {
                self.home_row = if p == PRESS_UP { self.home_row - 1 } else { self.home_row + 1 };
                // straight up and down in the tiles of two
                if let (Row::Quick(_), Row::Quick(to)) = (row, &rows[self.home_row]) {
                    self.home_at[self.home_row] = at.min(to.len() - 1);
                }
            }
            PRESS_LEFT => {
                step(&mut self.home_at[self.home_row], -1, wide);
            }
            PRESS_RIGHT => {
                step(&mut self.home_at[self.home_row], 1, wide);
            }
            PRESS_ACCEPT => match row {
                Row::Quick(e) => self.choose(e[at.min(e.len() - 1)]),
                Row::Shelf(l) => self.choose(Entry::Item(*l, at)),
            },
            _ => {}
        }
    }

    fn on_library(&mut self, p: u32, again: bool) {
        let rows = library_rows(&self.library);
        match p {
            PRESS_UP if self.shelf_at == 0 && !again => self.zone = Zone::Bar,
            PRESS_DOWN if self.shelf_at + 1 >= rows.len() => self.leave_down(again),
            PRESS_UP | PRESS_DOWN => {
                step(&mut self.shelf_at, if p == PRESS_UP { -1 } else { 1 }, rows.len());
            }
            PRESS_ACCEPT => {
                if let Some(e) = rows.get(self.shelf_at) {
                    self.choose(*e);
                }
            }
            _ => {}
        }
    }

    fn on_search(&mut self, p: u32, again: bool) {
        match p {
            PRESS_UP if self.found_at == 0 && !again => self.zone = Zone::Bar,
            PRESS_DOWN if self.found_at >= self.found.len() => self.leave_down(again),
            PRESS_UP | PRESS_DOWN => {
                step(&mut self.found_at, if p == PRESS_UP { -1 } else { 1 }, self.found.len() + 1);
            }
            PRESS_ACCEPT if self.found_at == 0 => {
                if self.pad {
                    self.letters = true;
                } else if !self.found.is_empty() {
                    self.found_at = 1;
                }
            }
            PRESS_ACCEPT => self.choose(self.found[self.found_at - 1]),
            _ => {}
        }
    }

    fn on_letters(&mut self, p: u32) {
        let (row, col) = self.letter;
        let last = LETTERS.len();
        // which of the last row's keys a column is on, and the first column of each
        let wide = |col: usize| (0..LAST.len()).find(|k| col < LAST[..=*k].iter().sum()).unwrap_or(LAST.len() - 1);
        let first = |k: usize| LAST[..k].iter().sum::<usize>();
        match p {
            PRESS_UP => self.letter.0 = if row == 0 { last } else { row - 1 },
            PRESS_DOWN => self.letter.0 = if row == last { 0 } else { row + 1 },
            PRESS_LEFT | PRESS_RIGHT if row == last => {
                let to = (wide(col) as i32 + if p == PRESS_LEFT { -1 } else { 1 }).rem_euclid(LAST.len() as i32);
                self.letter.1 = first(to as usize);
            }
            PRESS_LEFT => self.letter.1 = (col + COLUMNS - 1) % COLUMNS,
            PRESS_RIGHT => self.letter.1 = (col + 1) % COLUMNS,
            PRESS_ACCEPT if row < last => {
                let c = LETTERS[row].chars().nth(col).unwrap_or(' ');
                self.type_text(&c.to_string());
            }
            PRESS_ACCEPT => match wide(col) {
                0 => self.type_text(" "),
                1 => {
                    self.delete();
                }
                _ => {
                    self.letters = false;
                    self.found_at = usize::from(!self.found.is_empty());
                }
            },
            _ => {}
        }
    }

    fn on_list(&mut self, p: u32, _again: bool) {
        let Some(l) = self.list else { return };
        let len = self.library.get(l).len();
        match p {
            PRESS_UP | PRESS_DOWN => {
                step(&mut self.list_at, if p == PRESS_UP { -1 } else { 1 }, len + 1);
            }
            PRESS_LEFT | PRESS_RIGHT if self.list_at == 0 => self.list_button = usize::from(p == PRESS_RIGHT),
            PRESS_ACCEPT if self.list_at == 0 && self.list_button == 0 => self.wants.push(Want::Shuffle),
            PRESS_ACCEPT if self.list_at == 0 => {
                let here = (0..len).any(|k| self.is_on(Entry::Item(l, k)));
                self.wants.push(if here { Want::PlayPause } else { Want::Whole(l) });
            }
            PRESS_ACCEPT => self.choose(Entry::Item(l, self.list_at - 1)),
            _ => {}
        }
    }

    fn on_player(&mut self, p: u32) {
        let by = if p == PRESS_LEFT { -1 } else { 1 };
        match (p, self.control()) {
            (PRESS_UP, _) => {
                step(&mut self.control, -1, CONTROLS.len());
            }
            (PRESS_DOWN, _) => {
                step(&mut self.control, 1, CONTROLS.len());
            }
            (PRESS_LEFT | PRESS_RIGHT, Control::Seek) => self.wants.push(Want::Seek(by * 10)),
            (PRESS_LEFT | PRESS_RIGHT, Control::Volume) => self.wants.push(Want::Volume(by * 5)),
            (PRESS_LEFT | PRESS_RIGHT, Control::Buttons) => {
                step(&mut self.button, by, 5);
            }
            (PRESS_ACCEPT, Control::Heart) => self.wants.push(Want::Like),
            (PRESS_ACCEPT, Control::Buttons) => self.wants.push([Want::Shuffle, Want::Back, Want::PlayPause, Want::Next, Want::Repeat][self.button].clone()),
            (PRESS_ACCEPT, _) => self.wants.push(Want::PlayPause),
            _ => {}
        }
    }
}
