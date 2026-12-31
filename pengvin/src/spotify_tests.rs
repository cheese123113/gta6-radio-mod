// SPOTIFAST=1 also asks the running Spotifast what it plays (it is not told to do anything) and reads its
// lists; with RADIO_OUT=<folder> the pictures then show the real covers.

use crate::covers::Covers;
use crate::keys::Key;
use crate::overlay::Motion;
use crate::paint::Painter;
use crate::radio::{Do, Page, Way};
use crate::spotify::{self, Cmd, Item, List, Pilot, Repeat, State, Track, Wish, Worker};
use crate::tests::{menu, press, save_picture};
use crate::ui;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn songs(n: usize) -> Arc<Vec<Item>> {
    Arc::new((0..n).map(|k| Item { title: format!("Song {k}").into(), sub: "Someone, Else".into(), uri: format!("spotify:track:{k}"), art: Arc::from([]), secs: 100 }).collect())
}

/// Behaves as Spotifast's source says: one song per play-uri, and its own choice of song after that.
struct App {
    title: String,
    playing: bool,
    pos: f32,
    shuffle: bool,
    repeat: &'static str,
    volume: i32,
    liked: bool,
    /// songs need this long to load; pause does nothing until then
    loading: f32,
    got: Vec<String>,
}

const LEN: f32 = 100.0;

impl App {
    fn new() -> App {
        App { title: "Old one".into(), playing: false, pos: 30.0, shuffle: false, repeat: "off", volume: 100, liked: false, loading: 0.0, got: vec![] }
    }
    fn hear(&mut self, verb: &str) {
        self.got.push(verb.into());
        let (v, a) = verb.split_once(' ').unwrap_or((verb, ""));
        match v {
            "play-uri" => {
                self.title = format!("Song {}", a.rsplit(':').next().unwrap());
                (self.pos, self.playing, self.loading) = (0.0, false, 0.4);
            }
            "play" => self.playing = true,
            "pause" => self.playing = false,
            "next" | "previous" => (self.title, self.pos) = (format!("By {v}"), 0.0),
            "seek-to" => self.pos = a.parse::<f32>().unwrap() / 1000.0,
            "volume-set" => self.volume = a.parse().unwrap(),
            "shuffle-set" => self.shuffle = a == "on",
            "repeat-set" => self.repeat = ["off", "context", "track"].into_iter().find(|r| *r == a).unwrap(),
            "save-toggle" => self.liked = !self.liked,
            _ => {}
        }
    }
    fn run(&mut self, dt: f32) {
        if self.loading > 0.0 {
            self.loading -= dt;
            if self.loading <= 0.0 {
                self.playing = true;
            }
        } else if self.playing {
            self.pos += dt;
            if self.pos >= LEN {
                (self.title, self.pos) = ("Spotify's own pick".into(), 0.0);
            }
        }
    }
    fn line(&self) -> String {
        let state = if self.playing { "playing" } else { "paused" };
        let on = if self.shuffle { "on" } else { "off" };
        format!("{state}\t{}\tSomeone, Else\tAlbum\t{}\t{}\t{}\t{on}\t{}\thttps://x/cover\t{}\tSpotifast", self.title, (self.pos * 1000.0) as u32, LEN * 1000.0, self.volume, self.repeat, if self.liked { "yes" } else { "no" })
    }
}

struct Desk {
    app: App,
    pilot: Pilot,
    now: Instant,
}

impl Desk {
    fn new() -> Desk {
        Desk { app: App::new(), pilot: Pilot::new(7), now: Instant::now() }
    }
    fn track(&self) -> Option<Track> {
        spotify::read_track(&self.app.line(), self.now)
    }
    fn tell(&mut self, c: Cmd) {
        let t = self.track();
        for v in self.pilot.command(c, t.as_ref(), self.now) {
            self.app.hear(&v);
        }
    }
    fn go(&mut self, on: bool, heard: bool, seconds: f32) {
        for _ in 0..(seconds * 10.0) as u32 {
            self.now += Duration::from_millis(100);
            self.app.run(0.1);
            let t = self.track();
            for v in self.pilot.step(on, heard, t.as_ref(), self.now) {
                self.app.hear(&v);
            }
        }
    }
}

