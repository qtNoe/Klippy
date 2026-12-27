//! Start with Windows, one instance, links, folders, language.
use crate::win::{com, fail, handler, unwide, wide, Handle, Place, Pump, APP, CLASS};
use crate::{Event, Result, Sink};
use std::ffi::c_void;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::PCWSTR;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where the Task Manager notes what the user has switched off there.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

pub fn autostart() -> bool {
    Startup { run: RUN, approved: APPROVED }.get()
}
pub fn set_autostart(on: bool) -> Result<()> {
    Startup { run: RUN, approved: APPROVED }.set(on)
}

struct Startup<'a> {
    run: &'a str,
    approved: &'a str,
}
impl Startup<'_> {
    const NAME: &'static str = "Klippy";

    /// True only if Windows would really start this very file.
    fn get(&self) -> bool {
        let Ok(command) = Self::command() else { return false };
        // An odd first byte means switched off.
        let off = read(self.approved, Self::NAME, RRF_RT_REG_BINARY).and_then(|b| b.first().copied()).is_some_and(|b| b & 1 == 1);
        let same = read(self.run, Self::NAME, RRF_RT_REG_SZ).is_some_and(|b| text(&b).eq_ignore_ascii_case(&command));
        same && !off
    }

    fn set(&self, on: bool) -> Result<()> {
        // Also when switching on: the Task Manager's "off" would win over our entry.
        delete(self.approved, Self::NAME)?;
        if on {
            write(self.run, Self::NAME, &Self::command()?)
        } else {
            delete(self.run, Self::NAME)
        }
    }

    /// Quoted, or `C:\Program Files\...` would start `C:\Program`.
    fn command() -> Result<String> {
        let exe = std::env::current_exe().map_err(|_| fail("own path unknown"))?;
        Ok(format!("\"{}\"", exe.display()))
    }
}

fn text(utf16: &[u8]) -> String {
    unwide(&utf16.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())
}

fn read(key: &str, name: &str, kind: REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
    let (key, name) = (wide(key), wide(name));
    let mut data = vec![0u8; 2048];
    let mut size = data.len() as u32;
    // SAFETY: the strings end with NUL; `size` is that of `data`.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            kind,
            None,
            Some(data.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    };
    data.truncate(size as usize);
    (r == ERROR_SUCCESS).then_some(data)
}

fn write(key: &str, name: &str, value: &str) -> Result<()> {
    let (key, name, value) = (wide(key), wide(name), wide(value));
    // SAFETY: the strings end with NUL; the size covers `value` with its NUL.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            REG_SZ.0,
            Some(value.as_ptr() as *const c_void),
            size_of_val(&value[..]) as u32,
        )
    }
    .ok()
}

fn delete(key: &str, name: &str) -> Result<()> {
    let (key, name) = (wide(key), wide(name));
    // SAFETY: the strings end with NUL.
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr())) } {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
        r => r.ok(),
    }
}

/// `None` when another instance runs; it gets `Event::Again`.
pub struct Instance {
    /// Without it we still are the only one, just not told about a second.
    _pump: Option<Pump>,
    _mutex: Handle,
}

/// Programs with their own `KLIPPY_HOME` do not get in each other's way: there is one instance per folder.
pub fn single_instance(sink: Sink) -> Option<Instance> {
    let mut h = DefaultHasher::new();
    data_dir().to_string_lossy().to_lowercase().hash(&mut h);
    instance(sink, &format!("Klippy-{:016x}", h.finish()))
}

fn instance(sink: Sink, name: &str) -> Option<Instance> {
    let mutex = wide(format!(r"Local\{name}"));
    // SAFETY: the name ends with NUL; the last error is read right after the call that sets it.
    let (mutex, exists) = unsafe { (CreateMutexW(None, false, PCWSTR(mutex.as_ptr())), GetLastError() == ERROR_ALREADY_EXISTS) };
    match mutex.map(Handle) {
        Ok(m) if !exists => {
            let pump = Pump::spawn("klippy-instance", name, Place::MessageOnly, move |_| {
                handler(move |msg, _, _| {
                    if msg == APP {
                        sink(Event::Again);
                    }
                    msg == APP
                })
            })
            .ok();
            Some(Instance { _pump: pump, _mutex: m })
        }
        // There is one, or one of an administrator that we may not even look at.
        _ => {
            wake(name);
            None
        }
    }
}

