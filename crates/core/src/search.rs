//! Search while typing: folded text per item, scanned from front to back on every keystroke.
use std::ops::Range;

/// How far into an item the search looks. 1,000 items with that much text each are 5 MB in memory.
pub const SEARCH_CHARS: usize = 5_000;

/// Hits looked at per word and item to find one at the start of a word.
const MAX_HITS: usize = 32;

/// How well a word sits in an item; smaller is better.
const TITLE_START: u32 = 0;
const TITLE_WORD: u32 = 1;
const BODY_WORD: u32 = 2;
const TITLE_MIDDLE: u32 = 3;
const BODY_MIDDLE: u32 = 4;
const SOURCE_ONLY: u32 = 5;

/// The searchable form of an item: lower case, without diacritics, title first.
///
/// `ü` is stored as `u`. So that `ue` finds it too, words with umlauts follow once more in their long form,
/// those of the title right behind the title.
pub(crate) struct Haystack {
    text: Box<str>,
    title_len: usize,
}

impl Haystack {
    pub fn new(text: &str) -> Haystack {
        let text = text.trim_start();
        let (title, body) = text.split_at(text.find(['\n', '\r']).unwrap_or(text.len()));
        let mut out = String::with_capacity(text.len() + 8);
        push_with_long_forms(title, &mut out);
        let title_len = out.len();
        push_with_long_forms(body, &mut out);
        Haystack { text: out.into_boxed_str(), title_len }
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.text.len()
    }

    fn rank(&self, needle: &str) -> Option<u32> {
        let mut best = None;
        for (at, _) in self.text.match_indices(needle).take(MAX_HITS) {
            let in_title = at < self.title_len;
            let word = !self.text[..at].chars().next_back().is_some_and(char::is_alphanumeric);
            let rank = match (in_title, word) {
                (true, true) if at == 0 => TITLE_START,
                (true, true) => TITLE_WORD,
                (false, true) => BODY_WORD,
                (true, false) => TITLE_MIDDLE,
                (false, false) => BODY_MIDDLE,
            };
            best = Some(best.map_or(rank, |b: u32| b.min(rank)));
            // Hits come front to back: nothing better can follow the start of a word.
            if rank <= BODY_WORD {
                break;
            }
        }
        best
    }
}

pub(crate) fn push_with_long_forms(s: &str, out: &mut String) {
    fold(s, false, out);
    if s.is_ascii() {
        return;
    }
    for word in s.split_whitespace().filter(|w| w.chars().any(has_long_form)) {
        out.push(' ');
        fold(word, true, out);
    }
}

pub(crate) struct Query {
    words: Vec<Needle>,
}

struct Needle {
    short: String,
    /// `mueller` for `Müller`, so that it finds texts written that way.
    long: Option<String>,
}

impl Needle {
    fn forms(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.short.as_str()).chain(self.long.as_deref())
    }
}