#[test]
fn reads_what_spotifast_answers() {
    let now = Instant::now();
    let t = spotify::read_track("playing\tBack In Black\tAC/DC\tBack In Black\t131892\t256000\t85\ton\ttrack\thttps://i.scdn.co/image/x\tyes\tSpotifast\n", now).unwrap();
    assert_eq!((t.playing, &*t.title, &*t.artist, t.volume, t.shuffle, t.repeat, t.liked), (true, "Back In Black", "AC/DC", 85, true, Repeat::One, true));
    assert!((t.pos_now(now + Duration::from_secs(2)) - 133.892).abs() < 0.01);
    assert_eq!(t.pos_now(now + Duration::from_secs(900)), 256.0, "never past the end");
    for bad in ["stopped", "", "playing\tx", "buffering\ta\tb\tc\t1\t2\t3\toff\toff"] {
        assert!(spotify::read_track(bad, now).is_none(), "{bad}");
    }
}

#[test]
fn it_plays_with_the_radio_and_pauses_without_it() {
    let mut d = Desk::new();
    d.go(false, false, 5.0);
    assert!(d.app.got.is_empty(), "not chosen: Spotify is left alone");
    d.go(true, false, 5.0);
    assert!(d.app.got.is_empty(), "no radio yet");
    d.go(true, true, 3.0);
    assert_eq!(d.app.got, ["play"]);
    d.go(true, false, 20.0);
    assert_eq!((d.app.got.join(" "), d.app.playing), ("play pause".into(), false), "out of the car");
    d.go(true, true, 3.0);
    assert!(d.app.playing, "back in the car");
    // paused by the player: stays paused through a car change
    d.tell(Cmd::PlayPause);
    d.go(true, true, 30.0);
    d.go(true, false, 5.0);
    d.go(true, true, 30.0);
    assert!(!d.app.playing);
    d.tell(Cmd::PlayPause);
    d.go(true, true, 1.0);
    assert!(d.app.playing);
    // the game's radio again
    d.go(false, false, 2.0);
    assert!(!d.app.playing);
    d.app.got.clear();
    d.app.playing = true;
    d.go(false, false, 30.0);
    assert!(d.app.got.is_empty() && d.app.playing, "music the player starts later is not touched");
}

#[test]
fn music_already_playing_is_taken_over_without_a_gap() {
    let mut d = Desk::new();
    d.app.playing = true;
    d.go(true, false, 10.0);
    d.go(true, true, 10.0);
    assert!(d.app.got.is_empty() && d.app.playing);
}

#[test]
fn a_pause_while_a_song_loads_is_not_lost() {
    let mut d = Desk::new();
    d.go(true, true, 2.0);
    d.tell(Cmd::Play(songs(5), 2, true));
    d.go(true, true, 0.1);
    d.go(true, false, 8.0);
    assert!(!d.app.playing, "{:?}", d.app.got);
    d.go(true, true, 2.0);
    assert!(d.app.playing);
    assert_eq!(d.app.title, "Song 2");
}

#[test]
fn a_picked_song_does_not_start_the_old_one_first() {
    let mut d = Desk::new();
    d.tell(Cmd::Play(songs(5), 1, true));
    d.go(true, true, 5.0);
    assert_eq!(d.app.got, ["play-uri spotify:track:1"]);
}

#[test]
fn a_list_plays_on_in_order() {
    let mut d = Desk::new();
    d.go(true, true, 1.0);
    d.app.got.clear();
    d.tell(Cmd::Play(songs(4), 1, true));
    d.go(true, true, 320.0);
    let picks: Vec<_> = d.app.got.iter().filter(|v| v.starts_with("play-uri")).cloned().collect();
    assert_eq!(picks, ["play-uri spotify:track:1", "play-uri spotify:track:2", "play-uri spotify:track:3"]);
    assert_eq!(d.app.got.last().unwrap(), "next", "after the last one Spotify goes on by itself");
    // back and next keep to the list
    let mut d = Desk::new();
    d.go(true, true, 1.0);
    d.tell(Cmd::Play(songs(4), 0, true));
    d.go(true, true, 2.0);
    d.tell(Cmd::Next);
    d.go(true, true, 2.0);
    assert_eq!(d.app.title, "Song 1");
    d.tell(Cmd::Back);
    d.go(true, true, 6.0);
    assert_eq!(d.app.title, "Song 0");
    d.tell(Cmd::Back);
    assert_eq!((d.app.title.as_str(), d.app.pos), ("Song 0", 0.0), "back later in a song starts it over");
    // pausing in the car for a long time does not skip anything
    d.go(true, false, 500.0);
    d.go(true, true, 3.0);
    assert_eq!((d.app.title.as_str(), d.app.playing), ("Song 0", true));
}

