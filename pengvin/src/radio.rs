// The radio menu: every song in the game sorted into stations, favourites, a queue, recently played songs,
// a search and a few settings. Works with a car radio and with earbuds/headphones on foot.
//
// Spotify, through the Spotifast app (spotify.rs), is one more station on the dial (station/), and the game plays
// its sound (sound.rs). If the game's code is not as expected, Spotifast plays through its own output instead
// and the game's radio is silenced meanwhile (`Way::Direct`).
//
// Keys (keys.rs): U opens and closes; the D-pad works too. Up/down (held = faster) and Page Up/Down move, right or Enter opens
// or plays, left goes back, Tab searches, Esc closes. F favourite, Q queue, N next, B back, R repeat,
// X shuffle, comma / full stop jump 10 s; for Spotify also P pause, + and - volume. While the menu is open its keys are kept from the game.
//
// How a song is started (game build 1.0.2.1, worked out from the game code):
// - a station's settings (+0x360) list its track lists (count +0x3c, 12-byte entries from +0x40);
//   a track list holds references to songs (type 0x0f objects: their id at +8, a name object at +0x10)
// - the station's next-song field (+0x630) takes any song's id, so a song plays on whatever station is on
// - the station reads that field when it lines up its next song, which it does as soon as a song starts.
//   So the mod fills the field and calls the game's own "end everything on this station" (0x24303a0, what
//   the game itself uses to move a station on): the station then has nothing lined up, reads the field and
//   starts the song. Both under the audio lock the game's script commands take.
// - if that code does not look as expected, the older way is used: fill the field and jump to the end of
//   the song, twice, because one song is always lined up already.

use crate::catalog::{Catalog, Song};
use crate::covers::Covers;
use crate::keys::{self, Key};
use crate::overlay::VIEW;
use crate::player::{Deck, Event, Heard, Player};
use crate::sound::{self, FOCUSED, PAUSED, POWERED, SELECTED, WHEEL, radio_on};
use crate::phone::{self, link::{self, Facts}, model::Want};
use crate::spotify::{self, Cmd, Item, List, Repeat, Track, Wish};
use crate::station::{self, STATION_KEY, Station};
use crate::store::{self, Saved};
use crate::ui::{self, Lead, Now, Row, View};
use crate::{call, game_base, log, native, read_bytes, read_u32, read_u64, write_u32};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const GET_PLAYER_RADIO_STATION_INDEX: u64 = 0x3F95_236C_1750_883B;
const GET_RADIO_STATION_NAME: u64 = 0xFB93_5746_4D71_35EA; // index -> station name hash
const GET_NUM_UNLOCKED_RADIO_STATIONS: u64 = 0xAF1F_E218_0E9D_F134;
// unnamed in the native list; worked out from the code
const CURRENT_TRACK_ID: u64 = 0x82C1_2348_BE8E_F532; // (station hash) -> playing song id
const TRACK_POSITION: u64 = 0x9F04_FC8D_DB7D_C4CA; // (station hash) -> seconds into the song
const TRACK_LENGTH: u64 = 0xBD16_1DCE_A282_7A85; // (station hash) -> song length in seconds
const SEEK: u64 = 0xB5F3_6A82_7459_0B89; // (station hash, float seconds) -> bool

const SCRIPTED_CAR_RADIO: u64 = 0x6212_21D1_2B11_A7C3; // () -> a mission plays its own song in the car
const PLAYER_PED_ID: u64 = 0x6471_F11F_F69D_8A77; // () -> two words
const GET_VEHICLE_PED_IS_USING: u64 = 0xE5D1_5782_9F6B_52FE; // (ped, 0) -> two words

const CLOCK_HOURS: u64 = 0x3D4E_6E66_37D3_0DF7;
const CLOCK_MINUTES: u64 = 0x47DC_2440_B1E9_DDCE;
const CLOCK_BY_24: u64 = 0xCBA0_BB22_FE88_30DF; // () -> the player has the clock go to 24

pub const NEEDED: [(&str, u64); 10] = [
    ("GET_PLAYER_RADIO_STATION_INDEX", GET_PLAYER_RADIO_STATION_INDEX),
    ("GET_RADIO_STATION_NAME", GET_RADIO_STATION_NAME),
    ("GET_NUM_UNLOCKED_RADIO_STATIONS", GET_NUM_UNLOCKED_RADIO_STATIONS),
    ("current song (0x82C1)", CURRENT_TRACK_ID),
    ("song position (0x9F04)", TRACK_POSITION),
    ("song length (0xBD16)", TRACK_LENGTH),
    ("seek (0xB5F3)", SEEK),
    ("mission song in the car (0x6212)", SCRIPTED_CAR_RADIO),
    ("PLAYER_PED_ID", PLAYER_PED_ID),
    ("GET_VEHICLE_PED_IS_USING", GET_VEHICLE_PED_IS_USING),
];

const RADIO_MGR: u64 = 0x0AB5_CDF8;
const FIND_STATION: u64 = 0x009C_9040; // (radio manager, station hash) -> station or null
const STATION_CFG: u64 = 0x360;
const STATION_NEXT_SONG: u64 = 0x630;
const RESOLVE_REF: u64 = 0x0508_6440; // (ref, &type_out, type or -1) -> object or null
const T_SONG: u32 = 0x0f;
const T_TRACKLIST: u32 = 0x11;
const T_NAME: u32 = 0x0c;

const END_ALL: u64 = 0x0243_03A0; // (station): ends every song on it, playing or lined up
const AUDIO_LOCK: u64 = 0x0AAD_44E0;
const LOCK: u64 = 0x0000_4B40; // (lock)
const UNLOCK: u64 = 0x04D9_DAB0; // (lock)
/// What that code starts with. LOCK's first 5 bytes are left out: Larp More Better puts its own jump there.
pub const EXPECT_CODE: [(u64, &[u8]); 3] = [
    (END_ALL, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8d, 0xb1, 0x58, 0x01, 0x00, 0x00, 0x48, 0x89, 0xcf]),
    (LOCK + 5, &[0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x8b, 0x69, 0x1c]),
    (UNLOCK, &[0x48, 0x8b, 0x01, 0xff, 0x49, 0x10, 0x75]),
];
static DIRECT: AtomicBool = AtomicBool::new(false);

/// Looks at the game code the quick start needs. Returns a line for the log.
pub fn check_game() -> &'static str {
    let ok = EXPECT_CODE.iter().all(|(at, want)| read_bytes(game_base() + at, want.len()).is_some_and(|b| b == *want));
    DIRECT.store(ok, Ordering::SeqCst);
    if ok { "songs start directly" } else { "the game's song code looks different: starting songs by skipping" }
}

// ---- silencing the game's radio while Spotify is on it ----

/// The game's volume code: slider (0..10) of a kind of sound, times the master slider. It reads both every
/// frame from a working copy of the settings, which the game never saves from; kind 1 is the radio.
pub const VOLUME_CODE: (u64, &[u8]) = (0x053A_58C0, &[0x89, 0xc8, 0x48, 0x8d, 0x15, 0xcb, 0x05, 0xb7, 0x04, 0x8b, 0x04, 0x82, 0xc4, 0xe1, 0xfa, 0x2a, 0xc0]);
const RADIO_SLIDER: u64 = 0x09F1_5E98;
const NOT_MUTED: u32 = u32::MAX;
/// What the slider was at before it was set to 0.
static SLIDER: AtomicU32 = AtomicU32::new(NOT_MUTED);

fn can_mute() -> bool {
    read_bytes(game_base() + VOLUME_CODE.0, VOLUME_CODE.1.len()).is_some_and(|b| b == VOLUME_CODE.1)
        && read_u32(game_base() + RADIO_SLIDER).is_some_and(|v| v <= 10)
}

/// Any thread. Asked for every frame, so a slider moved in the pause menu is noticed.
pub fn mute(on: bool) {
    let at = game_base() + RADIO_SLIDER;
    let was = SLIDER.load(Ordering::Acquire);
    if !on && was == NOT_MUTED {
        return;
    }
    let Some(v) = read_u32(at) else { return };
    if on {
        if v != 0 && v <= 10 && write_u32(at, 0) {
            SLIDER.store(v, Ordering::Release);
        }
    } else {
        // not 0: the player has moved the slider meanwhile, and that counts
        if v == 0 {
            write_u32(at, was);
        }
        SLIDER.store(NOT_MUTED, Ordering::Release);
    }
}

// ---- reading the game's radio ----

fn resolve_ref(r: u32) -> (u64, u32) {
    if r & 0xff00_0000 != 0 || r < 0x1000 {
        return (0, 0);
    }
    let mut ty = 0u32;
    let o = call(RESOLVE_REF, &[u64::from(r), &raw mut ty as u64, 0xffff_ffff]).unwrap_or(0);
    (o, ty)
}

fn station_obj(hash: u32) -> u64 {
    let mgr = read_u64(game_base() + RADIO_MGR).unwrap_or(0);
    if mgr == 0 || hash == 0 {
        return 0;
    }
    call(FIND_STATION, &[mgr, u64::from(hash)]).unwrap_or(0)
}

/// "BLOW_THE_HOUSE_DOWN" -> "Blow The House Down"
fn pretty(raw: &str) -> String {
    raw.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| w[..1].to_uppercase() + &w[1..].to_lowercase())
        .collect::<Vec<_>>()
        .join(" ")
}

