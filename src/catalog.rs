// Turns the song names the game reports into a catalogue: proper titles and artists, sorted into stations.
// No game access here, so the tests can feed it the game's real song list.

use crate::songs::{MADE_FOR_GAME, SONGS, STATIONS};
use std::collections::HashMap;
use std::sync::Arc;

pub struct Song {
    /// the game's own name, squashed: what favourites are saved under
    pub key: String,
    pub title: Arc<str>,
    pub artist: Arc<str>,
    pub year: u16,
    pub id: u32,
    /// stations (index into STATIONS) it is on
    pub homes: Vec<usize>,
    /// folded text the search looks in: title, artist, stations
    find: [String; 3],
}

pub struct Group {
    pub name: Arc<str>,
    pub initials: Arc<str>,
    pub accent: u32,
    pub songs: Vec<usize>,
    station: Option<usize>,
}

#[derive(Default)]
pub struct Catalog {
    pub songs: Vec<Song>,
    pub groups: Vec<Group>,
    pub by_id: HashMap<u32, usize>,
}

const MADE: &str = "Made for GTA VI";
const OTHER: &str = "Other songs";

/// Four pairs of songs share a name in the game; the id tells them apart (from the game's track lists).
const SAME_NAME: [(u32, &str); 8] = [
    (0x4af8_7e5a, "Honey FM"),               // Dance With Me: 112
    (0x7299_e4f8, "Vice City Rap Radio"),    // Dance With Me: A Boogie Wit da Hoodie
    (0xfe34_feae, "Honey FM"),               // Baby: Brandy
    (0xa380_77a7, "CircoLoco Records Radio"), // Baby: Prospa & Murda Beatz
    (0xad75_a26f, "Leonida Jazz Radio"),     // Forever More: Tom Browne
    (0x19df_cadd, "Flash FM"),               // Forever More: Moloko
    (0x45ce_a6e2, "Flash FM"),               // Candy: Mandy Moore
    (0x7c9f_0754, "Cocoteo FM"),             // Candy: Rosalia
];

/// Initials and colour of a station's tile.
fn look(station: &str) -> (&'static str, u32) {
    match station {
        "AfroBank FM" => ("AB", 0xf2a03d),
        "Back Country Radio" => ("BC", 0xc98a4b),
        "CircoLoco Records Radio" => ("CL", 0xe8443a),
        "Cocoteo FM" => ("CO", 0x2fc98f),
        "Dirty South Classics" => ("DS", 0x9b6bf2),
        "Emotion 98.3" => ("EM", 0xe86aa6),
        "Flash FM" => ("FL", 0xff4fa3),
        "Gloriana Blues Radio" => ("GB", 0x4a7de0),
        "Honey FM" => ("HO", 0xf5b82e),
        "Kaleidoscope FM" => ("KA", 0x38c6d9),
        "La Ola" => ("LO", 0xff7a45),
        "Leonida Jazz Radio" => ("LJ", 0x5e8ff0),
        "Radio On-U" => ("OU", 0x5dbb4a),
        "Stockyard FM" => ("ST", 0xb9d33f),
        "Symphony FM" => ("SY", 0xc0a8f5),
        "The Chamber 106.6" => ("CH", 0xc0394b),
        "V-Rock" => ("VR", 0xe5484d),
        "Vice City FM" => ("VC", 0x2ec4e6),
        "Vice City Rap Radio" => ("RAP", 0xf06e3c),
        "WorldWide FM" => ("WW", 0x45b7a0),
        "The Sniper of La Perle" => ("LP", 0xd9488b),
        "The Vault Radio" => ("VA", 0x8a7bff),
        "Thrillbilly Mud Club Radio" => ("TM", 0xa88b5a),
        MADE => ("VI", 0xff5a8c),
        _ => ("\u{2022}\u{2022}", 0x8e88a0),
    }
}