#[test]
fn shuffle_plays_each_song_once_and_repeat_goes_round() {
    let mut d = Desk::new();
    d.go(true, true, 1.0);
    d.tell(Cmd::Shuffle);
    d.tell(Cmd::Play(songs(6), 3, true));
    d.go(true, true, 610.0);
    let mut seen: Vec<_> = d.app.got.iter().filter(|v| v.starts_with("play-uri")).cloned().collect();
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 6, "{:?}", d.app.got);
    let mut d = Desk::new();
    d.go(true, true, 1.0);
    d.tell(Cmd::Repeat);
    d.tell(Cmd::Play(songs(2), 0, true));
    d.go(true, true, 350.0);
    assert!(d.app.title.starts_with("Song"), "{}", d.app.title);
    assert_eq!(d.app.got.iter().filter(|v| v.starts_with("play-uri")).count(), 4);
}

#[test]
fn a_song_picked_in_spotifast_ends_the_list() {
    let mut d = Desk::new();
    d.go(true, true, 1.0);
    d.tell(Cmd::Play(songs(4), 0, true));
    d.go(true, true, 20.0);
    (d.app.title, d.app.pos) = ("Something else".into(), 0.0);
    d.app.got.clear();
    d.go(true, true, 99.0);
    assert!(d.app.got.is_empty());
    assert_eq!(d.app.title, "Something else");
}

#[test]
fn nothing_loaded_is_said_not_repeated_for_ever() {
    let mut p = Pilot::new(1);
    let mut now = Instant::now();
    let mut sent = vec![];
    for _ in 0..600 {
        now += Duration::from_millis(100);
        sent.extend(p.step(true, true, None, now));
    }
    assert_eq!((sent.len(), p.notice), (3, Some("Pick something to play")));
}

/// A folder of its own, taken away again at the end.
struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Folder {
        let d = std::env::temp_dir().join(format!("radio-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Folder(d)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The tests with a thread share what the sound is told.
static ONE: Mutex<()> = Mutex::new(());

fn serve(socket: &std::path::Path) -> Arc<Mutex<App>> {
    let app = Arc::new(Mutex::new(App::new()));
    let listener = UnixListener::bind(socket).unwrap();
    let there = app.clone();
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let mut line = String::new();
            BufReader::new(&s).read_line(&mut line).unwrap();
            let verb = line.trim_end().strip_prefix("spotifast:").unwrap().to_owned();
            let mut a = there.lock().unwrap();
            let answer = if verb == "nowplaying" { format!("now {}", a.line()) } else { a.hear(&verb); "ok".into() };
            (&s).write_all(format!("spotifast:{answer}\n").as_bytes()).unwrap();
        }
    });
    app
}

#[test]
fn the_thread_talks_to_a_socket_like_spotifasts() {
    static LAUNCHED: AtomicBool = AtomicBool::new(false);
    let _one = spotify::lock(&ONE);
    let dir = Folder::new("socket");
    let socket = dir.0.join("instance.sock");
    let mut w = Worker::new((socket.clone(), dir.0.clone()), Arc::default(), || !LAUNCHED.swap(true, Ordering::SeqCst), 5);
    let wish = |on, radio| Wish { on, radio, menu: true, beat: Some(Instant::now()), ..Wish::default() };
    w.round(wish(false, true), vec![], Instant::now());
    assert!(!w.state().up);
    // started from the menu
    w.round(wish(true, true), vec![Cmd::Start], Instant::now());
    assert!(LAUNCHED.load(Ordering::SeqCst) && w.state().starting.is_some());
    let app = serve(&socket);
    std::thread::sleep(Duration::from_millis(750));
    w.round(wish(true, true), vec![], Instant::now());
    let s = w.state();
    assert!(s.up && s.starting.is_none());
    assert_eq!(s.track.unwrap().title, "Old one");
    assert_eq!(app.lock().unwrap().got, ["play"], "starts as soon as it is there");
    w.round(wish(true, true), vec![Cmd::Volume(-5), Cmd::Seek(10), Cmd::Like, Cmd::Search("artist", "abba".into())], Instant::now());
    let got = app.lock().unwrap().got.clone();
    assert_eq!((&*got[1], &*got[3], &*got[4]), ("volume-set 95", "save-toggle", "play-search artist abba"));
    assert!(got[2].starts_with("seek-to 40"), "{}", got[2]);
    // the game stands still: no frames any more
    app.lock().unwrap().playing = true;
    let mut old = wish(true, true);
    old.beat = Some(Instant::now() - Duration::from_secs(2));
    w.round(old, vec![], Instant::now());
    assert_eq!(app.lock().unwrap().got.last().unwrap(), "pause");
    w.round(wish(true, true), vec![], Instant::now());
    assert!(app.lock().unwrap().playing);
    // the game closes
    w.end(Instant::now());
    assert!(!app.lock().unwrap().playing);
}

