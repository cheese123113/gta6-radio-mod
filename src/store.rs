// What the menu remembers between game starts: settings, favourites and recently played, in one small
// text file beside the mod (radio-settings.txt). Written to a side file first, then swapped in.

use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Clone, PartialEq, Debug)]
pub struct Saved {
    pub popups: bool,
    pub right_side: bool,
    /// 0 small, 1 normal, 2 large
    pub size: u8,
    /// closes by itself: 0 after 20 s, 1 after a minute, 2 never
    pub close: u8,
    pub key_labels: bool,
    /// Spotify was on the radio (PengVIn version only)
    pub spotify: bool,
    pub favourites: Vec<String>,
    /// newest first
    pub recent: Vec<String>,
}

impl Default for Saved {
    fn default() -> Self {
        Saved { popups: true, right_side: false, size: 1, close: 0, key_labels: true, spotify: false, favourites: Vec::new(), recent: Vec::new() }
    }
}

pub fn read(text: &str) -> Saved {
    let mut s = Saved::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        let small = |max: u8| v.parse::<u8>().ok().filter(|n| *n <= max);
        match k {
            "popups" => s.popups = v == "1",
            "right_side" => s.right_side = v == "1",
            "size" => s.size = small(2).unwrap_or(s.size),
            "close" => s.close = small(2).unwrap_or(s.close),
            "key_labels" => s.key_labels = v == "1",
            "spotify" => s.spotify = v == "1",
            "favourite" if !v.is_empty() => s.favourites.push(v.into()),
            "recent" if !v.is_empty() => s.recent.push(v.into()),
            _ => {}
        }
    }
    s
}

pub fn write(s: &Saved) -> String {
    let b = u8::from;
    let mut t = format!("popups={}\nright_side={}\nsize={}\nclose={}\nkey_labels={}\n", b(s.popups), b(s.right_side), s.size, s.close, b(s.key_labels));
    if s.spotify {
        t.push_str("spotify=1\n");
    }
    for f in &s.favourites {
        t.push_str(&format!("favourite={f}\n"));
    }
    for r in &s.recent {
        t.push_str(&format!("recent={r}\n"));
    }
    t
}

pub fn load(path: &PathBuf) -> Saved {
    std::fs::read_to_string(path).map(|t| read(&t)).unwrap_or_default()
}

static SAVING: Mutex<()> = Mutex::new(());

/// Saves on another thread, so the game never waits for the disk.
pub fn save(path: PathBuf, s: &Saved) {
    let text = write(s);
    std::thread::spawn(move || {
        let _one = SAVING.lock();
        let side = path.with_extension("tmp");
        if std::fs::write(&side, text).and_then(|()| std::fs::rename(&side, &path)).is_err() {
            crate::log("could not save radio-settings.txt");
        }
    });
}