fn song_name(song: u64) -> Option<String> {
    let (o, t) = resolve_ref(read_u32(song + 0x10)?);
    if o == 0 || t != T_NAME {
        return None;
    }
    let b = read_bytes(o + 0xc, 0x60)?;
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    let s = std::str::from_utf8(&b[..end]).ok()?.trim();
    (s.len() >= 2 && s.chars().all(|c| c.is_ascii_graphic() || c == ' ')).then(|| pretty(s))
}

/// The named songs in a station's track lists: (song id, name).
fn station_songs(hash: u32) -> Vec<(u32, String)> {
    let so = station_obj(hash);
    let cfg = if so == 0 { 0 } else { read_u64(so + STATION_CFG).unwrap_or(0) };
    if cfg == 0 {
        return Vec::new();
    }
    let count = read_u32(cfg + 0x3c).unwrap_or(0).min(400);
    let mut out = Vec::new();
    for k in 0..u64::from(count) {
        let (list, t) = resolve_ref(read_u32(cfg + 0x40 + k * 12).unwrap_or(0));
        if list == 0 || t != T_TRACKLIST {
            continue;
        }
        let Some(b) = read_bytes(list, 0x800) else { continue };
        for c in b.chunks_exact(4).skip(2) {
            let (song, t) = resolve_ref(u32::from_le_bytes(c.try_into().unwrap()));
            if song != 0
                && t == T_SONG
                && let (Some(id), Some(name)) = (read_u32(song + 8), song_name(song))
            {
                out.push((id, name));
            }
        }
    }
    out
}

fn whole(id: u64, station: u32) -> u32 {
    native(id, &[u64::from(station)]).map_or(0, |r| r[0] as u32)
}

fn number(id: u64, station: u32) -> f32 {
    let f = f32::from_bits(whole(id, station));
    if f.is_finite() { f } else { 0.0 }
}

struct Game;

impl Deck for Game {
    fn start(&mut self, station: u32, song: u32) -> bool {
        if !DIRECT.load(Ordering::Relaxed) {
            return false;
        }
        let base = game_base();
        if call(LOCK, &[base + AUDIO_LOCK]).is_none() {
            DIRECT.store(false, Ordering::Relaxed);
            return false;
        }
        let so = station_obj(station);
        if so != 0 {
            write_u32(so + STATION_NEXT_SONG, song);
            call(END_ALL, &[so]);
        }
        call(UNLOCK, &[base + AUDIO_LOCK]);
        log(&format!("  start {song:#010x} on station {station:#010x}{}", if so == 0 { ": station not found" } else { "" }));
        so != 0
    }

    fn skip(&mut self, station: u32, song: u32) -> bool {
        let so = station_obj(station);
        if so == 0 {
            return false;
        }
        write_u32(so + STATION_NEXT_SONG, song);
        let len = number(TRACK_LENGTH, station);
        let ok = self.seek(station, (len - 0.4).max(0.0));
        log(&format!("  skip to the end of {:#010x} ({len:.0} s): {ok}", whole(CURRENT_TRACK_ID, station)));
        ok
    }

    fn seek(&mut self, station: u32, seconds: f32) -> bool {
        native(SEEK, &[u64::from(station), u64::from(seconds.max(0.0).to_bits())]).is_some_and(|r| r[0] & 0xff != 0)
    }
}

// ---- the menu ----

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Home,
    Station(usize),
    Favourites,
    Queue,
    Recent,
    Settings,
    Search,
    Spotify,
    SpotifyList(List),
}

/// The rows of the Spotify page.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Do {
    /// Spotify or the game's own radio
    Switch,
    Start,
    PlayPause,
    Next,
    Back,
    Open(List),
    Shuffle,
    Repeat,
    Volume,
}

/// Opened again within this time, the menu is where it was.
const REOPEN: Duration = Duration::from_secs(60);
/// The first row of the first page.
const SPOTIFY: usize = 0;
/// Rows above the stations on the first page.
pub const TOP: usize = 4;
const SETTINGS: usize = 5;
const PINK: u32 = 0xff5a8c;
const BLUE: u32 = 0x5ac8fa;
const AMBER: u32 = 0xffb454;
const GREY: u32 = 0xa79fb8;
const GREEN: u32 = 0x2fd67b;

/// How Spotify gets on the radio.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Way {
    #[default]
    None,
    /// it plays through its own output, and the game's radio is silenced
    Direct,
    /// it is a station
    Station,
}

/// The Spotify part of the menu.
#[derive(Default)]
pub struct Spotify {
    /// Spotify is on the radio instead of the game's songs
    pub on: bool,
    pub way: Way,
    /// tune the radio to this station (0: any of the game's)
    pub tune: Option<u32>,
    /// asked to tune: to Spotify or away from it, and when
    pub asked: Option<(bool, Instant)>,
    /// that radio is to be switched on, too
    pub switch_on: link::Radio,
    /// a song of the game to play once the radio is on one of the game's stations
    after: Option<usize>,
    /// the game's station heard last
    game_station: u32,
    /// what the radio does, from station/
    pub flags: u32,
    pub state: spotify::State,
    /// what to tell the Spotify thread
    pub out: Vec<Cmd>,
    pub covers: Arc<Mutex<Covers>>,
    /// a mission plays its own song in the car
    pub scripted: bool,
    /// the car the player uses, and since when; to tell another station from another car
    pub car: ([u64; 2], Option<Instant>),
    station: u32,
    /// the song the pop-up was last shown for, and one waiting for its cover
    shown: Option<Arc<Track>>,
    waiting: Option<Instant>,
    told: u64,
}

impl Spotify {
    /// Spotify plays, or could: nothing else is to be heard on the radio.
    pub fn takes_over(&self) -> bool {
        self.on && self.way != Way::None && self.state.up && self.state.track.is_some() && !self.scripted
    }

    fn track(&self) -> Option<&Track> {
        self.state.track.as_deref()
    }

    /// Changes whenever a row could look different.
    fn look(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        (self.on, self.state.up, self.state.starting.is_some(), spotify::lock(&self.covers).version).hash(&mut h);
        List::ALL.map(|l| Arc::as_ptr(self.state.library.get(l)) as usize).hash(&mut h);
        if let Some(t) = self.track() {
            (t.playing, &t.title, &t.artist, t.volume, t.shuffle, t.repeat as u8, t.liked).hash(&mut h);
        }
        h.finish()
    }
}

/// Everything the menu knows; no game access, so the tests can press keys on it.
pub struct Menu {
    pub cat: Catalog,
    pub saved: Saved,
    pub open: bool,
    pub page: Page,
    pub selected: usize,
    /// pages to go back to, with their highlighted row
    trail: Vec<(Page, usize)>,
    pub typed: String,
    found: Vec<usize>,
    pub queue: VecDeque<usize>,
    /// songs shuffle picks from, and what is left of this round
    shuffle: Option<(Vec<usize>, Vec<usize>)>,
    pub player: Player,
    pub spotify: Spotify,
    heard: Option<Heard>,
    last_input: Instant,
    rolls: u64,
    save: bool,
    view: View,
    rows_for: Option<(Option<usize>, u64, u64, usize, bool, bool)>,
    version: u64,
    /// the songs on the page shown now
    list: Vec<usize>,
    /// used with the pad, not the keyboard
    pub pad: bool,
    /// the search page's letters for the pad: the one in the middle, and whether the D-pad turns them
    pub letter: usize,
    on_letters: bool,
    closed: Option<Instant>,
}

fn song_count(n: usize) -> String {
    if n == 1 { "1 song".into() } else { format!("{n} songs") }
}

impl Menu {
    pub fn new(saved: Saved, seed: u64) -> Menu {
        Menu {
            cat: Catalog::default(),
            saved,
            open: false,
            page: Page::Home,
            selected: 0,
            trail: Vec::new(),
            typed: String::new(),
            found: Vec::new(),
            queue: VecDeque::new(),
            shuffle: None,
            player: Player::default(),
            spotify: Spotify::default(),
            heard: None,
            last_input: Instant::now(),
            rolls: seed | 1,
            save: false,
            view: View::default(),
            rows_for: None,
            version: 0,
            list: Vec::new(),
            pad: false,
            letter: 0,
            on_letters: false,
            closed: None,
        }
    }

    pub fn set_catalog(&mut self, cat: Catalog) {
        // queue and shuffle hold positions in the old list
        let ids = |v: &VecDeque<usize>, c: &Catalog| v.iter().map(|&n| c.songs[n].id).collect::<Vec<_>>();
        let queue = ids(&self.queue, &self.cat);
        self.queue = queue.iter().filter_map(|id| cat.by_id.get(id).copied()).collect();
        let moved = |v: Vec<usize>, old: &Catalog| v.into_iter().filter_map(|n| cat.by_id.get(&old.songs[n].id).copied()).collect::<Vec<_>>();
        self.shuffle = self.shuffle.take().map(|(all, left)| (moved(all, &self.cat), moved(left, &self.cat))).filter(|s| !s.0.is_empty());
        self.cat = cat;
        self.found.clear();
        self.go_home();
        self.bump();
    }

    /// Something shown has changed.
    fn bump(&mut self) {
        self.version += 1;
        self.list = self.songs(self.page);
    }

    fn by_key(&self, keys: &[String]) -> Vec<usize> {
        keys.iter().filter_map(|k| self.cat.songs.iter().position(|s| s.key == *k)).collect()
    }

