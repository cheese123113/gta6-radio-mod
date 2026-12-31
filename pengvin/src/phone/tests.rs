use super::draw::{self, Anim, Artist, SCREEN};
use super::link::{self, Facts, Radio, Way};
use super::model::*;
use crate::covers::Covers;
use crate::spotify::{self, Item, Library, List, Repeat, Track};
use pengvin_mod::phone::*;
use std::sync::{Arc, Mutex};
use std::time::Instant;

fn items(name: &str, n: usize, kind: &str) -> Vec<Item> {
    (0..n).map(|k| Item { title: format!("{name} {k}").into(), sub: "Someone, Else".into(), uri: format!("spotify:{kind}:{name}{k}"), art: Arc::from([]), secs: if kind == "track" { 187 + k as u32 } else { 0 } }).collect()
}

fn library() -> Library {
    let mut l = Library::default();
    l.put(List::Liked, items("Liked", 40, "track"));
    l.put(List::Playlists, items("Playlist", 3, "playlist"));
    l.put(List::MadeForYou, items("Made", 6, "playlist"));
    l.put(List::Mixes, items("Mix", 6, "playlist"));
    l.put(List::Top, items("Top", 12, "track"));
    l.put(List::Artists, items("Artist", 9, "artist"));
    l.put(List::Recent, items("Lately", 20, "track"));
    l.put(List::New, items("New", 7, "album"));
    l
}

fn track(title: &str) -> Arc<Track> {
    Arc::new(Track { playing: true, title: title.into(), artist: "Someone, Else".into(), pos: 63.0, len: 201.0, volume: 80, shuffle: true, repeat: Repeat::One, art: String::new(), liked: true, at: Instant::now() })
}

fn model() -> Model {
    let mut m = Model::default();
    m.news(&library(), Some(&track("Liked 3")), true, false, 70, Some((21, 7, true)), "Headphones");
    m
}

fn go(m: &mut Model, presses: &[u32]) {
    for p in presses {
        m.press(*p, false);
    }
}

#[test]
fn finds_its_way_around() {
    let mut m = model();
    go(&mut m, &[PRESS_ACCEPT]);
    assert_eq!(m.list, Some(List::Liked), "the first tile");
    go(&mut m, &[PRESS_ACCEPT]);
    assert_eq!(m.wants, [Want::PlayPause], "a song of the list plays already");
    m.wants.clear();
    go(&mut m, &[PRESS_DOWN, PRESS_DOWN, PRESS_ACCEPT]);
    assert_eq!(m.wants, [Want::Play(List::Liked, 1)]);
    go(&mut m, &[PRESS_DOWN, PRESS_DOWN, PRESS_ACCEPT]);
    assert!(m.playing, "the song that plays opens its own page");
    m.wants.clear();
    go(&mut m, &[PRESS_ACCEPT, PRESS_RIGHT, PRESS_ACCEPT, PRESS_SECOND, PRESS_FIRST, PRESS_UP, PRESS_RIGHT, PRESS_DOWN, PRESS_DOWN, PRESS_LEFT]);
    assert_eq!(m.wants, [Want::PlayPause, Want::Next, Want::Like, Want::PlayPause, Want::Seek(10), Want::Volume(-5)]);
    assert!(m.press(PRESS_BACK, false) && !m.playing && m.list.is_some());
    assert!(m.press(PRESS_BACK, false) && m.list.is_none());
    assert!(!m.press(PRESS_BACK, false), "back to the phone's own home");
}

/// Whatever is pressed, nothing breaks, and Back always leads out.
#[test]
fn any_presses_at_all() {
    let all = [PRESS_UP, PRESS_DOWN, PRESS_LEFT, PRESS_RIGHT, PRESS_ACCEPT, PRESS_BACK, PRESS_FIRST, PRESS_SECOND];
    let mut roll = 0x9e37_79b9_7f4a_7c15u64;
    let covers = Mutex::new(Covers::default());
    let mut artist = Artist::new().unwrap();
    let mut a = Anim::default();
    let mut m = model();
    let (full, empty) = (library(), Library::default());
    let mut seen = std::collections::HashSet::new();
    for n in 0..60_000 {
        roll ^= roll << 13;
        roll ^= roll >> 7;
        roll ^= roll << 17;
        let r = (roll >> 20) as usize;
        match r % 40 {
            0 => m.shoulder(r & 64 != 0),
            1 => m.wheel((r >> 8) as i32 % 5 - 2),
            2 => m.type_text(["a", "li", " ", "å", "x y"][(r >> 8) % 5]),
            3 => {
                m.delete();
            }
            4 => m.pad = r & 64 != 0,
            5 if n % 7 == 0 => m.news(if r & 64 != 0 { &full } else { &empty }, (r & 128 != 0).then(|| track("Top 2")).as_ref(), r & 0x700 != 0, r & 0x800 != 0, 50, None, "x"),
            _ => {
                m.press(all[(r >> 8) % 8], r & 0x10_0000 != 0);
            }
        }
        m.wants.clear();
        seen.insert((m.tab as u8, m.zone as u8, m.list.is_some(), m.playing, m.letters));
        a.step(&m, None, 0.033);
        if n % 60 == 0 {
            artist.draw(&m, &a, &covers, Instant::now());
        }
        if n % 500 == 0 {
            let mut out = m.clone();
            assert!((0..8).any(|_| !out.press(PRESS_BACK, false)), "no way out");
        }
    }
    assert!(seen.len() > 15, "{seen:?}");
}