/// Letters and digits only, lowercase, accents removed.
pub fn fold(t: &str) -> String {
    let mut o = String::with_capacity(t.len());
    for c in t.chars() {
        if c.is_ascii_alphanumeric() {
            o.push(c.to_ascii_lowercase());
            continue;
        }
        o.push_str(match c {
            'à'..='å' | 'À'..='Å' | 'ă' | 'ā' | 'ạ' => "a",
            'æ' | 'Æ' => "ae",
            'ç' | 'Ç' | 'č' | 'Č' | 'ć' => "c",
            'đ' | 'Đ' => "d",
            'è'..='ë' | 'È'..='Ë' | 'ē' | 'ě' => "e",
            'ì'..='ï' | 'Ì'..='Ï' | 'ī' | 'ı' => "i",
            'ł' | 'Ł' => "l",
            'ñ' | 'Ñ' | 'ń' => "n",
            'ò'..='ö' | 'Ò'..='Ö' | 'ø' | 'Ø' | 'ō' | 'ơ' => "o",
            'š' | 'Š' | 'ş' => "s",
            'ß' => "ss",
            'ù'..='ü' | 'Ù'..='Ü' | 'ū' | 'ư' => "u",
            'ý' | 'ÿ' | 'Ý' => "y",
            'ž' | 'Ž' => "z",
            '$' => "s",
            _ => "",
        });
    }
    o
}

fn edits(a: &[u8], b: &[u8]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, &x) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, &y) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(x != y)).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// For names the song table does not have: equal, one a longer form of the other, or a letter or two apart.
fn close_enough(a: &str, b: &str) -> bool {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    if short.len() >= 7 && long.len() - short.len() <= 4 && long.starts_with(short) {
        return true;
    }
    if short.len() < 6 || long.len() - short.len() > 2 {
        return a == b;
    }
    edits(a.as_bytes(), b.as_bytes()) <= if short.len() >= 12 { 2 } else { 1 }
}

type Entry = (&'static str, &'static str, &'static str, u16, u8);

fn entries(key: &str) -> Vec<&'static Entry> {
    let exact: Vec<_> = SONGS.iter().filter(|e| e.0 == key).collect();
    if !exact.is_empty() { exact } else { SONGS.iter().filter(|e| close_enough(key, e.0)).collect() }
}

impl Catalog {
    /// `raw`: every (song id, name) the game's stations list, repeats included.
    pub fn build(raw: impl IntoIterator<Item = (u32, String)>) -> Catalog {
        let mut c = Catalog::default();
        let mut by_key: HashMap<(String, Option<usize>), usize> = HashMap::new();
        for (id, name) in raw {
            if c.by_id.contains_key(&id) {
                continue;
            }
            let key = fold(&name);
            let own = SAME_NAME.iter().find(|s| s.0 == id).and_then(|s| STATIONS.iter().position(|n| *n == s.1));
            if let Some(&n) = by_key.get(&(key.clone(), own)) {
                c.by_id.insert(id, n);
                continue;
            }
            let mut es = entries(&key);
            if let Some(o) = own
                && es.iter().any(|e| e.4 as usize == o)
            {
                es.retain(|e| e.4 as usize == o);
            }
            let (title, artist, year) = es.first().map_or((name.as_str(), "", 0), |e| (e.1, e.2, e.3));
            // songs with the same name but another id get their own favourites key
            let save = if own.is_some() { format!("{key}-{id:08x}") } else { key.clone() };
            let mut homes: Vec<usize> = es.iter().map(|e| e.4 as usize).collect();
            let mut met = [false; 256];
            homes.retain(|h| !std::mem::replace(&mut met[*h], true));
            let stations: String = homes.iter().map(|&h| fold(STATIONS[h])).collect::<Vec<_>>().join(" ");
            c.songs.push(Song {
                key: save,
                title: title.into(),
                artist: artist.into(),
                year,
                id,
                homes,
                find: [format!("{} {key}", fold(title)), fold(artist), stations],
            });
            c.by_id.insert(id, c.songs.len() - 1);
            by_key.insert((key, own), c.songs.len() - 1);
        }
        c.tell_versions_apart();
        c.make_groups();
        c
    }