    /// The songs on a page, in order.
    pub fn songs(&self, page: Page) -> Vec<usize> {
        match page {
            Page::Station(g) => self.cat.groups.get(g).map_or_else(Vec::new, |g| g.songs.clone()),
            Page::Favourites => {
                let mut v = self.by_key(&self.saved.favourites);
                v.sort_by_cached_key(|&n| self.cat.songs[n].title.to_lowercase());
                v
            }
            Page::Queue => self.queue.iter().copied().collect(),
            Page::Recent => self.by_key(&self.saved.recent),
            Page::Search => self.found.clone(),
            Page::Home | Page::Settings | Page::Spotify | Page::SpotifyList(_) => Vec::new(),
        }
    }

    fn len(&self) -> usize {
        match self.page {
            Page::Home => TOP + self.cat.groups.len() + 1,
            Page::Settings => SETTINGS,
            Page::Spotify => self.controls().len(),
            Page::SpotifyList(l) => self.spotify.state.library.get(l).len(),
            Page::Search => self.list.len() + self.asks().len(),
            _ => self.list.len(),
        }
    }

    pub fn playing(&self) -> Option<usize> {
        let id = self.player.starting().or(self.heard.map(|h| h.song))?;
        self.cat.by_id.get(&id).copied()
    }

    fn notice(&mut self, text: impl Into<Arc<str>>) {
        let id = self.view.notice.as_ref().map_or(1, |n| n.0 + 1);
        self.view.notice = Some((id, text.into()));
    }

    fn enter(&mut self, page: Page) {
        self.trail.push((self.page, self.selected));
        self.show(page, 0, true);
        if let Page::SpotifyList(l) = page {
            self.selected = self.now_in(l).unwrap_or(0);
        } else if let Some(n) = self.playing() {
            self.selected = self.list.iter().position(|&s| s == n).unwrap_or(0);
        }
    }

    fn show(&mut self, page: Page, selected: usize, forward: bool) {
        self.page = page;
        self.view.page += 1;
        self.view.forward = forward;
        self.bump();
        self.selected = selected.min(self.len().saturating_sub(1));
    }

    fn go_home(&mut self) {
        self.trail.clear();
        self.typed.clear();
        let at = if self.spotify.on { SPOTIFY } else { self.playing().and_then(|n| self.cat.home(n)).map_or(TOP, |g| g + TOP) };
        self.show(Page::Home, at, false);
    }

    /// Back a page; false when already on the first one.
    fn back(&mut self) -> bool {
        let Some((p, s)) = self.trail.pop() else { return false };
        self.show(p, s, false);
        true
    }

    pub fn set_open(&mut self, open: bool, now: Instant) {
        self.open = open;
        self.last_input = now;
        if !open {
            self.closed = Some(now);
        } else if self.page == Page::Search || !self.closed.is_some_and(|t| now.saturating_duration_since(t) < REOPEN) {
            self.go_home();
        }
    }

    fn step(&mut self, by: i64, wrap: bool) {
        let n = self.len() as i64;
        if n > 0 {
            let to = self.selected as i64 + by;
            self.selected = if wrap { to.rem_euclid(n) } else { to.clamp(0, n - 1) } as usize;
        }
    }

    fn chosen(&self) -> Option<usize> {
        self.list.get(self.selected.checked_sub(self.asks_before())?).copied()
    }

    // ---- Spotify ----

    /// The rows of the Spotify page, as things are now.
    pub fn controls(&self) -> Vec<Do> {
        let s = &self.spotify;
        if !s.state.up {
            return vec![Do::Start];
        }
        let mut v = vec![Do::Switch];
        if s.on && s.track().is_some() {
            v.extend([Do::PlayPause, Do::Next, Do::Back]);
        }
        v.extend(List::ALL.into_iter().filter(|l| !s.state.library.get(*l).is_empty()).map(Do::Open));
        if s.track().is_some() {
            v.extend([Do::Shuffle, Do::Repeat]);
            // a station is as loud as the game's radio slider says
            if s.way == Way::Direct {
                v.push(Do::Volume);
            }
        }
        v
    }

