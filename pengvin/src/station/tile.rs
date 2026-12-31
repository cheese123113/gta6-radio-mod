// SPDX-License-Identifier: GPL-3.0-or-later
// The station's picture on the wheel: the album cover, or the logo. The picture is a texture of the game's own
// (PengVIn's mod interface 1.11), and the station's empty tile is told to show it, so the game draws, moves and
// fades it like every other station's. Finding the tile is from PengVIn's Spotify Radio by Dot.
use super::{Game, base, unlocked_count};
use crate::log;
use crate::sound::radio_on;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
const SCREEN: u32 = 0x2c790e9c;
const TEXT: usize = 0x61a2c90;
const IMAGE: usize = 0x619dba0;
const LIST: usize = 0x631b060;
const NAMES: [u32; 3] = [0xf73ec61a, 0x9809dd82, 0x9cd9cb41];
const LOGO: &[u8] = include_bytes!("../../assets/spotify.png");
/// The image tile's own "this property changed".
pub const CHANGED: usize = 0x22ca4f0;
/// The property that names a picture by its key; the tile keeps it here.
static PICTURE: u32 = 0x4374_abeb;
const PICTURE_AT: usize = 0x198;
/// A widget's place across the screen.
#[derive(Clone, Copy)]
struct Rect {
    x: f32,
    w: f32,
}
impl Rect {
    fn read(s: &Game, widget: usize) -> Option<Self> {
        let mut bytes = [0; 16];
        s.bytes(widget + 0x118, &mut bytes)?;
        // width, height, x, y
        let f: [f32; 4] = std::array::from_fn(|i| f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()));
        f.iter().all(|v| v.is_finite() && v.abs() < 100000.).then_some(Self { x: f[2], w: f[0] })
    }
}
struct Registry {
    context: usize,
    slots: usize,
    count: usize,
    fields: [Option<usize>; 3],
    list: usize,
    images: Vec<usize>,
}
thread_local! { static REGISTRY:RefCell<Option<Registry>>=const {RefCell::new(None)}; }
fn widget(s: &Game, r: &Registry, index: usize, class: usize, name: u32) -> Option<usize> {
    if index >= r.count {
        return None;
    }
    let w = s.ptr(r.slots + index * 8)?;
    (s.ptr(w)? == base() + class
        && s.u32(w + 0x80)? == SCREEN
        && s.u32(w + 0x130)? == index as u32
        && s.u32(w + 0x134)? == name)
        .then_some(w)
}
pub fn fields(
    s: &Game,
    context: usize,
    slots: usize,
    count: usize,
) -> Option<[Option<usize>; 3]> {
    // Ignore other screens before scanning. The active radio registry grows as
    // the vehicle carousel is created (over 2,200 entries on this title build).
    if s.u32(s.ptr(slots)? + 0x80)? != SCREEN {
        return None;
    }
    REGISTRY.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(r) = cache.as_ref()
            && (r.context, r.slots, r.count) == (context, slots, count)
            && NAMES.iter().enumerate().all(|(i, n)| {
                r.fields[i].is_some_and(|index| widget(s, r, index, TEXT, *n).is_some())
            })
        {
            return Some(r.fields);
        }
        let mut r = Registry {
            context,
            slots,
            count,
            fields: [None; 3],
            list: 0,
            images: Vec::new(),
        };
        for i in 0..count {
            let Some(w) = s.ptr(slots + i * 8) else {
                continue;
            };
            if s.u32(w + 0x80) != Some(SCREEN) || s.u32(w + 0x130) != Some(i as u32) {
                continue;
            }
            let class = s.ptr(w)?;
            let name = s.u32(w + 0x134)?;
            if class == base() + TEXT {
                if let Some(f) = NAMES.iter().position(|n| *n == name)
                    && r.fields[f].replace(i).is_some()
                {
                    return None;
                }
            } else if class == base() + LIST && name == 0x01d5b133 {
                r.list = i;
            } else if class == base() + IMAGE && name == 0xfdfa48e7 {
                r.images.push(i);
            }
        }
        r.fields[0]?;
        let fields = r.fields;
        *cache = Some(r);
        Some(fields)
    })
}
struct Spot {
    image: usize,
    index: usize,
    /// dictionary, texture name and picture key the tile was told to show
    told: (u64, u32, u64),
    /// the picture it holds now
    holds: u64,
    size: Rect,
    room: Rect,
    centred: bool,
}
/// The tiles of the wheel, or None while it is being built.
fn cells(s: &Game, r: &Registry) -> Option<Vec<Spot>> {
    let list = widget(s, r, r.list, LIST, 0x01d5b133)?;
    // The live unlocked stations plus two wraparound cells.
    if s.u32(list + 0x1c4)? != unlocked_count(s)? + 2 {
        return None;
    }
    let viewport = s.ptr(list + 0x70)?;
    if s.ptr(viewport)? != base() + 0x6311690 {
        return None;
    }
    let clip = Rect::read(s, viewport)?;
    let scroll = Rect::read(s, list)?;
    let mut all = Vec::new();
    for index in &r.images {
        let image = widget(s, r, *index, IMAGE, 0xfdfa48e7)?;
        let content = s.ptr(image + 0x70)?;
        let cell = s.ptr(content + 0x70)?;
        if s.ptr(cell + 0x70) != Some(list) {
            continue;
        }
        let room = Rect::read(s, content)?;
        // Children retain their layout origin while the carousel scrolls its list.
        let middle = room.x + scroll.x - clip.x + room.w * 0.5;
        all.push(Spot {
            image,
            index: *index,
            told: (s.u64(image + 0x188)?, s.u32(image + 0x190)?, s.u64(image + PICTURE_AT)?),
            holds: s.u64(image + 0x178)?,
            size: Rect::read(s, image)?,
            room,
            centred: (middle - (clip.x + clip.w * 0.5)).abs() < 2.,
        });
    }
    Some(all)
}