fn library() -> spotify::Library {
    let mut l = spotify::Library::default();
    l.put(List::Liked, songs(40).to_vec());
    l.put(List::Playlists, vec![Item { title: "Road trip".into(), sub: "18 songs".into(), uri: "spotify:playlist:abc".into(), art: Arc::from([]), secs: 0 }]);
    l
}

fn state(app: &App, now: Instant) -> State {
    State { up: true, track: spotify::read_track(&app.line(), now).map(Arc::new), library: library(), ..State::default() }
}

#[test]
fn the_menu_controls_spotify() {
    let (mut m, mut f) = menu();
    m.spotify.way = Way::Direct;
    press(&mut m, &mut f, &[Key::Toggle]);
    m.selected = 0;
    press(&mut m, &mut f, &[Key::Enter]);
    assert_eq!((m.page, m.controls()), (Page::Spotify, vec![Do::Start]), "closed: it can only be started");
    let app = App::new();
    m.spotify.state = state(&app, f.now);
    assert!(!m.controls().contains(&Do::PlayPause) && m.controls().contains(&Do::Open(List::Playlists)) && !m.controls().contains(&Do::Open(List::New)));
    // N still means the game's radio
    press(&mut m, &mut f, &[Key::Char('n')]);
    assert!(m.spotify.out.is_empty() && !m.spotify.takes_over());
    press(&mut m, &mut f, &[Key::Enter]);
    assert!(m.spotify.on && m.saved.spotify && m.spotify.takes_over());
    assert_eq!(&*m.publish().now.unwrap().title, "Old one");
    press(&mut m, &mut f, &"nbpxr,.+f".chars().map(Key::Char).collect::<Vec<_>>());
    let out = std::mem::take(&mut m.spotify.out);
    assert_eq!(out, [Cmd::Next, Cmd::Back, Cmd::PlayPause, Cmd::Shuffle, Cmd::Repeat, Cmd::Seek(-10), Cmd::Seek(10), Cmd::Volume(5), Cmd::Like]);
    // a liked song, then a playlist
    m.selected = m.controls().iter().position(|d| *d == Do::Open(List::Liked)).unwrap();
    press(&mut m, &mut f, &[Key::Enter, Key::Down, Key::Down, Key::Enter]);
    assert_eq!(m.page, Page::SpotifyList(List::Liked));
    assert!(matches!(&m.spotify.out[..], [Cmd::Play(l, 2, true)] if l.len() == 40));
    m.spotify.out.clear();
    press(&mut m, &mut f, &[Key::Left, Key::Down, Key::Enter, Key::Enter]);
    assert!(matches!(&m.spotify.out[..], [Cmd::Play(_, 0, false)]), "{:?}", m.page);
    m.spotify.out.clear();
    // search: Spotify first while it is on
    press(&mut m, &mut f, &[Key::Tab]);
    press(&mut m, &mut f, &"abba".chars().map(Key::Char).collect::<Vec<_>>());
    press(&mut m, &mut f, &[Key::Down, Key::Enter]);
    assert_eq!(m.spotify.out, [Cmd::Search("artist", "abba".into())]);
    m.spotify.out.clear();
    // a song of the game takes the radio back
    press(&mut m, &mut f, &[Key::Esc, Key::Tab]);
    press(&mut m, &mut f, &"rosalia".chars().map(Key::Char).collect::<Vec<_>>());
    press(&mut m, &mut f, &[Key::Down, Key::Down, Key::Enter]);
    assert!(!m.spotify.on && !m.saved.spotify && m.playing().is_some());
    // and now the game's songs come first
    m.selected = 0;
    press(&mut m, &mut f, &[Key::Char('q')]);
    assert!(m.publish().rows.last().unwrap().title.contains("on Spotify"));
}

