// RADIO_OUT=<folder> saves pictures of the menu; GAME_EXE=<game_scarlett_master.exe> checks the game code the mod
// relies on; SUSPECT_DLL and VISE_DLL check those. The menu's own tests are those of ../pengvin/src/tests.rs.

use crate::catalog::Catalog;
use crate::keys::Key;
use crate::overlay::Motion;
use crate::player::{Deck, Event, Heard, Player};
use crate::pad;
use crate::radio::{self, Menu, Page};
use crate::store::{self, Saved};
use crate::paint::Painter;
use crate::ui;
use std::time::{Duration, Instant};

/// Every song of the table, under made-up ids.
fn real_songs() -> Vec<(u32, String)> {
    let mut names: Vec<&str> = crate::songs::SONGS.iter().map(|e| e.0).collect();
    names.dedup();
    // two songs each in the game; these are their real ids
    let twins = [(0x4af8_7e5a, "dancewithme"), (0x7299_e4f8, "dancewithme"), (0xfe34_feae, "baby"), (0xa380_77a7, "baby"), (0xad75_a26f, "forevermore"), (0x19df_cadd, "forevermore"), (0x45ce_a6e2, "candy"), (0x7c9f_0754, "candy")];
    names.retain(|n| twins.iter().all(|t| t.1 != *n));
    names.iter().zip(5000..).map(|(n, id)| (id, n.to_string())).chain(twins.map(|(id, n)| (id, n.to_string()))).collect()
}

/// A radio that behaves like the game's: one song is always lined up already, the next-song field is read
/// when the one after it gets lined up, and ending everything makes it read the field at once.
pub struct Fake {
    pub now: Instant,
    pub station: u32,
    song: u32,
    lined_up: u32,
    field: u32,
    pos: f32,
    random: u32,
    direct: bool,
    pub started: Vec<u32>,
    /// frames without a song after everything was ended
    silent: u32,
}

const LEN: f32 = 100.0;

impl Fake {
    fn new(direct: bool) -> Fake {
        Fake { now: Instant::now(), station: 7, song: 1000, lined_up: 1001, field: 0, pos: 30.0, random: 1002, direct, started: vec![], silent: 0 }
    }
    fn choose(&mut self) -> u32 {
        if self.field != 0 {
            return std::mem::take(&mut self.field);
        }
        self.random += 1;
        self.random
    }
    fn heard(&self) -> Heard {
        if self.silent > 0 {
            return Heard { now: self.now, station: self.station, song: 0, pos: 0.0, len: 0.0 };
        }
        Heard { now: self.now, station: self.station, song: self.song, pos: self.pos, len: LEN }
    }
    fn run(&mut self, dt: f32) {
        self.now += Duration::from_secs_f32(dt);
        if self.silent > 0 {
            self.silent -= 1;
            return;
        }
        self.pos += dt;
        if self.pos >= LEN {
            self.song = self.lined_up;
            self.lined_up = self.choose();
            self.started.push(self.song);
            self.pos = 0.0;
        }
    }
}

impl Deck for Fake {
    fn start(&mut self, _: u32, song: u32) -> bool {
        if self.direct {
            self.field = song;
            self.song = self.choose();
            self.lined_up = self.choose();
            self.started.push(self.song);
            (self.pos, self.silent) = (0.0, 6);
        }
        self.direct
    }
    fn skip(&mut self, _: u32, song: u32) -> bool {
        self.field = song;
        self.pos = LEN - 0.4;
        true
    }
    fn seek(&mut self, _: u32, s: f32) -> bool {
        self.pos = s;
        true
    }
}

fn play_for(p: &mut Player, f: &mut Fake, seconds: f32, queue: &mut Vec<u32>) -> Vec<Event> {
    let mut all = vec![];
    for _ in 0..(seconds / 0.02) as u32 {
        f.run(0.02);
        let h = f.heard();
        all.extend(p.tick(&h, f, &mut || (!queue.is_empty()).then(|| queue.remove(0))));
    }
    all
}

#[test]
fn a_pick_starts_at_once() {
    let (mut p, mut f, mut q) = (Player::default(), Fake::new(true), vec![]);
    play_for(&mut p, &mut f, 1.0, &mut q);
    let h = f.heard();
    p.play(&h, 5, &mut f);
    let e = play_for(&mut p, &mut f, 1.0, &mut q);
    assert_eq!((f.song, f.started.clone()), (5, vec![5]));
    assert_eq!(e, [Event::Playing(5)]);
    assert_eq!(p.starting(), None);
}

#[test]
fn a_pick_also_works_by_skipping() {
    let (mut p, mut f, mut q) = (Player::default(), Fake::new(false), vec![]);
    play_for(&mut p, &mut f, 1.0, &mut q);
    let h = f.heard();
    p.play(&h, 5, &mut f);
    let e = play_for(&mut p, &mut f, 20.0, &mut q);
    assert_eq!(f.song, 5);
    assert_eq!(e.last(), Some(&Event::Playing(5)));
    assert_eq!(f.started, [1001, 5], "one song in between, no more");
}

#[test]
fn the_queue_plays_in_order_at_each_end() {
    let (mut p, mut f, mut q) = (Player::default(), Fake::new(true), vec![11, 12, 13]);
    play_for(&mut p, &mut f, 71.0, &mut q);
    assert_eq!(f.started, [11]);
    play_for(&mut p, &mut f, 201.0, &mut q);
    assert_eq!(f.started, [11, 12, 13]);
    play_for(&mut p, &mut f, 100.0, &mut q);
    assert_eq!(f.started.len(), 4, "then the station goes on by itself");
}

