// Shapes and text drawn into a picture on the processor: premultiplied RGBA, top row first.

use crate::ui::{EDGE, Rgb, split};
use ab_glyph::{Font, FontRef, GlyphId, PxScale, ScaleFont, point};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use tiny_skia::{Color, FillRule, GradientStop, LineCap, LinearGradient, Mask, Paint, FilterQuality, Path, PathBuilder, Pattern, Pixmap, PixmapMut, Point, Rect, Shader, SpreadMode, Stroke, Transform};

pub struct Picture {
    pub pixels: Pixmap,
    /// the colour the cover is mostly in
    pub accent: Rgb,
}

/// A cover to draw; two are the same when they are the same picture.
#[derive(Clone)]
pub struct Art(pub Arc<Picture>);

impl PartialEq for Art {
    fn eq(&self, other: &Art) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone, Copy)]
pub enum Face {
    /// station names, headings, times
    Dial,
    Text,
    Strong,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Side {
    Left,
    Middle,
    Right,
}

struct Shape {
    left: i32,
    top: i32,
    w: usize,
    cover: Vec<u8>,
}

struct Placed {
    font: u8,
    glyph: GlyphId,
    x: f32,
    end: f32,
}

/// Holds the fonts and drawn letters. Make one per drawing thread and keep it.
pub struct Painter {
    /// text, strong, and one with more letters for what those lack
    fonts: [FontRef<'static>; 3],
    shapes: RefCell<HashMap<(u8, u16, u32, u8), Rc<Shape>>>,
    /// the empty panel in the last colour, so it is not drawn again for every picture
    pub panel: RefCell<((i32, i32, Rgb), Vec<u8>)>,
}

impl Painter {
    pub fn new() -> Option<Painter> {
        let font = |b: &'static [u8]| FontRef::try_from_slice(b).ok();
        Some(Painter {
            fonts: [
                font(include_bytes!("../fonts/selawk.ttf"))?,
                font(include_bytes!("../fonts/selawksb.ttf"))?,
                font(include_bytes!("../fonts/LiberationSans-Regular.ttf"))?,
            ],
            shapes: RefCell::default(),
            panel: RefCell::default(),
        })
    }

    /// `px` is the size of the em square.
    fn scale(&self, font: u8, px: f32) -> PxScale {
        let f = &self.fonts[font as usize];
        PxScale::from(px * f.height_unscaled() / f.units_per_em().unwrap_or(1000.0))
    }

    fn lay_out(&self, s: &str, face: Face, px: f32) -> Vec<Placed> {
        let main = u8::from(!matches!(face, Face::Text));
        let (mut x, mut last) = (0.0, None);
        s.chars()
            .map(|c| if c == '\u{a0}' { ' ' } else { c })
            .map(|c| {
                let mut font = main;
                let mut glyph = self.fonts[main as usize].glyph_id(c);
                if glyph.0 == 0 {
                    (font, glyph) = (2, self.fonts[2].glyph_id(c));
                }
                let f = self.fonts[font as usize].as_scaled(self.scale(font, px));
                if let Some((lf, lg)) = last
                    && lf == font
                {
                    x += f.kern(lg, glyph);
                }
                last = Some((font, glyph));
                let at = x;
                x += f.h_advance(glyph);
                Placed { font, glyph, x: at, end: x }
            })
            .collect()
    }

    fn shape(&self, font: u8, glyph: GlyphId, px: f32, sub: u8) -> Rc<Shape> {
        let key = (font, glyph.0, (px * 8.0).round() as u32, sub);
        if let Some(s) = self.shapes.borrow().get(&key) {
            return s.clone();
        }
        let f = &self.fonts[font as usize];
        let g = glyph.with_scale_and_position(self.scale(font, px), point(f32::from(sub) / 4.0, 0.0));
        let shape = Rc::new(f.outline_glyph(g).map_or(Shape { left: 0, top: 0, w: 0, cover: Vec::new() }, |o| {
            let b = o.px_bounds();
            let (w, h) = (b.width() as usize, b.height() as usize);
            let mut cover = vec![0u8; w * h];
            o.draw(|x, y, c| {
                if let Some(p) = cover.get_mut(y as usize * w + x as usize) {
                    *p = (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                }
            });
            Shape { left: b.min.x as i32, top: b.min.y as i32, w, cover }
        }));
        let mut all = self.shapes.borrow_mut();
        if all.len() > 6000 {
            all.clear();
        }
        all.insert(key, shape.clone());
        shape
    }
}

/// One picture being drawn: `dx`, `dy` move everything (used by the sliding pages), `s` is the scale.
pub struct Canvas<'a> {
    g: RefCell<PixmapMut<'a>>,
    clip: RefCell<Option<([i32; 4], Mask)>>,
    p: &'a Painter,
    pub s: f32,
    pub dx: f32,
    pub dy: f32,
    pub alpha: f32,
}

fn colour(c: Rgb, a: f32) -> Color {
    let [r, g, b] = split(c);
    Color::from_rgba(r, g, b, a.clamp(0.0, 1.0)).unwrap_or(Color::TRANSPARENT)
}

fn solid(c: Rgb, a: f32) -> Paint<'static> {
    Paint { shader: Shader::SolidColor(colour(c, a)), anti_alias: true, ..Paint::default() }
}

impl Canvas<'_> {
    pub fn x(&self, x: f32) -> f32 {
        (x + self.dx) * self.s
    }
    pub fn y(&self, y: f32) -> f32 {
        (y + self.dy) * self.s
    }

