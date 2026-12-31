// The radio menu: every song in the game sorted into stations, favourites, a queue, recently played songs,
// a search and a few settings. Works with a car radio and with earbuds/headphones on foot.
//
// This is the Windows version, the same menu as ../pengvin/src/radio.rs without its Spotify part. A change to the
// menu itself belongs in both.
//
// Keys (../pengvin/src/keys.rs): U or F3 opens and closes; on a pad R1/RB and D-pad down. Up/down (held = faster) and Page
// Up/Down move, Enter opens or plays, left goes back, Tab searches, Esc closes. F favourite, Q queue, N next, B back,
// R repeat, X shuffle, comma / full stop jump 10 s. While the menu is open the game gets no input.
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
use crate::keys::{self, Key};
use crate::overlay::VIEW;
use crate::player::{Deck, Event, Heard, Player};
use crate::store::{self, Saved};
use crate::ui::{self, Lead, Now, Row, View};
use crate::{call, game_base, joaat, log, native, pad, read_bytes, read_u32, read_u64, swallow, write_u32};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DISABLE_CONTROL_ACTION: u64 = 0xF863_0943_0166_4992;
const ENABLE_CONTROL_ACTION: u64 = 0xA29B_3EAA_CAED_DFDA;
const GET_PLAYER_RADIO_STATION_INDEX: u64 = 0x3F95_236C_1750_883B;
const GET_RADIO_STATION_NAME: u64 = 0xFB93_5746_4D71_35EA; // index -> station name hash
const GET_NUM_UNLOCKED_RADIO_STATIONS: u64 = 0xAF1F_E218_0E9D_F134;
// unnamed in the native list; worked out from the code
const CURRENT_TRACK_ID: u64 = 0x82C1_2348_BE8E_F532; // (station hash) -> playing song id
const TRACK_POSITION: u64 = 0x9F04_FC8D_DB7D_C4CA; // (station hash) -> seconds into the song
const TRACK_LENGTH: u64 = 0xBD16_1DCE_A282_7A85; // (station hash) -> song length in seconds
const SEEK: u64 = 0xB5F3_6A82_7459_0B89; // (station hash, float seconds) -> bool

pub const NEEDED: [(&str, u64); 9] = [
    ("DISABLE_CONTROL_ACTION", DISABLE_CONTROL_ACTION),
    ("ENABLE_CONTROL_ACTION", ENABLE_CONTROL_ACTION),
    ("GET_PLAYER_RADIO_STATION_INDEX", GET_PLAYER_RADIO_STATION_INDEX),
    ("GET_RADIO_STATION_NAME", GET_RADIO_STATION_NAME),
    ("GET_NUM_UNLOCKED_RADIO_STATIONS", GET_NUM_UNLOCKED_RADIO_STATIONS),
    ("current song (0x82C1)", CURRENT_TRACK_ID),
    ("song position (0x9F04)", TRACK_POSITION),
    ("song length (0xBD16)", TRACK_LENGTH),
    ("seek (0xB5F3)", SEEK),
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

/// What the D-pad does in the game, switched off by script command while the menu is open: pad.rs hides the
/// whole pad, and this is for a port that does not read it there.
const BLOCK: [&str; 27] = [
    "input_veh_headlight",
    "input_veh_indicator_right",
    "input_veh_indicator_left",
    "input_veh_roof",
    "input_context",
    "input_talk",
    "input_detonate",
    "input_phone",
    "input_quick_use_item",
    "input_character_wheel",
    "input_multiplayer_info",
    "input_hud_special",
    "input_select_radar_mode",
    "input_select_next_weapon",
    "input_select_prev_weapon",
    "input_veh_select_next_weapon",
    "input_veh_select_prev_weapon",
    "input_veh_next_radio_track",
    "input_veh_prev_radio_track",
    "input_veh_next_radio",
    "input_veh_prev_radio",
    "input_veh_grappling_hook",
    "input_veh_fly_select_next_weapon",
    "input_veh_fly_vertical_flight_mode",
    "input_veh_move_ud",
    "input_veh_move_up_only",
    "input_veh_move_down_only",
];

/// The menu is open: lib.rs answers "not pressed" to the scripts.
pub static BLOCKING: AtomicBool = AtomicBool::new(false);
static BLOCKED: std::sync::OnceLock<Vec<u32>> = std::sync::OnceLock::new();

fn blocked() -> &'static [u32] {
    BLOCKED.get_or_init(|| {
        let mut v: Vec<u32> = BLOCK.iter().map(|n| joaat(n)).collect();
        v.sort_unstable();
        v
    })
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
}

