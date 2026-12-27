//! Pictures through the decoders and encoders that come with Windows (WIC), and file icons.
use crate::dib::Dib;
use crate::win::{com, fail, wide};
use crate::{Pixels, Result};
use std::ffi::c_void;
use std::path::{Component, Path, Prefix};
use windows::Win32::Foundation::{GENERIC_READ, SIZE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CoCreateInstance, IStream, CLSCTX_INPROC_SERVER, STATFLAG_NONAME, STREAM_SEEK_SET};
use windows::Win32::System::WindowsProgramming::DRIVE_REMOTE;
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, HICON};
use windows_core::{w, Interface, GUID, PCWSTR};

fn wic() -> Result<IWICImagingFactory> {
    com();
    // SAFETY: COM is ready on every thread after `com()`.
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

pub fn encode_png(dib: &Dib) -> Result<Vec<u8>> {
    let alpha = dib.has_alpha();
    let format = if alpha { GUID_WICPixelFormat32bppBGRA } else { GUID_WICPixelFormat24bppBGR };
    let stride = dib.w as usize * if alpha { 4 } else { 3 };
    encode(&GUID_ContainerFormatPng, (dib.w, dib.h), format, stride, |_| Ok(()), |y, row| dib.read(y, alpha, row))
}

fn encode(
    container: &GUID,
    (w, h): (u32, u32),
    format: GUID,
    stride: usize,
    meta: impl Fn(&IWICBitmapFrameEncode) -> Result<()>,
    mut row: impl FnMut(u32, &mut [u8]),
) -> Result<Vec<u8>> {
    /// Rows at a time: the whole picture never has to exist a second time.
    const STRIP: u32 = 64;
    let wic = wic()?;
    // SAFETY: all pointers are to locals; the buffer given to WritePixels has the size that goes with it.
    unsafe {
        let stream = SHCreateMemStream(None).ok_or_else(|| fail("no memory"))?;
        let encoder = wic.CreateEncoder(container, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let (mut frame, mut options) = (None, None);
        encoder.CreateNewFrame(&mut frame, &mut options)?;
        let frame: IWICBitmapFrameEncode = frame.ok_or_else(|| fail("no frame"))?;
        frame.Initialize(options.as_ref())?;
        frame.SetSize(w, h)?;
        let mut accepted = format;
        frame.SetPixelFormat(&mut accepted)?;
        if accepted != format {
            return Err(fail("pixel format not supported"));
        }
        meta(&frame)?;
        let mut strip = vec![0u8; stride * STRIP.min(h) as usize];
        for top in (0..h).step_by(STRIP as usize) {
            let lines = STRIP.min(h - top);
            let part = &mut strip[..stride * lines as usize];
            part.chunks_exact_mut(stride).zip(top..).for_each(|(r, y)| row(y, r));
            frame.WritePixels(lines, stride as u32, part)?;
        }
        frame.Commit()?;
        encoder.Commit()?;
        read_all(&stream)
    }
}

unsafe fn read_all(stream: &IStream) -> Result<Vec<u8>> {
    let mut stat = Default::default();
    stream.Stat(&mut stat, STATFLAG_NONAME)?;
    stream.Seek(0, STREAM_SEEK_SET, None)?;
    let mut data = vec![0u8; stat.cbSize as usize];
    let mut read = 0;
    stream.Read(data.as_mut_ptr() as *mut c_void, data.len() as u32, Some(&mut read)).ok()?;
    data.truncate(read as usize);
    Ok(data)
}

/// A PNG as BGRA with straight alpha.
pub fn decode_png(png: &[u8]) -> Result<Pixels> {
    let wic = wic()?;
    // SAFETY: the stream reads from `png` and is gone when this function ends.
    unsafe {
        let stream = wic.CreateStream()?;
        stream.InitializeFromMemory(png)?;
        let decoder = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        pixels(&convert(&wic, &decoder.GetFrame(0)?.cast()?, &GUID_WICPixelFormat32bppBGRA)?)
    }
}

unsafe fn convert(wic: &IWICImagingFactory, from: &IWICBitmapSource, format: &GUID) -> Result<IWICBitmapSource> {
    if from.GetPixelFormat()? == *format {
        return Ok(from.clone());
    }
    let c = wic.CreateFormatConverter()?;
    c.Initialize(from, format, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
    c.cast()
}

unsafe fn scale(wic: &IWICImagingFactory, from: &IWICBitmapSource, (w, h): (u32, u32)) -> Result<IWICBitmapSource> {
    if size(from)? == (w, h) {
        return Ok(from.clone());
    }
    let s = wic.CreateBitmapScaler()?;
    s.Initialize(from, w, h, WICBitmapInterpolationModeFant)?;
    s.cast()
}

unsafe fn size(of: &IWICBitmapSource) -> Result<(u32, u32)> {
    let (mut w, mut h) = (0, 0);
    of.GetSize(&mut w, &mut h)?;
    Ok((w, h))
}

/// Four bytes per pixel, whichever they are.
unsafe fn pixels(from: &IWICBitmapSource) -> Result<Pixels> {
    let (w, h) = size(from)?;
    let bytes = (w as u64 * h as u64 * 4).try_into().ok().filter(|n: &u32| *n > 0).ok_or_else(|| fail("too big"))?;
    // A small file can claim to be a huge picture; running out of memory must be an error, not the end.
    let mut bgra = Vec::new();
    bgra.try_reserve_exact(bytes as usize).map_err(|_| fail("too big"))?;
    bgra.resize(bytes as usize, 0);
    from.CopyPixels(std::ptr::null(), w * 4, &mut bgra)?;
    Ok(Pixels { w, h, bgra })
}

/// Decode a picture, no larger than `w`×`h`, keeping its proportions. For worker threads.
pub fn thumbnail(file: &Path, w: u32, h: u32) -> Result<Pixels> {
    let wic = wic()?;
    let path = wide(file);
    // SAFETY: the path ends with NUL; everything else are COM objects kept alive by their owners.
    unsafe {
        let decoder = wic.CreateDecoderFromFilename(PCWSTR(path.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let turn = orientation(&frame);
        let sideways = turn.0 & 1 == 1;
        let frame: IWICBitmapSource = frame.cast()?;
        let full = size(&frame)?;
        let to = if sideways { fit(full, (h, w)) } else { fit(full, (w, h)) };
        // JPEGs decode straight to a smaller size when the scaler sits on the decoder itself. Everything else is
        // converted first, because colour tables and straight alpha do not scale well.
        let small = if decoder.GetContainerFormat()? == GUID_ContainerFormatJpeg {
            convert(&wic, &scale(&wic, &frame, to)?, &GUID_WICPixelFormat32bppPBGRA)?
        } else {
            scale(&wic, &convert(&wic, &frame, &GUID_WICPixelFormat32bppPBGRA)?, to)?
        };
        if turn == WICBitmapTransformRotate0 {
            return pixels(&small);
        }
        // Turning reads column by column; without this copy the file would be decoded again for each.
        let small = wic.CreateBitmapFromSource(&small, WICBitmapCacheOnLoad)?;
        let turned = wic.CreateBitmapFlipRotator()?;
        turned.Initialize(&small, turn)?;
        pixels(&turned.cast()?)
    }
}

/// How to turn a photo so that it stands upright.
unsafe fn orientation(frame: &IWICBitmapFrameDecode) -> WICBitmapTransformOptions {
    let read = || -> Result<u16> {
        let mut v = PROPVARIANT::default();
        frame.GetMetadataQueryReader()?.GetMetadataByName(w!("System.Photo.Orientation"), &mut v)?;
        u16::try_from(&v)
    };
    let (turn, flip) = match read().unwrap_or(1) {
        2 => (WICBitmapTransformRotate0, true),
        3 => (WICBitmapTransformRotate180, false),
        4 => (WICBitmapTransformRotate180, true),
        5 => (WICBitmapTransformRotate270, true),
        6 => (WICBitmapTransformRotate90, false),
        7 => (WICBitmapTransformRotate90, true),
        8 => (WICBitmapTransformRotate270, false),
        _ => (WICBitmapTransformRotate0, false),
    };
    WICBitmapTransformOptions(turn.0 | if flip { WICBitmapTransformFlipHorizontal.0 } else { 0 })
}

/// The largest size with the same proportions that fits. Never enlarges.
fn fit((w, h): (u32, u32), (max_w, max_h): (u32, u32)) -> (u32, u32) {
    let f = (max_w as f64 / w as f64).min(max_h as f64 / h as f64).min(1.0);
    (((w as f64 * f).round() as u32).max(1), ((h as f64 * f).round() as u32).max(1))
}

/// The icon Explorer shows for a file. For worker threads.
pub fn file_icon(file: &Path, size: u32) -> Result<Pixels> {
    com();
    if on_network(file) {
        // Asking for the file itself could take half a minute when the server is away.
        return icon_by_name(file, size);
    }
    let path = wide(file);
    // SAFETY: the path ends with NUL; the bitmap is owned by `Bitmap` right away.
    unsafe {
        match SHCreateItemFromParsingName::<_, _, IShellItemImageFactory>(PCWSTR(path.as_ptr()), None) {
            Ok(item) => {
                let mut p = bitmap_pixels(&Bitmap(item.GetImage(SIZE { cx: size as i32, cy: size as i32 }, SIIGBF_ICONONLY)?))?;
                // Unlike previews, icons come with straight alpha.
                for c in p.bgra.chunks_exact_mut(4) {
                    let a = c[3] as u16;
                    c[..3].iter_mut().for_each(|v| *v = ((*v as u16 * a + 127) / 255) as u8);
                }
                Ok(p)
            }
            Err(_) => icon_by_name(file, size),
        }
    }
}

fn on_network(file: &Path) -> bool {
    match file.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::UNC(..) | Prefix::VerbatimUNC(..) => true,
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                let root = [d as u16, b':' as u16, b'\\' as u16, 0];
                // SAFETY: the string ends with NUL. This asks the drive table, not the server.
                unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_REMOTE }
            }
            _ => false,
        },
        _ => false,
    }
}

/// The icon files with this ending have, without touching the file.
fn icon_by_name(file: &Path, want: u32) -> Result<Pixels> {
    let path = wide(file);
    let mut info = SHFILEINFOW::default();
    // SAFETY: the path ends with NUL; `info` has the size that is given.
    unsafe {
        let flags = SHGFI_USEFILEATTRIBUTES | SHGFI_SYSICONINDEX;
        if SHGetFileInfoW(PCWSTR(path.as_ptr()), FILE_ATTRIBUTE_NORMAL, Some(&mut info), size_of::<SHFILEINFOW>() as u32, flags) == 0 {
            return Err(fail("no icon"));
        }
        let list: IImageList = SHGetImageList(if want <= 48 { SHIL_EXTRALARGE } else { SHIL_JUMBO } as i32)?;
        let icon = Icon(list.GetIcon(info.iIcon, ILD_TRANSPARENT.0)?);
        let wic = wic()?;
        let bitmap = wic.CreateBitmapFromHICON(icon.0)?.cast()?;
        let to = fit(size(&bitmap)?, (want, want));
        pixels(&scale(&wic, &convert(&wic, &bitmap, &GUID_WICPixelFormat32bppPBGRA)?, to)?)
    }
}

/// An icon that is ours to destroy.
pub struct Icon(pub HICON);
impl Drop for Icon {
    fn drop(&mut self) {
        // SAFETY: whoever fills `Icon` hands over an icon nobody else destroys.
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

/// A bitmap that is ours to delete.
pub struct Bitmap(pub HBITMAP);
impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: as above.
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}

fn header(w: i32, h: i32) -> BITMAPINFO {
    let head = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: -h,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    BITMAPINFO { bmiHeader: head, ..Default::default() }
}

fn bitmap_pixels(b: &Bitmap) -> Result<Pixels> {
    let mut about = BITMAP::default();
    // SAFETY: `about` and `bgra` have the sizes that are given; the screen DC is given back.
    unsafe {
        if GetObjectW(b.0.into(), size_of::<BITMAP>() as i32, Some(&mut about as *mut BITMAP as *mut c_void)) == 0
            || about.bmWidth <= 0
            || about.bmHeight <= 0
        {
            return Err(fail("no bitmap"));
        }
        let (w, h) = (about.bmWidth, about.bmHeight);
        let mut bgra = vec![0u8; w as usize * h as usize * 4];
        let dc = GetDC(None);
        let lines = GetDIBits(dc, b.0, 0, h as u32, Some(bgra.as_mut_ptr() as *mut c_void), &mut header(w, h), DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        if lines != h {
            return Err(fail("bitmap not readable"));
        }
        Ok(Pixels { w: w as u32, h: h as u32, bgra })
    }
}

/// An icon from BGRA with straight alpha, which is what icons want.
pub fn make_icon(p: &Pixels) -> Result<Icon> {
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, ICONINFO};
    let mut bits = std::ptr::null_mut();
    // SAFETY: the section has room for w × h pixels, as many as are copied; the mask of one bit per pixel has rows of
    // whole words. Windows copies both bitmaps into the icon.
    unsafe {
        let color = Bitmap(CreateDIBSection(None, &header(p.w as i32, p.h as i32), DIB_RGB_COLORS, &mut bits, None, 0)?);
        std::ptr::copy_nonoverlapping(p.bgra.as_ptr(), bits as *mut u8, p.bgra.len().min(p.w as usize * p.h as usize * 4));
        let mask = vec![0u8; (p.w as usize).div_ceil(16) * 2 * p.h as usize];
        let mask = Bitmap(CreateBitmap(p.w as i32, p.h as i32, 1, 1, Some(mask.as_ptr() as *const c_void)));
        CreateIconIndirect(&ICONINFO { fIcon: true.into(), hbmMask: mask.0, hbmColor: color.0, ..Default::default() }).map(Icon)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::dib::{png_size, tests::dib};
    use std::path::PathBuf;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS, GR_USEROBJECTS};

    pub struct Temp(pub PathBuf);
    impl Temp {
        pub fn new(name: &str, data: &[u8]) -> Temp {
            let path = std::env::temp_dir().join(format!("klippy-test-{}-{name}", std::process::id()));
            std::fs::write(&path, data).unwrap();
            Temp(path)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// `w`×`h` with every pixel different.
    fn picture(w: i32, h: i32) -> Vec<u8> {
        let rest: Vec<u8> = (0..w * h).flat_map(|i| [i as u8, (i >> 8) as u8, (i * 7) as u8, 255 - (i % 200) as u8]).collect();
        dib(124, w, -h, 32, 3, &[0xFF_0000, 0xFF00, 0xFF, 0xFF00_0000], &rest)
    }

    #[test]
    fn png_there_and_back() {
        // More rows than one strip.
        let data = picture(37, 150);
        let png = encode_png(&Dib::parse(&data).unwrap()).unwrap();
        assert_eq!(png_size(&png), Some((png.len(), 37, 150)));
        let p = decode_png(&png).unwrap();
        assert_eq!((p.w, p.h), (37, 150));
        assert!(p.bgra == data[124..], "alpha and colours survive");
        assert!(decode_png(&png[..60]).is_err());
        assert!(decode_png(b"nonsense").is_err());
    }

    #[test]
    fn opaque_pictures_have_no_alpha_channel() {
        let png = encode_png(&Dib::parse(&dib(40, 2, 1, 32, 0, &[], &[1, 2, 3, 0, 4, 5, 6, 0])).unwrap()).unwrap();
        assert_eq!(png[25], 2, "colour type RGB");
        assert_eq!(decode_png(&png).unwrap().bgra, [1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn thumbnails_fit() {
        assert_eq!(fit((4000, 3000), (80, 80)), (80, 60));
        assert_eq!(fit((3000, 4000), (80, 80)), (60, 80));
        assert_eq!(fit((20, 10), (80, 80)), (20, 10));
        assert_eq!(fit((10_000, 1), (80, 80)), (80, 1));

        let png = encode_png(&Dib::parse(&picture(200, 100)).unwrap()).unwrap();
        let file = Temp::new("t.png", &png);
        let p = thumbnail(&file.0, 80, 80).unwrap();
        assert_eq!((p.w, p.h, p.bgra.len()), (80, 40, 80 * 40 * 4));
        assert!(p.bgra.chunks(4).all(|c| c[0] <= c[3] && c[1] <= c[3] && c[2] <= c[3]), "premultiplied");
        assert!(thumbnail(Path::new(r"C:\no\such.png"), 80, 80).is_err());
        assert!(thumbnail(&Temp::new("bad.png", b"nonsense").0, 80, 80).is_err());
    }

    #[test]
    fn photos_stand_upright() {
        // A B     The eight ways a camera can store this picture.
        // C D
        let (a, b, c, d) = (10u8, 20u8, 30u8, 40u8);
        let stored = [[a, b, c, d], [b, a, d, c], [d, c, b, a], [c, d, a, b], [a, c, b, d], [b, d, a, c], [d, b, c, a], [c, a, d, b]];
        for (n, grey) in stored.iter().enumerate() {
            let orientation = n as u16 + 1;
            let meta = |f: &IWICBitmapFrameEncode| unsafe {
                f.GetMetadataQueryWriter()?.SetMetadataByName(w!("/ifd/{ushort=274}"), &PROPVARIANT::from(orientation))
            };
            let tiff = encode(&GUID_ContainerFormatTiff, (2, 2), GUID_WICPixelFormat24bppBGR, 6, meta, |y, row| {
                row.chunks_exact_mut(3).zip(&grey[y as usize * 2..]).for_each(|(o, g)| o.fill(*g));
            })
            .unwrap();
            let p = thumbnail(&Temp::new(&format!("{n}.tif"), &tiff).0, 9, 9).unwrap();
            assert_eq!(p.bgra.chunks(4).map(|p| p[0]).collect::<Vec<_>>(), [a, b, c, d], "orientation {orientation}");
        }
    }

    #[test]
    fn a_turned_photo_fits_too() {
        let meta = |f: &IWICBitmapFrameEncode| unsafe {
            f.GetMetadataQueryWriter()?.SetMetadataByName(w!("/app1/ifd/{ushort=274}"), &PROPVARIANT::from(6u16))
        };
        let jpeg = encode(&GUID_ContainerFormatJpeg, (400, 200), GUID_WICPixelFormat24bppBGR, 1200, meta, |_, row| row.fill(90)).unwrap();
        let p = thumbnail(&Temp::new("turned.jpg", &jpeg).0, 80, 50).unwrap();
        assert_eq!((p.w, p.h), (25, 50));
    }

    #[test]
    fn icons_and_no_leaks() {
        let exe = std::env::current_exe().unwrap();
        let text = Temp::new("a.txt", b"x");
        let files =
            [exe.as_path(), &text.0, Path::new(r"C:\Windows"), Path::new(r"C:\no\such.pdf"), Path::new(r"\\no-such-server\share\a.docx")];
        let count =
            || unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) + GetGuiResources(GetCurrentProcess(), GR_USEROBJECTS) };
        let mut before = 0;
        for round in 0..30 {
            for f in files {
                for size in [32, 40, 80] {
                    let p = file_icon(f, size).unwrap_or_else(|e| panic!("{f:?}: {e}"));
                    assert!(p.w <= size && p.h <= size && p.w >= 32, "{f:?} {}×{} for {size}", p.w, p.h);
                    assert!(p.bgra.chunks(4).any(|c| c[3] == 255) && p.bgra.chunks(4).any(|c| c[3] == 0), "{f:?}: a shape");
                    assert!(p.bgra.chunks(4).all(|c| c[0] <= c[3] && c[1] <= c[3] && c[2] <= c[3]), "{f:?}: premultiplied");
                }
            }
            if round == 9 {
                before = count();
            }
        }
        // Other tests run at the same time and own a few themselves.
        assert!(count() < before + 100, "{before} -> {}", count());
    }

    #[test]
    fn icon_from_pixels() {
        let p = Pixels { w: 20, h: 20, bgra: [255, 255, 255, 128].repeat(400) };
        let icon = make_icon(&p).unwrap();
        let wic = wic().unwrap();
        let back = unsafe { pixels(&wic.CreateBitmapFromHICON(icon.0).unwrap().cast().unwrap()).unwrap() };
        assert_eq!((back.w, back.h), (20, 20));
        assert!(back.bgra == p.bgra);
    }

    #[test]
    fn network_paths() {
        assert!(on_network(Path::new(r"\\server\share\x")) && on_network(Path::new(r"\\?\UNC\server\share\x")));
        assert!(!on_network(Path::new(r"C:\x")) && !on_network(Path::new("x")));
    }
}