#[test]
fn repeat_starts_over_and_a_station_change_ends_it() {
    let (mut p, mut f, mut q) = (Player::default(), Fake::new(true), vec![]);
    play_for(&mut p, &mut f, 1.0, &mut q);
    p.repeat = true;
    play_for(&mut p, &mut f, 350.0, &mut q);
    assert_eq!((f.song, f.started.len()), (1000, 0));
    f.station = 8;
    let e = play_for(&mut p, &mut f, 1.0, &mut q);
    assert!(e.contains(&Event::Retuned) && !p.repeat);
}

#[test]
fn a_song_that_never_starts_is_given_up() {
    struct Dead;
    impl Deck for Dead {
        fn start(&mut self, _: u32, _: u32) -> bool {
            true
        }
        fn skip(&mut self, _: u32, _: u32) -> bool {
            true
        }
        fn seek(&mut self, _: u32, _: f32) -> bool {
            true
        }
    }
    let mut p = Player::default();
    let mut h = Heard { now: Instant::now(), station: 1, song: 9, pos: 5.0, len: 100.0 };
    p.tick(&h, &mut Dead, &mut || None);
    p.play(&h, 5, &mut Dead);
    let mut e = vec![];
    for _ in 0..3000 {
        h.now += Duration::from_millis(20);
        e.extend(p.tick(&h, &mut Dead, &mut || None));
    }
    assert_eq!(e, [Event::Failed(5)]);
}

#[test]
fn settings_survive_a_save() {
    let s = Saved { popups: false, right_side: true, size: 2, close: 1, key_labels: false, spotify: true, favourites: vec!["a".into(), "b-1".into()], recent: vec!["c".into()] };
    assert_eq!(store::read(&store::write(&s)), s);
    assert_eq!(store::read("size=9\nnonsense\nfavourite=\n"), Saved::default());
}

#[test]
fn every_song_finds_its_station() {
    let t = Instant::now();
    let c = Catalog::build(real_songs());
    println!("{} songs, {:?}", c.songs.len(), t.elapsed());
    for g in &c.groups {
        println!("  {:28} {}", g.name, g.songs.len());
    }
    assert!(c.songs.len() > 780);
    let nameless: Vec<_> = c.songs.iter().filter(|s| s.artist.is_empty()).map(|s| &*s.title).collect();
    println!("no artist: {nameless:?}");
    assert!(nameless.len() <= 3);
    let find = |q: &str| c.search(q).iter().take(4).map(|&n| format!("{} - {}", c.songs[n].title, c.songs[n].artist)).collect::<Vec<_>>();
    for q in ["roth", "rosalia candy", "phil", "sangare", "v-rock", "whip", "fth", "justice", "baby"] {
        println!("{q}: {:?}", find(q));
        assert!(!find(q).is_empty(), "{q}");
    }
    assert!(find("zzzz").is_empty());
    // one page never shows two rows that look the same
    for g in &c.groups {
        let mut seen = std::collections::HashSet::new();
        for &n in &g.songs {
            if !seen.insert((c.songs[n].title.to_lowercase(), c.songs[n].artist.to_lowercase())) {
                println!("twice on {}: {} ({})", g.name, c.songs[n].title, c.songs[n].key);
            }
        }
    }
}

pub fn menu() -> (Menu, Fake) {
    let mut m = Menu::new(Saved::default(), 42);
    m.set_catalog(Catalog::build(real_songs()));
    let mut f = Fake::new(true);
    f.song = m.cat.songs.iter().find(|s| s.key == "banshee" || s.key == "polksaladannie").unwrap().id;
    (m, f)
}

pub fn press(m: &mut Menu, f: &mut Fake, keys: &[Key]) {
    for k in keys {
        f.run(0.02);
        let h = f.heard();
        m.frame(h, &[*k], f);
    }
}