    pub fn round_path(&self, x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
        let (x, y, w, h) = (self.x(x), self.y(y), w * self.s, h * self.s);
        let r = (r * self.s).min(w / 2.0).min(h / 2.0).max(0.0);
        let k = r * 0.447_715; // control points of a quarter circle
        let (x2, y2) = (x + w, y + h);
        let mut p = PathBuilder::new();
        p.move_to(x + r, y);
        p.line_to(x2 - r, y);
        p.cubic_to(x2 - k, y, x2, y + k, x2, y + r);
        p.line_to(x2, y2 - r);
        p.cubic_to(x2, y2 - k, x2 - k, y2, x2 - r, y2);
        p.line_to(x + r, y2);
        p.cubic_to(x + k, y2, x, y2 - k, x, y2 - r);
        p.line_to(x, y + r);
        p.cubic_to(x, y + k, x + k, y, x + r, y);
        p.close();
        p.finish()
    }
    pub fn circle(&self, cx: f32, cy: f32, r: f32) -> Option<Path> {
        PathBuilder::from_circle(self.x(cx), self.y(cy), r * self.s)
    }
    pub fn polygon(&self, points: &[(f32, f32)]) -> Option<Path> {
        let mut p = PathBuilder::new();
        for (k, (x, y)) in points.iter().enumerate() {
            if k == 0 { p.move_to(self.x(*x), self.y(*y)) } else { p.line_to(self.x(*x), self.y(*y)) }
        }
        p.close();
        p.finish()
    }