#[test]
fn another_station_takes_the_radio_back_but_another_car_does_not() {
    let (mut m, mut f) = menu();
    m.spotify.way = Way::Direct;
    m.spotify.state = state(&App::new(), f.now);
    m.spotify.on = true;
    m.spotify.car = ([5, 0], Some(f.now));
    let mut run = |m: &mut crate::radio::Menu, seconds: u32, station: u32| {
        for _ in 0..seconds * 50 {
            f.now += Duration::from_millis(20);
            f.station = station;
            press(m, &mut f, &[Key::Char('z')]);
        }
        f.now
    };
    let now = run(&mut m, 10, 7);
    // out, and into a car tuned elsewhere
    run(&mut m, 5, 0);
    m.spotify.car = ([6, 0], Some(now));
    run(&mut m, 5, 9);
    assert!(m.spotify.on);
    // straight from headphones into a car
    let now = run(&mut m, 20, 9);
    m.spotify.car = ([7, 0], Some(now));
    run(&mut m, 5, 11);
    assert!(m.spotify.on);
    run(&mut m, 20, 11);
    run(&mut m, 1, 12);
    assert!(!m.spotify.on, "tuned by the player");
}

/// The radio does as it is told, a moment later.
fn tuned(m: &mut crate::radio::Menu, f: &mut crate::tests::Fake) -> Option<u32> {
    let to = m.spotify.tune.take();
    if let Some(s) = to {
        press(m, f, &[Key::Char('z')]);
        f.station = if s == 0 { 3 } else { s };
    }
    press(m, f, &[Key::Char('z')]);
    to
}

#[test]
fn as_a_station_the_menu_tunes_to_it_and_away() {
    use crate::station::STATION_KEY;
    let (mut m, mut f) = menu();
    m.spotify.way = Way::Station;
    m.spotify.state = state(&App::new(), f.now);
    press(&mut m, &mut f, &[Key::Toggle]);
    m.selected = 0;
    press(&mut m, &mut f, &[Key::Enter, Key::Enter]);
    assert!(!m.spotify.on, "only once the radio is there");
    assert_eq!(tuned(&mut m, &mut f), Some(STATION_KEY));
    assert!(m.spotify.on && m.spotify.asked.is_none() && !m.saved.spotify);
    assert!(!m.controls().contains(&Do::Volume) && m.controls().contains(&Do::PlayPause));
    assert_eq!(&*m.publish().now.unwrap().station, "Spotify");
    // switched off: the station from before
    m.selected = 0;
    press(&mut m, &mut f, &[Key::Enter]);
    assert_eq!(tuned(&mut m, &mut f), Some(7));
    assert!(!m.spotify.on);
    // a song of Spotify's while the game's radio is on: tuned first, and the song is not lost
    m.selected = m.controls().iter().position(|d| *d == Do::Open(List::Liked)).unwrap();
    press(&mut m, &mut f, &[Key::Enter, Key::Enter]);
    assert_eq!(tuned(&mut m, &mut f), Some(STATION_KEY));
    assert!(m.spotify.on && matches!(&m.spotify.out[..], [Cmd::Play(_, 0, true)]));
    m.spotify.out.clear();
    // a song of the game: its radio first, then that song
    press(&mut m, &mut f, &[Key::Tab]);
    press(&mut m, &mut f, &"rosalia".chars().map(Key::Char).collect::<Vec<_>>());
    press(&mut m, &mut f, &[Key::Down, Key::Down, Key::Enter]);
    assert!(m.spotify.on && f.started.is_empty());
    assert_eq!(tuned(&mut m, &mut f), Some(7));
    assert!(!m.spotify.on);
    assert_eq!(f.started.len(), 1);
    // the radio wheel does the same as the menu
    f.station = STATION_KEY;
    press(&mut m, &mut f, &[Key::Char('z')]);
    assert!(m.spotify.on);
    f.station = 9;
    press(&mut m, &mut f, &[Key::Char('z')]);
    assert!(!m.spotify.on && m.spotify.tune.is_none());
    // a radio that does not listen
    while m.open {
        press(&mut m, &mut f, &[Key::Esc]);
    }
    f.now += Duration::from_secs(70);
    press(&mut m, &mut f, &[Key::Toggle]);
    m.selected = 0;
    press(&mut m, &mut f, &[Key::Enter, Key::Enter]);
    assert_eq!(m.spotify.tune.take(), Some(STATION_KEY));
    for _ in 0..250 {
        press(&mut m, &mut f, &[Key::Char('z')]);
    }
    assert!(m.spotify.asked.is_none() && !m.spotify.on);
    assert_eq!(&*m.publish().notice.unwrap().1, "Choose Spotify on the radio wheel");
}