#[test]
fn keys_do_what_they_say() {
    let (mut m, mut f) = menu();
    press(&mut m, &mut f, &[Key::Char('f')]);
    assert!(m.saved.favourites.is_empty(), "nothing happens while closed");
    press(&mut m, &mut f, &[Key::Toggle]);
    assert!(m.open && m.page == Page::Home);
    press(&mut m, &mut f, &[Key::Enter]);
    let Page::Station(g) = m.page else { panic!("{:?}", m.page) };
    let first = m.cat.groups[g].songs[0];
    m.selected = 0;
    press(&mut m, &mut f, &[Key::Char('f'), Key::Down, Key::Char('q'), Key::Down, Key::Char('q'), Key::Up, Key::Up, Key::Enter]);
    assert_eq!(m.queue.len(), 2);
    assert_eq!(m.saved.favourites, [m.cat.songs[first].key.clone()]);
    assert_eq!(f.song, m.cat.songs[first].id);
    // the queue follows when the song ends
    for _ in 0..(101.0 / 0.02) as u32 {
        press(&mut m, &mut f, &[Key::Char('z')]);
    }
    assert_eq!(f.song, m.cat.songs[m.cat.groups[g].songs[1]].id);
    assert_eq!(m.queue.len(), 1);
    press(&mut m, &mut f, &[Key::Left]);
    assert_eq!((m.page, m.open), (Page::Home, true));
    m.selected = 0;
    press(&mut m, &mut f, &[Key::Enter]);
    assert_eq!((m.page, m.songs(Page::Favourites)), (Page::Favourites, vec![first]));
    press(&mut m, &mut f, &[Key::Char('f')]);
    assert!(m.saved.favourites.is_empty());
    press(&mut m, &mut f, &[Key::Char('f'), Key::Enter, Key::Left, Key::Down, Key::Enter, Key::Char('q')]);
    assert_eq!((m.page, m.queue.len()), (Page::Queue, 0));
    // search: letters type, they are not commands
    press(&mut m, &mut f, &[Key::Tab]);
    press(&mut m, &mut f, &"rockwell".chars().map(Key::Char).collect::<Vec<_>>());
    assert_eq!((m.page, m.typed.as_str()), (Page::Search, "rockwell"));
    press(&mut m, &mut f, &[Key::Esc]);
    assert_eq!((m.page, m.open), (Page::Queue, true));
    // shuffle keeps to its page and does not repeat within a round
    press(&mut m, &mut f, &[Key::Left, Key::Down, Key::Down, Key::Char('x')]);
    let mut seen = std::collections::HashSet::new();
    let from = m.songs(Page::Station(m.selected - radio::TOP));
    for _ in 0..from.len() - 1 {
        press(&mut m, &mut f, &[Key::Char('n')]);
        press(&mut m, &mut f, &[Key::Char('z'); 12]);
        let n = m.playing().unwrap();
        assert!(from.contains(&n) && seen.insert(n));
    }
    press(&mut m, &mut f, &[Key::Esc]);
    assert!(!m.open);
    f.station = 0;
    press(&mut m, &mut f, &[Key::Toggle]);
    assert!(!m.open && m.publish().popup.unwrap().1.title.contains("off"));
}

#[test]
fn the_menu_keeps_its_keys_from_the_game() {
    keys_lock(|| {
        use crate::keys::{TOGGLE, menu_key, on_key, on_mouse, on_pad, set, take, PAD_ALL};
        use crate::keys;
        use crate::input::{PAD_A, PAD_B, PAD_DPAD_DOWN, PAD_DPAD_LEFT, PAD_DPAD_UP, PAD_LEFT_THUMB, PAD_RIGHT_SHOULDER as R1};
        TOGGLE.store(b'U', std::sync::atomic::Ordering::Relaxed);
        set(0);
        assert!(!on_key(0x26, true, 0) && !on_key(b'F', true, 0), "closed: every key is the game's");
        assert_eq!(on_pad(0, PAD_DPAD_UP), 0);
        on_pad(0, 0);
        assert_eq!(take(), []);
        menu_key(true);
        assert_eq!(take(), [Key::Toggle]);
        set(1);
        assert!(on_key(0x26, true, 0) && on_key(0x26, true, 1) && !on_key(0x26, false, 0));
        assert!(on_key(b'W', true, 0) && on_key(b'W', true, 7) && on_mouse(0), "nothing drives, looks or shoots");
        assert!(!keys::with_pad());
        assert_eq!(on_pad(0, PAD_DPAD_LEFT | PAD_A | PAD_LEFT_THUMB), PAD_ALL, "the whole pad");
        assert_eq!(take(), [Key::Up, Key::Left, Key::Enter], "a held key counts once");
        assert!(keys::with_pad());
        set(0);
        assert_eq!(on_pad(0, PAD_DPAD_LEFT), PAD_DPAD_LEFT, "held since the menu closed");
        assert!(!on_mouse(1) && !on_key(b'W', true, 8), "closed: all of it is the game's again");
        assert_eq!((on_pad(0, 0), on_pad(0, PAD_DPAD_LEFT)), (0, 0));
        on_pad(0, 0);
        // circle closes the menu: the game does not get it until it is pressed anew
        set(1);
        assert_eq!(on_pad(0, PAD_B), PAD_ALL);
        set(0);
        assert_eq!((on_pad(0, PAD_B), on_pad(0, 0), on_pad(0, PAD_B)), (PAD_B, 0, 0));
        on_pad(0, 0);
        assert_eq!(take(), [Key::Esc]);
        // one held since before the menu opened does nothing in it, and is the game's again after
        on_pad(0, PAD_A | R1);
        set(1);
        assert_eq!(on_pad(0, PAD_A | R1 | PAD_B), PAD_ALL);
        set(0);
        assert_eq!(on_pad(0, PAD_A | R1 | PAD_B), PAD_B);
        set(1);
        on_pad(0, 0);
        assert_eq!(take(), [Key::Esc]);
        // R1 alone: the next song, when it is let go
        assert_eq!(on_pad(0, R1), PAD_ALL);
        assert_eq!(take(), []);
        on_pad(0, 0);
        assert_eq!(take(), [Key::Do('n')]);
        // R1 with down closes the menu, and does not move in it
        set(1);
        on_pad(0, keys::PAD_MENU_KEY & !PAD_DPAD_DOWN);
        assert_eq!(on_pad(0, keys::PAD_MENU_KEY), PAD_ALL);
        on_pad(0, 0);
        assert_eq!(take(), []);
        on_pad(0, PAD_DPAD_DOWN);
        on_pad(0, 0);
        assert_eq!(take(), [Key::Down]);
        // typing: U is a letter, and no key drives
        set(2);
        assert!(on_key(b'U', true, 0) && on_key(b'W', true, 0) && on_key(0x10, true, 0));
        menu_key(true);
        assert_eq!(take(), [Key::Char('w'), Key::Char('u')]);
        menu_key(false);
        assert_eq!(take(), [Key::Toggle], "the pad still closes it");
        // a held arrow repeats
        on_key(0x28, true, 0);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(take(), [Key::Down, Key::Roll(1)]);
        on_key(0x28, false, 0);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(take(), []);
        set(0);
        // the menu code stands still, as in the pause menu: the game gets everything within half a second
        set(1);
        take();
        std::thread::sleep(Duration::from_millis(520));
        assert!(!on_key(b'W', true, 0) && !on_mouse(1) && on_pad(0, PAD_A) == 0);
        on_pad(0, 0);
    });
}