    fn paint(&self, path: Option<Path>, with: &Paint) {
        if let Some(path) = path {
            let clip = self.clip.borrow();
            self.g.borrow_mut().fill_path(&path, with, FillRule::Winding, Transform::identity(), clip.as_ref().map(|c| &c.1));
        }
    }
    pub fn fill(&self, path: Option<Path>, c: Rgb, a: f32) {
        self.paint(path, &solid(c, a * self.alpha));
    }
    /// Filled from `c1` to `c2` between two points.
    #[allow(clippy::too_many_arguments)]
    pub fn fill_fade(&self, path: Option<Path>, from: (f32, f32), to: (f32, f32), c1: Rgb, a1: f32, c2: Rgb, a2: f32) {
        let at = |p: (f32, f32)| Point::from_xy(self.x(p.0), self.y(p.1));
        let stops = vec![GradientStop::new(0.0, colour(c1, a1 * self.alpha)), GradientStop::new(1.0, colour(c2, a2 * self.alpha))];
        if let Some(shader) = LinearGradient::new(at(from), at(to), stops, SpreadMode::Pad, Transform::identity()) {
            self.paint(path, &Paint { shader, anti_alias: true, ..Paint::default() });
        }
    }
    pub fn rrect(&self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgb, a: f32) {
        if w > 0.0 && h > 0.0 && a > 0.0 {
            self.fill(self.round_path(x, y, w, h, r), c, a);
        }
    }
    /// A square picture with round corners.
    pub fn picture(&self, from: &Pixmap, x: f32, y: f32, size: f32, r: f32, a: f32) {
        let k = size * self.s / from.width() as f32;
        let place = Transform::from_row(k, 0.0, 0.0, k, self.x(x), self.y(y));
        let shader = Pattern::new(from.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, (a * self.alpha).clamp(0.0, 1.0), place);
        self.paint(self.round_path(x, y, size, size, r), &Paint { shader, anti_alias: true, ..Paint::default() });
    }
    pub fn outline(&self, path: Option<Path>, c: Rgb, a: f32, width: f32) {
        if let Some(path) = path {
            let stroke = Stroke { width: width * self.s, line_cap: LineCap::Round, ..Stroke::default() };
            let clip = self.clip.borrow();
            self.g.borrow_mut().stroke_path(&path, &solid(c, a * self.alpha), &stroke, Transform::identity(), clip.as_ref().map(|c| &c.1));
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn line(&self, x1: f32, y1: f32, x2: f32, y2: f32, c: Rgb, a: f32, width: f32) {
        let mut p = PathBuilder::new();
        p.move_to(self.x(x1), self.y(y1));
        p.line_to(self.x(x2), self.y(y2));
        self.outline(p.finish(), c, a, width);
    }
    pub fn dot(&self, cx: f32, cy: f32, r: f32, c: Rgb, a: f32) {
        self.fill(self.circle(cx, cy, r), c, a);
    }

    /// One line, cut with dots when it does not fit, in the middle of the height `h`.
    #[allow(clippy::too_many_arguments)]
    pub fn text(&self, s: &str, x: f32, y: f32, w: f32, h: f32, face: Face, px: f32, side: Side, c: Rgb, a: f32) {
        if s.is_empty() || w <= 0.0 || a <= 0.0 {
            return;
        }
        let px = px * self.s;
        let room = w * self.s;
        let mut line = self.p.lay_out(s, face, px);
        let mut width = line.last().map_or(0.0, |g| g.end);
        if width > room + 0.5 {
            let dots = self.p.lay_out("\u{2026}", face, px);
            let dw = dots.last().map_or(0.0, |g| g.end);
            while line.last().is_some_and(|g| g.end + dw > room) {
                line.pop();
            }
            let end = line.last().map_or(0.0, |g| g.end);
            line.extend(dots.into_iter().map(|g| Placed { x: g.x + end, end: g.end + end, ..g }));
            width = end + dw;
        }
        let left = self.x(x)
            + match side {
                Side::Left => 0.0,
                Side::Middle => (room - width) / 2.0,
                Side::Right => room - width,
            };
        let main = u8::from(!matches!(face, Face::Text));
        let f = self.p.fonts[main as usize].as_scaled(self.p.scale(main, px));
        let base = (self.y(y) + (h * self.s - (f.ascent() - f.descent())) / 2.0 + f.ascent()).round() as i32;
        let mut g = self.g.borrow_mut();
        let (gw, gh) = (g.width() as i32, g.height() as i32);
        let clip = self.clip.borrow().as_ref().map_or([0, 0, gw, gh], |c| c.0);
        let rgb = split(c);
        let a = (a * self.alpha).clamp(0.0, 1.0);
        let data = g.data_mut();
        for p in &line {
            let at = left + p.x;
            let whole = at.floor();
            let shape = self.p.shape(p.font, p.glyph, px, ((at - whole) * 4.0) as u8);
            if shape.w == 0 {
                continue;
            }
            for (row, cover) in shape.cover.chunks_exact(shape.w).enumerate() {
                let py = base + shape.top + row as i32;
                if py < clip[1] || py >= clip[3] {
                    continue;
                }
                for (k, &v) in cover.iter().enumerate() {
                    let qx = whole as i32 + shape.left + k as i32;
                    if v == 0 || qx < clip[0] || qx >= clip[2] {
                        continue;
                    }
                    let o = (py * gw + qx) as usize * 4;
                    let k = f32::from(v) / 255.0 * a;
                    for (d, s) in data[o..o + 4].iter_mut().zip([rgb[0], rgb[1], rgb[2], 1.0]) {
                        *d = (s * k * 255.0 + f32::from(*d) * (1.0 - k) + 0.5) as u8;
                    }
                }
            }
        }
    }
    /// Width of a text, in unscaled units.
    pub fn width(&self, s: &str, face: Face, px: f32) -> f32 {
        self.p.lay_out(s, face, px * self.s).last().map_or(0.0, |g| g.end) / self.s
    }

    pub fn heart(&self, cx: f32, cy: f32, size: f32, c: Rgb, a: f32, filled: bool) {
        let (x, y, u) = (self.x(cx), self.y(cy), size * self.s * 0.5);
        let mut p = PathBuilder::new();
        p.move_to(x, y + u * 0.88);
        p.cubic_to(x - u * 1.45, y - u * 0.1, x - u * 0.72, y - u * 1.15, x, y - u * 0.38);
        p.cubic_to(x + u * 0.72, y - u * 1.15, x + u * 1.45, y - u * 0.1, x, y + u * 0.88);
        p.close();
        if filled { self.fill(p.finish(), c, a) } else { self.outline(p.finish(), c, a, 1.5) }
    }

    /// In picture units, not moved by `dx` and `dy`.
    pub fn clip(&self, x: f32, y: f32, w: f32, h: f32) {
        let g = self.g.borrow();
        let r = [x, y, x + w, y + h].map(|v| (v * self.s).round() as i32);
        let r = [r[0].max(0), r[1].max(0), r[2].min(g.width() as i32), r[3].min(g.height() as i32)];
        *self.clip.borrow_mut() = (|| {
            let mut m = Mask::new(g.width(), g.height())?;
            let rect = Rect::from_ltrb(r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32)?;
            m.fill_path(&PathBuilder::from_rect(rect), FillRule::Winding, false, Transform::identity());
            Some((r, m))
        })();
    }
    pub fn unclip(&self) {
        *self.clip.borrow_mut() = None;
    }
}

/// Draws into `pixels` (`w` x `h`, four bytes each).
pub fn on_canvas(p: &Painter, pixels: &mut [u8], (w, h): (i32, i32), s: f32, clear: bool, draw: impl FnOnce(&mut Canvas)) {
    if clear {
        pixels.fill(0);
    }
    if let Some(g) = PixmapMut::from_bytes(pixels, w as u32, h as u32) {
        draw(&mut Canvas { g: RefCell::new(g), clip: RefCell::new(None), p, s, dx: EDGE, dy: EDGE, alpha: 1.0 });
    }
}

/// PengVIn takes colours that are not multiplied by their alpha.
pub fn straight(pixels: &[u8]) -> Vec<u8> {
    let mut out = pixels.to_vec();
    for p in out.chunks_exact_mut(4) {
        let a = u32::from(p[3]);
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    out
}
