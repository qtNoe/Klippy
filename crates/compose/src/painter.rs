//! A small vocabulary for drawing interface: rounded boxes, text, icons, pictures.
//! All coordinates are device-independent pixels.
use crate::gfx::Gfx;
use smooth_shapes::color::Color;
use smooth_shapes::{rect, Rect};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use windows::core::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows_numerics::{Matrix3x2, Vector2};

const ICONS: &str = "Segoe Fluent Icons";
const ICONS_FALLBACK: &str = "Segoe MDL2 Assets";
const MONO: &str = "Cascadia Mono";
const MONO_FALLBACK: &str = "Consolas";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Face {
    #[default]
    Text,
    Mono,
    Icon,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub face: Face,
    pub size: f32,
    pub weight: u16,
    pub align: Align,
    pub color: Color,
    /// Break into lines instead of ending with an ellipsis.
    pub wrap: bool,
}

type Key = (u32, u16, Align, bool, Face);

/// Fonts; the same for every device.
pub struct Shared {
    dwrite: IDWriteFactory,
    formats: RefCell<HashMap<Key, IDWriteTextFormat>>,
    /// Figures of equal width, so times and counts below each other line up.
    tabular: IDWriteTypography,
    widths: RefCell<Widths>,
}

/// The size of a line of text, by its text, size, weight and typeface.
type Widths = HashMap<(String, u32, u16, Face), (f32, f32)>;

/// A block of text broken into lines, ready to be painted.
pub struct Paragraph {
    layout: IDWriteTextLayout,
    pub height: f32,
}

impl Shared {
    pub fn new() -> Result<Self> {
        unsafe {
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let tabular = dwrite.CreateTypography()?;
            tabular.AddFontFeature(DWRITE_FONT_FEATURE { nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, parameter: 1 })?;
            Ok(Self { dwrite, tabular, widths: Default::default(), formats: Default::default() })
        }
    }
    fn has_family(&self, name: &str) -> bool {
        unsafe {
            let mut c = None;
            let (mut i, mut ok) = (0, BOOL(0));
            self.dwrite.GetSystemFontCollection(&mut c, false).is_ok() && c.is_some_and(|c: IDWriteFontCollection| c.FindFamilyName(&HSTRING::from(name), &mut i, &mut ok).is_ok()) && ok.as_bool()
        }
    }
    fn format(&self, size: f32, weight: u16, align: Align, wrap: bool, face: Face) -> Result<IDWriteTextFormat> {
        let key = ((size * 100.0) as u32, weight, align, wrap, face);
        if let Some(f) = self.formats.borrow().get(&key) {
            return Ok(f.clone());
        }
        unsafe {
            let either = |a, b| if self.has_family(a) { a } else { b };
            let name = match face {
                Face::Icon => either(ICONS, ICONS_FALLBACK),
                Face::Mono => either(MONO, MONO_FALLBACK),
                Face::Text if size >= 18.0 => "Segoe UI Variable Display",
                Face::Text => "Segoe UI Variable Text",
            };
            let f = self.dwrite.CreateTextFormat(&HSTRING::from(name), None, DWRITE_FONT_WEIGHT(weight as i32), DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!(""))?;
            f.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            f.SetParagraphAlignment(if wrap { DWRITE_PARAGRAPH_ALIGNMENT_NEAR } else { DWRITE_PARAGRAPH_ALIGNMENT_CENTER })?;
            f.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP })?;
            if face != Face::Icon {
                let dots = self.dwrite.CreateEllipsisTrimmingSign(&f)?;
                f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &dots)?;
            }
            self.formats.borrow_mut().insert(key, f.clone());
            Ok(f)
        }
    }
    fn layout(&self, text: &str, size: f32, weight: u16, face: Face, wrap: Option<f32>) -> Result<IDWriteTextLayout> {
        unsafe {
            let f = self.format(size, weight, Align::Left, wrap.is_some(), face)?;
            let l = self.dwrite.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(), &f, wrap.unwrap_or(1e5), 1e6)?;
            if face == Face::Text {
                l.SetTypography(&self.tabular, DWRITE_TEXT_RANGE { startPosition: 0, length: u32::MAX })?;
            }
            Ok(l)
        }
    }
    pub fn paragraph(&self, text: &str, size: f32, weight: u16, face: Face, w: f32) -> Option<Paragraph> {
        let mut m = DWRITE_TEXT_METRICS::default();
        let layout = self.layout(text, size, weight, face, Some(w)).ok()?;
        unsafe { layout.GetMetrics(&mut m).ok()? };
        Some(Paragraph { layout, height: m.height })
    }
    /// Width and height of one line.
    pub fn measure(&self, text: &str, size: f32, weight: u16, face: Face) -> (f32, f32) {
        let key = (text.to_string(), (size * 100.0) as u32, weight, face);
        if let Some(m) = self.widths.borrow().get(&key) {
            return *m;
        }
        let mut m = DWRITE_TEXT_METRICS::default();
        let Ok(()) = self.layout(text, size, weight, face, None).and_then(|l| unsafe { l.GetMetrics(&mut m) }) else { return (0.0, 0.0) };
        let out = (m.widthIncludingTrailingWhitespace, m.height);
        let mut w = self.widths.borrow_mut();
        if w.len() > 500 {
            w.clear();
        }
        w.insert(key, out);
        out
    }
    /// The byte offset in `text` of the gap between characters nearest to `x`.
    pub fn gap_at(&self, text: &str, size: f32, weight: u16, x: f32) -> usize {
        unsafe {
            let (mut trail, mut inside, mut m) = (BOOL(0), BOOL(0), DWRITE_HIT_TEST_METRICS::default());
            let Ok(l) = self.layout(text, size, weight, Face::Text, None) else { return 0 };
            if l.HitTestPoint(x, 1.0, &mut trail, &mut inside, &mut m).is_err() {
                return 0;
            }
            let units = m.textPosition as usize + if trail.as_bool() { m.length as usize } else { 0 };
            let mut n = 0;
            text.char_indices().find(|(_, c)| {
                n += c.len_utf16();
                n > units
            }).map_or(text.len(), |(i, _)| i)
        }
    }
    /// Give back memory kept for speed.
    pub fn trim(&self) {
        self.widths.borrow_mut().clear();
    }
}