pub fn save_picture(px: &[u8], (w, h): (i32, i32), name: &str) {
    let Ok(dir) = std::env::var("RADIO_OUT") else { return };
    // over a plain street-like grey-blue
    let mut m = tiny_skia::Pixmap::new(w as u32, h as u32).unwrap();
    m.fill(tiny_skia::Color::from_rgba8(96, 118, 138, 255));
    let p = tiny_skia::PixmapRef::from_bytes(px, w as u32, h as u32).unwrap();
    m.draw_pixmap(0, 0, p, &tiny_skia::PixmapPaint::default(), tiny_skia::Transform::identity(), None);
    m.save_png(std::path::Path::new(&dir).join(format!("{name}.png"))).unwrap();
}

fn motion_settles(m: &mut Menu, mo: &mut Motion) {
    for _ in 0..240 {
        mo.step(&m.publish(), 1.0 / 60.0);
    }
}

#[test]
fn draw_the_menu() {
    let paint = Painter::new().unwrap();
    let (mut m, mut f) = menu();
    let s = 1440.0 / 1080.0;
    let mut slowest = 0.0f32;
    let mut shot = |m: &mut Menu, name: &str, steps: usize, motion: &mut Motion| {
        for _ in 0..steps {
            motion.step(&m.publish(), 1.0 / 60.0);
        }
        let size = ui::menu_size(s * m.publish().size);
        let mut pixels = vec![0u8; (size.0 * size.1 * 4) as usize];
        let mut took = f32::MAX;
        for _ in 0..3 {
            let t = Instant::now();
            ui::draw_menu(&paint, &mut pixels, s * m.publish().size, &m.publish(), &motion.a);
            took = took.min(t.elapsed().as_secs_f32() * 1000.0);
        }
        slowest = slowest.max(took);
        println!("{name}: {took:.1} ms");
        save_picture(&pixels, size, name);
    };
    m.saved.favourites = m.cat.songs.iter().step_by(37).map(|s| s.key.clone()).collect();
    m.saved.recent = m.cat.songs.iter().step_by(53).map(|s| s.key.clone()).collect();
    let mut mo = Motion::default();
    press(&mut m, &mut f, &[Key::Toggle]);
    shot(&mut m, "1-home", 60, &mut mo);
    let rock = m.cat.groups.iter().position(|g| &*g.name == "V-Rock").unwrap();
    m.selected = rock + radio::TOP;
    press(&mut m, &mut f, &[Key::Enter]);
    m.selected = 12;
    shot(&mut m, "2-sliding", 5, &mut mo);
    press(&mut m, &mut f, &[Key::Enter]);
    f.pos = 41.0;
    f.silent = 0;
    press(&mut m, &mut f, &[Key::Down, Key::Char('q'), Key::Down, Key::Char('q'), Key::Char('r'), Key::Down]);
    f.pos = 41.0;
    press(&mut m, &mut f, &[Key::Char('f')]);
    shot(&mut m, "3-station", 40, &mut mo);
    press(&mut m, &mut f, &[Key::Left]);
    m.selected = 0;
    press(&mut m, &mut f, &[Key::Enter]);
    shot(&mut m, "4-favourites", 240, &mut mo);
    press(&mut m, &mut f, &[Key::Tab]);
    press(&mut m, &mut f, &"love b".chars().map(Key::Char).collect::<Vec<_>>());
    shot(&mut m, "5-search", 60, &mut mo);
    press(&mut m, &mut f, &[Key::Esc]);
    m.pad = true;
    shot(&mut m, "5b-pad-list", 60, &mut mo);
    m.playstation = true;
    press(&mut m, &mut f, &[Key::Do('x'), Key::Do('x')]);
    shot(&mut m, "5b-playstation", 240, &mut mo);
    m.playstation = false;
    press(&mut m, &mut f, &[Key::Do('x'), Key::Do('x')]);
    motion_settles(&mut m, &mut mo);
    press(&mut m, &mut f, &[Key::Do('/'), Key::Enter]);
    press(&mut m, &mut f, &[Key::Right; 20]);
    shot(&mut m, "5c-pad-letters", 120, &mut mo);
    press(&mut m, &mut f, &[Key::Down, Key::Down]);
    shot(&mut m, "5d-pad-found", 60, &mut mo);
    press(&mut m, &mut f, &[Key::Esc]);
    m.pad = false;
    press(&mut m, &mut f, &[Key::Left]);
    m.selected = m.cat.groups.len() + radio::TOP;
    press(&mut m, &mut f, &[Key::Enter]);
    assert_eq!(m.page, Page::Settings);
    shot(&mut m, "6-settings", 60, &mut mo);
    let n = m.cat.songs.iter().position(|s| s.title.contains("Rhinestone")).unwrap();
    press(&mut m, &mut f, &[Key::Toggle]);
    f.song = m.cat.songs[n].id;
    press(&mut m, &mut f, &[Key::Char('z')]);
    let pop = m.publish().popup.unwrap().1;
    let size = ui::popup_size(s);
    let mut pixels = vec![0u8; (size.0 * size.1 * 4) as usize];
    ui::draw_popup(&paint, &mut pixels, s, &pop, 1.3);
    save_picture(&pixels, size, "7-popup");
    assert!(crate::paint::straight(&pixels).chunks_exact(4).zip(pixels.chunks_exact(4)).all(|(a, b)| a[3] == b[3] && a[0] >= b[0]));
    println!("slowest picture {slowest:.1} ms");
}