    /// The searches offered on Spotify for the words typed: what to look for, and the row.
    fn asks(&self) -> &'static [(&'static str, &'static str)] {
        if self.spotify.state.up && self.spotify.way != Way::None && !self.typed.trim().is_empty() { &[("track", "Best matching song"), ("artist", "Best matching artist")] } else { &[] }
    }

    /// Those rows come first while Spotify is on, else after the game's songs.
    fn asks_before(&self) -> usize {
        if self.page == Page::Search && self.spotify.on { self.asks().len() } else { 0 }
    }

    fn chosen_ask(&self) -> Option<&'static str> {
        if self.page != Page::Search {
            return None;
        }
        let first = if self.spotify.on { 0 } else { self.list.len() };
        self.asks().get(self.selected.checked_sub(first)?).map(|a| a.0)
    }

    /// The row of a list that is playing.
    fn now_in(&self, l: List) -> Option<usize> {
        let t = self.spotify.track().filter(|_| self.spotify.on)?;
        let items = self.spotify.state.library.get(l);
        items.iter().position(|i| l.is_songs() && *i.title == *t.title && *i.sub == *t.artist)
    }

    fn spotify_on(&mut self) -> bool {
        if self.spotify.way == Way::None {
            self.notice("Spotify can't be put on this radio");
            return false;
        }
        if self.spotify.way == Way::Station {
            if !self.spotify.on {
                self.tune(STATION_KEY);
            }
            return true;
        }
        if !self.spotify.on {
            self.spotify.on = true;
            self.spotify.shown = None;
            log("spotify is on the radio");
            (self.saved.spotify, self.save) = (true, true);
        }
        true
    }

    /// Asks the radio to change station; `spotify_frame` sees it happen.
    fn tune(&mut self, station: u32) {
        let now = self.heard.map_or_else(Instant::now, |h| h.now);
        self.spotify.tune = Some(station);
        self.spotify.asked = Some((station == STATION_KEY, now));
    }

    fn spotify_off(&mut self, why: &str) {
        if self.spotify.way == Way::Station {
            if self.spotify.on {
                self.tune(self.spotify.game_station);
            }
        } else if self.spotify.on {
            self.spotify.on = false;
            log(&format!("the game's radio again: {why}"));
            (self.saved.spotify, self.save) = (false, true);
        }
    }

    fn tell(&mut self, c: Cmd) {
        self.spotify.out.push(c);
    }

    fn control(&mut self) {
        let Some(&d) = self.controls().get(self.selected) else { return };
        match d {
            Do::Switch if self.spotify.on => self.spotify_off("switched off"),
            Do::Switch => {
                self.spotify_on();
            }
            Do::Start => {
                if self.spotify.state.starting.is_none() && self.spotify_on() {
                    self.tell(Cmd::Start);
                }
            }
            Do::PlayPause => self.tell(Cmd::PlayPause),
            Do::Next => self.tell(Cmd::Next),
            Do::Back => self.tell(Cmd::Back),
            Do::Open(l) => self.enter(Page::SpotifyList(l)),
            Do::Shuffle => self.tell(Cmd::Shuffle),
            Do::Repeat => self.tell(Cmd::Repeat),
            Do::Volume => {
                let v = self.spotify.track().map_or(100, |t| i32::from(t.volume));
                self.tell(Cmd::Volume(if v >= 100 { -90 } else { 10 }));
            }
        }
    }

    fn pick(&mut self, l: List) {
        let items = self.spotify.state.library.get(l).clone();
        let Some(i) = items.get(self.selected) else { return };
        let title = i.title.clone();
        if self.spotify_on() {
            self.notice(format!("Playing {title}"));
            let at = self.selected;
            self.tell(Cmd::Play(items, at, l.is_songs()));
        }
    }

    fn search_spotify(&mut self, kind: &'static str) {
        if self.spotify_on() {
            self.notice("Searching Spotify\u{2026}");
            let words = self.typed.trim().to_owned();
            self.tell(Cmd::Search(kind, words));
        }
    }

    /// The menu's one-letter keys while Spotify is on. False: not a key for Spotify.
    fn spotify_key(&mut self, c: char) -> bool {
        if !self.spotify.on {
            return false;
        }
        match c {
            // a song of the game is still marked as one
            'f' if self.chosen().is_some() => return false,
            'f' => {
                if let Some(t) = self.spotify.track() {
                    let text = format!("{}: {}", if t.liked { "Removed from liked songs" } else { "Added to liked songs" }, t.title);
                    self.notice(text);
                    self.tell(Cmd::Like);
                }
            }
            'p' => self.tell(Cmd::PlayPause),
            'n' => self.tell(Cmd::Next),
            'b' => self.tell(Cmd::Back),
            'x' => {
                if let Some(t) = self.spotify.track() {
                    let text = if t.shuffle { "Shuffle off" } else { "Shuffle on" };
                    self.notice(text);
                    self.tell(Cmd::Shuffle);
                }
            }
            'r' => {
                if let Some(t) = self.spotify.track() {
                    let text = match t.repeat {
                        Repeat::Off => "Repeating all",
                        Repeat::All => "Repeating this song",
                        Repeat::One => "Repeat off",
                    };
                    self.notice(text);
                    self.tell(Cmd::Repeat);
                }
            }
            ',' => self.tell(Cmd::Seek(-10)),
            '.' => self.tell(Cmd::Seek(10)),
            '+' | '-' if self.spotify.way == Way::Station => {}
            '+' | '-' => {
                if let Some(t) = self.spotify.track() {
                    let by = if c == '+' { 5 } else { -5 };
                    let text = format!("Volume {} %", (i32::from(t.volume) + by).clamp(0, 100));
                    self.notice(text);
                    self.tell(Cmd::Volume(by));
                }
            }
            _ => return false,
        }
        true
    }

    /// The song Spotify plays, for the card and the pop-up.
    fn spotify_card(&self, now: Instant) -> Option<Now> {
        let t = self.spotify.track()?;
        let art = spotify::lock(&self.spotify.covers).get(std::slice::from_ref(&t.art), true);
        Some(Now {
            title: t.title.as_str().into(),
            artist: t.artist.as_str().into(),
            station: "Spotify".into(),
            initials: "S".into(),
            accent: art.as_ref().map_or(GREEN, |a| a.0.accent),
            pos: t.pos_now(now),
            len: t.len,
            fav: t.liked,
            art,
            paused: !t.playing,
        })
    }

    /// Station changes, pop-ups and messages while Spotify is on.
    fn spotify_frame(&mut self, h: &Heard) {
        let before = std::mem::replace(&mut self.spotify.station, h.station);
        if let Some((id, text)) = self.spotify.state.notice
            && id != self.spotify.told
        {
            self.spotify.told = id;
            self.notice(text);
        }
        if self.spotify.way == Way::Station {
            self.station_frame(h);
        }
        if !self.spotify.on {
            return;
        }
        // tuned to another station in the same car: the player wants the game's radio
        let settled = self.spotify.way == Way::Direct && self.spotify.car.1.is_none_or(|t| h.now.saturating_duration_since(t) > Duration::from_secs(8));
        if before != 0 && h.station != 0 && before != h.station && settled {
            self.spotify_off("another station was picked");
            return;
        }
        let Some(t) = self.spotify.state.track.clone().filter(|t| t.playing && h.station != 0 && self.spotify.takes_over()) else { return };
        if self.spotify.shown.as_ref().is_none_or(|s| !s.same_song(&t)) {
            self.spotify.shown = Some(t.clone());
            self.spotify.waiting = Some(h.now + Duration::from_millis(1500));
        }
        if let Some(until) = self.spotify.waiting {
            // the cover may still be on its way
            let card = self.spotify_card(h.now);
            let ready = card.as_ref().is_some_and(|c| c.art.is_some()) || spotify::lock(&self.spotify.covers).hopeless(&t.art, true);
            if ready || h.now >= until {
                self.spotify.waiting = None;
                if self.saved.popups && !self.open && let Some(c) = card {
                    self.popup(c);
                }
            }
        }
    }

    /// Spotify is a station like any other: on when the radio is tuned to it.
    fn station_frame(&mut self, h: &Heard) {
        let s = &mut self.spotify;
        let on = h.station == STATION_KEY;
        if on != s.on {
            s.on = on;
            s.shown = None;
            log(if on { "spotify is on the radio" } else { "the radio is off spotify" });
        }
        if h.station != 0 && !on {
            s.game_station = h.station;
        }
        let Some((to, at)) = s.asked else { return };
        if h.station != 0 && to == on {
            s.asked = None;
        } else if h.now.saturating_duration_since(at) > Duration::from_secs(4) {
            (s.asked, s.after, s.tune, s.switch_on) = (None, None, None, link::Radio::Heard);
            s.out.clear();
            log("error: the radio did not change station");
            self.notice(if to { "Choose Spotify on the radio wheel" } else { "Choose a station on the radio wheel" });
        }
    }

    fn play(&mut self, n: usize, deck: &mut dyn Deck) {
        let Some(h) = self.heard.filter(|h| h.station != 0) else { return };
        if self.spotify.way == Way::Station && (self.spotify.on || self.spotify.asked.is_some_and(|a| a.0)) {
            // one of the game's stations first; this song as soon as it is on
            self.tune(self.spotify.game_station);
            self.spotify.after = Some(n);
            return;
        }
        self.spotify.after = None;
        log(&format!("play '{}' {:#010x}", self.cat.songs[n].title, self.cat.songs[n].id));
        let id = self.cat.songs[n].id;
        self.spotify_off("a song of the game was picked");
        self.player.repeat = false;
        self.player.play(&h, id, deck);
        self.bump();
    }

    fn favourite(&mut self) {
        let Some(n) = self.chosen().or_else(|| self.playing()) else { return };
        let (key, title) = (self.cat.songs[n].key.clone(), self.cat.songs[n].title.clone());
        let f = &mut self.saved.favourites;
        if let Some(k) = f.iter().position(|k| *k == key) {
            f.remove(k);
            self.notice(format!("Removed from favourites: {title}"));
        } else {
            f.push(key);
            self.notice(format!("Added to favourites: {title}"));
        }
        self.saved_changed();
        self.selected = self.selected.min(self.len().saturating_sub(1));
    }

    fn queue_key(&mut self) {
        if self.page == Page::Queue {
            if self.selected < self.queue.len() {
                self.queue.remove(self.selected);
                self.bump();
                self.selected = self.selected.min(self.len().saturating_sub(1));
            }
        } else if let Some(n) = self.chosen() {
            self.queue.push_back(n);
            let t = self.cat.songs[n].title.clone();
            self.notice(format!("Added to queue: {t}"));
        }
        self.bump();
    }

    fn roll(&mut self, n: usize) -> usize {
        // xorshift: plenty for picking songs
        self.rolls ^= self.rolls << 13;
        self.rolls ^= self.rolls >> 7;
        self.rolls ^= self.rolls << 17;
        (self.rolls >> 11) as usize % n.max(1)
    }

    fn shuffle_key(&mut self) {
        if self.shuffle.take().is_some() {
            self.notice("Shuffle off");
            return;
        }
        // from the page that is open, else from the station of the song playing
        let mut songs = if self.page == Page::Queue { Vec::new() } else { self.songs(self.page) };
        let mut from: Arc<str> = self.title();
        if self.page == Page::Home && (TOP..TOP + self.cat.groups.len()).contains(&self.selected) {
            songs = self.songs(Page::Station(self.selected - TOP));
            from = self.cat.groups[self.selected - TOP].name.clone();
        } else if self.page == Page::Home && self.selected == 1 {
            songs = self.songs(Page::Favourites);
            from = "Favourites".into();
        } else if self.page == Page::Search {
            from = "search results".into();
        }
        if songs.is_empty() {
            songs = (0..self.cat.songs.len()).collect();
            from = "every station".into();
        }
        self.player.repeat = false;
        self.shuffle = Some((songs, Vec::new()));
        self.notice(format!("Shuffling {from}"));
    }

    /// The song that should follow: the queue first, then shuffle.
    fn next(&mut self) -> Option<usize> {
        if let Some(n) = self.queue.pop_front() {
            self.bump();
            return Some(n);
        }
        let playing = self.playing();
        let (all, mut left) = self.shuffle.take()?;
        if left.is_empty() {
            left = all.clone();
        }
        if left.len() > 1 {
            left.retain(|n| Some(*n) != playing);
        }
        let k = self.roll(left.len());
        let n = left.swap_remove(k);
        self.shuffle = Some((all, left));
        Some(n)
    }

    fn next_key(&mut self, deck: &mut dyn Deck) {
        let n = self.next().or_else(|| {
            // nothing queued: any other song of the station playing
            let g = self.playing().and_then(|n| self.cat.home(n));
            let songs = g.map_or_else(|| (0..self.cat.songs.len()).collect(), |g| self.songs(Page::Station(g)));
            let others: Vec<usize> = songs.into_iter().filter(|n| Some(*n) != self.playing()).collect();
            (!others.is_empty()).then(|| others[self.roll(others.len())])
        });
        if let Some(n) = n {
            self.play(n, deck);
        }
    }

    fn back_key(&mut self, deck: &mut dyn Deck) {
        let Some(h) = self.heard else { return };
        if h.pos > 4.0 || self.saved.recent.len() < 2 {
            deck.seek(h.station, 0.0);
        } else if let Some(&n) = self.by_key(&self.saved.recent[1..2]).first() {
            self.play(n, deck);
        }
    }

    fn setting(&mut self) {
        let s = &mut self.saved;
        match self.selected {
            0 => s.popups = !s.popups,
            1 => s.right_side = !s.right_side,
            2 => s.size = (s.size + 1) % 3,
            3 => s.close = (s.close + 1) % 3,
            _ => s.key_labels = !s.key_labels,
        }
        self.saved_changed();
    }

    fn saved_changed(&mut self) {
        self.save = true;
        self.bump();
    }

    fn choose(&mut self, deck: &mut dyn Deck) {
        match self.page {
            Page::Home => {
                let g = self.cat.groups.len();
                let page = match self.selected {
                    SPOTIFY => Page::Spotify,
                    1 => Page::Favourites,
                    2 => Page::Queue,
                    3 => Page::Recent,
                    k if k < TOP + g => Page::Station(k - TOP),
                    _ => Page::Settings,
                };
                self.enter(page);
            }
            Page::Settings => self.setting(),
            Page::Spotify => self.control(),
            Page::SpotifyList(l) => self.pick(l),
            Page::Queue => {
                if self.selected < self.queue.len()
                    && let Some(n) = self.queue.remove(self.selected)
                {
                    self.bump();
                    self.selected = self.selected.min(self.len().saturating_sub(1));
                    self.play(n, deck);
                }
            }
            _ => {
                if let Some(kind) = self.chosen_ask() {
                    self.search_spotify(kind);
                } else if let Some(n) = self.chosen() {
                    self.play(n, deck);
                }
            }
        }
    }

    fn look_up(&mut self) {
        self.found = self.cat.search(&self.typed);
        self.selected = 0;
        self.bump();
    }

    /// The pad's letters have the D-pad, on the search page.
    fn on_letters(&self) -> bool {
        self.pad && self.page == Page::Search && self.on_letters
    }

    fn type_char(&mut self, c: char) {
        if self.typed.chars().count() < 40 && !(c == ' ' && (self.typed.is_empty() || self.typed.ends_with(' '))) {
            self.typed.push(c);
            self.look_up();
        }
    }

    /// A press while the pad's letters have the D-pad. False: it means what it always does.
    fn letters_key(&mut self, k: Key) -> bool {
        let n = ui::LETTERS.len();
        match k {
            Key::Left => self.letter = (self.letter + n - 1) % n,
            Key::Right => self.letter = (self.letter + 1) % n,
            Key::Enter => self.type_char(char::from(ui::LETTERS[self.letter])),
            Key::Do('f') => self.type_char(' '),
            Key::Do('s') => {
                self.press_back();
            }
            // into the songs found
            Key::Down | Key::Up if self.len() > 0 => {
                self.on_letters = false;
                self.selected = if k == Key::Down { 0 } else { self.len() - 1 };
            }
            Key::Down | Key::Up | Key::Roll(_) => {}
            _ => return false,
        }
        true
    }

    fn press_back(&mut self) {
        if self.typed.pop().is_some() {
            self.look_up();
        }
    }

    /// One key press while the menu is open. True: it closes the menu.
    pub fn press(&mut self, k: Key, deck: &mut dyn Deck) -> bool {
        if self.on_letters() && self.letters_key(k) {
            return false;
        }
        match k {
            Key::Toggle => return true,
            // from the songs found up to the letters
            Key::Up if self.pad && self.page == Page::Search && self.selected == 0 => self.on_letters = true,
            Key::Up => self.step(-1, true),
            Key::Down => self.step(1, true),
            Key::Roll(by) => self.step(by, false),
            Key::PageUp => self.step(-8, false),
            Key::PageDown => self.step(8, false),
            Key::Enter => self.choose(deck),
            Key::Right => {}
            // the arrow only goes back; it is too easily pressed once too often to close the menu
            Key::Left => {
                self.back();
            }
            Key::Esc => return !self.back(),
            Key::Tab if self.page == Page::Search => {
                self.back();
            }
            Key::Tab => {
                self.trail.push((self.page, self.selected));
                self.typed.clear();
                self.found = self.cat.search("");
                (self.letter, self.on_letters) = (0, true);
                self.show(Page::Search, 0, true);
            }
            Key::Back => self.press_back(),
            Key::Do('/') => return self.press(Key::Tab, deck),
            // the square button: what goes with the row, or with Spotify's song
            Key::Do('s') if self.spotify.on && self.chosen().is_none() => {
                self.spotify_key('p');
            }
            Key::Do('s') => self.queue_key(),
            Key::Char(c) if self.page == Page::Search => self.type_char(c),
            Key::Char(c) | Key::Do(c) => self.command(c, deck),
        }
        false
    }

    /// The one-letter commands.
    fn command(&mut self, c: char, deck: &mut dyn Deck) {
        match c {
            c if self.spotify_key(c) => {}
            'f' => self.favourite(),
            'q' => self.queue_key(),
            'n' => self.next_key(deck),
            'b' => self.back_key(deck),
            'x' => self.shuffle_key(),
            'r' => {
                self.player.repeat = !self.player.repeat;
                let on = self.player.repeat;
                self.notice(if on { "Repeating this song" } else { "Repeat off" });
            }
            ',' | '.' => {
                if let Some(h) = self.heard.filter(|h| h.len > 1.0) {
                    let to = (h.pos + if c == ',' { -10.0 } else { 10.0 }).clamp(0.0, h.len - 1.0);
                    deck.seek(h.station, to);
                }
            }
            _ => {}
        }
    }

    /// Everything that happens each frame. `keys` are the presses since the last one.
    pub fn frame(&mut self, h: Heard, keys: &[Key], deck: &mut dyn Deck) {
        self.heard = Some(h);
        self.spotify_frame(&h);
        // the silent station goes its own way; the queue and shuffle wait
        let silent = self.spotify.on;
        let mut player = std::mem::take(&mut self.player);
        let mut taken = None;
        let events = player.tick(&h, deck, &mut || {
            taken = if silent { None } else { self.next() };
            taken.map(|n| self.cat.songs[n].id)
        });
        self.player = player;
        for e in events {
            match e {
                Event::Playing(_) if silent => {}
                Event::Playing(id) => self.song_started(id),
                Event::Failed(id) => {
                    log(&format!("  gave up on {id:#010x}: playing {:#010x}", h.song));
                    self.notice("This song would not start");
                }
                Event::Retuned => {
                    self.shuffle = None;
                    log("radio retuned or off");
                }
                Event::RepeatOff => {}
            }
        }
        if h.station == 0 && self.open {
            self.set_open(false, h.now);
        }
        if h.station != 0 && !self.spotify.on && self.spotify.asked.is_none()
            && let Some(n) = self.spotify.after.take()
        {
            self.play(n, deck);
        }
        for &k in keys {
            self.last_input = h.now;
            if !self.open {
                if k == Key::Toggle {
                    if h.station == 0 {
                        self.popup(Now { title: "Radio is off".into(), artist: "No station playing".into(), station: "".into(), initials: "\u{2013}".into(), accent: GREY, pos: 0.0, len: 0.0, fav: false, art: None, paused: false });
                    } else {
                        self.set_open(true, h.now);
                    }
                }
            } else if self.press(k, deck) {
                self.set_open(false, h.now);
            }
        }
        let limit = [20, 60, u64::MAX][self.saved.close.min(2) as usize];
        if self.open && h.now.saturating_duration_since(self.last_input).as_secs() >= limit {
            self.set_open(false, h.now);
        }
    }

    fn popup(&mut self, n: Now) {
        let id = self.view.popup.as_ref().map_or(1, |p| p.0 + 1);
        self.view.popup = Some((id, n));
    }

    fn song_started(&mut self, id: u32) {
        let Some(&n) = self.cat.by_id.get(&id) else { return };
        log(&format!("now playing '{}' {id:#010x}", self.cat.songs[n].title));
        let key = self.cat.songs[n].key.clone();
        if self.saved.recent.first() != Some(&key) {
            self.saved.recent.retain(|k| *k != key);
            self.saved.recent.insert(0, key);
            self.saved.recent.truncate(60);
            self.save = true;
        }
        self.bump();
        if self.saved.popups && !self.open {
            let card = self.card(n, 0.0, 0.0);
            self.popup(card);
        }
    }

    fn accent(&self, n: usize) -> u32 {
        self.cat.home(n).map_or(GREY, |g| self.cat.groups[g].accent)
    }

    fn is_fav(&self, s: &Song) -> bool {
        self.saved.favourites.contains(&s.key)
    }

    fn card(&self, n: usize, pos: f32, len: f32) -> Now {
        let s = &self.cat.songs[n];
        let g = self.cat.home(n).map(|g| &self.cat.groups[g]);
        Now {
            title: s.title.clone(),
            artist: if s.year > 0 && !s.artist.is_empty() { format!("{}  \u{00b7}  {}", s.artist, s.year).into() } else { s.artist.clone() },
            station: g.map_or("".into(), |g| g.name.clone()),
            initials: g.map_or("\u{2022}\u{2022}".into(), |g| g.initials.clone()),
            accent: g.map_or(GREY, |g| g.accent),
            pos,
            len,
            fav: self.is_fav(s),
            art: None,
            paused: false,
        }
    }

    fn title(&self) -> Arc<str> {
        match self.page {
            Page::Home => "Radio".into(),
            Page::Station(g) => self.cat.groups[g].name.clone(),
            Page::Favourites => "Favourites".into(),
            Page::Queue => "Queue".into(),
            Page::Recent => "Recently played".into(),
            Page::Settings => "Settings".into(),
            Page::Search => "Search".into(),
            Page::Spotify => "Spotify".into(),
            Page::SpotifyList(l) => l.name().into(),
        }
    }

    fn rows(&self) -> Vec<Row> {
        let row = |lead, title: &str, sub: &str, right: String, accent| Row { lead, title: title.into(), sub: sub.into(), right: right.into(), accent, fav: false };
        match self.page {
            Page::Home => {
                let n = |k: usize| if k == 0 { String::new() } else { k.to_string() };
                let mut v = vec![
                    row(Lead::Note, "Spotify", "", if self.spotify.on { "On".into() } else { String::new() }, GREEN),
                    row(Lead::Heart, "Favourites", "", n(self.songs(Page::Favourites).len()), PINK),
                    row(Lead::Queue, "Queue", "", n(self.queue.len()), BLUE),
                    row(Lead::Clock, "Recently played", "", n(self.songs(Page::Recent).len()), AMBER),
                ];
                v.extend(self.cat.groups.iter().map(|g| row(Lead::Tile(g.initials.clone()), &g.name, "", g.songs.len().to_string(), g.accent)));
                v.push(row(Lead::Gear, "Settings", "", String::new(), GREY));
                v
            }
            Page::Settings => {
                let on = |b| if b { "On" } else { "Off" }.to_string();
                let s = &self.saved;
                vec![
                    row(Lead::None, "Song pop-ups", "Shows the song when a new one starts", on(s.popups), GREY),
                    row(Lead::None, "Side of the screen", "", if s.right_side { "Right" } else { "Left" }.into(), GREY),
                    row(Lead::None, "Size", "", ["Small", "Normal", "Large"][s.size as usize].into(), GREY),
                    row(Lead::None, "Close by itself", "", ["After 20 seconds", "After a minute", "Never"][s.close as usize].into(), GREY),
                    row(Lead::None, "Button names at the bottom", "", on(s.key_labels), GREY),
                ]
            }
            Page::Spotify => self.control_rows(),
            Page::SpotifyList(l) => self.item_rows(l),
            p => {
                // a station's own page needs no colour marks per song; mixed pages get their station's tile
                let own = match p {
                    Page::Station(g) if self.cat.groups[g].initials.as_ref() != "VI" => Some(self.cat.groups[g].accent),
                    _ => None,
                };
                let mut asks: Vec<Row> = self.asks().iter().map(|(_, what)| row(Lead::Note, &format!("\u{201c}{}\u{201d} on Spotify", self.typed.trim()), what, String::new(), GREEN)).collect();
                if p != Page::Search {
                    asks.clear();
                }
                let songs = self
                    .list
                    .iter()
                    .map(|&n| {
                        let s = &self.cat.songs[n];
                        let g = self.cat.home(n).map(|g| &self.cat.groups[g]);
                        Row {
                            lead: match (own, g) {
                                (None, Some(g)) => Lead::Tile(g.initials.clone()),
                                _ => Lead::None,
                            },
                            title: s.title.clone(),
                            sub: s.artist.clone(),
                            right: if s.year > 0 { s.year.to_string().into() } else { "".into() },
                            accent: own.unwrap_or_else(|| self.accent(n)),
                            fav: self.is_fav(s),
                        }
                    })
                    .collect::<Vec<_>>();
                if self.spotify.on { asks.into_iter().chain(songs).collect() } else { songs.into_iter().chain(asks).collect() }
            }
        }
    }

    fn control_rows(&self) -> Vec<Row> {
        let row = |lead, title: &str, sub: &str, right: String| Row { lead, title: title.into(), sub: sub.into(), right: right.into(), accent: GREEN, fav: false };
        let on = |b| if b { "On" } else { "Off" }.to_string();
        let s = &self.spotify;
        let t = s.track();
        self.controls()
            .into_iter()
            .map(|d| match d {
                Do::Switch => row(Lead::Note, "Spotify on the radio", "", on(s.on)),
                Do::Start => row(Lead::Play, "Start Spotifast", "", if s.state.starting.is_some() { "Starting\u{2026}".into() } else { String::new() }),
                Do::PlayPause if t.is_some_and(|t| t.playing) => row(Lead::Pause, "Pause", "", String::new()),
                Do::PlayPause => row(Lead::Play, "Play", "", String::new()),
                Do::Next => row(Lead::Next, "Next song", "", String::new()),
                Do::Back => row(Lead::Back, "Previous song", "", String::new()),
                Do::Open(l) => {
                    let lead = match l {
                        List::Liked => Lead::Heart,
                        List::Recent => Lead::Clock,
                        _ => Lead::Queue,
                    };
                    row(lead, l.name(), "", s.state.library.get(l).len().to_string())
                }
                Do::Shuffle => row(Lead::Shuffle, "Shuffle", "", on(t.is_some_and(|t| t.shuffle))),
                Do::Repeat => row(
                    Lead::Repeat,
                    "Repeat",
                    "",
                    match t.map(|t| t.repeat) {
                        Some(Repeat::All) => "All",
                        Some(Repeat::One) => "This song",
                        _ => "Off",
                    }
                    .into(),
                ),
                Do::Volume => row(Lead::Volume, "Volume", "", format!("{} %", t.map_or(100, |t| t.volume))),
            })
            .collect()
    }

    fn item_rows(&self, l: List) -> Vec<Row> {
        let mut covers = spotify::lock(&self.spotify.covers);
        let one = |(k, i): (usize, &Item)| {
            // covers only for what is on screen or near it
            let art = if k.abs_diff(self.selected) < 24 { covers.get(&i.art, false) } else { None };
            Row {
                lead: art.map_or(Lead::Note, Lead::Cover),
                title: i.title.clone(),
                sub: i.sub.clone(),
                right: if i.secs > 0 { format!("{}:{:02}", i.secs / 60, i.secs % 60).into() } else { "".into() },
                accent: GREEN,
                fav: false,
            }
        };
        self.spotify.state.library.get(l).iter().enumerate().map(one).collect()
    }

    /// The pad's buttons for the bottom line; ui.rs draws the signs.
    fn pad_labels(&self) -> Vec<(&'static str, &'static str)> {
        let on = self.spotify.on;
        let pause = if self.spotify.track().is_some_and(|t| t.playing) { "pause" } else { "play" };
        match self.page {
            Page::Home if on => vec![("cross", "open"), ("square", pause), ("triangle", "like"), ("R1", "next"), ("pad", "search")],
            Page::Home => vec![("cross", "open"), ("R1", "next"), ("R3", "shuffle"), ("pad", "search")],
            Page::Settings => vec![("cross", "change"), ("circle", "back")],
            Page::Search if self.on_letters => vec![("cross", "type"), ("square", "delete"), ("triangle", "space"), ("circle", "back")],
            Page::Spotify | Page::SpotifyList(_) if on => vec![("cross", if self.page == Page::Spotify { "choose" } else { "play" }), ("square", pause), ("triangle", "like"), ("R1", "next"), ("R3", "shuffle")],
            Page::Spotify | Page::SpotifyList(_) => vec![("cross", "choose"), ("circle", "back"), ("pad", "search")],
            Page::Queue => vec![("cross", "play"), ("square", "remove"), ("R1", "next"), ("circle", "back")],
            _ => vec![("cross", "play"), ("square", "queue"), ("triangle", "favourite"), ("R1", "next"), ("R3", "shuffle")],
        }
    }

    /// The picture's contents for the overlay.
    pub fn publish(&mut self) -> View {
        let on = self.spotify.on;
        let playing = if on { None } else { self.playing() };
        // the Spotify page can lose rows while it is open
        self.selected = self.selected.min(self.len().saturating_sub(1));
        let near = if matches!(self.page, Page::SpotifyList(_)) { self.selected / 8 } else { 0 };
        let now_for = Some((playing, self.version, self.spotify.look(), near, self.pad, self.on_letters));
        if self.rows_for != now_for {
            self.rows_for = now_for;
            let count = self.list.len();
            self.view.playing = match self.page {
                Page::Home if on => Some(SPOTIFY),
                Page::Home => playing.and_then(|n| self.cat.home(n)).map(|g| g + TOP),
                Page::SpotifyList(l) => self.now_in(l),
                _ => playing.and_then(|n| self.list.iter().position(|&s| s == n)),
            };
            self.view.rows = Arc::new(self.rows());
            self.view.title = self.title();
            self.view.sub = match self.page {
                Page::Home => song_count(self.cat.songs.len()).into(),
                Page::Settings | Page::Spotify => "".into(),
                Page::SpotifyList(l) if l.is_songs() => song_count(self.len()).into(),
                Page::SpotifyList(_) => self.len().to_string().into(),
                _ => song_count(count).into(),
            };
            self.view.accent = match self.page {
                Page::Station(g) => self.cat.groups[g].accent,
                Page::Queue => BLUE,
                Page::Recent => AMBER,
                Page::Home | Page::Favourites | Page::Search => PINK,
                Page::Settings => GREY,
                Page::Spotify | Page::SpotifyList(_) => GREEN,
            };
            self.view.empty = match self.page {
                Page::Favourites => "No favourites yet",
                Page::Queue => "The queue is empty",
                Page::Recent => "Nothing played yet",
                Page::SpotifyList(_) => "Nothing here",
                _ => "No songs match",
            };
            // Spotify is one more mark at the end of the dial
            self.view.dial = Arc::new(self.cat.groups.iter().map(|g| g.accent).chain([GREEN]).collect());
            self.view.dial_playing = if on { Some(self.cat.groups.len()) } else { playing.and_then(|n| self.cat.home(n)) };
            let song: &[_] = &[("Enter", "play"), ("F", "favourite"), ("Q", "queue"), ("X", "shuffle"), ("Tab", "search")];
            let last = if self.pad { self.pad_labels() } else { Vec::new() };
            self.view.keys = Arc::new(match self.page {
                _ if !self.saved.key_labels => Vec::new(),
                _ if self.pad => last,
                Page::Spotify | Page::SpotifyList(_) if on => vec![("Enter", if self.page == Page::Spotify { "choose" } else { "play" }), ("P", "pause"), ("N", "next"), ("F", "like"), ("X", "shuffle")],
                Page::Spotify | Page::SpotifyList(_) => vec![("Enter", "choose"), ("Esc", "back"), ("Tab", "search")],
                Page::Home => vec![("Enter", "open"), ("Tab", "search"), ("N", "next"), ("R", "repeat"), ("X", "shuffle")],
                Page::Queue => vec![("Enter", "play"), ("Q", "remove"), ("N", "next"), ("Esc", "back")],
                Page::Settings => vec![("Enter", "change"), ("Esc", "back")],
                Page::Search => vec![("Enter", "play"), ("Tab", "back")],
                _ => song.to_vec(),
            });
        }
        let dial = match self.page {
            Page::Spotify | Page::SpotifyList(_) => Some(self.cat.groups.len()),
            Page::Home if self.selected == SPOTIFY => Some(self.cat.groups.len()),
            Page::Home => (self.selected >= TOP).then(|| (self.selected - TOP).min(self.cat.groups.len().saturating_sub(1))),
            Page::Station(g) => Some(g),
            _ => self.chosen().and_then(|n| self.cat.home(n)),
        };
        let v = &mut self.view;
        v.dial_at = dial.or(v.dial_playing).unwrap_or(v.dial_at).min(v.dial.len().saturating_sub(1));
        v.open = self.open;
        v.selected = self.selected;
        v.letter = (self.pad && self.page == Page::Search).then_some((self.letter, self.on_letters));
        v.search = (self.page == Page::Search).then(|| self.typed.as_str().into());
        let t = self.spotify.state.track.as_deref().filter(|_| on);
        v.repeat = if on { t.is_some_and(|t| t.repeat != Repeat::Off) } else { self.player.repeat };
        v.shuffle = if on { t.is_some_and(|t| t.shuffle) } else { self.shuffle.is_some() };
        v.queued = if on { 0 } else { self.queue.len() };
        v.right_side = self.saved.right_side;
        v.size = [0.85, 1.0, 1.2][self.saved.size as usize];
        v.no_song = match (on, self.spotify.state.up) {
            (false, _) => "DJ or ads",
            (true, true) => "Nothing playing",
            (true, false) => "Spotifast is closed",
        };
        if self.open && on {
            let now = self.heard.map_or_else(Instant::now, |h| h.now);
            self.view.now = self.spotify_card(now);
        } else if self.open {
            let h = self.heard.filter(|_| self.player.starting().is_none());
            let card = playing.map(|n| self.card(n, h.map_or(0.0, |h| h.pos), h.map_or(0.0, |h| h.len)));
            self.view.now = card;
        }
        self.view.clone()
    }
}

