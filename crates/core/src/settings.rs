//! `settings.toml`. A wrong value falls back alone; an unreadable file is kept as `settings.broken.toml`.
use crate::model::Limits;
use std::fs;
use std::io::{self, Write};
use std::ops::RangeInclusive;
use std::path::Path;
use toml::{Table, Value};

const FILE: &str = "settings.toml";
const BROKEN: &str = "settings.broken.toml";

const ITEMS: RangeInclusive<i64> = 1..=10_000;
const DAYS: RangeInclusive<i64> = 1..=3_650;
const MAX_MB: RangeInclusive<i64> = 1..=512;
const SKIN: RangeInclusive<i64> = 0..=5;
const THEMES: [(&str, Theme); 3] = [("system", Theme::System), ("light", Theme::Light), ("dark", Theme::Dark)];
const GLASSES: [(&str, Glass); 2] = [("live", Glass::Live), ("solid", Glass::Solid)];
const POSITIONS: [(&str, Position); 6] = [
    ("top-left", Position::TopLeft),
    ("middle", Position::Middle),
    ("top-right", Position::TopRight),
    ("bottom-left", Position::BottomLeft),
    ("cursor", Position::Cursor),
    ("bottom-right", Position::BottomRight),
];
const LANGUAGES: [(&str, Language); 3] = [("system", Language::System), ("de", Language::German), ("en", Language::English)];
const MOTIONS: [(&str, Motion); 3] = [("lively", Motion::Lively), ("calm", Motion::Calm), ("off", Motion::Off)];

