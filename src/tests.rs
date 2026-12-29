// Run with the game's real song list: RADIO_SONGS=<radio-songs.txt> and, for pictures, RADIO_OUT=<folder>;
// GAME_EXE=<larp.exe or game_scarlett_master.exe> checks the game code the mod relies on.

use crate::catalog::Catalog;
use crate::keys::Key;
use crate::overlay::Motion;
use crate::player::{Deck, Event, Heard, Player};
use crate::radio::{self, Menu, Page};
use crate::store::{self, Saved};
use crate::ui::{self, Painter};
use std::time::{Duration, Instant};

fn real_songs() -> Vec<(u32, String)> {
    let text = std::fs::read_to_string(std::env::var("RADIO_SONGS").expect("RADIO_SONGS")).unwrap();
    text.lines()
        .filter_map(|l| {
            let (id, name) = l.split_once("  ")?;
            Some((u32::from_str_radix(id.strip_prefix("0x")?, 16).ok()?, name.to_string()))
        })
        .collect()
}

/// A radio that behaves like the game's: one song is always lined up already, the next-song field is read
/// when the one after it gets lined up, and ending everything makes it read the field at once.
struct Fake {
    now: Instant,
    station: u32,
    song: u32,
    lined_up: u32,
    field: u32,
    pos: f32,
    random: u32,
    direct: bool,
    started: Vec<u32>,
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
    let s = Saved { popups: false, right_side: true, size: 2, close: 1, key_labels: false, favourites: vec!["a".into(), "b-1".into()], recent: vec!["c".into()] };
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

fn menu() -> (Menu, Fake) {
    let mut m = Menu::new(Saved::default(), 42);
    m.set_catalog(Catalog::build(real_songs()));
    let mut f = Fake::new(true);
    f.song = m.cat.songs.iter().find(|s| s.key == "banshee" || s.key == "polksaladannie").unwrap().id;
    (m, f)
}

fn press(m: &mut Menu, f: &mut Fake, keys: &[Key]) {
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
    press(&mut m, &mut f, &[Key::Right]);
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
    let from = m.songs(Page::Station(m.selected - 3));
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
fn hidden_keys_stay_hidden_until_let_go() {
    use crate::swallow::answer;
    let down = i16::MIN;
    assert_eq!(answer(0x26, down, 0), down);
    assert_eq!(answer(0x26, down, 1), 0);
    assert_eq!(answer(0x57, down, 1), down, "W still drives");
    assert_eq!(answer(0x57, down, 2), 0);
    assert_eq!(answer(0x01, down, 2), down, "mouse buttons are left alone");
    assert_eq!(answer(0x26, down, 0), 0, "held since the menu closed");
    assert_eq!(answer(0x26, 0, 0), 0);
    assert_eq!(answer(0x26, down, 0), down);
    answer(0x57, 0, 0);
}

fn save_picture(px: *const u8, (w, h): (i32, i32), name: &str) {
    let Ok(dir) = std::env::var("RADIO_OUT") else { return };
    // raw pixels with a small header; tools\picture.py puts them on a background
    let mut b = Vec::from([w.to_le_bytes(), h.to_le_bytes()].concat());
    b.extend_from_slice(unsafe { std::slice::from_raw_parts(px, (w * h * 4) as usize) });
    std::fs::write(std::path::Path::new(&dir).join(format!("{name}.raw")), b).unwrap();
}

#[test]
fn draw_the_menu() {
    assert!(ui::start());
    let paint = Painter::new().unwrap();
    let (mut m, mut f) = menu();
    let s = 1440.0 / 1080.0;
    let mut layer = crate::overlay::Layer::new("test").unwrap();
    let mut slowest = 0.0f32;
    let mut shot = |m: &mut Menu, name: &str, steps: usize, motion: &mut Motion| {
        for _ in 0..steps {
            motion.step(&m.publish(), 1.0 / 60.0);
        }
        let size = ui::menu_size(s * m.publish().size);
        assert!(layer.resize(size.0, size.1));
        let mut took = f32::MAX;
        for _ in 0..3 {
            let t = Instant::now();
            ui::draw_menu(&paint, layer.pixels, s * m.publish().size, &m.publish(), &motion.a);
            took = took.min(t.elapsed().as_secs_f32() * 1000.0);
        }
        slowest = slowest.max(took);
        println!("{name}: {took:.1} ms");
        save_picture(layer.pixels, size, name);
    };
    m.saved.favourites = m.cat.songs.iter().step_by(37).map(|s| s.key.clone()).collect();
    m.saved.recent = m.cat.songs.iter().step_by(53).map(|s| s.key.clone()).collect();
    let mut mo = Motion::default();
    press(&mut m, &mut f, &[Key::Toggle]);
    shot(&mut m, "1-home", 60, &mut mo);
    let rock = m.cat.groups.iter().position(|g| &*g.name == "V-Rock").unwrap();
    m.selected = rock + 3;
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
    press(&mut m, &mut f, &[Key::Esc, Key::Left, Key::Up, Key::Enter]);
    assert_eq!(m.page, Page::Settings);
    shot(&mut m, "6-settings", 60, &mut mo);
    let n = m.cat.songs.iter().position(|s| s.title.contains("Rhinestone")).unwrap();
    press(&mut m, &mut f, &[Key::Esc]);
    f.song = m.cat.songs[n].id;
    press(&mut m, &mut f, &[Key::Char('z')]);
    let pop = m.publish().popup.unwrap().1;
    let size = ui::popup_size(s);
    let mut l2 = crate::overlay::Layer::new("test pop").unwrap();
    l2.resize(size.0, size.1);
    ui::draw_popup(&paint, l2.pixels, s, &pop, 1.3);
    save_picture(l2.pixels, size, "7-popup");
    // Windows takes the picture (the window itself is never shown)
    assert!(l2.present(-4000, -4000, 1.0));
    println!("slowest picture {slowest:.1} ms");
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
    for (at, want) in radio::EXPECT_CODE {
        assert_eq!(crate::read_bytes(base + at, want.len()).unwrap(), want, "{at:#x}");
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
fn menu_key_messages_are_hidden_only_while_open() {
    use crate::swallow::hides_message;
    assert!(!hides_message(0x100, 0x26, 0), "closed: the arrows are the game's");
    assert!(hides_message(0x100, 0x26, 1) && hides_message(0x104, 0x0d, 1));
    assert!(!hides_message(0x101, 0x26, 1), "letting go always passes");
    assert!(!hides_message(0x100, b'W' as usize, 1) && hides_message(0x100, b'W' as usize, 2));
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
fn u_opens_the_menu_in_suspect_but_types_in_a_search() {
    use crate::keys::{meaning, toggle_name, use_f3, use_suspects_key};
    use_suspects_key();
    let (u, f12) = (b'U' as usize, 0x7b);
    assert_eq!(toggle_name(), "U");
    assert_eq!((meaning(u, 0), meaning(u, 1)), (Some(Key::Toggle), Some(Key::Toggle)));
    assert_eq!(meaning(u, 2), Some(Key::Char('u')));
    assert_eq!((meaning(f12, 0), meaning(f12, 1)), (None, None), "F12 is Suspect's screenshot");
    // VISE's menu opens with Insert or F4: never the radio's, so they always reach VISE
    for vk in [0x2d, 0x73] {
        assert_eq!((meaning(vk, 0), meaning(vk, 1), meaning(vk, 2)), (None, None, None));
    }
    use_f3();
    assert_eq!((meaning(0x72, 2), toggle_name()), (Some(Key::Toggle), "F3"));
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
