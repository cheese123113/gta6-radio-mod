// Spotify on the radio, through the Spotifast app that runs beside the game. Spotifast takes one-line
// commands on a socket only this user can open ("spotifast:next") and answers with one line; "nowplaying"
// gives the song, where it is, the volume and so on. The song lists and covers are read from the files
// Spotifast keeps in its cache, so nothing here needs the internet.
//
// When Spotify is a station (station/), the game plays Spotifast's sound (sound.rs): nothing is started before
// its sound has been led over, and it gets its own output back only after it has paused.
//
// Everything runs on its own thread (`run`), so the game never waits for it. `Pilot` decides what to send
// and touches nothing, so the tests can drive it.

use crate::covers::Covers;
use crate::sound::{self, Route};
use serde_json::Value;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Repeat {
    Off,
    All,
    One,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Track {
    pub playing: bool,
    pub title: String,
    pub artist: String,
    /// seconds into the song when it was read, at `at`
    pub pos: f32,
    pub len: f32,
    pub volume: u8,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub art: String,
    pub liked: bool,
    pub at: Instant,
}

impl Track {
    pub fn pos_now(&self, now: Instant) -> f32 {
        let gone = if self.playing { now.saturating_duration_since(self.at).as_secs_f32() } else { 0.0 };
        (self.pos + gone).min(self.len.max(self.pos))
    }

    pub fn same_song(&self, other: &Track) -> bool {
        self.title == other.title && self.artist == other.artist
    }
}

/// The answer to "nowplaying"; None when nothing is loaded.
pub fn read_track(line: &str, at: Instant) -> Option<Track> {
    let f: Vec<&str> = line.trim_end_matches(['\r', '\n']).split('\t').collect();
    if f.len() < 9 || !matches!(f[0], "playing" | "paused") {
        return None;
    }
    let seconds = |s: &str| s.parse::<f32>().unwrap_or(0.0) / 1000.0;
    Some(Track {
        playing: f[0] == "playing",
        title: f[1].into(),
        artist: f[2].into(),
        pos: seconds(f[4]),
        len: seconds(f[5]),
        volume: f[6].parse().unwrap_or(100),
        shuffle: f[7] == "on",
        repeat: match f[8] {
            "track" => Repeat::One,
            "context" => Repeat::All,
            _ => Repeat::Off,
        },
        art: f.get(9).copied().unwrap_or_default().into(),
        liked: f.get(10) == Some(&"yes"),
        at,
    })
}

// ---- the lists Spotifast keeps ----

#[derive(Clone, PartialEq, Debug)]
pub struct Item {
    pub title: Arc<str>,
    pub sub: Arc<str>,
    pub uri: String,
    /// its cover in every size there is, smallest first
    pub art: Arc<[String]>,
    pub secs: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum List {
    Liked,
    Playlists,
    MadeForYou,
    Mixes,
    Top,
    Artists,
    Recent,
    New,
}

impl List {
    pub const ALL: [List; 8] = [List::Liked, List::Playlists, List::MadeForYou, List::Mixes, List::Top, List::Artists, List::Recent, List::New];

    pub fn name(self) -> &'static str {
        match self {
            List::Liked => "Liked songs",
            List::Playlists => "Playlists",
            List::MadeForYou => "Made for you",
            List::Mixes => "Your mixes",
            List::Top => "Your top songs",
            List::Artists => "Your top artists",
            List::Recent => "Played lately",
            List::New => "New releases",
        }
    }

    /// Lists of songs go on with the next one; the others are playlists and such, which Spotify plays through.
    pub fn is_songs(self) -> bool {
        matches!(self, List::Liked | List::Top | List::Recent)
    }
}

#[derive(Default, Clone, PartialEq, Debug)]
pub struct Library([Arc<Vec<Item>>; List::ALL.len()]);

impl Library {
    pub fn get(&self, list: List) -> &Arc<Vec<Item>> {
        &self.0[list as usize]
    }

    /// The very same lists, not only the same songs.
    pub fn same(&self, other: &Library) -> bool {
        self.0.iter().zip(&other.0).all(|(a, b)| Arc::ptr_eq(a, b))
    }

    #[cfg(test)]
    pub fn put(&mut self, list: List, items: Vec<Item>) {
        self.0[list as usize] = Arc::new(items);
    }
}

fn item(v: &Value) -> Option<Item> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let uri = text(&v["uri"]);
    let title = text(&v["name"]);
    let shaped = uri.len() <= 128 && uri.chars().all(|c| c.is_ascii_alphanumeric() || ":-_.%+".contains(c));
    if !uri.starts_with("spotify:") || !shaped || title.is_empty() || v["is_playable"] == Value::Bool(false) {
        return None;
    }
    let names = |v: &Value| v.as_array().map_or(String::new(), |a| a.iter().filter_map(|x| x["name"].as_str()).collect::<Vec<_>>().join(", "));
    let mut sub = names(&v["artists"]);
    if sub.is_empty() {
        sub = match v["items"]["total"].as_u64() {
            Some(1) => "1 song".into(),
            Some(n) => format!("{n} songs"),
            None => plain(v["description"].as_str().unwrap_or_default()),
        };
    }
    let images = if v["images"].is_array() { &v["images"] } else { &v["album"]["images"] };
    let mut art: Vec<(u64, String)> = images.as_array().map_or(Vec::new(), |a| a.iter().map(|i| (i["width"].as_u64().unwrap_or(300), text(&i["url"]))).collect());
    art.sort();
    Some(Item {
        title: title.into(),
        sub: sub.into(),
        uri,
        art: art.into_iter().map(|a| a.1).collect(),
        secs: v["duration_ms"].as_u64().unwrap_or(0) as u32 / 1000,
    })
}

