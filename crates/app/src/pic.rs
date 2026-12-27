//! PNG in memory.
use klippy_platform::Pixels;
use std::slice::from_raw_parts;
use windows::core::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::*;
use windows::Win32::System::Com::*;

fn factory() -> Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

/// Premultiplied BGRA, no larger than `w`×`h`, keeping its proportions.
pub fn decode(png: &[u8], w: u32, h: u32) -> Result<Pixels> {
    unsafe {
        let f = factory()?;
        let stream = f.CreateStream()?;
        stream.InitializeFromMemory(png)?;
        let frame = f.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?.GetFrame(0)?;
        let (mut fw, mut fh) = (0, 0);
        frame.GetSize(&mut fw, &mut fh)?;
        let k = (w as f64 / fw as f64).min(h as f64 / fh as f64).min(1.0);
        let (w, h) = (((fw as f64 * k).round() as u32).max(1), ((fh as f64 * k).round() as u32).max(1));
        let convert = f.CreateFormatConverter()?;
        convert.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let small = f.CreateBitmapScaler()?;
        small.Initialize(&convert, w, h, WICBitmapInterpolationModeFant)?;
        let mut bgra = vec![0; w as usize * h as usize * 4];
        small.CopyPixels(std::ptr::null(), w * 4, &mut bgra)?;
        Ok(Pixels { w, h, bgra })
    }
}

/// `bgra` has straight alpha, or none at all.
pub fn encode(bgra: &[u8], w: u32, h: u32) -> Result<Vec<u8>> {
    unsafe {
        let f = factory()?;
        let out = CreateStreamOnHGlobal(Default::default(), true)?;
        let enc = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        enc.Initialize(&out, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        enc.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or_else(Error::empty)?;
        frame.Initialize(None)?;
        frame.SetSize(w, h)?;
        let mut format = GUID_WICPixelFormat32bppBGRA;
        frame.SetPixelFormat(&mut format)?;
        frame.WritePixels(h, w * 4, bgra)?;
        frame.Commit()?;
        enc.Commit()?;
        let len = {
            let mut s = STATSTG::default();
            out.Stat(&mut s, STATFLAG_NONAME)?;
            s.cbSize as usize
        };
        let mem = GetHGlobalFromStream(&out)?;
        let p = windows::Win32::System::Memory::GlobalLock(mem) as *const u8;
        let png = from_raw_parts(p, len).to_vec();
        let _ = windows::Win32::System::Memory::GlobalUnlock(mem);
        Ok(png)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn there_and_back() {
        let _com = crate::win::Com::new();
        let px: Vec<u8> = (0..40 * 20).flat_map(|i| [(i % 40 * 6) as u8, 90, 200, 255]).collect();
        let png = encode(&px, 40, 20).unwrap();
        let back = decode(&png, 1000, 1000).unwrap();
        assert_eq!((back.w, back.h, back.bgra == px), (40, 20, true));
        let small = decode(&png, 10, 10).unwrap();
        assert_eq!((small.w, small.h), (10, 5));
    }
}