// ---- in the game ----

struct Session {
    menu: Menu,
    unlocked: u32,
    /// reading the songs, one station per frame: next station, songs so far
    reading: Option<(u32, Vec<(u32, String)>)>,
    was_open: bool,
    commands: Option<Sender<Cmd>>,
    beat: Instant,
    frames: u64,
    station: Option<Station>,
    /// the phone's app asked for a radio then, which is not heard yet
    connecting: Option<Instant>,
    /// the phone's volume slider, 0 to 100, for all of Spotify's sound in the game
    volume: u8,
    /// the song Spotifast last had: between two songs it says there is none
    last_track: Option<(Arc<Track>, Instant)>,
    clock: (Option<(u8, u8, bool)>, Option<Instant>),
    toasted: u64,
}

/// The hooks for Spotify as a station are in place.
pub static STAGED: AtomicBool = AtomicBool::new(false);
static ST: Mutex<Option<Session>> = Mutex::new(None);
static WORKER: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

/// Starts Spotifast in its tray, as the desktop would: not as a part of the game, which has no network and
/// takes its programs with it when it closes.
fn launch_spotifast() -> bool {
    let Some(h) = crate::host() else { return false };
    match h.programs().start(&["systemd-run", "--user", "--collect", "--quiet", "spotifast", "--start-hidden"], None, 0, false) {
        Ok(p) => {
            log(&format!("starting Spotifast ({})", p.pid));
            true
        }
        Err(e) => {
            log(&format!("error: Spotifast could not be started: {e}"));
            false
        }
    }
}

