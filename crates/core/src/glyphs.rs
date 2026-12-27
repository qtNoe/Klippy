//! Emoji, emoticons and symbols: what there is, what it is called and how to find it. The lists are part of
//! the program; reading one takes about a millisecond, so it is done when it is needed for the first time.
use crate::search::{fold, push_with_long_forms};
use std::borrow::Cow;
use std::path::Path;
use std::{fs, io};

const EMOJI: &str = include_str!("../data/emoji.txt");
const KAOMOJI: &str = include_str!("../data/kaomoji.txt");
const SYMBOLS: &str = include_str!("../data/symbols.txt");

/// Where the tone of the skin goes: behind this one, or instead of the variation selector.
const TONE: char = '^';
const TONE_OR_VS: char = '~';
const VS: char = '\u{fe0f}';
const LIGHTEST: u32 = 0x1f3fb;
/// 0 is the yellow without a tone, then from light to dark.
pub const TONES: u8 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Set {
    Emoji,
    Kaomoji,
    Symbols,
}
impl Set {
    pub const ALL: [Set; 3] = [Set::Emoji, Set::Kaomoji, Set::Symbols];
    /// How many are remembered as used lately: whole rows on screen.
    fn remembers(self) -> usize {
        match self {
            Set::Emoji => 24,
            Set::Kaomoji => 9,
            Set::Symbols => 16,
        }
    }
    fn key(self) -> &'static str {
        match self {
            Set::Emoji => "emoji",
            Set::Kaomoji => "kaomoji",
            Set::Symbols => "symbols",
        }
    }
}

pub struct Glyph {
    text: &'static str,
    de: &'static str,
    en: &'static str,
    /// What to show for something that cannot be seen, like a space.
    pub label: &'static str,
    /// Its part of `Table::hay`.
    hay: (u32, u32),
}
impl Glyph {
    pub fn name(&self, german: bool) -> &'static str {
        if german { self.de } else { self.en }
    }
}

pub struct Group {
    pub de: &'static str,
    pub en: &'static str,
    /// The same for a narrow tab; empty where the tab has a symbol.
    pub tab_de: &'static str,
    pub tab_en: &'static str,
    pub glyphs: std::ops::Range<u32>,
}

/// One of the three lists.
pub struct Table {
    pub set: Set,
    pub glyphs: Vec<Glyph>,
    pub groups: Vec<Group>,
    /// Everything to search in: per glyph both names and more words, folded, in lines.
    hay: String,
}

impl Table {
    pub fn new(set: Set) -> Table {
        let data = match set {
            Set::Emoji => EMOJI,
            Set::Kaomoji => KAOMOJI,
            Set::Symbols => SYMBOLS,
        };
        let mut t = Table { set, glyphs: vec![], groups: vec![], hay: String::with_capacity(data.len()) };
        let mut all = "";
        for line in data.lines().filter(|l| !l.starts_with("% ")) {
            let mut cells = line.split('\t');
            let mut next = || cells.next().unwrap_or_default();
            let n = t.glyphs.len() as u32;
            if let Some(line) = line.strip_prefix("# ") {
                let mut cells = line.split('\t');
                let mut next = || cells.next().unwrap_or_default();
                t.groups.push(Group { de: next(), en: next(), tab_de: next(), tab_en: next(), glyphs: n..n });
                all = next();
                continue;
            }
            let (text, de, en, words, label) = (next(), next(), next(), next(), next());
            let start = t.hay.len();
            for line in [de, en].into_iter().chain([words, all].into_iter().flat_map(|w| w.split('|')).filter(|w| !w.is_empty())) {
                push_with_long_forms(line, &mut t.hay);
                t.hay.push('\n');
            }
            t.glyphs.push(Glyph { text, de, en, label, hay: (start as u32, t.hay.len() as u32) });
            if let Some(g) = t.groups.last_mut() {
                g.glyphs.end = n + 1;
            }
        }
        t
    }