#[test]
fn searches() {
    let mut m = model();
    m.shoulder(true);
    assert!(m.typing() && m.tab == Tab::Search);
    m.type_text("li 1");
    assert_eq!(&m.found[..2], [Entry::Song, Entry::Artist]);
    assert_eq!(m.item(m.found[2]).unwrap().title.as_ref(), "Liked 1");
    go(&mut m, &[PRESS_DOWN, PRESS_ACCEPT]);
    assert_eq!(m.wants, [Want::Search("track", "li 1".into())]);
    // with a pad: the letters
    m.pad = true;
    go(&mut m, &[PRESS_UP, PRESS_ACCEPT]);
    assert!(m.letters);
    m.typed.clear();
    m.letter = (1, 0);
    go(&mut m, &[PRESS_ACCEPT, PRESS_RIGHT, PRESS_ACCEPT, PRESS_SECOND, PRESS_DOWN, PRESS_ACCEPT, PRESS_FIRST]);
    assert_eq!(m.typed, "qw ");
    m.letter = (4, 0);
    go(&mut m, &[PRESS_LEFT, PRESS_ACCEPT]);
    assert!(!m.letters, "done");
}

#[test]
fn closed_spotify_is_opened() {
    let mut m = Model::default();
    go(&mut m, &[PRESS_ACCEPT]);
    assert!(m.wants.is_empty(), "not known yet");
    m.known = true;
    assert!(m.press(PRESS_ACCEPT, false));
    assert_eq!(m.wants, [Want::Start]);
    assert!(!m.press(PRESS_BACK, false));
}

#[test]
fn only_a_radio_plays_it() {
    let on = |radio, spotify, seated, headphones| Facts { radio, spotify, seated, headphones };
    assert_eq!(link::way(on(false, false, false, false)), Way::Nothing, "on foot without headphones");
    assert_eq!(link::way(on(false, false, false, true)), Way::Tune(Radio::Headphones), "their radio is off");
    assert_eq!(link::way(on(true, false, false, true)), Way::Tune(Radio::Heard), "it plays something else");
    assert_eq!(link::way(on(true, true, false, true)), Way::Ready);
    // the game takes them off in a vehicle, whatever they are set to
    assert_eq!(link::way(on(false, false, true, true)), Way::Tune(Radio::Vehicle));
    assert_eq!(link::way(on(false, true, true, false)), Way::Tune(Radio::Vehicle), "on Spotify but switched off");
    assert_eq!(link::way(on(true, true, true, false)), Way::Ready);
    assert_eq!(on(false, false, false, false).output(false), "No headphones");
    assert_eq!(on(false, false, false, true).output(true), "Connecting\u{2026}");
}

#[test]
fn the_icon_is_a_circle() {
    let t = super::tile(&draw::logo().unwrap()).unwrap();
    let alpha = |x: u32, y: u32| t.pixel(x, y).unwrap().alpha();
    for (x, y) in [(0, 0), (255, 0), (0, 255), (255, 255), (30, 30), (225, 30)] {
        assert_eq!(alpha(x, y), 0, "{x} {y}");
    }
    for (x, y) in [(128, 3), (3, 128), (252, 128), (128, 252), (128, 128), (44, 44)] {
        assert_eq!(alpha(x, y), 255, "{x} {y}");
    }
}