#[test]
fn as_a_station_nothing_plays_before_its_sound_is_led_over() {
    use crate::sound;
    let _one = spotify::lock(&ONE);
    let dir = Folder::new("lead");
    let socket = dir.0.join("instance.sock");
    let app = serve(&socket);
    let mut w = Worker::new((socket, dir.0.clone()), Arc::default(), || false, 5);
    let t0 = Instant::now();
    let mut at = |ms: u64, on: bool, lead: bool, c: Vec<Cmd>| {
        let now = t0 + Duration::from_millis(ms);
        w.round(Wish { on, radio: on, menu: false, beat: Some(now), station: true, lead }, c, now)
    };
    let got = || app.lock().unwrap().got.clone();
    at(0, false, false, vec![]);
    assert!(!sound::WANT.load(Ordering::SeqCst), "left alone on another station");
    at(800, false, true, vec![]);
    assert!(sound::WANT.load(Ordering::SeqCst), "led over while the radio is still tuning");
    let rest = at(900, true, true, vec![Cmd::Play(songs(3), 1, true)]);
    assert!(got().is_empty() && rest < Duration::from_millis(50), "{:?}", got());
    // the sound thread does not run here, so it goes on without it after a while
    at(2400, true, true, vec![]);
    assert_eq!(got(), ["play-uri spotify:track:1"]);
    app.lock().unwrap().run(1.0);
    at(3000, true, true, vec![]);
    at(3100, true, true, vec![]);
    // to another station: paused at once, and only then does it get its own output back
    at(4000, false, false, vec![]);
    assert_eq!(got().last().unwrap(), "pause");
    assert!(sound::WANT.load(Ordering::SeqCst));
    at(4500, false, false, vec![]);
    at(5600, false, false, vec![]);
    assert!(!sound::WANT.load(Ordering::SeqCst));
    // music the player starts on the desktop is theirs
    app.lock().unwrap().playing = true;
    at(9000, false, false, vec![]);
    assert!(app.lock().unwrap().playing && !sound::WANT.load(Ordering::SeqCst));
}

/// In the order the game side does it for the phone: the sound first, then the command, then the wish to hear it.
#[test]
fn the_phone_plays_once_its_sound_is_led_over() {
    let _one = spotify::lock(&ONE);
    let dir = Folder::new("phone");
    let socket = dir.0.join("instance.sock");
    let app = serve(&socket);
    let mut w = Worker::new((socket, dir.0.clone()), Arc::default(), || false, 5);
    let t0 = Instant::now();
    let mut at = |ms: u64, on: bool, lead: bool, c: Vec<Cmd>| {
        let now = t0 + Duration::from_millis(ms);
        w.round(Wish { on, radio: on, menu: true, beat: Some(now), station: true, lead }, c, now);
        w.state()
    };
    let got = || app.lock().unwrap().got.clone();
    assert!(at(0, false, false, vec![]).known);
    at(100, false, true, vec![]);
    at(116, false, true, vec![Cmd::PlayPause]);
    at(132, true, true, vec![]);
    assert!(got().is_empty(), "{:?}", got());
    at(1700, true, true, vec![]);
    at(1800, true, true, vec![]);
    assert_eq!(got(), ["play"], "once");
    at(1900, true, true, vec![Cmd::PlayPause]);
    at(9000, true, true, vec![]);
    assert_eq!(got(), ["play", "pause"], "and stays paused");
}