/// Opened again within this time, the menu is where it was.
const REOPEN: Duration = Duration::from_secs(60);
/// Rows above the stations on the first page.
pub const TOP: usize = 3;
const SETTINGS: usize = 5;
const PINK: u32 = 0xff5a8c;
const BLUE: u32 = 0x5ac8fa;
const AMBER: u32 = 0xffb454;
const GREY: u32 = 0xa79fb8;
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
    heard: Option<Heard>,
    last_input: Instant,
    rolls: u64,
    save: bool,
    view: View,
    rows_for: Option<(Option<usize>, u64, bool, bool)>,
    version: u64,
    /// the songs on the page shown now
    list: Vec<usize>,
    /// used with the pad, not the keyboard
    pub pad: bool,
    /// and it is a PlayStation one, else its buttons are shown as Xbox's
    pub playstation: bool,
    /// the search page's letters for the pad: the one in the middle, and whether the D-pad turns them
    pub letter: usize,
    on_letters: bool,
    closed: Option<Instant>,
}

fn xbox_sign(playstation: &'static str) -> &'static str {
    match playstation {
        "cross" => "xbox A",
        "circle" => "xbox B",
        "square" => "xbox X",
        "triangle" => "xbox Y",
        "R1" => "RB",
        "R3" => "RS",
        "pad" => "xbox view",
        k => k,
    }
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
            heard: None,
            last_input: Instant::now(),
            rolls: seed | 1,
            save: false,
            view: View::default(),
            rows_for: None,
            version: 0,
            list: Vec::new(),
            pad: false,
            playstation: false,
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
            Page::Home | Page::Settings => Vec::new(),
        }
    }

    fn len(&self) -> usize {
        match self.page {
            Page::Home => TOP + self.cat.groups.len() + 1,
            Page::Settings => SETTINGS,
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
        if let Some(n) = self.playing() {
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
        let at = self.playing().and_then(|n| self.cat.home(n)).map_or(TOP, |g| g + TOP);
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
        self.list.get(self.selected).copied()
    }

    fn play(&mut self, n: usize, deck: &mut dyn Deck) {
        let Some(h) = self.heard.filter(|h| h.station != 0) else { return };
        log(&format!("play '{}' {:#010x}", self.cat.songs[n].title, self.cat.songs[n].id));
        let id = self.cat.songs[n].id;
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
        } else if self.page == Page::Home && self.selected == 0 {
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
                    0 => Page::Favourites,
                    1 => Page::Queue,
                    2 => Page::Recent,
                    k if k < TOP + g => Page::Station(k - TOP),
                    _ => Page::Settings,
                };
                self.enter(page);
            }
            Page::Settings => self.setting(),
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
                if let Some(n) = self.chosen() {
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
            // the square button
            Key::Do('s') => self.queue_key(),
            Key::Char(c) if self.page == Page::Search => self.type_char(c),
            Key::Char(c) | Key::Do(c) => self.command(c, deck),
        }
        false
    }

    /// The one-letter commands.
    fn command(&mut self, c: char, deck: &mut dyn Deck) {
        match c {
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
        let mut player = std::mem::take(&mut self.player);
        let mut taken = None;
        let events = player.tick(&h, deck, &mut || {
            taken = self.next();
            taken.map(|n| self.cat.songs[n].id)
        });
        self.player = player;
        for e in events {
            match e {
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
        }
    }

    fn rows(&self) -> Vec<Row> {
        let row = |lead, title: &str, sub: &str, right: String, accent| Row { lead, title: title.into(), sub: sub.into(), right: right.into(), accent, fav: false };
        match self.page {
            Page::Home => {
                let n = |k: usize| if k == 0 { String::new() } else { k.to_string() };
                let mut v = vec![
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
            p => {
                // a station's own page needs no colour marks per song; mixed pages get their station's tile
                let own = match p {
                    Page::Station(g) if self.cat.groups[g].initials.as_ref() != "VI" => Some(self.cat.groups[g].accent),
                    _ => None,
                };
                self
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
                    .collect()
            }
        }
    }

    /// The pad's buttons for the bottom line; ui.rs draws the signs.
    fn pad_labels(&self) -> Vec<(&'static str, &'static str)> {
        let v = match self.page {
            Page::Home => vec![("cross", "open"), ("R1", "next"), ("R3", "shuffle"), ("pad", "search")],
            Page::Settings => vec![("cross", "change"), ("circle", "back")],
            Page::Search if self.on_letters => vec![("cross", "type"), ("square", "delete"), ("triangle", "space"), ("circle", "back")],
            Page::Queue => vec![("cross", "play"), ("square", "remove"), ("R1", "next"), ("circle", "back")],
            _ => vec![("cross", "play"), ("square", "queue"), ("triangle", "favourite"), ("R1", "next"), ("R3", "shuffle")],
        };
        if self.playstation { v } else { v.into_iter().map(|(k, what)| (xbox_sign(k), what)).collect() }
    }

    /// The picture's contents for the overlay.
    pub fn publish(&mut self) -> View {
        let playing = self.playing();
        let now_for = Some((playing, self.version, self.pad, self.on_letters));
        if self.rows_for != now_for {
            self.rows_for = now_for;
            let count = self.list.len();
            self.view.playing = match self.page {
                Page::Home => playing.and_then(|n| self.cat.home(n)).map(|g| g + TOP),
                _ => playing.and_then(|n| self.list.iter().position(|&s| s == n)),
            };
            self.view.rows = Arc::new(self.rows());
            self.view.title = self.title();
            self.view.sub = match self.page {
                Page::Home => song_count(self.cat.songs.len()).into(),
                Page::Settings => "".into(),
                _ => song_count(count).into(),
            };
            self.view.accent = match self.page {
                Page::Station(g) => self.cat.groups[g].accent,
                Page::Queue => BLUE,
                Page::Recent => AMBER,
                Page::Home | Page::Favourites | Page::Search => PINK,
                Page::Settings => GREY,
            };
            self.view.empty = match self.page {
                Page::Favourites => "No favourites yet",
                Page::Queue => "The queue is empty",
                Page::Recent => "Nothing played yet",
                _ => "No songs match",
            };
            self.view.dial = Arc::new(self.cat.groups.iter().map(|g| g.accent).collect());
            self.view.dial_playing = playing.and_then(|n| self.cat.home(n));
            let song: &[_] = &[("Enter", "play"), ("F", "favourite"), ("Q", "queue"), ("X", "shuffle"), ("Tab", "search")];
            let last = if self.pad { self.pad_labels() } else { Vec::new() };
            self.view.keys = Arc::new(match self.page {
                _ if !self.saved.key_labels => Vec::new(),
                _ if self.pad => last,
                Page::Home => vec![("Enter", "open"), ("Tab", "search"), ("N", "next"), ("R", "repeat"), ("X", "shuffle")],
                Page::Queue => vec![("Enter", "play"), ("Q", "remove"), ("N", "next"), ("Esc", "back")],
                Page::Settings => vec![("Enter", "change"), ("Esc", "back")],
                Page::Search => vec![("Enter", "play"), ("Tab", "back")],
                _ => song.to_vec(),
            });
        }
        let dial = match self.page {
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
        v.repeat = self.player.repeat;
        v.shuffle = self.shuffle.is_some();
        v.queued = self.queue.len();
        v.right_side = self.saved.right_side;
        v.size = [0.85, 1.0, 1.2][self.saved.size as usize];
        v.no_song = "DJ or ads";
        if self.open {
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
    beat: Instant,
    frames: u64,
}

static ST: Mutex<Option<Session>> = Mutex::new(None);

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
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
        Session { menu: Menu::new(saved, seed), unlocked: 0, reading: None, was_open: false, beat: now, frames: 0 }
    });
    s.frames += 1;
    if now - s.beat >= Duration::from_secs(600) {
        log(&format!("still running: {} frames in the last {} s", s.frames, (now - s.beat).as_secs()));
        (s.frames, s.beat) = (0, now);
    }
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
    s.menu.pad = keys::with_pad();
    let mut pressed = keys::take();
    if crate::vise::menu_open() {
        // both menus use the arrows and Enter: they are VISE's while its menu is open
        if pressed.contains(&keys::Key::Toggle) && !s.menu.open {
            log("not opened: VISE's menu is open");
        }
        pressed.clear();
        if s.menu.open {
            s.menu.set_open(false, now);
        }
    }
    s.menu.frame(heard, &pressed, &mut Game);

    let open = s.menu.open;
    if open {
        for &h in blocked() {
            native(DISABLE_CONTROL_ACTION, &[0, u64::from(h), 1]);
        }
    }
    if open != s.was_open {
        s.was_open = open;
        BLOCKING.store(open, Ordering::SeqCst);
        if !open {
            // hand the game's D-pad actions back straight away
            for &h in blocked() {
                native(ENABLE_CONTROL_ACTION, &[0, u64::from(h), 1]);
            }
        }
        if open {
            s.menu.playstation = pad::is_playstation();
            swallow::watch_messages();
        }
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
