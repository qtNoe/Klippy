//! Short texts for the list, in German and English.
use crate::model::{Item, Kind};
use std::sync::atomic::{AtomicI32, Ordering};

/// Longer titles are cut; no row is that wide.
pub const TITLE_CHARS: usize = 200;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// First line with something in it, trimmed. "Notepad.exe +1" for files, "1920 × 1080" for images.
pub fn title(item: &Item) -> String {
    if item.kind == Kind::Image {
        return format!("{} × {}", item.size.0, item.size.1);
    }
    let line = item.preview.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    let mut title: String = line.chars().take(TITLE_CHARS).map(|c| if c.is_control() { ' ' } else { c }).collect();
    if item.kind == Kind::Files && item.count > 1 {
        title += &format!(" +{}", item.count - 1);
    }
    title
}

/// When, and what more there is to say: "2 min · 127 Zeichen".
pub fn subtitle(item: &Item, now_ms: i64, german: bool) -> String {
    let count = grouped(item.count, german);
    let more = match (item.kind, german) {
        (Kind::Text | Kind::Code, true) => format!("{count} Zeichen"),
        (Kind::Text | Kind::Code, false) if item.count == 1 => "1 character".into(),
        (Kind::Text | Kind::Code, false) => format!("{count} characters"),
        (Kind::Files, true) if item.count == 1 => "1 Datei".into(),
        (Kind::Files, true) => format!("{count} Dateien"),
        (Kind::Files, false) if item.count == 1 => "1 file".into(),
        (Kind::Files, false) => format!("{count} files"),
        (Kind::Link, _) => "Link".into(),
        (Kind::Color, true) => "Farbe".into(),
        (Kind::Color, false) => "Color".into(),
        (Kind::Image, true) => "Bild".into(),
        (Kind::Image, false) => "Image".into(),
    };
    format!("{} · {more}", ago(item.at, now_ms, german))
}

fn grouped(n: u32, german: bool) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + 3);
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(if german { '.' } else { ',' });
        }
        out.push(d);
    }
    out
}

static UTC_OFFSET: AtomicI32 = AtomicI32::new(0);

/// Minutes that local time is ahead of UTC, needed for "yesterday" and dates.
/// `History::open` and `History::prune` keep it right; nobody else has to call it.
pub fn set_utc_offset(minutes: i32) {
    UTC_OFFSET.store(minutes, Ordering::Relaxed);
}

/// "jetzt", "2 min", "3 Std", "gestern", then the date.
pub fn ago(at_ms: i64, now_ms: i64, german: bool) -> String {
    ago_at(at_ms, now_ms, german, UTC_OFFSET.load(Ordering::Relaxed))
}

fn ago_at(at: i64, now: i64, german: bool, offset_minutes: i32) -> String {
    let word = |de: &str, en: &str| if german { de.to_string() } else { en.to_string() };
    let past = now.saturating_sub(at);
    if past < MINUTE {
        return word("jetzt", "now");
    }
    if past < HOUR {
        return format!("{} min", past / MINUTE);
    }
    let day = |ms: i64| ms.saturating_add(offset_minutes as i64 * MINUTE).div_euclid(DAY);
    let days = day(now) - day(at);
    // Shortly after midnight "3 h" says more than "yesterday".
    if days == 0 || past < 6 * HOUR {
        return format!("{} {}", past / HOUR, word("Std", "h"));
    }
    if days == 1 {
        return word("gestern", "yesterday");
    }
    let (y, m, d) = date(day(at));
    let this_year = y == date(day(now)).0;
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    match (german, this_year) {
        (true, true) => format!("{d}.{m}."),
        (true, false) => format!("{d}.{m}.{y}"),
        (false, true) => format!("{} {d}", MONTHS[m as usize - 1]),
        (false, false) => format!("{} {d}, {y}", MONTHS[m as usize - 1]),
    }
}

/// Year, month, day of a day counted from 1970-01-01 (Howard Hinnant's `civil_from_days`).
pub(crate) fn date(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + (month <= 2) as i64, month, day)
}