fn start_spotify(covers: Arc<Mutex<Covers>>, seed: u64) -> Option<Sender<Cmd>> {
    let (send, commands) = channel();
    let work = move || {
        let w = spotify::Worker::new(spotify::places(), covers, launch_spotifast, seed);
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| spotify::run(w, &commands, &crate::STOP))).is_err() {
            *spotify::lock(&spotify::STATE) = None;
            sound::WANT.store(false, Ordering::Release);
            log("error: the Spotify code panicked; no Spotify until the next start");
        }
    };
    let t = std::thread::Builder::new().name("radio-spotify".into()).spawn(work).ok()?;
    *spotify::lock(&WORKER) = Some(t);
    Some(send)
}

/// The game closes, or the menu code failed: the radio is the game's again, and Spotify pauses.
pub fn stop() {
    mute(false);
    sound::publish(None);
    *spotify::lock(&spotify::WISH) = Wish::default();
    station::close_hooks();
    if let Some(s) = spotify::lock(&ST).as_mut().and_then(|s| s.station.take()) {
        s.restore();
    }
}

/// No player in the game now (loading): no radio either.
pub fn idle() {
    if STAGED.load(Ordering::Acquire) {
        sound::publish(None);
        station::show(None, None, None, 0);
    }
}

/// A radio takes a moment to find a station; longer than `station_frame` waits for it.
const CONNECTS: Duration = Duration::from_millis(5000);

