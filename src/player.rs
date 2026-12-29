// Decides when a song has to start: picks, the queue, shuffle and repeat. It only sees what is playing and
// asks a `Deck` to act, so the tests can run it against a pretend radio.

use std::time::{Duration, Instant};

pub trait Deck {
    /// Make `song` the station's next song and end everything playing on it now. False if not possible.
    fn start(&mut self, station: u32, song: u32) -> bool;
    /// Make `song` the station's next song and jump to the end of the one playing now.
    fn skip(&mut self, station: u32, song: u32) -> bool;
    fn seek(&mut self, station: u32, seconds: f32) -> bool;
}

#[derive(Clone, Copy)]
pub struct Heard {
    pub now: Instant,
    /// 0 = radio off
    pub station: u32,
    pub song: u32,
    pub pos: f32,
    pub len: f32,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Event {
    /// another song (or DJ talk, an ad) is playing
    Playing(u32),
    Failed(u32),
    /// the radio was turned to another station or off
    Retuned,
    RepeatOff,
}

struct Pick {
    song: u32,
    /// starts asked for; from the third on by skipping, the slower way
    tries: u32,
    asked: Instant,
    began: Instant,
    /// skipping: the song it skipped away from, and whether another has started since
    from: u32,
    moved: bool,
}

#[derive(Default)]
pub struct Player {
    pick: Option<Pick>,
    station: u32,
    last: u32,
    pos: f32,
    len: f32,
    /// already acted on the end of this song
    ended: bool,
    pub repeat: bool,
}

/// This close to the end the next song is started.
const END: f32 = 0.35;
const RETRY: Duration = Duration::from_millis(2500);
const DIRECT_TRIES: u32 = 2;
const TRIES: u32 = 7;

impl Player {
    pub fn starting(&self) -> Option<u32> {
        self.pick.as_ref().map(|p| p.song)
    }

    pub fn play(&mut self, h: &Heard, song: u32, deck: &mut dyn Deck) {
        self.pick = None;
        if h.station == 0 {
            return;
        }
        if h.song == song {
            deck.seek(h.station, 0.0);
            self.ended = false;
            return;
        }
        let ok = deck.start(h.station, song);
        self.pick = Some(Pick { song, tries: if ok { 1 } else { DIRECT_TRIES }, asked: if ok { h.now } else { h.now - RETRY }, began: h.now, from: h.song, moved: false });
    }

    /// `next` hands out the song that should follow, if anything is queued or shuffled.
    pub fn tick(&mut self, h: &Heard, deck: &mut dyn Deck, next: &mut dyn FnMut() -> Option<u32>) -> Vec<Event> {
        let mut out = Vec::new();
        if h.station != self.station {
            if self.station != 0 {
                out.push(Event::Retuned);
            }
            *self = Player { station: h.station, ..Default::default() };
        }
        if h.station == 0 {
            return out;
        }
        if self.pick.is_some() {
            self.chase(h, deck, &mut out);
            if self.pick.is_none() && h.song != 0 {
                self.last = h.song;
                self.ended = false;
            }
        } else if h.song != 0 && h.song != self.last {
            // the game moved on by itself
            let (before, natural) = (self.last, self.len > 1.0 && self.pos > self.len - 12.0);
            self.last = h.song;
            self.ended = false;
            let mut follow = None;
            if before != 0 {
                if self.repeat && natural {
                    follow = Some(before);
                } else {
                    if self.repeat {
                        self.repeat = false;
                        out.push(Event::RepeatOff);
                    }
                    follow = next();
                }
            }
            match follow {
                Some(s) if s != h.song => self.play(h, s, deck),
                _ => out.push(Event::Playing(h.song)),
            }
        } else if h.song != 0 && h.len > 1.0 {
            if h.pos >= h.len - END {
                if !self.ended {
                    self.ended = true;
                    if self.repeat {
                        deck.seek(h.station, 0.0);
                    } else if let Some(s) = next() {
                        self.play(h, s, deck);
                    }
                }
            } else if h.pos < h.len - 2.0 {
                self.ended = false;
            }
        }
        (self.pos, self.len) = (h.pos, h.len);
        out
    }

    fn chase(&mut self, h: &Heard, deck: &mut dyn Deck, out: &mut Vec<Event>) {
        let Some(p) = &mut self.pick else { return };
        if h.song == p.song {
            out.push(Event::Playing(p.song));
            self.pick = None;
            return;
        }
        let waited = h.now.saturating_duration_since(p.asked);
        if p.tries < DIRECT_TRIES {
            if waited >= RETRY {
                p.tries += 1;
                p.asked = h.now;
                deck.start(h.station, p.song);
            }
            return;
        }
        // the slower way: the station reads its next-song field when it lines up a song, and that is one
        // song ahead, so the one after the skip has to play a few seconds before skipping again
        if h.song != 0 && h.song != p.from {
            p.from = h.song;
            p.moved = true;
        }
        let ready = if p.moved { h.song != 0 && h.pos >= 4.0 && waited >= Duration::from_secs(1) } else { waited >= RETRY.max(Duration::from_secs(if p.tries > DIRECT_TRIES { 5 } else { 0 })) };
        if p.tries >= TRIES || h.now.saturating_duration_since(p.began) > Duration::from_secs(40) {
            out.push(Event::Failed(p.song));
            self.pick = None;
        } else if ready {
            p.tries += 1;
            p.asked = h.now;
            p.moved = false;
            deck.skip(h.station, p.song);
        }
    }
}
