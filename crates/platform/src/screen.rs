//! Monitors and the mouse pointer, in physical pixels.
use crate::win::PhysicalPixels;
use crate::{Area, Screen};
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

impl Area {
    pub(crate) fn from_rect(r: RECT) -> Area {
        Area { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top }
    }
}

/// The monitor at this point, or the nearest one.
pub fn screen_at(x: i32, y: i32) -> Screen {
    let _pixels = PhysicalPixels::new();
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let (mut dpi, mut same) = (96, 96);
    // SAFETY: all pointers are to locals of the right type; with NEAREST there always is a monitor.
    unsafe {
        let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let _ = GetMonitorInfoW(monitor, &mut info);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
    }
    Screen { work: Area::from_rect(info.rcWork), scale: dpi as f32 / 96.0 }
}

pub fn pointer() -> (i32, i32) {
    let _pixels = PhysicalPixels::new();
    let mut p = POINT::default();
    // SAFETY: writes to a local. Fails on the lock screen; then the point stays 0, 0.
    let _ = unsafe { GetCursorPos(&mut p) };
    (p.x, p.y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_far_away_point_still_has_a_screen() {
        for p in [(0, 0), (-90_000, 90_000), pointer()] {
            let s = screen_at(p.0, p.1);
            assert!(s.work.w > 300 && s.work.h > 200, "{s:?}");
            assert!((1.0..=5.0).contains(&s.scale), "{s:?}");
        }
    }
}