/// What the player hears the phone with.
fn facts(s: &Session, station: u32) -> Facts {
    let sp = &s.menu.spotify;
    let radio = match sp.way {
        Way::Station if sp.on => radio_on(sp.flags),
        _ => station != 0,
    };
    let ped = native(PLAYER_PED_ID, &[]).map_or([0; 2], |r| [r[0], r[1]]);
    let seated = ped != [0; 2] && native(GET_VEHICLE_PED_IS_USING, &[ped[0], ped[1], 0]).is_some_and(|r| [r[0], r[1]] != [0; 2]);
    Facts { radio, spotify: sp.on, seated, headphones: s.station.as_ref().is_some_and(Station::headphones_worn) }
}

/// What the phone's app asked for. Music needs a radio that is on Spotify: the one that is heard, or the headphones',
/// which is switched on. Returns the commands that need none.
fn run_phone(s: &mut Session, station: u32, now: Instant) -> Vec<Cmd> {
    let wants = phone::wants();
    let open = phone::is_open();
    if !open && wants.is_empty() && s.connecting.is_none() {
        return Vec::new();
    }
    let f = facts(s, station);
    // Spotifast can also be playing outside the game, which is not the phone's
    let playing = f.heard() && s.menu.spotify.track().is_some_and(|t| t.playing);
    let mut at_once = Vec::new();
    for w in wants {
        let sp = &s.menu.spotify;
        let music = matches!(w, Want::Play(..) | Want::Whole(_) | Want::Search(..) | Want::PlayPause | Want::Next | Want::Back | Want::Seek(_));
        let c = match w {
            Want::Play(l, k) => Cmd::Play(sp.state.library.get(l).clone(), k, l.is_songs()),
            Want::Whole(l) => {
                let list = sp.state.library.get(l).clone();
                let shuffled = sp.track().is_some_and(|t| t.shuffle);
                let at = if shuffled && !list.is_empty() { s.menu.roll(list.len()) } else { 0 };
                Cmd::Play(list, at, l.is_songs())
            }
            Want::Search(kind, words) => Cmd::Search(kind, words),
            Want::PlayPause => Cmd::PlayPause,
            Want::Next => Cmd::Next,
            Want::Back => Cmd::Back,
            Want::Seek(by) => Cmd::Seek(by),
            Want::Volume(by) if s.station.is_some() => {
                s.volume = (i32::from(s.volume) + by).clamp(0, 100) as u8;
                continue;
            }
            Want::Volume(by) => Cmd::Volume(by),
            Want::Shuffle => Cmd::Shuffle,
            Want::Repeat => Cmd::Repeat,
            Want::Like => Cmd::Like,
            Want::Start => Cmd::Start,
        };
        if !music {
            at_once.push(c);
            continue;
        }
        let way = link::way(f);
        match way {
            link::Way::Ready => {}
            link::Way::Tune(radio) if s.menu.spotify.way == Way::Station || radio == link::Radio::Heard && s.menu.spotify.way == Way::Direct => {
                if s.connecting.is_none() {
                    log(&format!("phone: {f:?}, so {way:?}"));
                    s.connecting = Some(now);
                    s.menu.spotify_on();
                    if s.menu.spotify.way == Way::Station {
                        s.menu.tune(STATION_KEY);
                        s.menu.spotify.switch_on = radio;
                    }
                }
            }
            _ => {
                phone::tell(|m| m.say("Put on headphones to listen"));
                continue;
            }
        }
        let sp = &mut s.menu.spotify;
        // it plays outside the game: nothing to say but where to, and that comes with the radio
        if c == Cmd::PlayPause && !playing && sp.track().is_some_and(|t| t.playing) {
            continue;
        }
        sp.out.push(c);
    }
    if f.heard() && s.connecting.take().is_some() {
        log("phone: the radio plays Spotify");
    } else if s.connecting.is_some_and(|t| now - t > CONNECTS) {
        s.connecting = None;
        log(&format!("error: phone: the radio did not come on: {f:?}, state {:#x}", s.menu.spotify.flags));
        phone::tell(|m| m.say(if f.seated { "The car radio is off" } else { "The headphones did not connect" }));
        // nor is it to play on unheard
        let sp = &mut s.menu.spotify;
        sp.out.clear();
        if sp.on && sp.track().is_some_and(|t| t.playing) {
            at_once.push(Cmd::PlayPause);
        }
    }
    if open {
        tell_phone(s, &f, now);
    }
    at_once
}