/// The picture's key for the game (0: none yet), and the one before it.
static KEY: AtomicU64 = AtomicU64::new(0);
static OLD: AtomicU64 = AtomicU64::new(0);
const SIDE: u32 = 512;
/// The side the picture should have, so that the game shows it as large as the others.
static FIT: AtomicU32 = AtomicU32::new(SIDE);

#[derive(Default)]
struct Seen {
    /// what our tile is told by the game, if that is not simply nothing
    sign: Option<(u64, u32)>,
    centre: (usize, u32),
    steady: u32,
    fitted: bool,
    given: bool,
}
thread_local! {
    static SEEN: RefCell<Seen> = RefCell::default();
    static PRESELECTED: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Which of the tiles are Spotify's. The station has no picture in the game's files, so nothing, or something
/// that is not there, was asked of its tile. `named`: the wheel says "Spotify" for the one in the middle.
fn ours(told: &[(u64, u32, u64)], sign: Option<(u64, u32)>, keys: [u64; 2]) -> Vec<usize> {
    let has = |t: &(u64, u32, u64)| t.2 != 0 && keys.contains(&t.2);
    let find = |f: &dyn Fn(&(u64, u32, u64)) -> bool| (0..told.len()).filter(|&i| has(&told[i]) || f(&told[i])).collect::<Vec<_>>();
    let empty = find(&|t| *t == (0, 0, 0));
    // the tile, and its twin at the other end of the round
    let found = match sign {
        Some((d, n)) if empty.is_empty() => find(&|t| (t.0, t.1) == (d, n) && t.2 == 0),
        _ => empty,
    };
    if found.len() > 2 { Vec::new() } else { found }
}

/// Is Spotify the tile in the middle? None: no wheel.
pub fn selected(s: &Game, context: usize) -> Option<bool> {
    REGISTRY.with(|r| {
        let r = r.borrow();
        let r = r.as_ref()?;
        (r.context == context).then_some(())?;
        PRESELECTED.with(|p| p.get()).or_else(|| look(s, r, false))
    })
}

/// Gives Spotify's tiles their picture. On the game's own drawing thread, from the wheel's layout.
pub fn update(s: &Game, context: usize, named: bool) -> Option<bool> {
    PRESELECTED.with(|p| p.set(None));
    let is = REGISTRY.with(|r| {
        let r = r.borrow();
        let r = r.as_ref()?;
        (r.context == context).then_some(())?;
        look(s, r, named)
    });
    PRESELECTED.with(|p| p.set(is));
    is
}

fn look(s: &Game, r: &Registry, named: bool) -> Option<bool> {
    let all = cells(s, r)?;
    let key = KEY.load(Ordering::Acquire);
    let keys = [key, OLD.load(Ordering::Acquire)];
    let told: Vec<_> = all.iter().map(|c| c.told).collect();
    SEEN.with(|seen| {
        let mut seen = seen.borrow_mut();
        let mut mine = ours(&told, seen.sign, keys);
        if mine.is_empty() && named && let Some(c) = all.iter().find(|c| c.centred) {
            // the wheel stands still on it for a while: remember what it looks like
            seen.centre = if seen.centre.0 == c.index { (c.index, seen.centre.1 + 1) } else { (c.index, 0) };
            if seen.centre.1 == 15 {
                seen.sign = Some((c.told.0, c.told.1));
                log(&format!("wheel: Spotify's tile found by its name: {:#x} {:#x}", c.told.0, c.told.1));
                mine = ours(&told, seen.sign, keys);
            }
        }
        if key != 0 {
            for c in mine.iter().map(|&i| &all[i]).filter(|c| c.told.2 != key) {
                s.write(c.image + PICTURE_AT, &key.to_le_bytes())?;
                s.call(CHANGED, &[c.image as u64, &raw const PICTURE as u64])?;
                if !seen.given {
                    seen.given = true;
                    log(&format!("wheel: {} of {} tiles are Spotify's, picture given", mine.len(), all.len()));
                }
            }
            fit(&mut seen, &all, &mine, key);
        }
        // not known: the name decides (words.rs)
        (!mine.is_empty()).then(|| mine.iter().any(|&i| all[i].centred))
    })
}

/// Once: the game may size a tile by its picture. Then ours is made as large as the others.
fn fit(seen: &mut Seen, all: &[Spot], mine: &[usize], key: u64) {
    if seen.fitted {
        return;
    }
    let part = |c: &Spot| (c.room.w > 1.0 && c.size.w > 1.0).then(|| c.size.w / c.room.w);
    let Some(us) = mine.iter().map(|&i| &all[i]).filter(|c| c.holds == key).find_map(part) else { return };
    let mut them: Vec<f32> = all.iter().enumerate().filter(|(i, c)| !mine.contains(i) && c.holds != 0).filter_map(|(_, c)| part(c)).collect();
    if them.len() < 3 {
        return;
    }
    seen.steady += 1;
    if seen.steady < 20 {
        return;
    }
    seen.fitted = true;
    them.sort_by(f32::total_cmp);
    let usual = them[them.len() / 2];
    static TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !TOLD.swap(true, Ordering::Relaxed) {
        log(&format!("wheel: Spotify's picture fills {us:.3} of its tile, the others {usual:.3}"));
    }
    if (us / usual - 1.0).abs() > 0.03 {
        FIT.store((SIDE as f32 * usual / us).round().clamp(16.0, 1024.0) as u32, Ordering::Release);
    }
}

/// A picture for the wheel: `SIDE` squared, plain RGBA.
pub type Pixels = Arc<Vec<u8>>;

/// The cover's file as a picture. Takes a few milliseconds: not for the game's threads.
pub fn cover(file: &[u8]) -> Option<Pixels> {
    // no part of a cover is see-through
    crate::covers::read(file, SIDE as usize).map(|a| Arc::new(a.0.pixels.data().to_vec()))
}

static LOGO_PIXELS: OnceLock<Option<Pixels>> = OnceLock::new();
/// The logo, made on the first call; that too is for a thread of our own.
pub fn prepare() {
    LOGO_PIXELS.get_or_init(|| {
        let p = tiny_skia::Pixmap::decode_png(LOGO).ok()?;
        let (w, h) = (p.width() as usize, p.height() as usize);
        Some(Arc::new(scaled(&crate::paint::straight(p.data()), (w, h), SIDE as usize)))
    });
}

/// Another size, between the nearest four pixels; colours count by how solid they are.
fn scaled(from: &[u8], (w, h): (usize, usize), side: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(side * side * 4);
    let at = |k: usize, n: usize| {
        let p = ((k as f32 + 0.5) * n as f32 / side as f32 - 0.5).clamp(0.0, (n - 1) as f32);
        (p as usize, (p as usize + 1).min(n - 1), p.fract())
    };
    for y in 0..side {
        let (y0, y1, fy) = at(y, h);
        for x in 0..side {
            let (x0, x1, fx) = at(x, w);
            let mut sum = [0.0f32; 4];
            for (px, py, k) in [(x0, y0, (1.0 - fx) * (1.0 - fy)), (x1, y0, fx * (1.0 - fy)), (x0, y1, (1.0 - fx) * fy), (x1, y1, fx * fy)] {
                let p = &from[(py * w + px) * 4..][..4];
                let a = k * f32::from(p[3]);
                (0..3).for_each(|c| sum[c] += a * f32::from(p[c]));
                sum[3] += a;
            }
            let a = sum[3].max(1e-6);
            out.extend([sum[0] / a, sum[1] / a, sum[2] / a, sum[3]].map(|v| v.round().clamp(0.0, 255.0) as u8));
        }
    }
    out
}

#[derive(Default)]
struct Art {
    side: u32,
    /// the cover on the texture now (0: the logo)
    shown: u64,
    tried: Option<Instant>,
    failed: u32,
    /// since when a song plays whose cover is not there
    without: Option<Instant>,
}
static ART: Mutex<Option<Art>> = Mutex::new(None);

/// Each frame of the game's script. `art`: the cover number `id`; None: it is not there (yet).
pub fn publish(art: Option<&Pixels>, id: u64, flags: u32) {
    let (Some(h), Some(Some(logo))) = (crate::host(), LOGO_PIXELS.get()) else { return };
    let mut g = ART.lock().unwrap_or_else(|e| e.into_inner());
    let a = g.get_or_insert_default();
    let now = Instant::now();
    let on = radio_on(flags);
    let (pixels, want) = match art.filter(|_| on) {
        Some(p) => (p, id),
        None => (logo, 0),
    };
    // the next song's cover comes a moment after the song: no logo in between
    if want == 0 && on {
        if now - *a.without.get_or_insert(now) < Duration::from_millis(1500) && a.shown != 0 {
            return;
        }
    } else {
        a.without = None;
    }
    let side = FIT.load(Ordering::Acquire);
    let made = KEY.load(Ordering::Relaxed) != 0 && a.side == side;
    if made && a.shown == want || a.failed >= 40 || a.tried.is_some_and(|t| now - t < Duration::from_millis(500)) && !made {
        return;
    }
    let other = (side != SIDE).then(|| scaled(pixels, (SIDE as usize, SIDE as usize), side as usize));
    let data = other.as_deref().unwrap_or(pixels);
    if made {
        // refused while the last one is still on its way: again next frame
        if h.update_native_texture(KEY.load(Ordering::Relaxed), data) {
            a.shown = want;
        }
        return;
    }
    a.tried = Some(now);
    match h.create_native_texture(side, side, data) {
        Some(k) => {
            (a.side, a.shown, a.failed) = (side, want, 0);
            OLD.store(KEY.swap(k, Ordering::AcqRel), Ordering::Release);
            log(&format!("wheel: picture made, {side} pixels"));
        }
        None => {
            a.failed += 1;
            if a.failed == 40 {
                log("error: the game took no picture for the wheel");
            }
        }
    }
}

#[test]
fn spotifys_tile_is_found_among_the_others() {
    let other = |n: u32| (0x5000, n, 0);
    let mut wheel = vec![(0, 0, 0), other(1), other(2), other(3), (0, 0, 0), other(1)];
    assert_eq!(ours(&wheel, None, [0, 0]), [0, 4]);
    // given its picture, and another one later
    wheel[0].2 = 77;
    assert_eq!(ours(&wheel, None, [77, 0]), [0, 4]);
    assert_eq!(ours(&wheel, None, [78, 77]), [0, 4]);
    // a wheel still being filled
    assert!(ours(&[(0, 0, 0); 24], None, [77, 0]).is_empty());
    // a name for a picture that does not exist
    let named = [other(9), other(1), other(2), other(9)];
    assert!(ours(&named, None, [77, 0]).is_empty());
    assert_eq!(ours(&named, Some((0x5000, 9)), [77, 0]), [0, 3]);
}

#[test]
fn the_logo_becomes_a_picture() {
    prepare();
    let p = LOGO_PIXELS.get().unwrap().as_ref().unwrap();
    assert_eq!(p.len(), (SIDE * SIDE * 4) as usize);
    let middle = &p[((SIDE * SIDE / 2 + SIDE / 2) * 4) as usize..][..4];
    assert!(middle[3] > 200, "{middle:?}");
    assert!(p[3] < 40, "clear corners");
}