#[test]
fn the_pad_does_it_all() {
    let (mut m, mut f) = menu();
    m.pad = true;
    let typed = |m: &mut Menu, f: &mut Fake, word: &str| {
        for c in word.bytes() {
            let to = ui::LETTERS.iter().position(|l| *l == c).unwrap();
            while m.letter != to {
                press(m, f, &[Key::Right]);
            }
            press(m, f, &[Key::Enter]);
        }
    };
    press(&mut m, &mut f, &[Key::Toggle, Key::Left]);
    assert!(m.open, "left does not close the menu");
    press(&mut m, &mut f, &[Key::Right]);
    assert_eq!(m.page, Page::Home, "only cross and Enter go in");
    // search with the letters; delete, space, and round the end
    press(&mut m, &mut f, &[Key::Do('/')]);
    assert_eq!((m.page, m.publish().letter), (Page::Search, Some((0, true))));
    press(&mut m, &mut f, &[Key::Left]);
    assert_eq!(m.letter, ui::LETTERS.len() - 1);
    typed(&mut m, &mut f, "rosz");
    press(&mut m, &mut f, &[Key::Do('s'), Key::Do('f'), Key::Do('s')]);
    typed(&mut m, &mut f, "alia");
    assert_eq!(m.typed, "rosalia");
    // down into the songs, up again to the letters
    press(&mut m, &mut f, &[Key::Down]);
    assert_eq!((m.publish().letter.unwrap().1, m.selected), (false, 0));
    press(&mut m, &mut f, &[Key::Up]);
    assert!(m.publish().letter.unwrap().1);
    press(&mut m, &mut f, &[Key::Down, Key::Do('s'), Key::Do('f')]);
    assert_eq!((m.queue.len(), m.saved.favourites.len(), m.typed.as_str()), (1, 1, "rosalia"));
    let song = m.songs(Page::Search)[0];
    press(&mut m, &mut f, &[Key::Enter]);
    assert_eq!(f.song, m.cat.songs[song].id);
    // the keyboard takes over: no letters, the arrows are the list's
    m.pad = false;
    press(&mut m, &mut f, &[Key::Char('x')]);
    assert_eq!((m.publish().letter, m.typed.as_str()), (None, "rosaliax"));
    m.pad = true;
    // circle goes back page by page, then closes
    press(&mut m, &mut f, &[Key::Esc]);
    assert_eq!((m.page, m.open), (Page::Home, true));
    let at = m.selected;
    press(&mut m, &mut f, &[Key::Enter]);
    assert_eq!(m.page, Page::Station(at - radio::TOP));
    // a held arrow stops at the end, single presses go round
    press(&mut m, &mut f, &[Key::Roll(3); 200]);
    let last = m.songs(m.page).len() - 1;
    assert_eq!(m.selected, last);
    press(&mut m, &mut f, &[Key::Down]);
    assert_eq!(m.selected, 0);
    // opened again soon, it is where it was; later it starts at the front
    press(&mut m, &mut f, &[Key::Roll(5), Key::Toggle, Key::Toggle]);
    assert_eq!((m.page, m.selected), (Page::Station(at - radio::TOP), 5));
    press(&mut m, &mut f, &[Key::Toggle]);
    f.now += std::time::Duration::from_secs(70);
    press(&mut m, &mut f, &[Key::Toggle]);
    assert_eq!((m.page, m.open), (Page::Home, true));
    press(&mut m, &mut f, &[Key::Esc]);
    assert!(!m.open);
}