/// Gives the app what it shows.
fn tell_phone(s: &mut Session, f: &Facts, now: Instant) {
    if s.clock.1.is_none_or(|t| now - t > Duration::from_millis(500)) {
        let ask = |id| native(id, &[]).map(|r| r[0] as u32);
        let clock = ask(CLOCK_HOURS).zip(ask(CLOCK_MINUTES)).filter(|c| c.0 < 24 && c.1 < 60);
        s.clock = (clock.map(|(h, m)| (h as u8, m as u8, ask(CLOCK_BY_24).is_none_or(|v| v & 0xff != 0))), Some(now));
    }
    let st = &s.menu.spotify.state;
    // what plays outside the game does not play on the phone
    let shown = st.track.clone().map(|t| if t.playing && !f.heard() { Arc::new(Track { playing: false, pos: t.pos_now(now), at: now, ..(*t).clone() }) } else { t });
    if let Some(t) = &shown {
        s.last_track = Some((t.clone(), now));
    } else if !st.up || s.last_track.as_ref().is_some_and(|t| now - t.1 > Duration::from_secs(3)) {
        s.last_track = None;
    }
    let volume = if s.station.is_some() { s.volume } else { st.track.as_ref().map_or(100, |t| t.volume) };
    let output = f.output(s.connecting.is_some());
    let (track, clock) = (s.last_track.as_ref().map(|t| &t.0), s.clock.0);
    let notice = st.notice.filter(|n| n.0 != s.toasted);
    phone::tell(|m| {
        if m.known != st.known {
            m.known = st.known;
            m.version += 1;
        }
        m.news(&st.library, track, st.up, st.starting.is_some(), volume, clock, output);
        if let Some((_, text)) = notice {
            m.say(text);
        }
    });
    if let Some((id, _)) = notice {
        s.toasted = id;
    }
}

/// Keeps the station on the dial and asks what the radio does. The wheel's buttons act here.
fn run_station(s: &mut Session) {
    let Some(st) = &mut s.station else { return };
    let there = crate::host().is_some_and(|h| h.natives().script_thread() != 0);
    let state = match if there { st.register() } else { Ok(false) } {
        Ok(true) => st.sample(keys::power_held(), crate::host().is_some_and(|h| h.input().window_focused())),
        Ok(false) => None,
        Err(e) => {
            log(&format!("error: no Spotify station: {e}"));
            st.restore();
            s.station = None;
            sound::publish(None);
            s.menu.spotify.on = false;
            s.menu.spotify.way = if can_mute() { Way::Direct } else { Way::None };
            return;
        }
    };
    let mut sounds = state;
    if let Some(o) = &mut sounds {
        o.receiver_volume *= f32::from(s.volume) / 100.0;
    }
    sound::publish(sounds.as_ref());
    let sp = &mut s.menu.spotify;
    sp.flags = state.map_or(0, |s| s.flags);
    let on_wheel = SELECTED | POWERED | FOCUSED | WHEEL;
    for next in keys::wheel_presses() {
        if sp.flags & (on_wheel | PAUSED) == on_wheel {
            sp.out.push(if next { Cmd::Next } else { Cmd::Back });
        }
    }
    let song = match (&sp.state.track, sp.state.up) {
        (Some(t), _) => (t.title.as_str(), t.artist.as_str()),
        (None, true) => ("Nothing playing", ""),
        (None, false) => ("Spotifast is closed", ""),
    };
    let cover = sp.state.cover.as_ref();
    station::show(state.as_ref(), Some(song), cover.map(|c| &c.1), cover.map_or(0, |c| c.0));
}

pub fn join_spotify() {
    if let Some(t) = spotify::lock(&WORKER).take() {
        let _ = t.join();
    }
}

/// Reads one more station's songs; makes the catalogue after the last one.
fn read_station(s: &mut Session) {
    let Some((at, mut raw)) = s.reading.take() else { return };
    if let Some(r) = native(GET_RADIO_STATION_NAME, &[u64::from(at)]) {
        raw.extend(station_songs(r[0] as u32));
    }
    if at + 1 < s.unlocked.min(64) {
        s.reading = Some((at + 1, raw));
        return;
    }
    let cat = Catalog::build(raw);
    let named = cat.songs.iter().filter(|s| !s.artist.is_empty()).count();
    log(&format!("{} songs ({named} with an artist) in {} groups from {} stations", cat.songs.len(), cat.groups.len(), s.unlocked));
    s.menu.set_catalog(cat);
}

pub fn tick() {
    let mut g = ST.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let s = g.get_or_insert_with(|| {
        let saved = crate::beside("radio-settings.txt").map(|p| store::load(&p)).unwrap_or_default();
        log(&format!("{} favourites, {} recently played", saved.favourites.len(), saved.recent.len()));
        for (name, id) in NEEDED {
            if !crate::host().is_some_and(|h| h.natives().exists(id)) {
                log(&format!("error: missing script command: {name}"));
            }
        }
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
        let mut menu = Menu::new(saved, seed);
        let station = if STAGED.load(Ordering::Acquire) { Station::new().map_err(|e| log(&format!("error: no Spotify station: {e}"))).ok() } else { None };
        menu.spotify.way = match () {
            () if station.is_some() => Way::Station,
            () if can_mute() => Way::Direct,
            () => Way::None,
        };
        log(&format!("spotify on the radio: {:?}", menu.spotify.way));
        menu.spotify.on = menu.saved.spotify && menu.spotify.way == Way::Direct;
        if station.is_some() {
            sound::start();
        }
        phone::start(menu.spotify.covers.clone());
        let commands = start_spotify(menu.spotify.covers.clone(), seed);
        Session { menu, commands, unlocked: 0, reading: None, was_open: false, beat: now, frames: 0, station, connecting: None, volume: 100, last_track: None, clock: (None, None), toasted: 0 }
    });
    s.frames += 1;
    if now - s.beat >= Duration::from_secs(600) {
        log(&format!("still running: {} frames in the last {} s", s.frames, (now - s.beat).as_secs()));
        (s.frames, s.beat) = (0, now);
    }
    if let Ok(g) = spotify::STATE.try_lock() {
        s.menu.spotify.state = g.clone().unwrap_or_default();
    }
    run_station(s);
    // the radio the player hears: the car's, or earbuds/headphones on foot
    let index = native(GET_PLAYER_RADIO_STATION_INDEX, &[]).map_or(255, |r| r[0] as u32);
    let station = if index < 255 { native(GET_RADIO_STATION_NAME, &[u64::from(index)]).map_or(0, |r| r[0] as u32) } else { 0 };
    let heard = if station == 0 {
        Heard { now, station: 0, song: 0, pos: 0.0, len: 0.0 }
    } else {
        Heard { now, station, song: whole(CURRENT_TRACK_ID, station), pos: number(TRACK_POSITION, station), len: number(TRACK_LENGTH, station) }
    };
    if station != 0 {
        // read the songs once a radio plays, and again when a station is unlocked
        let unlocked = native(GET_NUM_UNLOCKED_RADIO_STATIONS, &[]).map_or(0, |r| r[0] as u32);
        if unlocked != s.unlocked && unlocked > 0 && !s.menu.open {
            s.unlocked = unlocked;
            s.reading = Some((0, Vec::new()));
        }
        // not under an open menu: it would jump back to its first page
        if s.reading.is_some() && (!s.menu.open || s.menu.cat.songs.is_empty()) {
            read_station(s);
        }
    }
    let sp = &mut s.menu.spotify;
    let direct = sp.way == Way::Direct;
    sp.scripted = direct && sp.on && station != 0 && native(SCRIPTED_CAR_RADIO, &[]).is_some_and(|r| r[0] & 0xff != 0);
    if direct && sp.on {
        let ped = native(PLAYER_PED_ID, &[]).map_or([0; 2], |r| [r[0], r[1]]);
        let car = if ped == [0; 2] { [0; 2] } else { native(GET_VEHICLE_PED_IS_USING, &[ped[0], ped[1], 0]).map_or([0; 2], |r| [r[0], r[1]]) };
        if car != sp.car.0 {
            sp.car = (car, Some(now));
        }
    }
    s.menu.pad = keys::with_pad();
    s.menu.frame(heard, &keys::take(), &mut Game);
    let sp = &mut s.menu.spotify;
    mute(direct && sp.takes_over() && station != 0);
    if let (Some(hash), Some(st)) = (sp.tune.take(), &s.station) {
        let hash = if hash == 0 { native(GET_RADIO_STATION_NAME, &[0]).map_or(0, |r| r[0] as u32) } else { hash };
        let radio = std::mem::take(&mut sp.switch_on);
        log(&format!("tuning to {hash:#010x} ({radio:?}): {}", st.tune(hash, radio)));
    }
    let at_once = run_phone(s, station, now);
    let sp = &mut s.menu.spotify;
    if let Some(send) = &s.commands {
        for c in at_once {
            let _ = send.send(c);
        }
        // what was picked is played on the radio, so not before the radio is there
        let ready = direct || sp.on;
        for c in sp.out.extract_if(.., |c| ready || *c == Cmd::Start) {
            let _ = send.send(c);
        }
    }
    let radio = if direct { station != 0 && !sp.scripted } else { radio_on(sp.flags) && sp.flags & PAUSED == 0 };
    let lead = !direct && (sp.on || sp.asked.is_some_and(|a| a.0));
    *spotify::lock(&spotify::WISH) = Wish { on: sp.on, radio, menu: s.menu.open || phone::is_open(), beat: Some(now), station: s.station.is_some(), lead };

    let open = s.menu.open;
    if open != s.was_open {
        s.was_open = open;
        log(if open { "menu opened" } else { "menu closed" });
    }
    keys::set(match (open, s.menu.page) {
        (false, _) => 0,
        (true, Page::Search) if s.menu.on_letters() => 3,
        (true, Page::Search) => 2,
        _ => 1,
    });
    if std::mem::take(&mut s.menu.save)
        && let Some(p) = crate::beside("radio-settings.txt")
    {
        store::save(p, &s.menu.saved);
    }
    let v = s.menu.publish();
    if let Ok(mut g) = VIEW.lock() {
        *g = Some(v);
    }
}
