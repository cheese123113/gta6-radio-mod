// Album covers, from the pictures Spotifast has already saved: art/<SHA-1 of the address>, JPEG.

use crate::paint::{Art, Picture};
use crate::ui::join;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tiny_skia::{IntSize, Pixmap};
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};

/// Sides of the covers kept: in a list, and beside the song playing.
const SMALL: usize = 64;
const BIG: usize = 160;
/// The phone's player; no more than the picture has.
pub const HUGE: usize = 460;
const KEPT: usize = 500;
const HUGE_KEPT: usize = 4;

#[derive(Default)]
pub struct Covers {
    /// by address and size; None: not to be had
    have: HashMap<(String, usize), Option<Art>>,
    wanted: Vec<(Vec<String>, usize)>,
    /// goes up with every new cover
    pub version: u64,
}

impl Covers {
    /// The cover, or None while it is still being read. `addresses`: the same cover in several sizes.
    pub fn get(&mut self, addresses: &[String], big: bool) -> Option<Art> {
        self.sized(addresses, if big { BIG } else { SMALL })
    }

    pub fn huge(&mut self, addresses: &[String]) -> Option<Art> {
        self.sized(addresses, HUGE)
    }

    fn sized(&mut self, addresses: &[String], big: usize) -> Option<Art> {
        let first = addresses.first().filter(|a| !a.is_empty())?;
        if let Some(a) = self.have.get(&(first.clone(), big)) {
            return a.clone();
        }
        if !self.wanted.iter().any(|w| w.1 == big && w.0.first() == Some(first)) {
            self.wanted.push((addresses.to_vec(), big));
        }
        None
    }

    /// Asked for and not there: no use waiting.
    pub fn hopeless(&self, address: &str, big: bool) -> bool {
        matches!(self.have.get(&(address.to_owned(), if big { BIG } else { SMALL })), Some(None))
    }

    /// Reads what is wanted, without holding the lock meanwhile.
    pub fn load(this: &Mutex<Covers>, dir: &Path) {
        let wanted = std::mem::take(&mut crate::spotify::lock(this).wanted);
        for (addresses, big) in wanted {
            // the smallest that is large enough, then larger ones, then what there is
            let first = match big {
                SMALL => 0,
                BIG => addresses.len() / 2,
                _ => addresses.len() - 1,
            };
            let art = addresses[first..].iter().chain(addresses[..first].iter().rev()).find_map(|a| {
                let name = sha1_smol::Sha1::from(a.as_bytes()).digest().to_string();
                read(&std::fs::read(dir.join(name)).ok()?, big)
            });
            let mut c = crate::spotify::lock(this);
            if c.have.len() >= KEPT {
                c.have.clear();
            }
            if big == HUGE && c.have.keys().filter(|k| k.1 == HUGE).count() >= HUGE_KEPT {
                c.have.retain(|k, _| k.1 != HUGE);
            }
            c.have.insert((addresses[0].clone(), big), art);
            c.version += 1;
        }
    }

    /// Covers that could not be found may have come since.
    pub fn retry(&mut self) {
        self.have.retain(|_, a| a.is_some());
    }
}

/// A JPEG as a square picture with this side, or its own if that is smaller.
pub fn read(jpeg: &[u8], side: usize) -> Option<Art> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB).set_max_width(4096).set_max_height(4096);
    let mut d = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
    let rgb = d.decode().ok()?;
    let (w, h) = d.dimensions()?;
    if w == 0 || h == 0 || rgb.len() < w * h * 3 {
        return None;
    }
    // the middle square, each new pixel the mean of the old ones under it
    let cut = w.min(h);
    let side = side.min(cut);
    let (x0, y0) = ((w - cut) / 2, (h - cut) / 2);
    let mut out = Vec::with_capacity(side * side * 4);
    let span = |k: usize| (k * cut / side, ((k + 1) * cut / side).max(k * cut / side + 1).min(cut));
    let (mut colour, mut weight) = ([0.0f32; 3], 0.0f32);
    for y in 0..side {
        let (ya, yb) = span(y);
        for x in 0..side {
            let (xa, xb) = span(x);
            let mut sum = [0u32; 3];
            for yy in ya..yb {
                for xx in xa..xb {
                    let o = ((y0 + yy) * w + x0 + xx) * 3;
                    for (s, v) in sum.iter_mut().zip(&rgb[o..o + 3]) {
                        *s += u32::from(*v);
                    }
                }
            }
            let n = ((yb - ya) * (xb - xa)) as u32;
            let p = sum.map(|s| (s / n) as u8);
            out.extend([p[0], p[1], p[2], 255]);
            // strong colours count, grey, black and white do not
            let c = p.map(|v| f32::from(v) / 255.0);
            let (hi, lo) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
            let k = (hi - lo) * (hi - lo) * hi + 1e-5;
            for (s, v) in colour.iter_mut().zip(c) {
                *s += v * k;
            }
            weight += k;
        }
    }
    let mut c = colour.map(|v| v / weight);
    // bright enough to be seen on the dark panel
    let hi = c[0].max(c[1]).max(c[2]).max(0.01);
    c = c.map(|v| v / hi * hi.clamp(0.62, 0.95));
    let pixels = Pixmap::from_vec(out, IntSize::from_wh(side as u32, side as u32)?)?;
    Some(Art(Arc::new(Picture { pixels, accent: join(c) })))
}