/// A playlist's description without its links.
fn plain(html: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in html.chars() {
        match c {
            '<' => tag = true,
            '>' => tag = false,
            c if !tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&#x27;", "'").replace("&quot;", "\"").trim().to_owned()
}

fn newest(dir: PathBuf) -> Option<(SystemTime, PathBuf)> {
    std::fs::read_dir(dir).ok()?.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).filter(|e| e.1.extension().is_some_and(|x| x == "json")).max()
}

/// The three files, with when each was last written.
fn files(cache: &Path) -> [Option<(SystemTime, PathBuf)>; 3] {
    ["liked-songs", "library", "home"].map(|d| newest(cache.join(d)))
}

pub fn read_library(cache: &Path) -> Library {
    let [liked, library, home] = files(cache).map(|f| f.and_then(|(_, p)| serde_json::from_slice::<Value>(&std::fs::read(p).ok()?).ok()).unwrap_or_default());
    let all = |v: &Value, inner: &str| -> Arc<Vec<Item>> {
        let mut out: Vec<Item> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for v in v.as_array().into_iter().flatten() {
            if let Some(i) = item(if inner.is_empty() { v } else { &v[inner] })
                && seen.insert(i.uri.clone())
            {
                out.push(i);
            }
        }
        Arc::new(out)
    };
    let home = &home["data"];
    Library(List::ALL.map(|l| match l {
        List::Liked => all(&liked["items"], "track"),
        List::Playlists => all(&library["data"], ""),
        List::MadeForYou => all(&home["made_for_you"], ""),
        List::Mixes => all(&home["top_mixes"], ""),
        List::Top => all(&home["top_tracks"], ""),
        List::Artists => all(&home["top_artists"], ""),
        List::Recent => all(&home["recently_played"], "track"),
        List::New => all(&home["new_releases"], ""),
    }))
}

// ---- what to send ----

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    /// a song of a list (the rest follows), or one playlist, album or artist
    Play(Arc<Vec<Item>>, usize, bool),
    /// "track" or "artist", and the words
    Search(&'static str, String),
    PlayPause,
    Next,
    Back,
    /// seconds from here
    Seek(i32),
    /// percentage points
    Volume(i32),
    Shuffle,
    Repeat,
    Like,
    /// start the app
    Start,
}

/// A list of songs being played: Spotifast is only ever given one song, so the next one is sent as this ends.
struct Follow {
    list: Arc<Vec<Item>>,
    at: usize,
    /// already played in this round
    played: Vec<usize>,
    asked: Instant,
    seen: bool,
}

pub struct Pilot {
    heard: bool,
    /// music should play again when the radio is next heard
    resume: bool,
    /// asked to play: last time, and how often
    starting: Option<(Instant, u32)>,
    /// asked to pause: until when to insist, and last time
    hushing: Option<(Instant, Instant)>,
    follow: Option<Follow>,
    /// the song last seen, and how much of it was left
    last: Option<(Track, f32)>,
    rolls: u64,
    pub notice: Option<&'static str>,
}

/// The next song is sent this long before the end of the one playing.
const END: f32 = 0.6;
const WAIT_START: Duration = Duration::from_secs(4);

pub fn is(t: &Track, i: &Item) -> bool {
    *t.title == *i.title && (i.sub.is_empty() || *t.artist == *i.sub || i.sub.split(", ").next().is_some_and(|a| t.artist.starts_with(a)))
}

impl Pilot {
    pub fn new(seed: u64) -> Pilot {
        Pilot { heard: false, resume: true, starting: None, hushing: None, follow: None, last: None, rolls: seed | 1, notice: None }
    }

    fn go(&mut self, at: usize, now: Instant) -> Vec<String> {
        let Some(f) = &mut self.follow else { return Vec::new() };
        if !f.played.contains(&at) {
            f.played.push(at);
        }
        (f.at, f.asked, f.seen) = (at, now, false);
        self.starting = Some((now, 1));
        self.resume = true;
        vec![format!("play-uri {}", f.list[at].uri)]
    }

    /// The song after this one in the list.
    fn after(&mut self, t: Option<&Track>) -> Option<usize> {
        let (shuffle, wrap) = t.map_or((false, false), |t| (t.shuffle, t.repeat != Repeat::Off));
        self.rolls ^= self.rolls << 13;
        self.rolls ^= self.rolls >> 7;
        self.rolls ^= self.rolls << 17;
        let f = self.follow.as_mut()?;
        let n = f.list.len();
        if !shuffle {
            return if f.at + 1 < n { Some(f.at + 1) } else { wrap.then_some(0) };
        }
        let mut left: Vec<usize> = (0..n).filter(|k| !f.played.contains(k)).collect();
        if left.is_empty() && wrap {
            f.played.clear();
            left = (0..n).filter(|k| *k != f.at || n == 1).collect();
        }
        (!left.is_empty()).then(|| left[(self.rolls >> 11) as usize % left.len()])
    }

    fn next(&mut self, t: Option<&Track>, now: Instant) -> Vec<String> {
        match self.after(t) {
            Some(k) => self.go(k, now),
            None => {
                self.follow = None;
                vec!["next".into()]
            }
        }
    }

    pub fn command(&mut self, c: Cmd, t: Option<&Track>, now: Instant) -> Vec<String> {
        let playing = t.is_some_and(|t| t.playing);
        match c {
            Cmd::Play(list, at, songs) => {
                let Some(i) = list.get(at) else { return Vec::new() };
                if songs {
                    self.follow = Some(Follow { list, at, played: Vec::new(), asked: now, seen: false });
                    return self.go(at, now);
                }
                let send = format!("play-uri {}", i.uri);
                self.follow = None;
                self.starting = Some((now, 1));
                self.resume = true;
                vec![send]
            }
            Cmd::Search(kind, words) => {
                self.follow = None;
                self.starting = Some((now, 1));
                self.resume = true;
                vec![format!("play-search {kind} {words}")]
            }
            Cmd::PlayPause => {
                self.starting = (!playing).then_some((now, 1));
                self.resume = !playing;
                vec![if playing { "pause" } else { "play" }.into()]
            }
            Cmd::Next => self.next(t, now),
            Cmd::Back => {
                let begun = t.is_some_and(|t| t.pos_now(now) > 4.0);
                match self.follow.as_ref().and_then(|f| f.played.iter().rev().nth(1).copied()) {
                    _ if begun => vec!["seek-to 0".into()],
                    Some(before) => {
                        if let Some(f) = &mut self.follow {
                            f.played.pop();
                        }
                        self.go(before, now)
                    }
                    None => {
                        self.follow = None;
                        vec!["previous".into()]
                    }
                }
            }
            Cmd::Seek(by) => {
                let Some(t) = t.filter(|t| t.len > 1.0) else { return Vec::new() };
                let to = (t.pos_now(now) + by as f32).clamp(0.0, t.len - 1.0);
                vec![format!("seek-to {}", (to * 1000.0) as u32)]
            }
            Cmd::Volume(by) => {
                let Some(t) = t else { return Vec::new() };
                vec![format!("volume-set {}", (i32::from(t.volume) + by).clamp(0, 100))]
            }
            Cmd::Shuffle => t.map_or(Vec::new(), |t| vec![format!("shuffle-set {}", if t.shuffle { "off" } else { "on" })]),
            Cmd::Repeat => t.map_or(Vec::new(), |t| {
                let to = match t.repeat {
                    Repeat::Off => "context",
                    Repeat::All => "track",
                    Repeat::One => "off",
                };
                vec![format!("repeat-set {to}")]
            }),
            Cmd::Like => vec!["save-toggle".into()],
            Cmd::Start => {
                self.resume = true;
                Vec::new()
            }
        }
    }

    /// Spotifast was closed.
    pub fn lost(&mut self) {
        if self.heard {
            self.resume = self.starting.is_some() || self.last.as_ref().is_some_and(|l| l.0.playing);
        }
        (self.heard, self.starting, self.hushing, self.follow) = (false, None, None, None);
    }

    /// Called several times a second. `on`: Spotify is chosen; `heard`: and the player hears a radio now.
    pub fn step(&mut self, on: bool, heard: bool, t: Option<&Track>, now: Instant) -> Vec<String> {
        let mut out = Vec::new();
        let playing = t.is_some_and(|t| t.playing);
        if heard && !self.heard {
            self.hushing = None;
            // a song picked from the menu is already on its way
            let picked = self.starting.is_some_and(|s| now.saturating_duration_since(s.0) < WAIT_START);
            if self.resume && !playing && !picked {
                out.push("play".into());
                self.starting = Some((now, 1));
            }
        } else if self.heard && !heard {
            // a song still loading can start late; one that plays pauses at once
            let insist = if self.starting.is_some() { 5000 } else { 1200 };
            let active = playing || self.starting.is_some();
            self.resume = active || !on;
            self.starting = None;
            if active {
                out.push("pause".into());
                self.hushing = Some((now + Duration::from_millis(insist), now));
            }
        }
        self.heard = heard;
        if let Some((until, last)) = self.hushing {
            // a pause sent while a song was still starting is lost
            if now > until {
                self.hushing = None;
            } else if playing && now - last > Duration::from_millis(700) {
                out.push("pause".into());
                self.hushing = Some((until, now));
            }
        }
        if let Some((asked, tries)) = self.starting {
            if playing && self.follow.as_ref().is_none_or(|f| f.seen) {
                self.starting = None;
            } else if heard && now - asked > WAIT_START {
                if playing {
                    self.starting = None;
                } else if tries < 3 {
                    out.push("play".into());
                    self.starting = Some((now, tries + 1));
                } else {
                    self.starting = None;
                    self.notice = Some(if t.is_some() { "Spotify would not start playing" } else { "Pick something to play" });
                }
            }
        }
        out.extend(self.follow_on(heard, t, now));
        if let Some(t) = t {
            self.last = Some((t.clone(), t.len - t.pos_now(now)));
        }
        out
    }

    fn follow_on(&mut self, heard: bool, t: Option<&Track>, now: Instant) -> Vec<String> {
        let Some(f) = &mut self.follow else { return Vec::new() };
        let Some(t) = t else { return Vec::new() };
        if is(t, &f.list[f.at]) {
            // the same song again only counts once it has begun anew
            f.seen |= t.playing;
            let left = t.len - t.pos_now(now);
            if f.seen && heard && t.playing && t.len > 5.0 && left <= END && t.repeat != Repeat::One && now - f.asked > Duration::from_secs(3) {
                return self.next(Some(t), now);
            }
        } else if f.seen {
            // another song: this one ended a moment too soon, or something else was picked in Spotifast
            let ended = self.last.as_ref().is_some_and(|(l, left)| is(l, &f.list[f.at]) && *left < 3.0);
            if ended && heard && t.repeat != Repeat::One {
                return self.next(Some(t), now);
            }
            self.follow = None;
        } else if now - f.asked > Duration::from_secs(20) {
            self.follow = None;
        }
        Vec::new()
    }
}

// ---- the thread ----

/// What the menu tells the thread each frame.
#[derive(Default, Clone, Copy)]
pub struct Wish {
    pub on: bool,
    /// a radio is on, so Spotify may be heard
    pub radio: bool,
    pub menu: bool,
    pub beat: Option<Instant>,
    /// Spotify is a station
    pub station: bool,
    /// and the radio is on it, or on its way there
    pub lead: bool,
}

/// What the thread tells the menu.
#[derive(Default, Clone)]
pub struct State {
    /// Spotifast answers
    pub up: bool,
    /// it was asked at all
    pub known: bool,
    /// being started since
    pub starting: Option<Instant>,
    pub track: Option<Arc<Track>>,
    pub library: Library,
    /// the playing song's cover for the radio wheel, numbered
    pub cover: Option<(u64, crate::station::tile::Pixels)>,
    pub notice: Option<(u64, &'static str)>,
}

pub static WISH: Mutex<Wish> = Mutex::new(Wish { on: false, radio: false, menu: false, beat: None, station: false, lead: false });
pub static STATE: Mutex<Option<State>> = Mutex::new(None);

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The game stands still (pause menu, loading) when no frame has come for this long.
const STILL: Duration = Duration::from_millis(900);

/// Where Spotifast listens, and its cache folder.
pub fn places() -> (PathBuf, PathBuf) {
    use std::os::unix::fs::MetadataExt;
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let run = env("XDG_RUNTIME_DIR").unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", std::fs::metadata("/proc/self").map_or(1000, |m| m.uid()))));
    let cache = env("XDG_CACHE_HOME").or_else(|| env("HOME").map(|h| h.join(".cache"))).unwrap_or_default();
    (run.join("spotifast/instance.sock"), cache.join("spotifast"))
}

pub fn ask(socket: &Path, verb: &str) -> std::io::Result<String> {
    let bad = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    let mut s = UnixStream::connect(socket)?;
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    s.set_write_timeout(Some(Duration::from_secs(2)))?;
    s.write_all(format!("spotifast:{verb}\n").as_bytes())?;
    let mut answer = Vec::new();
    s.take(16 * 1024).read_to_end(&mut answer)?;
    let line = String::from_utf8_lossy(&answer);
    line.lines().next().and_then(|l| l.strip_prefix("spotifast:")).map(Into::into).ok_or_else(bad)
}

pub struct Worker {
    socket: PathBuf,
    cache: PathBuf,
    pilot: Pilot,
    covers: Arc<Mutex<Covers>>,
    /// starts Spotifast; false if it could not
    launch: fn() -> bool,
    state: State,
    read: Option<[Option<(SystemTime, PathBuf)>; 3]>,
    looked: Option<Instant>,
    /// unanswered questions in a row
    missed: u32,
    was_menu: bool,
    /// the address of the cover in `state`, and when its file was last looked for
    cover: (String, Option<Instant>),
    covers_read: u64,
    /// the sound belongs to the game since, and until
    led: Option<(Instant, Instant)>,
    /// commands waiting for the sound to be led over
    held: Vec<Cmd>,
    muted: bool,
}

impl Worker {
    pub fn new((socket, cache): (PathBuf, PathBuf), covers: Arc<Mutex<Covers>>, launch: fn() -> bool, seed: u64) -> Worker {
        Worker { socket, cache, pilot: Pilot::new(seed), covers, launch, state: State::default(), read: None, looked: None, missed: 0, was_menu: false, cover: (String::new(), None), covers_read: 0, led: None, held: Vec::new(), muted: false }
    }

    fn say(&mut self, text: &'static str) {
        self.state.notice = Some((self.state.notice.map_or(1, |n| n.0 + 1), text));
    }

    fn send(&mut self, verbs: Vec<String>) {
        for v in verbs {
            // what was searched for is nobody's business
            let shown = if v.starts_with("play-search") { "play-search" } else { &v };
            match ask(&self.socket, &v) {
                Ok(a) if a == "ok" => crate::log(&format!("spotify: {shown}")),
                Ok(_) => crate::log(&format!("error: spotify: {shown}: refused")),
                Err(e) => crate::log(&format!("error: spotify: {shown}: {e}")),
            }
        }
    }

    fn look(&mut self, now: Instant) {
        let was = self.state.up;
        match ask(&self.socket, "nowplaying") {
            Ok(a) => {
                self.missed = 0;
                self.state.up = true;
                self.state.starting = None;
                self.state.track = a.strip_prefix("now ").and_then(|l| read_track(l, now)).map(Arc::new);
            }
            Err(e) => {
                // busy is not closed
                self.missed += 1;
                let gone = matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused);
                if gone || self.missed >= 3 {
                    self.state.up = false;
                    self.state.track = None;
                    self.pilot.lost();
                }
            }
        }
        self.looked = Some(now);
        self.state.known = true;
        if was != self.state.up {
            crate::log(if self.state.up { "spotify: Spotifast is there" } else { "spotify: Spotifast is closed" });
        }
    }

    /// The cover's file, for the radio wheel. Spotifast saves it a moment after the song begins.
    fn cover(&mut self, now: Instant) {
        let art = self.state.track.as_ref().map_or("", |t| t.art.as_str());
        if art != self.cover.0 {
            self.cover = (art.into(), None);
            self.state.cover = None;
        }
        if self.state.cover.is_none() && !art.is_empty() && self.cover.1.is_none_or(|t| now - t > Duration::from_millis(400)) {
            self.cover.1 = Some(now);
            let name = sha1_smol::Sha1::from(art.as_bytes()).digest().to_string();
            if let Ok(b) = std::fs::read(self.cache.join("art").join(name))
                && b.len() < 4 << 20
                && let Some(p) = crate::station::tile::cover(&b)
            {
                self.covers_read += 1;
                self.state.cover = Some((self.covers_read, p));
            }
        }
    }

    /// Leads the sound to the game and back. True once Spotifast may play.
    fn lead(&mut self, wish: &Wish, now: Instant) -> bool {
        // a while longer: the pause has to come first, or the last notes are heard outside the game
        let playing = self.state.track.as_ref().is_some_and(|t| t.playing);
        if wish.lead {
            self.led = Some((self.led.map_or(now, |l| l.0), now + Duration::from_millis(1500)));
        } else if let Some((_, until)) = self.led
            && (now > until || !playing && now + Duration::from_millis(1100) > until)
        {
            self.led = None;
        }
        sound::WANT.store(self.led.is_some() && self.state.up, Ordering::Release);
        if !wish.station {
            return true;
        }
        if let Some(volume) = self.state.track.as_ref().map(|t| t.volume) {
            sound::player_volume(volume);
            let muted = wish.on && volume == 0;
            if muted && !self.muted {
                self.say("Spotifast is muted");
            }
            self.muted = muted;
        }
        let Some((since, _)) = self.led else { return true };
        // not for ever: heard from the wrong place is better than not at all
        !matches!(sound::route(), Route::Off | Route::Settling) || now - since > Duration::from_millis(1500)
    }

    /// One round. Returns how long to rest.
    pub fn round(&mut self, wish: Wish, commands: Vec<Cmd>, now: Instant) -> Duration {
        let awake = wish.on || wish.lead || wish.menu || !commands.is_empty() || self.state.starting.is_some();
        if wish.menu && !self.was_menu || self.read.is_none() {
            // again when the menu opens: Spotifast may have written newer lists and covers
            lock(&self.covers).retry();
            let now_there = files(&self.cache);
            if self.read.as_ref() != Some(&now_there) {
                self.state.library = read_library(&self.cache);
                self.read = Some(now_there);
            }
        }
        self.was_menu = wish.menu;
        if awake && (self.state.up || self.looked.is_none_or(|t| now - t > Duration::from_millis(700))) {
            self.look(now);
        }
        let settled = self.lead(&wish, now);
        self.cover(now);
        self.held.extend(commands);
        let commands: Vec<Cmd> = self.held.extract_if(.., |c| settled || !self.state.up || *c == Cmd::Start).collect();
        for c in commands {
            if c == Cmd::Start && !self.state.up && self.state.starting.is_none() {
                if (self.launch)() {
                    self.state.starting = Some(now);
                } else {
                    self.say("Spotifast could not be started");
                }
            }
            let t = self.state.track.clone();
            let verbs = self.pilot.command(c, t.as_deref(), now);
            self.send(verbs);
        }
        if self.state.starting.is_some_and(|t| now - t > Duration::from_secs(25)) {
            self.state.starting = None;
            self.say("Spotifast did not start");
        }
        let playing_game = wish.beat.is_some_and(|b| now.saturating_duration_since(b) < STILL);
        if self.state.up {
            let t = self.state.track.clone();
            let verbs = self.pilot.step(wish.on, wish.on && wish.radio && playing_game && settled, t.as_deref(), now);
            self.send(verbs);
        }
        if let Some(n) = self.pilot.notice.take() {
            self.say(n);
        }
        Covers::load(&self.covers, &self.cache.join("art"));
        Duration::from_millis(match () {
            () if !settled => 25,
            () if awake => 100,
            () => 400,
        })
    }

    pub fn state(&self) -> State {
        self.state.clone()
    }

    /// The game closes: no music without it, unless Spotify was not on the radio.
    pub fn end(&mut self, now: Instant) {
        if self.state.up {
            self.look(now);
            let t = self.state.track.clone();
            let verbs = self.pilot.step(false, false, t.as_deref(), now);
            let paused = !verbs.is_empty();
            self.send(verbs);
            if paused && self.led.is_some() {
                // its sound is still the game's; the last of it is to end there
                std::thread::sleep(Duration::from_millis(300));
            }
        }
    }
}

pub fn run(mut w: Worker, commands: &Receiver<Cmd>, stop: &AtomicBool) {
    crate::station::tile::prepare();
    let mut rest = Duration::ZERO;
    while !stop.load(Ordering::Acquire) {
        let first = match commands.recv_timeout(rest) {
            Ok(c) => Some(c),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        // the wish first: a picked song's command is always sent before the wish that turns Spotify on
        let wish = *lock(&WISH);
        let all: Vec<Cmd> = first.into_iter().chain(commands.try_iter()).collect();
        rest = w.round(wish, all, Instant::now());
        *lock(&STATE) = Some(w.state());
    }
    w.end(Instant::now());
}
