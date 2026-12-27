//! The bitmap layout of the clipboard (CF_DIB, CF_DIBV5), read and written without Windows. Input is not trusted.

/// A picture inside the bytes of a CF_DIB or CF_DIBV5.
pub struct Dib<'a> {
    pub w: u32,
    pub h: u32,
    top_down: bool,
    stride: usize,
    bits: &'a [u8],
    pixel: Pixel<'a>,
}

enum Pixel<'a> {
    /// Indices of 1, 4 or 8 bits into BGRx colours.
    Table {
        bits: u32,
        colors: &'a [u8],
    },
    Bgr,
    /// 32 bits with the usual byte order.
    Bgra {
        alpha: bool,
    },
    /// 16 or 32 bits with any other order: red, green, blue, alpha.
    Masks {
        bytes: usize,
        masks: [u32; 4],
    },
}

const RGB: u32 = 0;
const BITFIELDS: u32 = 3;
const ALPHA_BITFIELDS: u32 = 6;

impl<'a> Dib<'a> {
    /// `None` for damaged data and for the kinds nobody puts on the clipboard (RLE, OS/2, embedded JPEG).
    pub fn parse(data: &'a [u8]) -> Option<Dib<'a>> {
        let u32_at = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
        let header = u32_at(0)? as usize;
        if !(40..=1024).contains(&header) || data.len() < header {
            return None;
        }
        let (w, h) = (u32_at(4)? as i32, u32_at(8)? as i32);
        let bpp = u32_at(12)? >> 16;
        let compression = u32_at(16)?;
        let used = u32_at(32)? as usize;
        if w <= 0 || h == 0 || h == i32::MIN || w > 1 << 20 || h.abs() > 1 << 20 {
            return None;
        }
        let (width, height) = (w as usize, h.unsigned_abs() as usize);

        let mut start = header;
        let masks = match compression {
            RGB => None,
            BITFIELDS | ALPHA_BITFIELDS if matches!(bpp, 16 | 32) => {
                let alpha = compression == ALPHA_BITFIELDS || header >= 56;
                let m = [u32_at(40)?, u32_at(44)?, u32_at(48)?, if alpha { u32_at(52)? } else { 0 }];
                if header == 40 {
                    start += if alpha { 16 } else { 12 };
                }
                Some(m)
            }
            _ => return None,
        };
        let colors = match bpp {
            1 | 4 | 8 => {
                if used == 0 {
                    1 << bpp
                } else {
                    used.min(1 << bpp)
                }
            }
            16 | 24 | 32 => used.min(256),
            _ => return None,
        };
        let table = data.get(start..start + colors * 4)?;
        start += table.len();

        let stride = (width * bpp as usize).div_ceil(32) * 4;
        let size = stride.checked_mul(height)?;
        // Some programs repeat the masks behind a header that already has them.
        if let Some(m) = masks.filter(|_| header > 40 && data.len() >= start + 12 + size) {
            if (0..3).all(|i| u32_at(start + i * 4) == Some(m[i])) {
                start += 12;
            }
        }
        // The last row may lack its padding.
        let least = size - (stride - (width * bpp as usize).div_ceil(8));
        let bits = data.get(start..).filter(|b| b.len() >= least)?;

        let pixel = match (bpp, masks) {
            (1 | 4 | 8, _) => Pixel::Table { bits: bpp, colors: table },
            (24, _) => Pixel::Bgr,
            (32, None) => Pixel::Bgra { alpha: false },
            (32, Some([0xFF_0000, 0xFF00, 0xFF, a @ (0 | 0xFF00_0000)])) => Pixel::Bgra { alpha: a != 0 },
            (32, Some(masks)) => Pixel::Masks { bytes: 4, masks },
            (_, None) => Pixel::Masks { bytes: 2, masks: [0x7C00, 0x3E0, 0x1F, 0] },
            (_, Some(masks)) => Pixel::Masks { bytes: 2, masks },
        };
        Some(Dib { w: w as u32, h: height as u32, top_down: h < 0, stride, bits, pixel })
    }

    fn row(&self, y: u32) -> &'a [u8] {
        let line = if self.top_down { y } else { self.h - 1 - y } as usize;
        let rest = &self.bits[line * self.stride..];
        &rest[..self.stride.min(rest.len())]
    }

