//! How the user has set Windows up to look.
use crate::win::wide;
use crate::Look;
use std::ffi::c_void;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Graphics::Dwm::DwmGetColorizationColor;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
use windows_core::{w, BOOL, PCSTR, PCWSTR};

const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

pub fn look() -> Look {
    let accent = number(r"Software\Microsoft\Windows\DWM", "AccentColor").map(from_abgr).or_else(dwm_color).unwrap_or(0x0078D4);
    Look {
        dark: number(PERSONALIZE, "AppsUseLightTheme") == Some(0),
        transparency: number(PERSONALIZE, "EnableTransparency") != Some(0),
        animations: animations(),
        accent,
    }
}

/// The taskbar has a setting of its own, separate from that of the programs.
pub fn dark_taskbar() -> bool {
    number(PERSONALIZE, "SystemUsesLightTheme") == Some(0)
}

fn animations() -> bool {
    let mut on = BOOL(1);
    // SAFETY: this action writes one BOOL.
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut on as *mut BOOL as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    on.as_bool()
}

fn dwm_color() -> Option<u32> {
    let (mut argb, mut opaque) = (0, BOOL(0));
    // SAFETY: writes to two locals.
    unsafe { DwmGetColorizationColor(&mut argb, &mut opaque) }.ok()?;
    Some(argb & 0xFF_FFFF)
}

/// 0xAABBGGRR to 0xRRGGBB.
fn from_abgr(c: u32) -> u32 {
    c.swap_bytes() >> 8
}

fn number(key: &str, name: &str) -> Option<u32> {
    let (key, name) = (wide(key), wide(name));
    let (mut value, mut size) = (0u32, 4u32);
    // SAFETY: both strings end with NUL; `size` is that of `value`.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    (r == ERROR_SUCCESS).then_some(value)
}

/// Lets our menus follow the dark mode. Windows offers this only without a name, by number; Explorer and Notepad use
/// it as well. Where it is missing, menus stay light. Call again when the theme has changed.
pub fn dark_menus() {
    // SAFETY: loaded from System32 and never freed. Both numbers have meant these functions since Windows 10 1903
    // (135 took a BOOL before that, which our 1 also is).
    unsafe {
        let Ok(uxtheme) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else { return };
        let by_number = |n: usize| GetProcAddress(uxtheme, PCSTR(n as *const u8));
        if let (Some(set_mode), Some(flush)) = (by_number(135), by_number(136)) {
            const ALLOW_DARK: i32 = 1;
            std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "system" fn(i32) -> i32>(set_mode)(ALLOW_DARK);
            flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours() {
        assert_eq!(from_abgr(0xFF_D4_78_00), 0x00_78_D4);
    }

    #[test]
    fn reads_the_real_settings() {
        let l = look();
        assert!(l.accent <= 0xFF_FFFF);
        assert_eq!(l, look());
        assert_eq!(number(PERSONALIZE, "no such value"), None);
    }
}