    pub fn has_tones(&self, i: u32) -> bool {
        self.set == Set::Emoji && self.glyphs[i as usize].text.contains([TONE, TONE_OR_VS])
    }
    /// The characters themselves. A tone is left out where there is no skin.
    pub fn text(&self, i: u32, tone: u8) -> Cow<'static, str> {
        let text = self.glyphs[i as usize].text;
        if !self.has_tones(i) {
            return Cow::Borrowed(text);
        }
        let skin = (1..TONES).contains(&tone).then(|| char::from_u32(LIGHTEST + tone as u32 - 1)).flatten();
        let put = |c: char| match c {
            TONE => skin,
            TONE_OR_VS => skin.or(Some(VS)),
            c => Some(c),
        };
        Cow::Owned(text.chars().filter_map(put).collect())
    }
    /// The other way round: what a text is, and in which tone.
    pub fn find(&self, text: &str) -> Option<(u32, u8)> {
        let tone = |c: char| (c as u32).checked_sub(LIGHTEST).filter(|t| *t < TONES as u32 - 1).map_or(0, |t| t as u8 + 1);
        let bare = |s: &'static str| s.chars().filter(|c| ![TONE, TONE_OR_VS, VS].contains(c));
        let exact = self.glyphs.iter().position(|g| g.text == text);
        let i = exact.or_else(|| (self.set == Set::Emoji).then(|| self.glyphs.iter().position(|g| bare(g.text).eq(text.chars().filter(|c| *c != VS && tone(*c) == 0)))).flatten())? as u32;
        Some((i, if self.has_tones(i) { text.chars().map(tone).max().unwrap_or(0) } else { 0 }))
    }

    /// The best first. All words must be there, in either language; `german` only decides whose names count for more.
    pub fn search(&self, query: &str, german: bool) -> Vec<u32> {
        if let Some((i, _)) = self.find(query.trim()) {
            return vec![i];
        }
        // Umlauts are folded like those in the lists; both ways to write them are in there.
        let words: Vec<String> = query
            .split_whitespace()
            .map(|w| {
                let mut s = String::new();
                fold(w, false, &mut s);
                s
            })
            .filter(|w| !w.is_empty())
            .collect();
        if words.is_empty() {
            return vec![];
        }
        let whole = words.join(" ");
        let mut found: Vec<(u32, u32)> = vec![];
        for (i, g) in self.glyphs.iter().enumerate() {
            let hay = &self.hay[g.hay.0 as usize..g.hay.1 as usize];
            if let Some(rank) = words.iter().try_fold(0, |sum, w| Some(sum + rank(hay, w, german)?)) {
                // Exactly what was asked for comes before what only begins like it.
                let exact = hay.lines().take(2).any(|l| l == whole);
                found.push((if exact { 0 } else { rank + 1 }, i as u32));
            }
        }
        found.sort();
        found.into_iter().map(|(_, i)| i).collect()
    }
}

/// How well a word sits in the lines of a glyph; smaller is better.
fn rank(hay: &str, word: &str, german: bool) -> Option<u32> {
    let mut best: Option<u32> = None;
    let mut line = 0;
    let mut from = 0;
    for (at, _) in hay.match_indices(word) {
        line += hay[from..at].bytes().filter(|b| *b == b'\n').count();
        from = at;
        let starts = !hay[..at].chars().next_back().is_some_and(char::is_alphanumeric);
        let ends = !hay[at + word.len()..].chars().next().is_some_and(char::is_alphanumeric);
        // German puts words together, so the middle counts too; but two letters are in the middle of everything.
        let fit = match (starts, ends) {
            (true, true) => 0,
            (true, false) => 2,
            (false, _) if word.chars().count() > 2 => 4,
            _ => continue,
        };
        let name = line == if german { 0 } else { 1 };
        let r = fit + !name as u32;
        best = Some(best.map_or(r, |b| b.min(r)));
    }
    best
}

/// What was used lately, the latest first. A small file of its own: losing it does no harm.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recent {
    lists: [Vec<String>; 3],
}