    /// Whether to believe the alpha channel. Many programs promise one and leave it all zero.
    pub fn has_alpha(&self) -> bool {
        match self.pixel {
            Pixel::Bgra { alpha: true } => {
                let (mut any, mut all) = (0u8, 255u8);
                for y in 0..self.h {
                    for p in self.row(y).chunks_exact(4) {
                        any |= p[3];
                        all &= p[3];
                    }
                }
                any != 0 && all != 255
            }
            Pixel::Masks { masks: [_, _, _, a], .. } if a != 0 => {
                let mut line = vec![0; self.w as usize * 4];
                let (mut any, mut all) = (0u8, 255u8);
                for y in 0..self.h {
                    self.read(y, true, &mut line);
                    for p in line.chunks_exact(4) {
                        any |= p[3];
                        all &= p[3];
                    }
                }
                any != 0 && all != 255
            }
            _ => false,
        }
    }

    /// Row `y` from the top as BGRA (straight alpha) or, without `alpha`, as BGR.
    pub fn read(&self, y: u32, alpha: bool, out: &mut [u8]) {
        let row = self.row(y);
        let n = if alpha { 4 } else { 3 };
        let out = out.chunks_exact_mut(n).take(self.w as usize);
        let put = |o: &mut [u8], bgra: [u8; 4]| o.copy_from_slice(&bgra[..n]);
        match &self.pixel {
            Pixel::Bgra { .. } => out.zip(row.chunks_exact(4)).for_each(|(o, p)| put(o, [p[0], p[1], p[2], p[3]])),
            Pixel::Bgr => out.zip(row.chunks_exact(3)).for_each(|(o, p)| put(o, [p[0], p[1], p[2], 255])),
            Pixel::Table { bits, colors } => {
                for (x, o) in out.enumerate() {
                    let at = x * *bits as usize;
                    let index = row[at / 8] >> (8 - *bits as usize - at % 8) & ((1u16 << bits) - 1) as u8;
                    let c = colors.get(index as usize * 4..index as usize * 4 + 3).unwrap_or(&[0, 0, 0]);
                    put(o, [c[0], c[1], c[2], 255]);
                }
            }
            Pixel::Masks { bytes, masks } => {
                for (o, p) in out.zip(row.chunks_exact(*bytes)) {
                    let v = p.iter().rev().fold(0u32, |v, b| v << 8 | *b as u32);
                    let c = masks.map(|m| channel(v, m));
                    put(o, [c[2], c[1], c[0], if masks[3] == 0 { 255 } else { c[3] }]);
                }
            }
        }
    }
}

/// The bits of `mask`, stretched to 0..=255.
fn channel(v: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let max = (mask >> mask.trailing_zeros()) as u64;
    let v = ((v & mask) >> mask.trailing_zeros()) as u64;
    ((v * 255 + max / 2) / max).min(255) as u8
}

/// A CF_DIBV5 from rows of BGRA, top row first. Bottom-up, because some programs only know that order.
pub fn write_v5(w: u32, h: u32, bgra: &[u8], out: &mut [u8]) {
    let stride = w as usize * 4;
    let mut header = [0u8; V5];
    let mut put = |at: usize, v: u32| header[at..at + 4].copy_from_slice(&v.to_le_bytes());
    put(0, V5 as u32);
    put(4, w);
    put(8, h);
    put(12, 32 << 16 | 1);
    put(16, BITFIELDS);
    put(20, (stride * h as usize) as u32);
    put(40, 0xFF_0000);
    put(44, 0xFF00);
    put(48, 0xFF);
    put(52, 0xFF00_0000);
    put(56, u32::from_be_bytes(*b"sRGB"));
    put(108, 4); // LCS_GM_IMAGES
    out[..V5].copy_from_slice(&header);
    for (o, i) in out[V5..].chunks_exact_mut(stride).zip(bgra.chunks_exact(stride).rev()) {
        o.copy_from_slice(i);
    }
}
/// Size of a BITMAPV5HEADER.
pub const V5: usize = 124;

/// Length, width and height of the PNG at the start of `data`: clipboard memory may be longer than what is in it.
pub fn png_size(data: &[u8]) -> Option<(usize, u32, u32)> {
    let u32_at = |at: usize| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?));
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") || data.get(12..16)? != b"IHDR" {
        return None;
    }
    let (w, h) = (u32_at(16)?, u32_at(20)?);
    let mut at = 8usize;
    loop {
        let kind = data.get(at + 4..at + 8)?;
        at = at.checked_add(u32_at(at)? as usize)?.checked_add(12)?;
        if at > data.len() {
            return None;
        }
        if kind == b"IEND" {
            return (w > 0 && h > 0).then_some((at, w, h));
        }
    }
}