fn wake(name: &str) {
    let title = wide(name);
    // The first one may still be starting.
    for _ in 0..50 {
        // SAFETY: class and title end with NUL.
        if let Ok(first) = unsafe { FindWindowExW(Some(HWND_MESSAGE), None, CLASS, PCWSTR(title.as_ptr())) } {
            let mut pid = 0;
            // SAFETY: writes to a local; posting to a window that is gone only fails.
            unsafe {
                GetWindowThreadProcessId(first, Some(&mut pid));
                // The user has just started us, so we may come to the front, and pass that right on.
                let _ = AllowSetForegroundWindow(pid);
                let _ = PostMessageW(Some(first), APP, WPARAM(0), LPARAM(0));
            }
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Open a link in the user's browser or mail program. Refuses everything that is not a link.
pub fn open_link(url: &str) -> Result<()> {
    if !is_link(url) {
        return Err(fail("not a link"));
    }
    com();
    let url = wide(url);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: windows_core::w!("open"),
        lpFile: PCWSTR(url.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: the structure and its strings outlive the call.
    unsafe { ShellExecuteExW(&mut info) }
}

/// ShellExecute runs whatever it is given, so only what clearly is a web or mail address gets there.
fn is_link(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once(':') else { return false };
    let web = rest.strip_prefix("//").is_some_and(|r| r.starts_with(|c: char| c.is_alphanumeric() || c == '['));
    let known = match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" | "ftp" => web,
        "mailto" => !rest.is_empty() && !rest.starts_with(['/', '\\']),
        _ => false,
    };
    known && url.len() <= 8192 && !url.contains(|c: char| c.is_control() || c.is_whitespace() || matches!(c, '"' | '<' | '>' | '\\'))
}

/// Show a file in Explorer.
pub fn reveal(file: &Path) -> Result<()> {
    com();
    let path = wide(file);
    // SAFETY: the path ends with NUL; the list is checked and freed by its owner.
    unsafe {
        let list = IdList(ILCreateFromPathW(PCWSTR(path.as_ptr())));
        if list.0.is_null() {
            return Err(ERROR_FILE_NOT_FOUND.into());
        }
        SHOpenFolderAndSelectItems(list.0, None, 0)
    }
}

struct IdList(*mut ITEMIDLIST);
impl Drop for IdList {
    fn drop(&mut self) {
        // SAFETY: made by the shell for us; null is allowed.
        unsafe { ILFree(Some(self.0)) };
    }
}

/// `%LOCALAPPDATA%\Klippy`, or the folder in `KLIPPY_HOME`.
pub fn data_dir() -> PathBuf {
    match std::env::var_os("KLIPPY_HOME").filter(|v| !v.is_empty()) {
        Some(home) => home.into(),
        None => local_app_data().unwrap_or_else(std::env::temp_dir).join("Klippy"),
    }
}

fn local_app_data() -> Option<PathBuf> {
    // SAFETY: the string is ours after the call and is freed once, after copying it.
    unsafe {
        let s = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None).ok()?;
        let path = s.to_hstring().to_os_string();
        CoTaskMemFree(Some(s.0 as *const c_void));
        Some(path.into())
    }
}

/// Whether Windows talks German to the user.
pub fn german() -> bool {
    const GERMAN: u16 = 0x07;
    // SAFETY: takes nothing, returns a number.
    unsafe { GetUserDefaultUILanguage() & 0x3FF == GERMAN }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{mpsc, Arc};

    #[test]
    fn autostart_in_a_key_of_our_own() {
        let root = format!(r"Software\Klippy-Test-{}", std::process::id());
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let key = wide(&self.0);
                // SAFETY: the string ends with NUL and names the test's own key.
                let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr())) };
            }
        }
        let _cleanup = Cleanup(root.clone());
        let (run, approved) = (format!(r"{root}\Run"), format!(r"{root}\Approved"));
        let s = Startup { run: &run, approved: &approved };

        assert!(!s.get());
        s.set(false).unwrap();
        s.set(true).unwrap();
        assert!(s.get());
        let command = text(&read(&run, "Klippy", RRF_RT_REG_SZ).unwrap());
        assert_eq!(command, format!("\"{}\"", std::env::current_exe().unwrap().display()));

        // Switched off in the Task Manager, and on again here.
        let (key, name, off) = (wide(&approved), wide("Klippy"), [3u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        // SAFETY: NUL-terminated strings and the size of `off`.
        unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), REG_BINARY.0, Some(off.as_ptr() as _), 12)
        }
        .ok()
        .unwrap();
        assert!(!s.get());
        s.set(true).unwrap();
        assert!(s.get());

        // The program was moved.
        write(&run, "Klippy", r#""C:\old\klippy.exe""#).unwrap();
        assert!(!s.get());
        s.set(false).unwrap();
        assert_eq!(read(&run, "Klippy", RRF_RT_REG_SZ), None);
    }

    #[test]
    fn second_instance_wakes_the_first() {
        let name = format!("Klippy-Test-{}", std::process::id());
        let (tx, rx) = mpsc::channel();
        let sink: Sink = Arc::new(move |e| tx.send(matches!(e, Event::Again)).unwrap());
        let nobody: Sink = Arc::new(|_| panic!("only the first one is told"));
        let first = instance(sink.clone(), &name).expect("nobody else has this name");
        assert!(instance(nobody.clone(), &name).is_none());
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(true));
        drop(first);
        assert!(instance(nobody, &name).is_some(), "free again");
    }

    #[test]
    fn only_links_are_links() {
        for ok in [
            "https://a.de",
            "HTTP://a.de/x?y=1&z=%20#top",
            "ftp://a.de/f",
            "mailto:a@b.de?subject=Hi",
            "https://[::1]:80/",
            "https://müller.de/ä",
        ] {
            assert!(is_link(ok), "{ok}");
        }
        for bad in [
            "",
            ":",
            "a.de",
            "calc.exe",
            r"C:\Windows\System32\calc.exe",
            "file:///C:/Windows/System32/calc.exe",
            "https:calc.exe",
            "https:",
            "https://",
            r"https:\\a.de",
            "https:///x",
            "javascript:alert(1)",
            "ms-settings:display",
            "search-ms:query=x",
            "mailto:",
            r"mailto:\\srv\x",
            " https://a.de",
            "https://a.de/ x",
            "https://a.de/\"x",
            "https://a.de\n",
            "https://a.de\0calc",
            "vbscript:x",
            "shell:startup",
        ] {
            assert!(!is_link(bad), "{bad}");
            assert!(open_link(bad).is_err());
        }
        assert!(!is_link(&format!("https://a.de/{}", "x".repeat(9000))));
    }

    #[test]
    fn revealing_nothing_fails() {
        assert!(reveal(Path::new(r"C:\no\such\file.txt")).is_err());
    }

    #[test]
    fn folders() {
        assert!(local_app_data().unwrap().is_absolute());
    }
}