impl Query {
    pub fn new(query: &str) -> Query {
        let form = |word: &str, long| {
            let mut s = String::with_capacity(word.len());
            fold(word, long, &mut s);
            s
        };
        let words = query
            .split_whitespace()
            .map(|w| {
                let short = form(w, false);
                let long = Some(form(w, true)).filter(|l| *l != short);
                Needle { short, long }
            })
            .filter(|n| !n.short.is_empty())
            .collect();
        Query { words }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// Smaller is better, `None` if one of the words is missing.
    pub fn rank(&self, hay: &Haystack, source: Option<&str>) -> Option<u32> {
        self.words.iter().try_fold(0, |sum, word| {
            let in_text = word.forms().filter_map(|f| hay.rank(f)).min();
            let rank = in_text.or_else(|| source.filter(|s| source_matches(s, &word.short)).map(|_| SOURCE_ONLY))?;
            Some(sum + rank)
        })
    }
}

/// Without a dot only the name counts, or `exe` would find everything.
fn source_matches(source: &str, word: &str) -> bool {
    let name = source.strip_suffix(".exe").unwrap_or(source);
    let s = if word.contains('.') { source } else { name };
    if s.is_ascii() {
        return s.contains(word);
    }
    let mut folded = String::new();
    fold(s, false, &mut folded);
    folded.contains(word)
}

/// Byte ranges of `title` that match the words of `query`, for highlighting.
/// Sorted, never overlapping or touching, always on character borders.
pub fn matches(title: &str, query: &str) -> Vec<Range<usize>> {
    let query = Query::new(query);
    if query.is_empty() {
        return Vec::new();
    }
    let short = Mapped::new(title, false);
    let long = Mapped::new(title, true);
    let mut found = Vec::new();
    for word in &query.words {
        for form in word.forms() {
            short.find(form, &mut found);
            long.find(form, &mut found);
        }
    }
    found.sort_unstable_by_key(|r| (r.start, r.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(found.len());
    for r in found {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    merged
}

/// Folded text that knows which bytes of the original each of its bytes came from.
struct Mapped {
    text: String,
    origin: Vec<Range<usize>>,
}

impl Mapped {
    fn new(s: &str, long: bool) -> Mapped {
        let mut m = Mapped { text: String::with_capacity(s.len()), origin: Vec::with_capacity(s.len()) };
        for (at, c) in s.char_indices() {
            fold_char(c, long, &mut m.text);
            let end = at + c.len_utf8();
            if m.text.len() == m.origin.len() {
                // A combining mark belongs to the character before it.
                if let Some(start) = m.origin.last().map(|r| r.start) {
                    m.origin.iter_mut().rev().take_while(|r| r.start == start).for_each(|r| r.end = end);
                }
            }
            m.origin.resize(m.text.len(), at..end);
        }
        m
    }

    fn find(&self, needle: &str, out: &mut Vec<Range<usize>>) {
        out.extend(self.text.match_indices(needle).map(|(at, _)| self.origin[at].start..self.origin[at + needle.len() - 1].end));
    }
}

/// Lower case without diacritics. `long` writes umlauts as `ae`, `oe`, `ue` instead of `a`, `o`, `u`.
pub(crate) fn fold(s: &str, long: bool, out: &mut String) {
    let mut rest = s;
    loop {
        let (plain, special) = rest.split_at(rest.bytes().position(|b| !b.is_ascii()).unwrap_or(rest.len()));
        let start = out.len();
        out.push_str(plain);
        out[start..].make_ascii_lowercase();
        let mut chars = special.chars();
        let Some(c) = chars.next() else { return };
        fold_char(c, long, out);
        rest = chars.as_str();
    }
}

fn fold_char(c: char, long: bool, out: &mut String) {
    if c.is_ascii() {
        out.push(c.to_ascii_lowercase());
        return;
    }
    for c in c.to_lowercase() {
        match c {
            // Combining diaeresis: macOS writes ü as u + U+0308.
            '\u{308}' if long && out.ends_with(['a', 'o', 'u']) => out.push('e'),
            // Combining marks, soft hyphen, zero-width characters.
            '\u{300}'..='\u{36f}' | '\u{ad}' | '\u{200b}'..='\u{200d}' | '\u{2060}' | '\u{feff}' => {}
            'ä' => out.push_str(if long { "ae" } else { "a" }),
            'ö' | 'ø' => out.push_str(if long { "oe" } else { "o" }),
            'ü' => out.push_str(if long { "ue" } else { "u" }),
            'å' => out.push_str(if long { "aa" } else { "a" }),
            _ => match without_diacritics(c) {
                Some(s) => out.push_str(s),
                None => out.push(c),
            },
        }
    }
}

fn has_long_form(c: char) -> bool {
    matches!(c, 'ä' | 'ö' | 'ü' | 'å' | 'ø' | 'Ä' | 'Ö' | 'Ü' | 'Å' | 'Ø' | '\u{308}')
}

fn without_diacritics(c: char) -> Option<&'static str> {
    Some(match c {
        'à' | 'á' | 'â' | 'ã' | 'ā' | 'ă' | 'ą' | 'ǎ' | 'ǟ' | 'ǡ' | 'ǻ' | 'ȁ' | 'ȃ' | 'ȧ' | 'ḁ' | 'ẚ' | 'ạ' | 'ả' | 'ấ' | 'ầ'
        | 'ẩ' | 'ẫ' | 'ậ' | 'ắ' | 'ằ' | 'ẳ' | 'ẵ' | 'ặ' => "a",
        'ƀ' | 'ḃ' | 'ḅ' | 'ḇ' => "b",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' | 'ḉ' => "c",
        'ď' | 'đ' | 'ð' | 'ḋ' | 'ḍ' | 'ḏ' | 'ḑ' | 'ḓ' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' | 'ȅ' | 'ȇ' | 'ȩ' | 'ḕ' | 'ḗ' | 'ḙ' | 'ḛ' | 'ḝ' | 'ẹ' | 'ẻ' | 'ẽ'
        | 'ế' | 'ề' | 'ể' | 'ễ' | 'ệ' => "e",
        'ƒ' | 'ḟ' => "f",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' | 'ǧ' | 'ǵ' | 'ḡ' => "g",
        'ĥ' | 'ħ' | 'ḣ' | 'ḥ' | 'ḧ' | 'ḩ' | 'ḫ' | 'ẖ' => "h",
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' | 'ǐ' | 'ȉ' | 'ȋ' | 'ḭ' | 'ḯ' | 'ỉ' | 'ị' => "i",
        'ĵ' | 'ǰ' => "j",
        'ķ' | 'ǩ' | 'ḱ' | 'ḳ' | 'ḵ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' | 'ḷ' | 'ḹ' | 'ḻ' | 'ḽ' => "l",
        'ḿ' | 'ṁ' | 'ṃ' => "m",
        'ñ' | 'ń' | 'ņ' | 'ň' | 'ŉ' | 'ŋ' | 'ǹ' | 'ṅ' | 'ṇ' | 'ṉ' | 'ṋ' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ō' | 'ŏ' | 'ő' | 'ơ' | 'ǒ' | 'ǫ' | 'ǭ' | 'ȍ' | 'ȏ' | 'ȫ' | 'ȭ' | 'ȯ' | 'ȱ' | 'ṍ' | 'ṏ' | 'ṑ'
        | 'ṓ' | 'ọ' | 'ỏ' | 'ố' | 'ồ' | 'ổ' | 'ỗ' | 'ộ' | 'ớ' | 'ờ' | 'ở' | 'ỡ' | 'ợ' => "o",
        'ṕ' | 'ṗ' => "p",
        'ŕ' | 'ŗ' | 'ř' | 'ȑ' | 'ȓ' | 'ṙ' | 'ṛ' | 'ṝ' | 'ṟ' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' | 'ſ' | 'ṡ' | 'ṣ' | 'ṥ' | 'ṧ' | 'ṩ' => "s",
        'ţ' | 'ť' | 'ŧ' | 'ț' | 'ṫ' | 'ṭ' | 'ṯ' | 'ṱ' | 'ẗ' => "t",
        'ù' | 'ú' | 'û' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' | 'ư' | 'ǔ' | 'ǖ' | 'ǘ' | 'ǚ' | 'ǜ' | 'ȕ' | 'ȗ' | 'ṳ' | 'ṵ' | 'ṷ'
        | 'ṹ' | 'ṻ' | 'ụ' | 'ủ' | 'ứ' | 'ừ' | 'ử' | 'ữ' | 'ự' => "u",
        'ṽ' | 'ṿ' => "v",
        'ŵ' | 'ẁ' | 'ẃ' | 'ẅ' | 'ẇ' | 'ẉ' | 'ẘ' => "w",
        'ẋ' | 'ẍ' => "x",
        'ý' | 'ÿ' | 'ŷ' | 'ȳ' | 'ẏ' | 'ẙ' | 'ỳ' | 'ỵ' | 'ỷ' | 'ỹ' => "y",
        'ź' | 'ż' | 'ž' | 'ẑ' | 'ẓ' | 'ẕ' => "z",
        'ß' => "ss",
        'æ' | 'ǣ' | 'ǽ' => "ae",
        'œ' => "oe",
        'þ' => "th",
        'ĳ' => "ij",
        // Ligatures, common in text copied from PDF files.
        'ﬀ' => "ff",
        'ﬁ' => "fi",
        'ﬂ' => "fl",
        'ﬃ' => "ffi",
        'ﬄ' => "ffl",
        'ά' => "α",
        'έ' => "ε",
        'ή' => "η",
        'ί' | 'ϊ' | 'ΐ' => "ι",
        'ό' => "ο",
        'ύ' | 'ϋ' | 'ΰ' => "υ",
        'ώ' => "ω",
        'ς' => "σ",
        'ё' => "е",
        '‘' | '’' => "'",
        '‐' | '‑' | '–' | '—' => "-",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rank(text: &str, query: &str) -> Option<u32> {
        Query::new(query).rank(&Haystack::new(text), Some("notepad.exe"))
    }
    fn finds(text: &str, query: &str) -> bool {
        rank(text, query).is_some()
    }
    fn marked(title: &str, query: &str) -> Vec<String> {
        matches(title, query).into_iter().map(|r| title[r].to_string()).collect()
    }

    #[test]
    fn umlauts_in_every_spelling() {
        for query in ["Müller", "müller", "MÜLLER", "Muller", "mueller", "MUELLER", "mu\u{308}ller"] {
            assert!(finds("Herr Müller", query), "{query}");
            assert!(finds("Herr Mu\u{308}ller", query), "{query} in decomposed text");
        }
        assert!(finds("Herr Mueller", "müller"));
        assert!(finds("Herr Muller", "müller"));
        assert!(!finds("Herr Muller", "mueller"));
        assert!(finds("Straße", "strasse") && finds("STRASSE", "straße") && finds("STRAẞE", "strasse"));
        assert!(finds("Smørrebrød på Ærø", "smorrebrod aero") && finds("Smørrebrød", "smoerrebroed"));
        assert!(finds("Łódź, São Tomé, İstanbul, Đà Nẵng", "lodz sao tome istanbul da nang"));
        assert!(finds("ein ﬂinker Zugriﬀ", "flinker zugriff"));
        assert!(finds("Donau\u{ad}dampf\u{200b}schiff", "donaudampfschiff"));
        assert!(finds("Ελλάδα Ёлка 日本語", "ελλαδα елка 本語"));
    }

    #[test]
    fn long_forms_do_not_spill_into_other_words() {
        assert!(!finds("trunk", "true"));
        assert!(!finds("must", "mue"));
        assert!(finds("Duell", "uell") && finds("true blue", "ue"));
    }

    #[test]
    fn all_words_in_any_order() {
        assert!(finds("Rechnung für März 2026", "2026 rechnung marz"));
        assert!(finds("Rechnung für März 2026", "  maerz\tfuer "));
        assert!(!finds("Rechnung für März 2026", "rechnung april"));
        assert!(finds("line one\r\nline two", "two one"));
    }

    #[test]
    fn better_places_rank_first() {
        let places = ["foobar x", "x foobar", "x\ny foo", "x barfoo", "x\ny barfoo"];
        let ranks: Vec<_> = places.iter().map(|t| rank(t, "foo").unwrap()).collect();
        assert_eq!(ranks, [0, 1, 2, 3, 4]);
        assert_eq!(rank("x", "notep"), Some(5));
        assert_eq!(rank("  \n  foo", "foo"), Some(0), "leading blank lines do not count");
        assert_eq!(rank("barfoo foo", "foo"), Some(1), "a later start of a word wins");
    }

    #[test]
    fn source_program() {
        assert!(finds("x", "notepad") && finds("x", "notepad.exe") && finds("x", "pad.e"));
        assert!(!finds("x", "exe") && !finds("x", "code"));
        assert!(finds("setup.exe", "exe"));
    }

    #[test]
    fn highlights() {
        assert_eq!(marked("Herr Müller", "mueller"), ["Müller"]);
        assert_eq!(marked("Herr Müller", "mu"), ["Mü"]);
        assert_eq!(marked("Herr Mu\u{308}ller", "mu"), ["Mu\u{308}"]);
        assert_eq!(marked("Herr Mu\u{308}ller", "mue"), ["Mu\u{308}"]);
        assert_eq!(marked("Straße 5", "stras 5"), ["Straß", "5"]);
        assert_eq!(marked("foo bar foo", "FOO"), ["foo", "foo"]);
        assert_eq!(marked("foobar", "foo oba bar"), ["foobar"], "overlapping and touching ones are merged");
        assert_eq!(marked("👩‍👩‍👧 日本", "本"), ["本"]);
        assert!(marked("foo", "").is_empty() && marked("", "foo").is_empty() && marked("foo", "x").is_empty());
        assert!(marked("\u{308}\u{308}", "a").is_empty());
    }

    /// Whatever is found has to lie on character borders, or slicing would panic.
    #[test]
    fn ranges_are_valid_for_any_mixture() {
        let parts = ["ß", "ü", "u\u{308}", "\u{308}", "İ", "a", "S", "ﬃ", "👍🏽", "\u{200d}", " ", "é", "x", "Å", "語"];
        let mut n = 7u32;
        let mut next = |len: usize| {
            (0..len)
                .map(|_| {
                    n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    parts[(n >> 16) as usize % parts.len()]
                })
                .collect::<String>()
        };
        for _ in 0..5_000 {
            let (title, query) = (next(12), next(2));
            let ranges = matches(&title, &query);
            assert!(ranges.windows(2).all(|w| w[0].end < w[1].start));
            assert!(ranges.iter().all(|r| !title[r.clone()].is_empty()));
            let found = Query::new(&query).rank(&Haystack::new(&title), None).is_some();
            if !Query::new(&query).is_empty() && found && !title.contains(['\n', ' ']) && !query.contains(' ') {
                assert!(!ranges.is_empty(), "{title:?} {query:?}");
            }
        }
    }
}