/// An image in main memory. It is painted once into the surface that shows it, so nothing is kept on the device.
pub struct Bitmap {
    pub w: u32,
    pub h: u32,
    /// Premultiplied BGRA.
    pub bgra: Vec<u8>,
}

impl Bitmap {
    pub fn new(w: u32, h: u32, bgra: Vec<u8>) -> Rc<Bitmap> {
        assert_eq!(bgra.len(), w as usize * h as usize * 4);
        Rc::new(Bitmap { w, h, bgra })
    }
}

pub struct Painter<'a> {
    dc: &'a ID2D1DeviceContext,
    gfx: &'a Gfx,
    base: Matrix3x2,
    pub scale: f32,
    pub size: (f32, f32),
    /// What can be seen of the area; anything outside is not worth drawing.
    seen: Rect,
    clips: Vec<Rect>,
}

fn c(v: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: v.r, g: v.g, b: v.b, a: v.a }
}
fn r(v: Rect) -> D2D_RECT_F {
    D2D_RECT_F { left: v.x, top: v.y, right: v.right(), bottom: v.bottom() }
}
fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

impl<'a> Painter<'a> {
    pub(crate) fn new(dc: &'a ID2D1DeviceContext, gfx: &'a Gfx, base: Matrix3x2, scale: f32, size: (f32, f32)) -> Self {
        unsafe {
            dc.SetTransform(&base);
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        }
        Self { dc, gfx, base, scale, size, seen: rect(0.0, 0.0, size.0, size.1), clips: vec![] }
    }
    pub fn shared(&self) -> &'a Shared {
        &self.gfx.shared
    }
    pub fn area(&self) -> Rect {
        rect(0.0, 0.0, self.size.0, self.size.1)
    }
    /// Whether any of `a` shows.
    pub fn sees(&self, a: Rect) -> bool {
        a.x < self.seen.right() && a.right() > self.seen.x && a.y < self.seen.bottom() && a.bottom() > self.seen.y
    }
    fn brush(&self, col: Color) -> Option<ID2D1SolidColorBrush> {
        unsafe { self.dc.CreateSolidColorBrush(&c(col), None).ok() }
    }
    fn gradient(&self, stops: &[(f32, Color)], a: (f32, f32), b: (f32, f32)) -> Option<ID2D1LinearGradientBrush> {
        unsafe {
            let s: Vec<_> = stops.iter().map(|s| D2D1_GRADIENT_STOP { position: s.0, color: c(s.1) }).collect();
            let col = self.dc.cast::<ID2D1RenderTarget>().ok()?.CreateGradientStopCollection(&s, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP).ok()?;
            self.dc.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: v2(a.0, a.1), endPoint: v2(b.0, b.1) }, None, &col).ok()
        }
    }
    pub fn fill(&self, a: Rect, radius: f32, col: Color) {
        if col.a <= 0.0 || a.w <= 0.0 || a.h <= 0.0 || !self.sees(a) {
            return;
        }
        let q = radius.min(a.w / 2.0).min(a.h / 2.0);
        if let Some(b) = self.brush(col) {
            unsafe { self.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r(a), radiusX: q, radiusY: q }, &b) }
        }
    }
    pub fn fill_gradient(&self, a: Rect, radius: f32, stops: &[(f32, Color)], horizontal: bool) {
        let q = radius.min(a.w / 2.0).min(a.h / 2.0);
        let end = if horizontal { (a.right(), a.y) } else { (a.x, a.bottom()) };
        if let Some(b) = self.gradient(stops, (a.x, a.y), end) {
            unsafe { self.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r(a), radiusX: q, radiusY: q }, &b) }
        }
    }
    pub fn stroke(&self, a: Rect, radius: f32, width: f32, col: Color) {
        let a = a.inset(width / 2.0, width / 2.0);
        let q = (radius - width / 2.0).max(0.0).min(a.w / 2.0).min(a.h / 2.0);
        if let Some(b) = self.brush(col) {
            unsafe { self.dc.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r(a), radiusX: q, radiusY: q }, &b, width, None) }
        }
    }
    pub fn circle(&self, x: f32, y: f32, radius: f32, col: Color) {
        if let Some(b) = self.brush(col) {
            unsafe { self.dc.FillEllipse(&D2D1_ELLIPSE { point: v2(x, y), radiusX: radius, radiusY: radius }, &b) }
        }
    }
    /// One line, vertically centred in `a`, ending with an ellipsis when it does not fit.
    pub fn text(&self, s: &str, a: Rect, t: TextStyle) {
        self.marked(s, a, t, &[], t.color);
    }
    /// The same with some parts (byte ranges) in another colour.
    pub fn marked(&self, s: &str, a: Rect, t: TextStyle, marks: &[Range<usize>], mark: Color) {
        if s.is_empty() || a.w <= 0.0 || !self.sees(a) {
            return;
        }
        let Some(b) = self.brush(t.color) else { return };
        unsafe {
            let sh = &self.gfx.shared;
            let Ok(f) = sh.format(t.size, t.weight, t.align, t.wrap, t.face) else { return };
            let utf: Vec<u16> = s.encode_utf16().collect();
            let Ok(l) = sh.dwrite.CreateTextLayout(&utf, &f, a.w, a.h) else { return };
            if t.face == Face::Text {
                let _ = l.SetTypography(&sh.tabular, DWRITE_TEXT_RANGE { startPosition: 0, length: utf.len() as u32 });
            }
            let units = |to: usize| s.get(..to).map_or(0, |s| s.encode_utf16().count()) as u32;
            for m in marks {
                let (mut found, mut n) = ([DWRITE_HIT_TEST_METRICS::default(); 4], 0);
                let _ = l.HitTestTextRange(units(m.start), units(m.end).saturating_sub(units(m.start)), a.x, a.y, Some(&mut found), &mut n);
                for f in found.iter().take(n as usize) {
                    let right = (f.left + f.width).min(a.right());
                    let line = Rect { x: f.left - 1.0, y: f.top + 2.0, w: right - f.left + 2.0, h: f.height - 2.0 };
                    if right > f.left {
                        self.fill(line, 3.5, mark);
                    }
                }
            }
            self.dc.DrawTextLayout(v2(a.x, a.y), &l, &b, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP);
        }
    }
    pub fn paragraph(&self, p: &Paragraph, x: f32, y: f32, col: Color) {
        if let Some(b) = self.brush(col) {
            unsafe { self.dc.DrawTextLayout(v2(x, y), &p.layout, &b, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT) }
        }
    }
    pub fn measure(&self, s: &str, size: f32, weight: u16) -> f32 {
        self.gfx.shared.measure(s, size, weight, Face::Text).0
    }
    /// A glyph from the system icon font, centred in `a`.
    pub fn icon(&self, glyph: char, a: Rect, size: f32, col: Color) {
        if !self.sees(a) {
            return;
        }
        let Some(b) = self.brush(col) else { return };
        unsafe {
            let Ok(f) = self.gfx.shared.format(size, 400, Align::Center, false, Face::Icon) else { return };
            let mut buf = [0u16; 2];
            let grow = a.inset(-size, -size);
            self.dc.DrawText(glyph.encode_utf16(&mut buf), &f, &r(grow), &b, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        }
    }
    fn upload(&self, w: u32, h: u32, bgra: &[u8]) -> Option<ID2D1Bitmap1> {
        let props = D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
        unsafe { self.dc.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(bgra.as_ptr() as _), w * 4, &props).ok() }
    }
    /// The image covering `a` (cropped, never stretched), with rounded corners.
    pub fn image(&self, b: &Bitmap, a: Rect, radius: f32, opacity: f32) {
        if !self.sees(a) {
            return;
        }
        let Some(img) = self.upload(b.w, b.h, &b.bgra) else { return };
        let k = (a.w / b.w as f32).max(a.h / b.h as f32);
        let (w, h) = (b.w as f32 * k, b.h as f32 * k);
        let m = Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: a.cx() - w / 2.0, M32: a.cy() - h / 2.0 };
        unsafe {
            let props = D2D1_BITMAP_BRUSH_PROPERTIES1 { extendModeX: D2D1_EXTEND_MODE_CLAMP, extendModeY: D2D1_EXTEND_MODE_CLAMP, interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC };
            let bp = D2D1_BRUSH_PROPERTIES { opacity, transform: m };
            if let Ok(br) = self.dc.CreateBitmapBrush(&img, Some(&props), Some(&bp)) {
                self.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r(a), radiusX: radius, radiusY: radius }, &br);
            }
        }
    }
    /// The whole image inside `a`, keeping its shape.
    pub fn image_fit(&self, b: &Bitmap, a: Rect, opacity: f32) {
        if !self.sees(a) {
            return;
        }
        let Some(img) = self.upload(b.w, b.h, &b.bgra) else { return };
        let k = (a.w / b.w as f32).min(a.h / b.h as f32);
        let to = r(a.center(b.w as f32 * k, b.h as f32 * k));
        unsafe { self.dc.DrawBitmap(&img, Some(&to), opacity, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None) }
    }
    /// Small square images as they are, one of their pixels for one of the surface: pixels, side, and where the
    /// middle goes. They must not overlap: they are put together first, because one upload is much faster than many.
    pub fn sprites<'b>(&self, a: Rect, all: impl Iterator<Item = (&'b [u8], u32, f32, f32)>) {
        if !self.sees(a) {
            return;
        }
        let px = |v: f32| (v * self.scale).round();
        let (w, h) = (px(a.w).max(1.0) as usize, px(a.h).max(1.0) as usize);
        let mut sheet = vec![0u8; w * h * 4];
        for (bgra, side, x, y) in all {
            let side = side as i32;
            let (left, top) = (px(x - a.x) as i32 - side / 2, px(y - a.y) as i32 - side / 2);
            // What sticks out is cut off.
            let (skip, end) = ((-left).max(0), (w as i32 - left).min(side));
            for row in 0..side {
                if skip < end && (0..h as i32).contains(&(top + row)) {
                    let from = ((row * side + skip) * 4) as usize;
                    let to = ((top + row) as usize * w + (left + skip) as usize) * 4;
                    let n = (end - skip) as usize * 4;
                    sheet[to..to + n].copy_from_slice(&bgra[from..from + n]);
                }
            }
        }
        if let Some(img) = self.upload(w as u32, h as u32, &sheet) {
            let to = rect(px(a.x) / self.scale, px(a.y) / self.scale, w as f32 / self.scale, h as f32 / self.scale);
            unsafe { self.dc.DrawBitmap(&img, Some(&r(to)), 1.0, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None) }
        }
    }
    /// Draw inside `r` as if it were a painter of its own.
    pub fn inner(&mut self, r: Rect, draw: impl FnOnce(&mut Painter)) {
        let base = Matrix3x2 { M31: self.base.M31 + r.x * self.scale, M32: self.base.M32 + r.y * self.scale, ..self.base };
        let mut p = Painter::new(self.dc, self.gfx, base, self.scale, (r.w, r.h));
        // Things may stick out of `r`, so only the outer limits count.
        p.seen = self.seen.offset(-r.x, -r.y);
        draw(&mut p);
        drop(p);
        unsafe { self.dc.SetTransform(&self.base) }
    }
    pub fn clip(&mut self, a: Rect) {
        unsafe { self.dc.PushAxisAlignedClip(&r(a), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) }
        self.clips.push(self.seen);
        let s = self.seen;
        let (x, y) = (s.x.max(a.x), s.y.max(a.y));
        self.seen = rect(x, y, (s.right().min(a.right()) - x).max(0.0), (s.bottom().min(a.bottom()) - y).max(0.0));
    }
    pub fn unclip(&mut self) {
        if let Some(s) = self.clips.pop() {
            self.seen = s;
            unsafe { self.dc.PopAxisAlignedClip() }
        }
    }
    /// Black pixels of a rounded, blurred box: the shadow texture.
    pub(crate) fn raw(&self, w: u32, h: u32, bgra: &[u8]) {
        if let Some(img) = self.upload(w, h, bgra) {
            unsafe { self.dc.DrawBitmap(&img, Some(&r(rect(0.0, 0.0, w as f32 / self.scale, h as f32 / self.scale))), 1.0, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None) }
        }
    }
}

impl Drop for Painter<'_> {
    fn drop(&mut self) {
        while !self.clips.is_empty() {
            self.unclip();
        }
    }
}