/// Host without `www.`, and what follows it: `https://www.example.com/a?b` is `("example.com", "/a?b")`.
/// Name and password are left out, so that the host shown is the one that gets opened.
pub fn link_parts(link: &str) -> (String, String) {
    let link = link.trim();
    let (scheme, rest) = link.split_once(':').unwrap_or(("", link));
    if scheme.eq_ignore_ascii_case("mailto") {
        let (address, query) = rest.split_at(rest.find('?').unwrap_or(rest.len()));
        return (address.to_string(), query.to_string());
    }
    let rest = rest.strip_prefix("//").unwrap_or(link);
    let (authority, path) = rest.split_at(rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len()));
    let host = authority.rsplit('@').next().unwrap_or_default();
    let host = match host.get(..4) {
        Some(www) if www.eq_ignore_ascii_case("www.") => &host[4..],
        _ => host,
    };
    (host.to_lowercase(), if path == "/" { String::new() } else { path.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: Kind, preview: &str, count: u32) -> Item {
        Item { id: 1, kind, at: 0, pinned: false, source: None, preview: preview.into(), count, size: (1920, 1080), path: None }
    }

    #[test]
    fn titles() {
        assert_eq!(title(&item(Kind::Text, " \r\n\t\n  Hallo\tWelt  \r\nzwei", 9)), "Hallo Welt");
        assert_eq!(title(&item(Kind::Text, "ü😀".repeat(500).as_str(), 1000)), "ü😀".repeat(TITLE_CHARS / 2));
        assert_eq!(title(&item(Kind::Files, "Notepad.exe\nb.txt", 2)), "Notepad.exe +1");
        assert_eq!(title(&item(Kind::Files, "Notepad.exe", 1)), "Notepad.exe");
        assert_eq!(title(&item(Kind::Image, "", 0)), "1920 × 1080");
        assert_eq!(title(&item(Kind::Text, "   ", 3)), "");
    }

    #[test]
    fn subtitles() {
        let sub = |kind, count, german| subtitle(&item(kind, "", count), 2 * MINUTE, german);
        assert_eq!(sub(Kind::Text, 127, true), "2 min · 127 Zeichen");
        assert_eq!(sub(Kind::Code, 1_234_567, true), "2 min · 1.234.567 Zeichen");
        assert_eq!(sub(Kind::Text, 1_000, false), "2 min · 1,000 characters");
        assert_eq!(sub(Kind::Text, 1, false), "2 min · 1 character");
        assert_eq!(sub(Kind::Files, 1, true), "2 min · 1 Datei");
        assert_eq!(sub(Kind::Files, 3, true), "2 min · 3 Dateien");
        assert_eq!(sub(Kind::Image, 0, true), "2 min · Bild");
    }

    #[test]
    fn relative_time() {
        // Friday 2026-03-06 14:00 UTC, 15:00 in Berlin
        let now = 1_772_805_600_000;
        let de = |past: i64| ago_at(now - past, now, true, 60);
        let en = |past: i64| ago_at(now - past, now, false, 60);
        assert_eq!((de(0), en(59_999)), ("jetzt".into(), "now".into()));
        assert_eq!(de(-5 * DAY), "jetzt", "clock was set back");
        assert_eq!((de(MINUTE), en(59 * MINUTE)), ("1 min".into(), "59 min".into()));
        assert_eq!((de(HOUR), en(15 * HOUR)), ("1 Std".into(), "15 h".into()));
        assert_eq!((de(15 * HOUR + 1), en(39 * HOUR)), ("gestern".into(), "yesterday".into()));
        assert_eq!((de(39 * HOUR + 1), en(39 * HOUR + 1)), ("4.3.".into(), "Mar 4".into()));
        assert_eq!((de(65 * DAY), en(65 * DAY)), ("31.12.2025".into(), "Dec 31, 2025".into()));
        // 00:30 local time
        let night = now - 14 * HOUR - 30 * MINUTE;
        assert_eq!(ago_at(night - 2 * HOUR, night, true, 60), "2 Std");
        assert_eq!(ago_at(night - 7 * HOUR, night, true, 60), "gestern");
        let _ = (ago_at(i64::MIN, i64::MAX, true, 60), ago_at(i64::MAX, i64::MIN, true, 60), ago_at(0, i64::MAX, false, 840));
    }

    #[test]
    fn dates() {
        assert_eq!(date(0), (1970, 1, 1));
        assert_eq!(date(-1), (1969, 12, 31));
        assert_eq!(date(11_016), (2000, 2, 29));
        assert_eq!(date(20_454), (2026, 1, 1));
    }

    #[test]
    fn links() {
        let parts = |s: &str| {
            let (host, rest) = link_parts(s);
            format!("{host}|{rest}")
        };
        assert_eq!(parts("https://www.Example.com/a?b#c"), "example.com|/a?b#c");
        assert_eq!(parts("http://localhost:3000/"), "localhost:3000|");
        assert_eq!(parts("example.com:8080/x"), "example.com:8080|/x");
        assert_eq!(parts("www.example.com"), "example.com|");
        assert_eq!(parts("https://bank.de@evil.com/bank.de"), "evil.com|/bank.de");
        assert_eq!(parts("https://bank.de\\@evil.com"), "bank.de|\\@evil.com");
        assert_eq!(parts("https://a.de?q=x@y"), "a.de|?q=x@y");
        assert_eq!(parts("mailto:a@b.de?subject=Hi"), "a@b.de|?subject=Hi");
        assert_eq!(parts("ü"), "ü|");
        assert_eq!(parts(""), "|");
    }
}