/// Where the window opens, in the order the settings show them: the upper row, then the lower one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Position {
    TopLeft,
    Middle,
    TopRight,
    BottomLeft,
    /// At the mouse pointer.
    #[default]
    Cursor,
    BottomRight,
}
impl Position {
    pub const ALL: [Position; 6] = [Self::TopLeft, Self::Middle, Self::TopRight, Self::BottomLeft, Self::Cursor, Self::BottomRight];
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Language {
    /// German if Windows is, else English.
    #[default]
    System,
    German,
    English,
}
impl Language {
    pub fn german(self, system: bool) -> bool {
        match self {
            Self::System => system,
            Self::German => true,
            Self::English => false,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Glass {
    #[default]
    Live,
    Solid,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Motion {
    #[default]
    Lively,
    Calm,
    Off,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub limits: Limits,
    pub position: Position,
    pub language: Language,
    pub theme: Theme,
    pub glass: Glass,
    pub motion: Motion,
    /// For emoji of people: 0 is yellow, then from light to dark.
    pub skin: u8,
    /// Take Win+V over. Off: Ctrl+Shift+V opens Klippy and Windows keeps its own.
    pub win_v: bool,
    pub paused: bool,
    /// Lower-case file names of programs that are never recorded.
    pub excluded: Vec<String>,
    /// Larger things are not kept.
    pub max_mb: u32,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            position: Position::Cursor,
            language: Language::System,
            theme: Theme::System,
            glass: Glass::Live,
            motion: Motion::Lively,
            skin: 0,
            win_v: true,
            paused: false,
            excluded: Vec::new(),
            max_mb: 32,
        }
    }
}
impl Settings {
    /// Defaults for whatever is missing or wrong. Never fails.
    pub fn load(dir: &Path) -> Settings {
        let Ok(bytes) = fs::read(dir.join(FILE)) else { return Settings::default() };
        let table = std::str::from_utf8(&bytes).ok().and_then(|s| s.trim_start_matches('\u{feff}').parse::<Table>().ok());
        let Some(table) = table else {
            let _ = fs::rename(dir.join(FILE), dir.join(BROKEN));
            return Settings::default();
        };
        let d = Settings::default();
        let flag = |key: &str, default| table.get(key).and_then(Value::as_bool).unwrap_or(default);
        Settings {
            limits: Limits {
                items: number(&table, "items", ITEMS).map_or(d.limits.items, |n| n as usize),
                days: number(&table, "days", DAYS).map_or(d.limits.days, |n| n as u32),
            },
            position: choice(&table, "position", &POSITIONS),
            language: choice(&table, "language", &LANGUAGES),
            theme: choice(&table, "theme", &THEMES),
            glass: choice(&table, "glass", &GLASSES),
            motion: choice(&table, "motion", &MOTIONS),
            skin: number(&table, "skin", SKIN).map_or(d.skin, |n| n as u8),
            win_v: flag("win_v", d.win_v),
            paused: flag("paused", d.paused),
            excluded: programs(table.get("excluded").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str)),
            max_mb: number(&table, "max_mb", MAX_MB).map_or(d.max_mb, |n| n as u32),
        }
    }

    /// Writes a new file and swaps it in.
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let tmp = dir.join("settings.toml.tmp");
        let mut file = fs::File::create(&tmp)?;
        file.write_all(self.to_toml().as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(tmp, dir.join(FILE))
    }

    fn to_toml(&self) -> String {
        let excluded = Value::from(programs(self.excluded.iter().map(String::as_str)));
        format!(
            r#"# Klippy settings. A value that is missing or wrong falls back to its default.

# How many entries are kept, {} to {}. Pinned ones always stay and do not count.
items = {}
# Entries older than this many days are dropped, {} to {}.
days = {}
# Larger things are not kept, in megabytes, {} to {}.
max_mb = {}

# Where the window opens: "cursor" (mouse pointer), "middle", "top-left", "top-right", "bottom-left", "bottom-right"
position = "{}"
# "system" (as Windows), "de" or "en"
language = "{}"
# "system", "light" or "dark"
theme = "{}"
# "live": glass that shows what is behind it. "solid": opaque, easier to read and on the battery.
glass = "{}"
# "lively", "calm" or "off"
motion = "{}"
# Skin of emoji: 0 is yellow, 1 to 5 go from light to dark.
skin = {}

# true: Win+V opens Klippy. false: Ctrl+Shift+V does, and Windows keeps Win+V.
win_v = {}
# true: nothing is recorded.
paused = {}
# Programs that are never recorded, e.g. ["keepass.exe", "bitwarden.exe"]
excluded = {}
"#,
            ITEMS.start(),
            ITEMS.end(),
            self.limits.items,
            DAYS.start(),
            DAYS.end(),
            self.limits.days,
            MAX_MB.start(),
            MAX_MB.end(),
            self.max_mb,
            name(self.position, &POSITIONS),
            name(self.language, &LANGUAGES),
            name(self.theme, &THEMES),
            name(self.glass, &GLASSES),
            name(self.motion, &MOTIONS),
            self.skin,
            self.win_v,
            self.paused,
            excluded,
        )
    }
}

fn number(table: &Table, key: &str, range: RangeInclusive<i64>) -> Option<i64> {
    table.get(key)?.as_integer().filter(|n| range.contains(n))
}

fn choice<T: Copy + Default>(table: &Table, key: &str, names: &[(&str, T)]) -> T {
    let value = table.get(key).and_then(Value::as_str).unwrap_or_default();
    names.iter().find(|(name, _)| name.eq_ignore_ascii_case(value)).map_or_else(T::default, |(_, v)| *v)
}

fn name<T: PartialEq>(value: T, names: &[(&'static str, T)]) -> &'static str {
    names.iter().find(|(_, v)| *v == value).map_or("", |(name, _)| name)
}

/// Lower case, without empty and double ones.
fn programs<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut list: Vec<String> = Vec::new();
    for name in names.map(|n| n.trim().to_lowercase()) {
        if !name.is_empty() && !list.contains(&name) {
            list.push(name);
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    #[test]
    fn missing_file_is_default() {
        assert_eq!(Settings::load(&TempDir::new().0.join("nowhere")), Settings::default());
    }

    #[test]
    fn round_trip_with_comments() {
        let dir = TempDir::new();
        let s = Settings {
            limits: Limits { items: 250, days: 7 },
            position: Position::TopRight,
            language: Language::English,
            theme: Theme::Dark,
            glass: Glass::Solid,
            motion: Motion::Calm,
            skin: 4,
            win_v: false,
            paused: true,
            excluded: vec!["keepass.exe".into(), "o\"dd\\ münze.exe".into()],
            max_mb: 8,
        };
        s.save(&dir.0).unwrap();
        s.save(&dir.0).unwrap();
        assert_eq!(Settings::load(&dir.0), s);
        Settings::default().save(&dir.0).unwrap();
        assert_eq!(Settings::load(&dir.0), Settings::default());
        let names: Vec<_> = fs::read_dir(&dir.0).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, [FILE], "no temporary file left");
    }

    #[test]
    fn a_wrong_value_falls_back_alone() {
        let dir = TempDir::new();
        let text =
            "\u{feff}items = 0\ndays = \"ten\"\ntheme = \"DARK\"\nglass = \"wood\"\nmotion = 3\nskin = 6\nwin_v = 1\npaused = true\n\
                    excluded = [\" KeePass.EXE \", 5, \"\", \"keepass.exe\"]\nmax_mb = 100000\nunknown = 1\n";
        fs::write(dir.0.join(FILE), text).unwrap();
        let expected = Settings { theme: Theme::Dark, paused: true, excluded: vec!["keepass.exe".into()], ..Settings::default() };
        assert_eq!(Settings::load(&dir.0), expected);
        assert!(dir.0.join(FILE).exists());
    }

    #[test]
    fn an_unreadable_file_is_kept() {
        for bytes in [&b"items = = 5"[..], b"\xff\xfe\x00"] {
            let dir = TempDir::new();
            fs::write(dir.0.join(FILE), bytes).unwrap();
            assert_eq!(Settings::load(&dir.0), Settings::default());
            assert!(!dir.0.join(FILE).exists());
            assert_eq!(fs::read(dir.0.join(BROKEN)).unwrap(), bytes);
        }
    }
}