#[test]
fn fits_the_game() {
    let Ok(exe) = std::env::var("GAME_EXE") else { return };
    let b = std::fs::read(&exe).unwrap();
    let u32at = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as usize;
    let pe = u32at(0x3c);
    let size = u32at(pe + 0x18 + 56);
    let mut img = vec![0u8; size + 0x1_0000];
    let pad = img.as_ptr().align_offset(0x1_0000);
    let img = &mut img[pad..];
    let head = u32at(pe + 0x18 + 60);
    img[..head].copy_from_slice(&b[..head]);
    let (n, opt) = (u16::from_le_bytes([b[pe + 6], b[pe + 7]]) as usize, u16::from_le_bytes([b[pe + 20], b[pe + 21]]) as usize);
    for k in 0..n {
        let o = pe + 24 + opt + k * 40;
        let (va, rs, rp) = (u32at(o + 12), u32at(o + 16), u32at(o + 20));
        img[va..va + rs].copy_from_slice(&b[rp..rp + rs]);
    }
    let base = img.as_ptr() as u64;
    assert!(crate::is_game(base), "is_game");
    let ids = crate::scan(base);
    println!("{} commands", ids.len());
    for (name, id) in radio::NEEDED {
        assert!(ids.contains_key(&id), "{name}");
    }
    assert_eq!(crate::read::<[u8; 8]>(ids[&crate::GET_FRAME_COUNT]).unwrap(), crate::EXPECT);
    for (id, name) in crate::FILTERS {
        assert_eq!(crate::read::<[u8; 10]>(ids[&id]).unwrap(), crate::FILTER_EXPECT, "{name}");
    }
    for (at, want) in radio::EXPECT_CODE.into_iter().chain([pad::PAD_SITE, pad::KEY_SITE]) {
        assert_eq!(crate::read_bytes(base + at, want.len()).unwrap(), want, "{at:#x}");
    }
    // the two calls, placed in this copy of the game
    let mut old = 0;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    unsafe { VirtualProtect(img.as_ptr().cast(), size, PAGE_EXECUTE_READWRITE, &mut old) };
    let said = pad::install(base);
    assert_eq!(said, "pad: ready; the game's keyboard: ready");
    for ((at, was), moved, stub) in [(pad::PAD_SITE, pad::PAD_MOVED, 0x48u8), (pad::KEY_SITE, pad::KEY_MOVED, 0x28)] {
        let now = crate::read_bytes(base + at, was.len()).unwrap();
        assert_eq!((now[0], &now[moved..]), (0xe8, &was[moved..]), "only the moved bytes change");
        assert!(now[5..moved].iter().all(|b| *b == 0x90));
        let to = (base + at + 5).wrapping_add_signed(i64::from(i32::from_le_bytes(now[1..5].try_into().unwrap())));
        assert_eq!(crate::read_bytes(to, 4).unwrap(), [0x48, 0x83, 0xec, stub], "it leads to the mod's code");
    }
    assert!(pad::install(base).contains("different code there"), "and not twice");
}

/// The code between the game and the mod, run for real with the registers the game has there.
#[test]
fn the_pad_call_changes_what_the_game_has() {
    use crate::input::Pad;
    extern "system" fn change(p: *mut Pad) {
        let p = unsafe { &mut *p };
        assert_eq!((p.buttons, p.triggers, p.sticks), (0x808, [0.25, 0.5], [1.0, -1.0, 0.125, 0.75]));
        *p = Pad { buttons: 5, triggers: [0.1, 0.2], sticks: [0.3, 0.4, 0.5, 0.6] };
        // the registers a function may change
        unsafe { std::arch::asm!("xorps xmm0, xmm0", "xorps xmm5, xmm5", "xor r8d, r8d", out("xmm0") _, out("xmm5") _, out("r8") _) };
    }
    let code = run_memory(&pad::pad_stub(change as *const () as usize as u64));
    let (mut t, mut s) = ([0.25f32, 0.5, 0.0, 0.0], [1.0f32, -1.0, 0.125, 0.75]);
    let mut rt = 0.0f32;
    let (mut buttons, mut r8, mut rcx) = (0x808u64, 0u64, 0u64);
    unsafe {
        std::arch::asm!(
            "push rsi", "push rsi", "mov rsi, 0x1234",
            "movups xmm6, [r12]", "movups xmm9, [r13]",
            "mov r15, rsp", "and rsp, -16", "call r14", "mov rsp, r15",
            "movups [r12 + 0], xmm6", "movups [r13 + 0], xmm9",
            "pop rsi", "pop rsi",
            in("r12") t.as_mut_ptr(), in("r13") s.as_mut_ptr(), in("r14") code,
            inout("rdi") buttons, out("r8") r8, out("rcx") rcx, out("xmm7") rt,
            out("r15") _, out("rax") _, out("rdx") _, out("r9") _, out("r10") _, out("r11") _,
            out("xmm0") _, out("xmm1") _, out("xmm2") _, out("xmm3") _, out("xmm4") _, out("xmm5") _, out("xmm6") _, out("xmm9") _,
        );
    }
    assert_eq!((buttons, r8, rcx), (5, 5, 0x1234), "and the two moved instructions ran");
    assert_eq!((t, rt, s), ([0.1, 0.2, 0.0, 0.0], 0.2, [0.3, 0.4, 0.5, 0.6]));
}

#[test]
fn the_key_call_asks_the_reading_and_sets_the_flags() {
    extern "system" fn held(_: *mut core::ffi::c_void, room: u32, out: *mut pad::Held) -> u32 {
        assert_eq!(room, 3);
        unsafe { (*out)[8] = 0x57 };
        1
    }
    let table = [held as *const () as usize; 16];
    let reading = [table.as_ptr() as usize];
    let mut out = [[0u8; 12]; 3];
    keys_lock(|| {
        crate::keys::set(0);
        let code = run_memory(&pad::key_stub(pad::on_keys_address()));
        let f: extern "system" fn(*const usize, u32, *mut pad::Held) -> u32 = unsafe { std::mem::transmute(code) };
        assert_eq!((f(reading.as_ptr(), 3, out.as_mut_ptr()), out[0][8]), (1, 0x57));
        crate::keys::set(1);
        assert_eq!((f(reading.as_ptr(), 3, out.as_mut_ptr()), out[0]), (0, [0; 12]), "nothing while the menu is open");
        crate::keys::set(0);
    });
}

fn run_memory(code: &[u8]) -> usize {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
    unsafe {
        let p = VirtualAlloc(std::ptr::null(), 4096, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE);
        std::ptr::copy_nonoverlapping(code.as_ptr(), p.cast(), code.len());
        p as usize
    }
}

/// The key code keeps its state in one place: one test at a time.
fn keys_lock(f: impl FnOnce()) {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    f();
}

