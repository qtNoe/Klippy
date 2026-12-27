//! Windows: keys, clipboard, pasting, tray, theme. Draws nothing. Signatures here are the contract with `app`.
use klippy_core::Capture;
use std::sync::Arc;
pub use windows_core::Result;

mod caret;
mod clip;
mod dib;
mod image;
mod keys;
mod look;
mod paste;
mod screen;
mod system;
mod tray;
mod win;

pub use clip::{write_clipboard, Watcher};
pub use image::{file_icon, thumbnail};
pub use keys::Keys;
pub use look::look;
pub use paste::{focus, Target};
pub use screen::{pointer, screen_at};
pub use system::{autostart, data_dir, german, open_link, reveal, set_autostart, single_instance, Instance};
pub use tray::Tray;

pub enum Event {
    /// The shortcut was pressed.
    Toggle,
    Copied(Capture),
    Tray(TrayCommand),
    /// Dark mode, accent, transparency or animations changed. Comes from the `Tray`.
    Theme,
    /// Somebody started the program a second time.
    Again,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    Open,
    Pause,
    Settings,
    Clear,
    Autostart,
    Quit,
}
/// Called on whatever thread notices the event; must return at once.
pub type Sink = Arc<dyn Fn(Event) + Send + Sync>;

/// Physical screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Debug, Default)]
pub struct WatchRules {
    pub paused: bool,
    /// File names of programs; upper or lower case and `.exe` do not matter.
    pub excluded: Vec<String>,
    /// Larger things are skipped, pictures by the size of their PNG. 0: no limit.
    pub max_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pasted {
    Yes,
    /// Runs as administrator; we may not type there.
    Elevated,
    /// The window did not come back, or keys were held for too long. Nothing was typed.
    Lost,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub work: Area,
    pub scale: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub dark: bool,
    pub transparency: bool,
    pub animations: bool,
    /// 0xRRGGBB
    pub accent: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrayState {
    pub paused: bool,
    pub autostart: bool,
    pub german: bool,
}

/// Premultiplied BGRA.
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}
