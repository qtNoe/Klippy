//! Colour glyphs as small pictures. Windows builds such a glyph from dozens of gradients, which takes
//! milliseconds for each, every time. So that is done on another thread and the pixels are kept.
//! Nothing here needs the compositor or its device.
use crate::painter::Bitmap;
use windows::core::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows_numerics::Vector2;

const EMOJI: PCWSTR = w!("Segoe UI Emoji");
/// The middle of most emoji lies this far above the line they stand on, in parts of the size.
const MIDDLE: f32 = 0.338;

/// The font emoji are drawn with, for asking what it can do.
pub struct EmojiFont {
    dwrite: IDWriteFactory,
    font: IDWriteFont,
    face: IDWriteFontFace,
    analyzer: IDWriteTextAnalyzer,
    /// How wide one emoji is at size 100.
    one: f32,
}

impl EmojiFont {
    pub fn open() -> Result<EmojiFont> {
        // SAFETY: plain calls with locals that outlive them.
        unsafe {
            // Not the shared one: that would keep what it knows about the font for as long as the program runs.
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED)?;
            let mut fonts = None;
            dwrite.GetSystemFontCollection(&mut fonts, false)?;
            let fonts = fonts.ok_or_else(Error::empty)?;
            let (mut i, mut there) = (0, BOOL(0));
            fonts.FindFamilyName(EMOJI, &mut i, &mut there)?;
            there.ok()?;
            let font = fonts.GetFontFamily(i)?.GetFirstMatchingFont(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)?;
            let face = font.CreateFontFace()?;
            let analyzer = dwrite.CreateTextAnalyzer()?;
            let mut f = EmojiFont { dwrite, font, face, analyzer, one: 0.0 };
            f.one = f.width("😀").unwrap_or(0.0);
            Ok(f)
        }
    }
    /// Another version may draw everything differently.
    pub fn version(&self) -> String {
        let (mut names, mut there, mut buf) = (None, BOOL(0), [0u16; 256]);
        // SAFETY: writes to locals; the buffer says how long it is.
        unsafe {
            let _ = self.font.GetInformationalStrings(DWRITE_INFORMATIONAL_STRING_VERSION_STRINGS, &mut names, &mut there);
            if let Some(n) = names {
                let _ = n.GetString(0, &mut buf);
            }
        }
        String::from_utf16_lossy(&buf[..buf.iter().position(|c| *c == 0).unwrap_or(0)])
    }
    /// The font makes one picture of it. What it does not know would be a box, and what it cannot put
    /// together falls apart into several pictures side by side.
    pub fn draws(&self, text: &str) -> bool {
        self.width(text).is_some_and(|w| w > 0.0 && w <= self.one * 1.02)
    }
    /// At size 100; nothing if a glyph is missing.
    fn width(&self, text: &str) -> Option<f32> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let n = units.len();
        // As many as the documentation recommends.
        let most = 3 * n / 2 + 16;
        let script = DWRITE_SCRIPT_ANALYSIS::default();
        let (mut map, mut props) = (vec![0u16; n], vec![DWRITE_SHAPING_TEXT_PROPERTIES::default(); n]);
        let (mut glyphs, mut shapes) = (vec![0u16; most], vec![DWRITE_SHAPING_GLYPH_PROPERTIES::default(); most]);
        let (mut wide, mut off) = (vec![0f32; most], vec![DWRITE_GLYPH_OFFSET::default(); most]);
        let mut count = 0;
        // SAFETY: every array is as long as the call is told.
        unsafe {
            let (a, at) = (&self.analyzer, PCWSTR(units.as_ptr()));
            a.GetGlyphs(at, n as u32, &self.face, false, false, &script, None, None, None, None, 0, most as u32, map.as_mut_ptr(), props.as_mut_ptr(), glyphs.as_mut_ptr(), shapes.as_mut_ptr(), &mut count).ok()?;
            a.GetGlyphPlacements(at, map.as_ptr(), props.as_mut_ptr(), n as u32, glyphs.as_ptr(), shapes.as_ptr(), count, &self.face, 100.0, false, false, &script, None, None, None, 0, wide.as_mut_ptr(), off.as_mut_ptr()).ok()?;
        }
        let count = count as usize;
        (!glyphs[..count].contains(&0)).then(|| wide[..count].iter().sum())
    }
}

/// Painted this many times larger and then averaged. An emoji is a stack of gradients with the same outline,
/// and what each of them leaves half covered at the edge adds up to steps.
const FINE: u32 = 2;