#[test]
fn a_held_key_stays_hidden_from_the_game_until_let_go() {
    use crate::pad::filter_keys;
    let key = |vk: u8| {
        let mut h = [1u8; 12];
        h[8] = vk;
        h
    };
    let (esc, w) = (key(0x1b), key(0x57));
    let mut l = [esc, w];
    assert_eq!((filter_keys(&mut l, false, 1000, |_| true), l), (2, [esc, w]), "closed: all of them");
    assert_eq!((filter_keys(&mut l, true, 1000, |_| true), l), (0, [[0; 12]; 2]));
    // Esc has closed the menu and is still held; W has been let go and shows in an older list
    let mut l = [w, esc, key(0x41)];
    assert_eq!((filter_keys(&mut l, false, 1010, |vk| vk == 0x1b), l), (1, [key(0x41), [0; 12], [0; 12]]));
    assert_eq!(filter_keys(&mut [w], false, 1100, |_| false), 0);
    assert_eq!(filter_keys(&mut [w], false, 1200, |_| true), 1, "pressed anew");
    assert_eq!(filter_keys(&mut [esc], false, 1200, |_| true), 0, "still held");
}

#[test]
fn the_pads_menu_buttons_open_and_close() {
    use crate::input::{PAD_A, PAD_DPAD_DOWN as DOWN, PAD_RIGHT_SHOULDER as R1};
    use crate::keys::{PAD_ALL, set, take};
    use crate::pad::step;
    keys_lock(|| {
        set(0);
        take();
        assert_eq!((step(R1, true), step(R1 | DOWN, true)), (0, R1 | DOWN), "the press that opens it is not the game's");
        assert_eq!(take(), [Key::Toggle]);
        set(1);
        assert_eq!((step(R1 | DOWN, true), step(DOWN, true), step(0, true)), (PAD_ALL, PAD_ALL, PAD_ALL));
        assert_eq!(take(), [], "neither the next song nor a step down");
        step(R1, true);
        step(R1 | DOWN, true);
        assert_eq!(take(), [Key::Toggle]);
        set(0);
        assert_eq!((step(R1 | DOWN | PAD_A, true), step(DOWN, true), step(0, true), step(DOWN, true)), (R1 | DOWN, DOWN, 0, 0), "until let go");
        step(0, true);
        // paused: nothing happens and nothing is hidden
        assert_eq!((step(R1 | DOWN, false), take()), (0, vec![]));
        step(0, true);
    });
}

#[test]
fn xbox_signs_unless_it_is_a_playstation_pad() {
    let (mut m, mut f) = menu();
    m.pad = true;
    press(&mut m, &mut f, &[Key::Toggle]);
    let signs = |m: &mut Menu| m.publish().keys.iter().map(|k| k.0).collect::<Vec<_>>();
    assert_eq!(signs(&mut m), ["xbox A", "RB", "RS", "xbox view"]);
    let (mut m, mut f) = menu();
    (m.pad, m.playstation) = (true, true);
    press(&mut m, &mut f, &[Key::Toggle]);
    assert_eq!(signs(&mut m), ["cross", "R1", "R3", "pad"]);
    pad::is_playstation();
}

#[test]
fn pictures_get_the_colours_windows_wants() {
    let mut out = [0; 8];
    crate::window::to_windows(&[255, 128, 0, 255, 200, 100, 50, 128], &mut out);
    assert_eq!(out, [0, 128, 255, 255, 25, 50, 100, 128]);
}

#[test]
fn presses_from_a_paused_game_are_dropped() {
    use std::time::{Duration, Instant};
    let now = Instant::now() + Duration::from_secs(10);
    let ago = |ms| now - Duration::from_millis(ms);
    let all = vec![(ago(4000), Key::Down), (ago(600), Key::Enter), (ago(100), Key::Up), (now, Key::Toggle)];
    assert_eq!(crate::keys::recent(all, now), [Key::Up, Key::Toggle]);
}

#[test]
fn shuffle_and_queue_survive_a_new_song_list() {
    let (mut m, mut f) = menu();
    press(&mut m, &mut f, &[Key::Toggle, Key::Char('x')]);
    assert!(m.publish().shuffle);
    m.queue.push_back(0);
    let id = m.cat.songs[0].id;
    // the same songs in another order, as after a station was unlocked
    let mut raw = real_songs();
    raw.reverse();
    m.set_catalog(crate::catalog::Catalog::build(raw));
    assert!(m.publish().shuffle, "still shuffling");
    assert_eq!(m.cat.songs[m.queue[0]].id, id, "the queue still holds the same song");
    for g in &m.cat.groups {
        let mut s = g.songs.clone();
        s.sort_unstable();
        s.dedup();
        assert_eq!(s.len(), g.songs.len(), "{} lists a song twice", g.name);
    }
}

#[test]
fn finds_where_larp_more_better_reads_keys() {
    use windows_sys::Win32::System::LibraryLoader::{DONT_RESOLVE_DLL_REFERENCES, LoadLibraryExW};
    let Ok(exe) = std::env::var("GAME_EXE") else { return };
    // SUSPECT_DLL=<suspect_native.dll> checks that one instead
    let dll = std::env::var("SUSPECT_DLL").map_or_else(|_| std::path::Path::new(&exe).with_file_name("larp_runtime.dll"), Into::into);
    if !dll.is_file() {
        return;
    }
    let name: Vec<u16> = dll.to_string_lossy().encode_utf16().chain([0]).collect();
    // mapped only: none of its code runs
    let m = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), DONT_RESOLVE_DLL_REFERENCES) };
    assert!(!m.is_null());
    let slot = crate::swallow::import_slot(m as u64, 1).expect("GetAsyncKeyState import");
    println!("the launcher reads keys through +{:#x}", slot - m as u64);
}