#[test]
fn draw_the_app() {
    let mut artist = Artist::new().unwrap();
    let covers = Arc::new(Mutex::new(Covers::default()));
    let real = std::env::var("SPOTIFAST").is_ok();
    let (socket, cache) = spotify::places();
    let mut m = model();
    if real {
        let line = spotify::ask(&socket, "nowplaying").unwrap();
        let t = line.strip_prefix("now ").and_then(|l| spotify::read_track(l, Instant::now())).map(Arc::new);
        m = Model::default();
        m.news(&spotify::read_library(&cache), t.as_ref(), true, false, 70, Some((21, 7, true)), "Headphones");
    }
    let steps = std::cell::Cell::new(150);
    let mut shot = |m: &Model, name: &str| {
        let mut a = Anim::default();
        a.step(m, None, 0.03);
        for _ in 0..steps.get() {
            a.step(m, draw::accent(m, &covers), 0.03);
        }
        let now = m.track.as_ref().map_or_else(Instant::now, |t| t.at);
        for _ in 0..2 {
            artist.draw(m, &a, &covers, now);
            Covers::load(&covers, &cache.join("art"));
        }
        let t = Instant::now();
        artist.draw(m, &a, &covers, now);
        println!("{name}: {:.1} ms", t.elapsed().as_secs_f32() * 1000.0);
        assert!(artist.screen.chunks_exact(4).all(|p| p[3] == 255));
        if let Ok(dir) = std::env::var("RADIO_OUT") {
            let size = tiny_skia::IntSize::from_wh(SCREEN.0 as u32, SCREEN.1 as u32).unwrap();
            // as it looks on the phone, whose pixels are higher than wide
            let p = tiny_skia::Pixmap::from_vec(artist.screen.clone(), size).unwrap();
            let mut out = tiny_skia::Pixmap::new(512, 896).unwrap();
            let q = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bicubic, ..Default::default() };
            out.draw_pixmap(0, 0, p.as_ref(), &q, tiny_skia::Transform::from_scale(1.0, 0.875), None);
            out.save_png(std::path::Path::new(&dir).join(format!("{name}.png"))).unwrap();
        }
    };
    shot(&m, "p1-home");
    go(&mut m, &[PRESS_DOWN, PRESS_DOWN, PRESS_DOWN, PRESS_DOWN, PRESS_RIGHT, PRESS_RIGHT]);
    shot(&m, "p2-shelves");
    let mut mini = m.clone();
    mini.zone = Zone::Mini;
    shot(&mini, "p3-mini");
    m = { m.home_row = 0; m };
    go(&mut m, &[PRESS_ACCEPT]);
    shot(&m, "p4-list");
    go(&mut m, &[PRESS_DOWN; 8]);
    shot(&m, "p5-list-down");
    go(&mut m, &[PRESS_SECOND]);
    shot(&m, "p6-player");
    // moving titles and a list sliding in, part of the way
    steps.set(190);
    shot(&m, "p6b-player-later");
    steps.set(150);
    go(&mut m, &[PRESS_UP]);
    shot(&m, "p7-player-seek");
    go(&mut m, &[PRESS_BACK, PRESS_BACK]);
    m.shoulder(true);
    shot(&m, "p8-search");
    m.type_text("l");
    go(&mut m, &[PRESS_DOWN, PRESS_DOWN, PRESS_DOWN]);
    shot(&m, "p9-found");
    m.pad = true;
    m.found_at = 0;
    go(&mut m, &[PRESS_ACCEPT]);
    m.letter = (2, 4);
    shot(&m, "p10-letters");
    go(&mut m, &[PRESS_BACK]);
    m.shoulder(true);
    go(&mut m, &[PRESS_DOWN]);
    shot(&m, "p11-library");
    let mut off = Model { known: true, ..Model::default() };
    shot(&off, "p12-closed");
    off.starting = true;
    shot(&off, "p13-starting");
    if let Ok(dir) = std::env::var("RADIO_OUT") {
        super::tile(&draw::logo().unwrap()).unwrap().save_png(std::path::Path::new(&dir).join("p0-icon.png")).unwrap();
    }
}

/// Two pads, one of them lying still, and the keyboard.
#[test]
fn the_shoulder_buttons_change_tabs_once() {
    use pengvin_mod::input::{PAD_DPAD_DOWN, PAD_RIGHT_SHOULDER as R1};
    super::tell(|m| *m = model());
    super::OPEN.store(true, std::sync::atomic::Ordering::SeqCst);
    let polls = |held: u32| {
        for _ in 0..5 {
            super::on_pad(0, 0);
            assert_eq!(super::on_pad(1, held), held & R1, "kept from the game");
        }
    };
    let tab = || super::with(|m| (m.tab, m.pad));
    polls(R1);
    assert_eq!(tab(), (Tab::Home, true));
    polls(0);
    assert_eq!(tab().0, Tab::Search);
    // the radio menu's buttons
    polls(R1);
    polls(R1 | PAD_DPAD_DOWN);
    polls(R1 | PAD_DPAD_DOWN);
    polls(0);
    assert_eq!(tab().0, Tab::Search);
    assert!(super::typing());
    assert!(!super::on_key(0x0d, true, 0, 0) && !super::on_key(0x26, true, 0, 0), "Enter and the arrows are the phone's");
    assert!(!super::on_key(0x08, true, 0, 0), "nothing to delete: back");
    super::tell(|m| m.type_text("ab"));
    assert!(super::on_key(0x08, true, 0, 0) && super::on_key(0x08, true, 1, 0) && super::on_key(0x08, true, 2, 0));
    assert_eq!(tab(), (Tab::Search, false));
    super::OPEN.store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(!super::typing());
}
