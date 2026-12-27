//! Types shared by all crates. This file is the contract: change it only together with its users.
use std::path::PathBuf;
use std::sync::Arc;

pub type ItemId = i64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind { Text, Link, Color, Code, Image, Files }

/// The complete thing, as it was copied and as it goes back.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    /// `html` is the raw "HTML Format" payload, `rtf` the raw "Rich Text Format" one.
    Text { text: String, html: Option<Vec<u8>>, rtf: Option<Vec<u8>> },
    /// Always PNG, whatever the source offered.
    Image { png: Vec<u8>, w: u32, h: u32 },
    Files(Vec<PathBuf>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Capture {
    /// Unix time in milliseconds.
    pub at: i64,
    /// Lower-case file name of the program copied from, e.g. `code.exe`.
    pub source: Option<String>,
    pub content: Content,
}

/// What the list needs, small enough to keep all of them in memory. The rest stays on disk.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: ItemId,
    pub kind: Kind,
    pub at: i64,
    pub pinned: bool,
    pub source: Option<Arc<str>>,
    /// Beginning of the text with its line breaks (at most 2,000 characters), or the file names one per line. Empty for images.
    pub preview: Arc<str>,
    /// Characters of a text, number of files; 0 for images.
    pub count: u32,
    /// Pixels of an image, else (0, 0).
    pub size: (u32, u32),
    /// The PNG of an image, or the first file of a list.
    pub path: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum Filter { #[default] All, Text, Links, Images, Files }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits { pub items: usize, pub days: u32 }
impl Default for Limits { fn default() -> Self { Self { items: 1000, days: 30 } } }