#[test]
fn messages_are_hidden_only_while_open() {
    use crate::swallow::hides_message;
    let (down, up, wheel, click) = (0x100, 0x101, 0x20a, 0x201);
    assert!(!hides_message(down, 0x26, false) && !hides_message(wheel, 0, false), "closed: all the game's");
    assert!(hides_message(down, 0x26, true) && hides_message(down, b'W' as usize, true) && hides_message(wheel, 0, true) && hides_message(click, 1, true));
    assert!(!hides_message(up, b'W' as usize, true), "letting go always passes");
    assert!(!hides_message(0x104, 0x73, true) && !hides_message(down, 0x2d, true), "Alt+F4 and VISE's keys work");
    assert!(hides_message(down, 0x26, false), "still held since the menu closed");
    assert!(!hides_message(up, 0x26, false) && !hides_message(down, 0x26, false));
}

#[test]
fn hidden_keys_stay_hidden_until_let_go() {
    use crate::swallow::answer;
    let down = i16::MIN;
    assert_eq!(answer(0x26, down, false), down);
    assert_eq!((answer(0x26, down, true), answer(0x57, down, true), answer(0x01, down, true)), (0, 0, 0), "nothing drives or shoots");
    assert_eq!(answer(0x26, down, false), 0, "held since the menu closed");
    assert_eq!((answer(0x26, 0, false), answer(0x26, down, false)), (0, down));
}

#[test]
fn finds_vises_menu_byte() {
    use windows_sys::Win32::System::LibraryLoader::{DONT_RESOLVE_DLL_REFERENCES, GetProcAddress, LoadLibraryExW};
    let Ok(dll) = std::env::var("VISE_DLL") else { return };
    let name: Vec<u16> = dll.encode_utf16().chain([0]).collect();
    // mapped only: none of its code runs
    let m = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), DONT_RESOLVE_DLL_REFERENCES) };
    assert!(!m.is_null());
    let f = unsafe { GetProcAddress(m, windows_sys::s!("vise_core_set_menu_open")) }.expect("the function") as usize as u64;
    let at = crate::vise::flag_in(&crate::read_bytes(f, 48).unwrap(), f).expect("the byte");
    println!("VISE's menu byte is at +{:#x}", at - m as u64);
    // 0x418bd9 in 1.2.0; the byte must be one that can be written, read below
    // the real lookup, against the mapped file
    assert!(!crate::vise::menu_open());
    unsafe { (at as *mut u8).write_volatile(1) };
    assert!(crate::vise::menu_open());
    unsafe { (at as *mut u8).write_volatile(0) };
    assert!(!crate::vise::menu_open());
}

/// WINDOW_TEST=1, with a display: the menu comes over a window of this process, and goes again.
#[test]
fn the_menu_shows_over_the_games_window() {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    if std::env::var("WINDOW_TEST").is_err() {
        return;
    }
    let find = || unsafe {
        let h = FindWindowW(windows_sys::w!("RadioMenuPanel"), std::ptr::null());
        let mut r: RECT = std::mem::zeroed();
        (!h.is_null() && IsWindowVisible(h) != 0 && GetWindowRect(h, &mut r) != 0).then_some((r.left, r.top, r.right - r.left, r.bottom - r.top))
    };
    let pump = |for_ms: u64, each: &mut dyn FnMut()| {
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(for_ms) {
            let mut m: MSG = unsafe { std::mem::zeroed() };
            while unsafe { PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
                unsafe { DispatchMessageW(&m) };
            }
            each();
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let game = unsafe {
        let class = windows_sys::w!("TheGame");
        let hinst = GetModuleHandleW(std::ptr::null());
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), hInstance: hinst, lpszClassName: class, ..std::mem::zeroed() });
        CreateWindowExW(0, class, class, WS_POPUP | WS_VISIBLE, 0, 0, 1280, 720, std::ptr::null_mut(), std::ptr::null_mut(), hinst, std::ptr::null())
    };
    unsafe { SetForegroundWindow(game) };
    let (mut m, mut f) = menu();
    press(&mut m, &mut f, &[Key::Toggle]);
    std::thread::spawn(crate::overlay::run);
    std::thread::spawn(crate::window::run);
    keys_lock(|| {
        pump(2500, &mut || {
            crate::keys::set(1);
            *crate::overlay::VIEW.lock().unwrap() = Some(m.publish());
        });
        assert_eq!(unsafe { GetForegroundWindow() }, game, "the menu takes no focus");
        let (w, h) = ui::menu_size((720.0f32 / 1080.0).min(720.0 * 0.96 / ui::H));
        let (x, y, ww, hh) = find().expect("the menu is on screen");
        println!("the menu is at {x},{y}, {ww}x{hh}");
        assert_eq!((ww, hh), (w, h));
        assert!((y - (720 - h) / 2).abs() <= 1 && x > 0 && x < 100);
        m.open = false;
        pump(1000, &mut || {
            crate::keys::set(0);
            *crate::overlay::VIEW.lock().unwrap() = Some(m.publish());
        });
        assert_eq!(find(), None, "and gone when closed");
    });
}
