//! Everything that can be decided without Windows: history, search, storage, settings, and what emoji are called.
mod classify;
pub mod glyphs;
pub mod history;
pub mod model;
mod search;
pub mod settings;
mod store;
pub mod text;
pub use classify::parse_color;
pub use history::History;
pub use model::*;
pub use search::{matches, SEARCH_CHARS};
pub use settings::Settings;

#[cfg(test)]
mod testing {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A folder of its own for each test, gone afterwards.
    pub struct TempDir(pub PathBuf);

    impl TempDir {
        pub fn new() -> TempDir {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let name = format!("klippy-core-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
            let dir = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