/// Draws one emoji after the other into squares of `px` pixels.
pub struct Sprites {
    dwrite: IDWriteFactory,
    format: IDWriteTextFormat,
    target: ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
    bitmap: IWICBitmap,
    px: u32,
    size: f32,
}

impl Sprites {
    /// `size` is that of the font, in pixels. The thread needs COM.
    pub fn new(font: &EmojiFont, px: u32, size: f32) -> Result<Sprites> {
        let (large, size) = (px * FINE, size * FINE as f32);
        // SAFETY: plain calls with locals that outlive them.
        unsafe {
            let format = font.dwrite.CreateTextFormat(EMOJI, None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!(""))?;
            format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let bitmap = wic.CreateBitmap(large, large, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let how = D2D1_RENDER_TARGET_PROPERTIES { r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
            let target = factory.CreateWicBitmapRenderTarget(&bitmap, &how)?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = target.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.5, g: 0.5, b: 0.53, a: 1.0 }, None)?;
            Ok(Sprites { dwrite: font.dwrite.clone(), format, target, brush, bitmap, px, size })
        }
    }
    pub fn draw(&self, text: &str) -> Result<Bitmap> {
        let large = self.px * FINE;
        let side = large as f32;
        // SAFETY: the buffer is as large as the call is told.
        unsafe {
            let l = self.dwrite.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(), &self.format, side * 2.0, side)?;
            let (mut line, mut n) = (DWRITE_LINE_METRICS::default(), 0);
            l.GetLineMetrics(Some(std::slice::from_mut(&mut line)), &mut n)?;
            self.target.BeginDraw();
            self.target.Clear(None);
            let at = Vector2 { X: -side / 2.0, Y: side / 2.0 + self.size * MIDDLE - line.baseline };
            self.target.DrawTextLayout(at, &l, &self.brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            self.target.EndDraw(None, None)?;
            let mut fine = vec![0u8; (large * large * 4) as usize];
            self.bitmap.CopyPixels(std::ptr::null(), large * 4, &mut fine)?;
            Ok(Bitmap { w: self.px, h: self.px, bgra: average(&fine, self.px as usize) })
        }
    }
}

/// Colours are multiplied with their alpha already, so they can simply be added up.
fn average(fine: &[u8], px: usize) -> Vec<u8> {
    let n = FINE as usize;
    let mut out = Vec::with_capacity(px * px * 4);
    for y in 0..px {
        for x in 0..px {
            for c in 0..4 {
                let sum: u32 = (0..n * n).map(|i| fine[((y * n + i / n) * px * n + x * n + i % n) * 4 + c] as u32).sum();
                out.push(((sum + FINE * FINE / 2) / (FINE * FINE)) as u8);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    #[test]
    fn knows_what_the_font_can_do() {
        let f = EmojiFont::open().unwrap();
        assert!(!f.version().is_empty());
        for good in ["😀", "👍🏽", "❤️", "👩‍🚀", "🏳️‍🌈", "1️⃣", "👨‍👩‍👧"] {
            assert!(f.draws(good), "{good}");
        }
        // Two that do not belong together, a character that will never exist, and nothing.
        for bad in ["👩\u{200d}🍕", "\u{10ffff}", ""] {
            assert!(!f.draws(bad), "{bad:?}");
        }
    }
    /// All of an emoji is inside its square, and in the middle of it.
    #[test]
    fn pictures_are_whole() {
        // SAFETY: for this thread, which ends with the test.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let s = Sprites::new(&EmojiFont::open().unwrap(), 68, 56.0).unwrap();
        for text in ["😀", "👍🏽", "🤣", "⛹️‍♂️", "🏠", "#️⃣", "🥕", "👨‍👩‍👧‍👦"] {
            let b = s.draw(text).unwrap();
            let seen = |i: usize| b.bgra[i * 4 + 3] > 24;
            let at: Vec<(usize, usize)> = (0..68 * 68).filter(|i| seen(*i)).map(|i| (i % 68, i / 68)).collect();
            assert!(at.len() > 700, "{text}");
            let (x0, x1) = (at.iter().map(|p| p.0).min().unwrap(), at.iter().map(|p| p.0).max().unwrap());
            let (y0, y1) = (at.iter().map(|p| p.1).min().unwrap(), at.iter().map(|p| p.1).max().unwrap());
            assert!(x0 > 0 && y0 > 0 && x1 < 67 && y1 < 67, "{text} {x0} {y0} {x1} {y1}");
            assert!((x0 + x1).abs_diff(67) < 9 && (y0 + y1).abs_diff(67) < 11, "{text} {x0} {y0} {x1} {y1}");
        }
    }
}