    /// Two versions of one song ("Dimez Fth Clean" / "Dimez Fth Dirty") get the game's last word added.
    fn tell_versions_apart(&mut self) {
        let mut count: HashMap<(String, String), usize> = HashMap::new();
        for s in &self.songs {
            *count.entry((fold(&s.title), fold(&s.artist))).or_default() += 1;
        }
        for s in &mut self.songs {
            if count[&(fold(&s.title), fold(&s.artist))] < 2 {
                continue;
            }
            for (end, word) in [("clean", "clean"), ("dirty", "dirty"), ("night", "night version"), ("remix", "remix"), ("dsc", "short"), ("instrumental", "instrumental")] {
                if s.key.ends_with(end) && !fold(&s.title).ends_with(end) {
                    s.title = format!("{} ({word})", s.title).into();
                }
            }
        }
        // still the same: number them
        let mut seen: HashMap<(String, String), usize> = HashMap::new();
        for s in &mut self.songs {
            let n = seen.entry((fold(&s.title), fold(&s.artist))).or_default();
            *n += 1;
            if *n > 1 {
                s.title = format!("{} (version {n})", s.title).into();
            }
        }
    }

    fn make_groups(&mut self) {
        let mut stations: Vec<Group> = STATIONS
            .iter()
            .enumerate()
            .map(|(k, n)| {
                let (i, a) = look(n);
                Group { name: (*n).into(), initials: i.into(), accent: a, songs: Vec::new(), station: Some(k) }
            })
            .collect();
        let extra = |n: &str| Group { name: n.into(), initials: look(n).0.into(), accent: look(n).1, songs: Vec::new(), station: None };
        let (mut made, mut other) = (extra(MADE), extra(OTHER));
        for (n, s) in self.songs.iter().enumerate() {
            for &h in &s.homes {
                stations[h].songs.push(n);
            }
            if s.homes.is_empty() {
                other.songs.push(n);
            }
            let plain = s.key.split('-').next().unwrap_or(&s.key);
            let title = fold(&s.title);
            if MADE_FOR_GAME.iter().any(|m| *m == title || close_enough(plain, m)) {
                made.songs.push(n);
            }
        }
        stations.sort_by_key(|g| g.name.to_lowercase());
        let mut groups = vec![made];
        groups.extend(stations);
        groups.push(other);
        groups.retain(|g| !g.songs.is_empty());
        for g in &mut groups {
            g.songs.sort_by_cached_key(|&n| self.songs[n].title.to_lowercase());
        }
        self.groups = groups;
    }

    /// The group (page) of the station a song belongs to.
    pub fn home(&self, song: usize) -> Option<usize> {
        let h = self.songs.get(song)?.homes.first().copied();
        self.groups.iter().position(|g| if h.is_some() { g.station == h } else { &*g.name == OTHER })
    }

    /// Songs that have every typed word in title, artist or station; best matches first.
    pub fn search(&self, typed: &str) -> Vec<usize> {
        let words: Vec<String> = typed.split_whitespace().map(fold).filter(|w| !w.is_empty()).collect();
        let whole = fold(typed);
        let mut hits: Vec<(u8, usize)> = Vec::new();
        for (n, s) in self.songs.iter().enumerate() {
            let [title, artist, station] = &s.find;
            let rank = if words.is_empty() || title.starts_with(&whole) {
                0
            } else if artist.starts_with(&whole) {
                1
            } else if words.iter().all(|w| title.contains(w.as_str())) {
                2
            } else if words.iter().all(|w| title.contains(w.as_str()) || artist.contains(w.as_str())) {
                3
            } else if words.iter().all(|w| title.contains(w.as_str()) || artist.contains(w.as_str()) || (w.len() >= 3 && station.contains(w.as_str()))) {
                4
            } else {
                continue;
            };
            hits.push((rank, n));
        }
        hits.sort_by_cached_key(|h| (h.0, self.songs[h.1].title.to_lowercase()));
        hits.into_iter().map(|h| h.1).collect()
    }
}