const FILE: &str = "recent.txt";

impl Recent {
    pub fn load(dir: &Path) -> Recent {
        let mut r = Recent::default();
        for line in fs::read_to_string(dir.join(FILE)).unwrap_or_default().lines() {
            let mut cells = line.split('\t');
            let key = cells.next();
            if let Some(set) = Set::ALL.into_iter().find(|s| Some(s.key()) == key) {
                r.lists[set as usize] = cells.filter(|t| !t.is_empty() && t.len() < 200).take(set.remembers()).map(String::from).collect();
            }
        }
        r
    }
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let lines = Set::ALL.map(|s| [s.key()].into_iter().chain(self.of(s).iter().map(String::as_str)).collect::<Vec<_>>().join("\t"));
        let tmp = dir.join("recent.txt.tmp");
        fs::write(&tmp, lines.join("\n") + "\n")?;
        fs::rename(tmp, dir.join(FILE))
    }
    pub fn of(&self, set: Set) -> &[String] {
        &self.lists[set as usize]
    }
    pub fn note(&mut self, set: Set, text: &str) {
        let list = &mut self.lists[set as usize];
        list.retain(|t| t != text);
        list.insert(0, text.to_string());
        list.truncate(set.remembers());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;
    use std::collections::HashSet;

    fn first(t: &Table, query: &str) -> String {
        t.search(query, true).first().map_or(String::new(), |i| t.text(*i, 0).into_owned())
    }

    #[test]
    fn the_lists_are_complete() {
        for set in Set::ALL {
            let t = Table::new(set);
            let mut seen = HashSet::new();
            let mut next = 0;
            for g in &t.groups {
                assert!(!g.de.is_empty() && !g.en.is_empty() && !g.glyphs.is_empty(), "{}", g.en);
                assert!((g.tab_de.is_empty() && g.tab_en.is_empty()) == (set == Set::Emoji), "{}", g.en);
                assert_eq!(g.glyphs.start, next);
                next = g.glyphs.end;
            }
            assert_eq!(next as usize, t.glyphs.len());
            for (i, g) in t.glyphs.iter().enumerate() {
                let text = t.text(i as u32, 0);
                assert!(!text.is_empty() && !g.de.is_empty() && !g.en.is_empty() && !text.contains(['\r', '\t']), "{text:?}");
                assert!(seen.insert(text.to_string()), "{text:?} is there twice");
                assert_eq!(t.find(&text), Some((i as u32, 0)), "{text:?}");
                assert_eq!(g.label.is_empty(), !text.chars().all(|c| c.is_whitespace() || "\u{ad}\u{200b}\u{2011}\u{2060}".contains(c)), "{text:?}");
            }
        }
        let n = |s| Table::new(s).glyphs.len();
        assert!(n(Set::Emoji) > 1600 && n(Set::Kaomoji) > 100 && n(Set::Symbols) > 350);
    }
    #[test]
    fn skin_tones() {
        let t = Table::new(Set::Emoji);
        let of = |text: &str, tone| t.text(t.find(text).unwrap().0, tone).into_owned();
        assert_eq!((of("👍", 0), of("👍", 3)), ("👍".into(), "👍\u{1f3fd}".into()));
        // The selector gives way to the tone.
        assert_eq!((of("✌️", 0), of("✌️", 5)), ("✌\u{fe0f}".into(), "✌\u{1f3ff}".into()));
        assert_eq!(of("👩‍🚀", 1), "👩\u{1f3fb}\u{200d}🚀");
        assert_eq!(of("🧑‍🤝‍🧑", 2), "🧑\u{1f3fc}\u{200d}🤝\u{200d}🧑\u{1f3fc}");
        assert_eq!(of("😀", 4), "😀");
        for tone in 0..TONES {
            for text in ["👍", "✌️", "👩‍🚀", "🧑‍🤝‍🧑"] {
                assert_eq!(t.find(&of(text, tone)).unwrap().1, tone);
            }
        }
        // It is found without the selector, too.
        assert_eq!(t.find("❤"), t.find("❤\u{fe0f}"));
        assert_eq!(t.find("🇩🇪"), None);
        // Neither the tilde nor the caret are anything special among the others.
        let k = Table::new(Set::Kaomoji);
        assert_eq!(k.text(k.find("^_^").unwrap().0, 3), "^_^");
    }
    #[test]
    fn finds_in_both_languages() {
        let t = Table::new(Set::Emoji);
        for (query, wanted) in [("katze", "🐈"), ("cat", "🐈"), ("rotes herz", "❤️"), ("herz rot", "❤️"), ("rocket", "🚀"), ("rakete", "🚀"), ("daumen hoch", "👍"), ("thumbs up", "👍"), ("bär", "🐻"), ("baer", "🐻"), ("BÄR", "🐻"), ("pizza", "🍕"), ("👍🏽", "👍")] {
            assert_eq!(first(&t, query), wanted, "{query}");
        }
        assert!(t.search("gesicht träne", true).len() > 1);
        assert!(t.search("qqq", true).is_empty() && t.search("  ", true).is_empty());
        // Whole words first, then beginnings, then the middle of words.
        let found = t.search("haus", true);
        let at = |e: &str| found.iter().position(|i| t.text(*i, 0) == e).unwrap();
        assert!(at("🏠") < at("🏥"));
        let s = Table::new(Set::Symbols);
        for (query, wanted) in [("gedankenstrich", "–"), ("em dash", "—"), ("nbsp", "\u{a0}"), ("geschütztes leerzeichen", "\u{a0}"), ("euro", "€"), ("ungleich", "≠"), ("pi", "π"), ("ae", "ä"), ("hoch 2", "²"), ("rechts pfeil", "→"), ("half", "½")] {
            assert_eq!(first(&s, query), wanted, "{query}");
        }
        let k = Table::new(Set::Kaomoji);
        for (query, wanted) in [("achselzucken", r"¯\_(ツ)_/¯"), ("shrug", r"¯\_(ツ)_/¯"), ("table flip", "(╯°□°)╯︵ ┻━┻"), ("bär", "ʕ•ᴥ•ʔ")] {
            assert_eq!(first(&k, query), wanted, "{query}");
        }
    }
    /// One character that runs from right to left stays where it is; two take everything between them along.
    #[test]
    fn nothing_turns_the_direction() {
        for set in Set::ALL {
            let t = Table::new(set);
            for i in 0..t.glyphs.len() as u32 {
                let text = t.text(i, 0);
                let turned = text.chars().filter(|c| matches!(*c as u32, 0x590..=0x8ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff | 0x200f | 0x202b | 0x202e)).count();
                assert!(turned < 2, "{text}");
            }
        }
    }
    #[test]
    fn the_latest_first_and_not_too_many() {
        let dir = TempDir::new();
        assert_eq!(Recent::load(&dir.0), Recent::default());
        let mut r = Recent::default();
        for n in 0..40 {
            r.note(Set::Emoji, &format!("e{n}"));
        }
        r.note(Set::Emoji, "e30");
        r.note(Set::Kaomoji, "(╯°□°)╯︵ ┻━┻");
        assert_eq!(r.of(Set::Emoji).len(), 24);
        assert_eq!(r.of(Set::Emoji)[..3], ["e30", "e39", "e38"]);
        r.save(&dir.0).unwrap();
        r.save(&dir.0).unwrap();
        assert_eq!(Recent::load(&dir.0), r);
        fs::write(dir.0.join(FILE), b"emoji\t\xff").unwrap();
        assert_eq!(Recent::load(&dir.0), Recent::default());
        fs::write(dir.0.join(FILE), "emoji\t😀\t\nnonsense\tx\nsymbols").unwrap();
        assert_eq!(Recent::load(&dir.0).of(Set::Emoji), ["😀"]);
    }
}