/// "HTML Format" and "Rich Text Format" end at the first NUL; what follows is left-over memory.
pub fn until_nul(data: &[u8]) -> &[u8] {
    data.split(|b| *b == 0).next().unwrap_or_default()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A header of 40 bytes or more, followed by `rest`.
    pub fn dib(header: usize, w: i32, h: i32, bpp: u32, compression: u32, masks: &[u32], rest: &[u8]) -> Vec<u8> {
        let mut v = vec![0u8; header];
        let mut put = |at: usize, x: u32| v[at..at + 4].copy_from_slice(&x.to_le_bytes());
        put(0, header as u32);
        put(4, w as u32);
        put(8, h as u32);
        put(12, bpp << 16 | 1);
        put(16, compression);
        if header == 40 {
            v.extend(masks.iter().flat_map(|m| m.to_le_bytes()));
        } else {
            masks.iter().enumerate().for_each(|(i, m)| put(40 + i * 4, *m));
        }
        v.extend(rest);
        v
    }
    const MASKS: [u32; 4] = [0xFF_0000, 0xFF00, 0xFF, 0xFF00_0000];

    fn pixels(data: &[u8]) -> Vec<[u8; 4]> {
        let d = Dib::parse(data).expect("valid");
        let alpha = d.has_alpha();
        let mut all = vec![];
        for y in 0..d.h {
            let mut line = vec![0; d.w as usize * if alpha { 4 } else { 3 }];
            d.read(y, alpha, &mut line);
            all.extend(line.chunks(if alpha { 4 } else { 3 }).map(|p| [p[0], p[1], p[2], *p.get(3).unwrap_or(&255)]));
        }
        all
    }

    #[test]
    fn rows_from_below_or_above() {
        let rest = [1, 2, 3, 0, 4, 5, 6, 0];
        assert_eq!(pixels(&dib(40, 1, 2, 32, RGB, &[], &rest)), [[4, 5, 6, 255], [1, 2, 3, 255]]);
        assert_eq!(pixels(&dib(40, 1, -2, 32, RGB, &[], &rest)), [[1, 2, 3, 255], [4, 5, 6, 255]]);
    }

    #[test]
    fn padded_rows() {
        let rest = [1, 2, 3, 9, 4, 5, 6, 9];
        assert_eq!(pixels(&dib(40, 1, 2, 24, RGB, &[], &rest)), [[4, 5, 6, 255], [1, 2, 3, 255]]);
        // Without the padding of the last row.
        assert_eq!(pixels(&dib(40, 1, 2, 24, RGB, &[], &rest[..7])), [[4, 5, 6, 255], [1, 2, 3, 255]]);
        assert!(Dib::parse(&dib(40, 1, 2, 24, RGB, &[], &rest[..6])).is_none());
    }

    #[test]
    fn alpha_only_where_it_means_something() {
        let half = [1, 2, 3, 128, 4, 5, 6, 0];
        assert_eq!(pixels(&dib(124, 2, 1, 32, BITFIELDS, &MASKS, &half)), [[1, 2, 3, 128], [4, 5, 6, 0]]);
        // All zero, and no alpha mask at all.
        assert_eq!(pixels(&dib(124, 2, 1, 32, BITFIELDS, &MASKS, &[1, 2, 3, 0, 4, 5, 6, 0])), [[1, 2, 3, 255], [4, 5, 6, 255]]);
        assert_eq!(pixels(&dib(124, 2, 1, 32, BITFIELDS, &MASKS[..3], &half)), [[1, 2, 3, 255], [4, 5, 6, 255]]);
        assert_eq!(pixels(&dib(40, 2, 1, 32, RGB, &[], &half)), [[1, 2, 3, 255], [4, 5, 6, 255]]);
        // All opaque needs no alpha channel either.
        assert!(!Dib::parse(&dib(124, 1, 1, 32, BITFIELDS, &MASKS, &[1, 2, 3, 255])).unwrap().has_alpha());
    }

    #[test]
    fn masks() {
        // RGBA order with alpha.
        let m = [0xFF, 0xFF00, 0xFF_0000, 0xFF00_0000];
        assert_eq!(pixels(&dib(108, 1, 1, 32, BITFIELDS, &m, &[1, 2, 3, 9])), [[3, 2, 1, 9]]);
        assert_eq!(pixels(&dib(40, 1, 1, 32, BITFIELDS, &m[..3], &[1, 2, 3, 9])), [[3, 2, 1, 255]]);
        // 565 and the default 555.
        assert_eq!(
            pixels(&dib(40, 2, 1, 16, BITFIELDS, &[0xF800, 0x7E0, 0x1F], &[0, 0xF8, 0xE0, 7])),
            [[0, 0, 255, 255], [0, 255, 0, 255]]
        );
        assert_eq!(pixels(&dib(40, 2, 1, 16, RGB, &[], &[0, 0x7C, 0x1F, 0])), [[0, 0, 255, 255], [255, 0, 0, 255]]);
        // Ten bits per colour.
        assert_eq!(
            pixels(&dib(40, 1, 1, 32, BITFIELDS, &[0x3FF0_0000, 0xF_FC00, 0x3FF], &0x3FF0_0000u32.to_le_bytes())),
            [[0, 0, 255, 255]]
        );
    }

    #[test]
    fn masks_said_twice() {
        let mut rest: Vec<u8> = MASKS[..3].iter().flat_map(|m| m.to_le_bytes()).collect();
        rest.extend([1, 2, 3, 0]);
        assert_eq!(pixels(&dib(124, 1, 1, 32, BITFIELDS, &MASKS, &rest)), [[1, 2, 3, 255]]);
    }

    #[test]
    fn colour_tables() {
        let mut rest = vec![10, 11, 12, 0, 20, 21, 22, 0];
        rest.extend([0b0100_0000, 0, 0, 0]);
        assert_eq!(pixels(&dib(40, 3, 1, 1, RGB, &[], &rest)), [[10, 11, 12, 255], [20, 21, 22, 255], [10, 11, 12, 255]]);
        let mut four = dib(40, 2, 1, 4, RGB, &[], &[1, 1, 1, 0, 2, 2, 2, 0, 0x1F, 0, 0, 0]);
        four[32] = 2;
        assert_eq!(pixels(&four), [[2, 2, 2, 255], [0, 0, 0, 255]], "an index outside the table is black");
        let mut eight = vec![0u8; 1024];
        eight[7 * 4..7 * 4 + 3].copy_from_slice(&[7, 8, 9]);
        eight.extend([7, 0, 0, 0]);
        assert_eq!(pixels(&dib(40, 1, 1, 8, RGB, &[], &eight)), [[7, 8, 9, 255]]);
    }

    #[test]
    fn broken_data_never_panics() {
        assert!(Dib::parse(&[]).is_none());
        assert!(Dib::parse(&dib(40, i32::MAX, i32::MAX, 32, RGB, &[], &[0; 64])).is_none());
        assert!(Dib::parse(&dib(40, 1, i32::MIN, 32, RGB, &[], &[0; 64])).is_none());
        assert!(Dib::parse(&dib(40, -1, 1, 32, RGB, &[], &[0; 64])).is_none());
        assert!(Dib::parse(&dib(40, 1, 1, 8, 1, &[], &[0; 2000])).is_none(), "RLE");
        // Every byte of the header with odd values, and every length.
        let good = dib(124, 3, 2, 32, BITFIELDS, &MASKS, &[7; 24]);
        for at in 0..124 {
            for x in [0, 1, 2, 3, 4, 8, 16, 24, 40, 127, 128, 255] {
                let mut bad = good.clone();
                bad[at] = x;
                if Dib::parse(&bad).is_some() {
                    pixels(&bad);
                }
            }
        }
        for n in 0..good.len() {
            assert!(Dib::parse(&good[..n]).is_none());
        }
    }

    #[test]
    fn written_and_read_again() {
        let bgra = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let mut out = vec![0; V5 + 16];
        write_v5(2, 2, &bgra, &mut out);
        assert_eq!(pixels(&out).concat(), bgra);
    }

    #[test]
    fn png_ends_where_it_ends() {
        let chunk = |kind: &[u8], data: &[u8]| [&(data.len() as u32).to_be_bytes()[..], kind, data, &[0; 4]].concat();
        let ihdr = [&300u32.to_be_bytes()[..], &200u32.to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
        let png = [&b"\x89PNG\r\n\x1a\n"[..], &chunk(b"IHDR", &ihdr), &chunk(b"IDAT", &[1; 9]), &chunk(b"IEND", &[])].concat();
        assert_eq!(png_size(&png), Some((png.len(), 300, 200)));
        assert_eq!(png_size(&[&png[..], &[0xAB; 20]].concat()), Some((png.len(), 300, 200)));
        for n in 0..png.len() {
            assert_eq!(png_size(&png[..n]), None);
        }
        let mut huge = png.clone();
        huge[33..37].copy_from_slice(&[0xFF; 4]);
        assert_eq!(png_size(&huge), None);
    }

    #[test]
    fn nul() {
        assert_eq!(until_nul(b"ab\0cd"), b"ab");
        assert_eq!(until_nul(b"ab"), b"ab");
        assert_eq!(until_nul(b""), b"");
    }
}