#[test]
fn the_games_songs_are_quiet_while_spotify_is_on() {
    let (mut m, mut f) = menu();
    m.spotify.way = Way::Direct;
    let mut app = App::new();
    app.playing = true;
    m.spotify.state = state(&app, f.now);
    m.spotify.on = true;
    m.queue.extend([1, 2]);
    for _ in 0..(150.0 / 0.02) as u32 {
        press(&mut m, &mut f, &[Key::Char('z')]);
    }
    assert_eq!((m.queue.len(), m.saved.recent.len()), (2, 0), "the queue waits, nothing counts as played");
    let (n, pop) = m.publish().popup.unwrap();
    assert_eq!((n, &*pop.title, &*pop.station), (1, "Old one", "Spotify"));
    // a mission's own song: Spotify steps aside
    m.spotify.scripted = true;
    assert!(!m.spotify.takes_over());
}

#[test]
fn draw_spotify() {
    let paint = Painter::new().unwrap();
    let (mut m, mut f) = menu();
    m.spotify.way = Way::Direct;
    let (socket, cache) = spotify::places();
    let real = std::env::var("SPOTIFAST").is_ok();
    let mut app = App::new();
    (app.playing, app.volume, app.liked) = (true, 80, true);
    m.spotify.state = state(&app, f.now);
    if real {
        let t = Instant::now();
        let library = spotify::read_library(&cache);
        println!("lists read in {:?}", t.elapsed());
        for l in List::ALL {
            println!("  {}: {}", l.name(), library.get(l).len());
        }
        let line = spotify::ask(&socket, "nowplaying").unwrap();
        m.spotify.state = State { up: true, track: line.strip_prefix("now ").and_then(|l| spotify::read_track(l, f.now)).map(Arc::new), library, ..State::default() };
        let t = m.spotify.state.track.clone().unwrap();
        println!("playing now is found in the liked songs: {}", m.spotify.state.library.get(List::Liked).iter().any(|i| *i.title == *t.title && *i.sub == *t.artist));
    }
    let s = 1440.0 / 1080.0;
    let shot = |m: &mut crate::radio::Menu, name: &str, motion: &mut Motion| {
        m.publish();
        let t = Instant::now();
        Covers::load(&m.spotify.covers, &cache.join("art"));
        let covers = t.elapsed();
        for _ in 0..200 {
            motion.step(&m.publish(), 1.0 / 60.0);
        }
        let size = ui::menu_size(s);
        let mut px = vec![0u8; (size.0 * size.1 * 4) as usize];
        let t = Instant::now();
        ui::draw_menu(&paint, &mut px, s, &m.publish(), &motion.a);
        println!("{name}: {:.1} ms, covers {covers:?}", t.elapsed().as_secs_f32() * 1000.0);
        save_picture(&px, size, name);
    };
    let mut mo = Motion::default();
    press(&mut m, &mut f, &[Key::Toggle]);
    m.selected = 0;
    shot(&mut m, "s1-home", &mut mo);
    press(&mut m, &mut f, &[Key::Enter, Key::Enter]);
    shot(&mut m, "s2-spotify", &mut mo);
    m.selected = m.controls().len() - 1;
    shot(&mut m, "s3-spotify-end", &mut mo);
    m.selected = m.controls().iter().position(|d| *d == Do::Open(List::Liked)).unwrap();
    press(&mut m, &mut f, &[Key::Enter, Key::Down, Key::Down]);
    shot(&mut m, "s4-liked", &mut mo);
    if real {
        press(&mut m, &mut f, &[Key::Left]);
        m.selected = m.controls().iter().position(|d| *d == Do::Open(List::MadeForYou)).unwrap();
        press(&mut m, &mut f, &[Key::Enter]);
        shot(&mut m, "s5-made-for-you", &mut mo);
    }
    press(&mut m, &mut f, &[Key::Tab]);
    press(&mut m, &mut f, &"love b".chars().map(Key::Char).collect::<Vec<_>>());
    shot(&mut m, "s6-search", &mut mo);
    let card = m.publish().now.unwrap();
    let size = ui::popup_size(s);
    let mut px = vec![0u8; (size.0 * size.1 * 4) as usize];
    ui::draw_popup(&paint, &mut px, s, &card, 1.3);
    save_picture(&px, size, "s7-popup");
}
