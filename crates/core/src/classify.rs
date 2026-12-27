//! What a text is: link, color, code or just text. In doubt, text.
use crate::model::Kind;

pub(crate) fn classify(text: &str) -> Kind {
    let t = text.trim();
    if is_link(t) {
        Kind::Link
    } else if parse_color(t).is_some() {
        Kind::Color
    } else if is_code(t) {
        Kind::Code
    } else {
        Kind::Text
    }
}

/// Endings that say "address" even without `www.` or a path.
const DOMAINS: &[&str] = &[
    "com", "org", "net", "edu", "gov", "eu", "de", "at", "ch", "uk", "fr", "it", "es", "nl", "be", "se", "dk", "fi", "cz", "jp",
    "br", "au", "ca", "us", "io", "dev", "xyz", "gg", "online", "shop", "blog", "tech", "cloud",
];
/// Also endings of files or words in code: only together with a path (`docs.rs/serde`, but `main.rs`).
const DOMAINS_WITH_PATH: &[&str] = &[
    "rs", "md", "sh", "py", "pl", "ai", "cc", "so", "me", "tv", "to", "ly", "co", "id", "app", "in", "is", "info", "name", "no",
    "ru", "cn",
];

const MAX_LINK: usize = 8_192;

fn is_link(s: &str) -> bool {
    if s.is_empty() || s.len() > MAX_LINK || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    if let Some((scheme, rest)) = s.split_once(':') {
        let is = |name: &str| scheme.eq_ignore_ascii_case(name);
        if is("mailto") {
            return rest.find('@').is_some_and(|at| at > 0 && at + 1 < rest.len());
        }
        if is("http") || is("https") || is("ftp") {
            return rest.strip_prefix("//").is_some_and(|r| r.starts_with(|c: char| c.is_alphanumeric() || c == '['));
        }
    }
    let end = s.find(['/', '?', '#']).unwrap_or(s.len());
    let (authority, path) = s.split_at(end);
    let host = match authority.split_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => host,
        Some(_) => return false,
        None => authority,
    };
    let good = |l: &str| !l.is_empty() && !l.starts_with('-') && l.chars().all(|c| c.is_alphanumeric() || c == '-');
    if !host.contains('.') || !host.split('.').all(good) {
        return false;
    }
    let ending = host.rsplit('.').next().unwrap_or_default();
    if host.get(..4).is_some_and(|w| w.eq_ignore_ascii_case("www.")) {
        return host[4..].contains('.') && ending.chars().all(char::is_alphabetic);
    }
    DOMAINS.contains(&ending) || (path.starts_with('/') && DOMAINS_WITH_PATH.contains(&ending))
}

/// `#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb()`, `rgba()`, `hsl()`, `hsla()` as red, green, blue, alpha.
/// Space around it and one closing semicolon are fine.
pub fn parse_color(s: &str) -> Option<[u8; 4]> {
    let s = s.trim();
    let s = s.strip_suffix(';').unwrap_or(s).trim_end();
    if s.len() > 64 || !s.is_ascii() {
        return None;
    }
    if let Some(hex) = s.strip_prefix('#') {
        let digits = hex.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<Vec<u8>>>()?;
        return match *digits.as_slice() {
            [r, g, b] => Some([r * 17, g * 17, b * 17, 255]),
            [a, b, c, d, e, f] => Some([a * 16 + b, c * 16 + d, e * 16 + f, 255]),
            [a, b, c, d, e, f, g, h] => Some([a * 16 + b, c * 16 + d, e * 16 + f, g * 16 + h]),
            _ => None,
        };
    }
    let lower = s.to_ascii_lowercase();
    let (name, args) = lower.strip_suffix(')')?.split_once('(')?;
    let args: Vec<&str> = if args.contains(',') {
        args.split(',').map(str::trim).collect()
    } else {
        // Modern form: `r g b / a`
        let (rgb, alpha) = args.split_once('/').map_or((args, None), |(c, a)| (c, Some(a.trim())));
        rgb.split_whitespace().chain(alpha).collect()
    };
    if !(3..=4).contains(&args.len()) {
        return None;
    }
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let alpha = args.get(3).map_or(Some(1.0), |a| unit(a, 1.0))?;
    let [r, g, b] = match name {
        "rgb" | "rgba" => [unit(args[0], 255.0)?, unit(args[1], 255.0)?, unit(args[2], 255.0)?],
        "hsl" | "hsla" => {
            let hue = number(args[0].strip_suffix("deg").unwrap_or(args[0]))?;
            hsl_to_rgb(hue, percent(args[1])?.clamp(0.0, 1.0), percent(args[2])?.clamp(0.0, 1.0))
        }
        _ => return None,
    };
    Some([byte(r), byte(g), byte(b), byte(alpha)])
}

/// `f32::parse` would also take `inf`, `nan` and `1e5`.
fn number(s: &str) -> Option<f32> {
    s.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+')).then(|| s.parse().ok())?
}

fn percent(s: &str) -> Option<f32> {
    Some(number(s.strip_suffix('%')?)? / 100.0)
}

fn unit(s: &str, full: f32) -> Option<f32> {
    percent(s).or_else(|| Some(number(s)? / full))
}

fn hsl_to_rgb(hue: f32, s: f32, l: f32) -> [f32; 3] {
    let a = s * l.min(1.0 - l);
    [0.0, 8.0, 4.0].map(|n| {
        let k = (n + hue.rem_euclid(360.0) / 30.0) % 12.0;
        l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    })
}

const KEYWORDS: &[&str] = &[
    "abstract",
    "async",
    "await",
    "case",
    "catch",
    "class",
    "const",
    "def",
    "do",
    "elif",
    "else",
    "enum",
    "except",
    "export",
    "extern",
    "final",
    "fn",
    "for",
    "from",
    "func",
    "function",
    "if",
    "impl",
    "import",
    "interface",
    "let",
    "match",
    "mod",
    "namespace",
    "new",
    "package",
    "private",
    "protected",
    "pub",
    "public",
    "return",
    "static",
    "struct",
    "switch",
    "throw",
    "trait",
    "try",
    "type",
    "typedef",
    "use",
    "using",
    "var",
    "void",
    "while",
    "with",
    "yield",
    "int",
    "float",
    "double",
    "bool",
    "string",
];
const OPERATORS: &[&str] =
    &["=>", "->", "::", "==", "!=", "&&", "||", "+=", "-=", ":=", "();", "()", "#include", "#define", "#[", "</", "/>", "${"];

/// How many lines are looked at.
const CODE_LINES: usize = 60;

/// Several independent signs have to come together, and they have to run through the whole text.
fn is_code(text: &str) -> bool {
    if text.starts_with("#!") || is_json(text) || is_markup(text) || is_sql(text) {
        return true;
    }
    let (mut lines, mut strong, mut some, mut proof) = (0, 0, 0, false);
    for line in text.lines().filter(|l| !l.trim().is_empty()).take(CODE_LINES) {
        let signs = Signs::of(line);
        lines += 1;
        some += (signs.count > 0) as usize;
        strong += (signs.count > 1) as usize;
        proof |= signs.proof;
    }
    proof && strong >= if lines > 2 { 2 } else { 1 } && some * 10 >= lines * 6
}

struct Signs {
    count: u32,
    /// Something that lists and legal texts, which also end lines with semicolons, do not have.
    proof: bool,
}

impl Signs {
    fn of(line: &str) -> Signs {
        let indented = line.starts_with([' ', '\t']);
        let line = line.trim();
        if ["//", "/*", "*/", "# ", "* "].iter().any(|c| line.starts_with(c)) {
            return Signs { count: 1, proof: false };
        }
        if is_sentence(line) {
            return Signs { count: 0, proof: false };
        }
        let brace = line.ends_with('{') || line.starts_with('}');
        let semicolon = line.ends_with(';');
        let first = line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').next().unwrap_or_default();
        let keyword = KEYWORDS.contains(&first);
        let operator = OPERATORS.iter().any(|o| line.contains(o));
        let assignment = line.contains(" = ");
        let call = has_call(line);
        let block = keyword && line.ends_with(':');
        let closing = line.bytes().all(|b| matches!(b, b'}' | b')' | b']' | b';' | b','));
        let count = [brace, semicolon, keyword, operator, assignment, call, block, closing, indented && (semicolon || brace)];
        Signs {
            count: count.iter().filter(|&&sign| sign).count() as u32,
            proof: brace || operator || (assignment && (semicolon || keyword || call)) || (call && (semicolon || keyword)),
        }
    }
}

/// Six plain words in a row do not happen in code.
fn is_sentence(line: &str) -> bool {
    let mut run = 0;
    line.split(' ').any(|word| {
        let word = word.trim_end_matches([',', '.', ':', '!', '?']);
        run = if !word.is_empty() && word.chars().all(char::is_alphabetic) { run + 1 } else { 0 };
        run >= 6
    })
}

/// `name(…)` with nothing between name and parenthesis, but not `Mitarbeiter(innen)`.
fn has_call(line: &str) -> bool {
    line.match_indices('(').any(|(at, _)| {
        let (before, inside) = (&line[..at], &line[at + 1..]);
        let name = before.rsplit(|c: char| c.is_whitespace()).next().unwrap_or_default();
        let Some(end) = inside.find(')') else { return false };
        let word = |s: &str| !s.is_empty() && s.chars().all(char::is_lowercase);
        name.ends_with(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '!'))
            && !(name.starts_with(char::is_uppercase) && word(&inside[..end]))
    })
}

fn is_json(s: &str) -> bool {
    let object = s.starts_with('{') && s.ends_with('}');
    let array = s.starts_with('[') && s.ends_with(']');
    (object || array) && (s.contains("\":") || s.contains("\" :"))
}

fn is_markup(s: &str) -> bool {
    let tag = s.strip_prefix('<').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_alphabetic() || c == '!' || c == '?'));
    // A long text is only known from its beginning, so its end does not have to be a tag.
    tag && (s.contains("</") || s.contains("/>") || s.starts_with("<?xml") || s.starts_with("<!"))
}

fn is_sql(s: &str) -> bool {
    let has = |words: &[&str]| words.iter().all(|w| s.contains(w));
    (s.starts_with("SELECT ") && has(&["FROM "]))
        || (s.starts_with("INSERT INTO ") && has(&["VALUES"]))
        || (s.starts_with("UPDATE ") && has(&[" SET ", "="]))
        || (s.starts_with("DELETE FROM "))
        || (s.starts_with("CREATE TABLE "))
        || (s.starts_with("select ") && has(&["* from "]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(kind: Kind, texts: &[&str]) {
        for t in texts {
            assert_eq!(classify(t), kind, "{t:?}");
        }
    }

    #[test]
    fn links() {
        all(
            Kind::Link,
            &[
                "https://example.com",
                " http://localhost:3000/a?b=c#d \n",
                "HTTPS://EXAMPLE.COM",
                "ftp://host/file",
                "https://[::1]:80/",
                "mailto:a@b.de",
                "mailto:a@b.de?subject=Hi",
                "www.example.com",
                "example.com",
                "sub.example.co.uk/path",
                "github.com/fursonek/smooth",
                "example.com:8080/x",
                "docs.rs/serde",
                "müller.de",
                "https://de.wikipedia.org/wiki/Straße",
                "https://user:pw@host.de/",
            ],
        );
        all(
            Kind::Text,
            &[
                "main.rs",
                "README.md",
                "script.sh",
                "index.html",
                "Cargo.toml",
                "archive.tar.gz",
                "src/main.rs",
                "a@b.de",
                "3.14",
                "1.2.3.4",
                "z.B.",
                "console.info",
                "System.IO",
                "https://",
                "http:// foo",
                "https://a.de https://b.de",
                "see https://example.com",
                "mailto:",
                "mailto:x",
                "www.",
                "www.de",
                "example..com",
                ".com",
                "-a.com",
                "C:\\Users\\x.com",
                "note: example.com",
                "https://a.de\nhttps://b.de",
                "12:30",
            ],
        );
    }

    #[test]
    fn colors() {
        let cases: &[(&str, [u8; 4])] = &[
            ("#fff", [255, 255, 255, 255]),
            ("#1a2B3c", [26, 43, 60, 255]),
            ("#11223344", [17, 34, 51, 68]),
            (" #f00; ", [255, 0, 0, 255]),
            ("rgb(1, 2, 3)", [1, 2, 3, 255]),
            ("RGBA(1,2,3,.5)", [1, 2, 3, 128]),
            ("rgb(1 2 3 / 50%)", [1, 2, 3, 128]),
            ("rgb(100%, 0%, 50%)", [255, 0, 128, 255]),
            ("rgb(300, -5, 0)", [255, 0, 0, 255]),
            ("hsl(0, 100%, 50%)", [255, 0, 0, 255]),
            ("hsl(120deg 100% 50%)", [0, 255, 0, 255]),
            ("hsla(240,100%,50%,0)", [0, 0, 255, 0]),
            ("hsl(-120, 100%, 50%)", [0, 0, 255, 255]),
            ("hsl(210, 50%, 40%)", [51, 102, 153, 255]),
        ];
        for (s, rgba) in cases {
            assert_eq!(parse_color(s), Some(*rgba), "{s}");
            assert_eq!(classify(s), Kind::Color, "{s}");
        }
        for s in [
            "",
            "#",
            "#12",
            "#1234",
            "#12345",
            "#ggg",
            "#ääa",
            "fff",
            "rgb()",
            "rgb(1,2)",
            "rgb(1,2,3,4,5)",
            "rgb(a,b,c)",
            "rgb(nan,1,1)",
            "rgb(inf 1 1)",
            "hsl(1,2,3)",
            "rgb(1,2,3",
            "rgb 1 2 3",
            "#fff #000",
            "(1,2,3)",
            "rgb(1,,3)",
        ] {
            assert_eq!(parse_color(s), None, "{s}");
        }
    }

    #[test]
    fn code() {
        all(
            Kind::Code,
            &[
                "fn main() {\n    println!(\"hi\");\n}",
                "let x = 5;",
                "foo.bar(baz);",
                "const a = () => 1;",
                "#!/bin/sh\necho hi",
                "def f(x):\n    return x + 1",
                "if (a == b) {\n  go();\n}",
                "{\n  \"name\": \"x\",\n  \"n\": [1, 2]\n}",
                "[{\"a\":1}]",
                "<div class=\"a\">hi</div>",
                "<?xml version=\"1.0\"?>\n<a/>",
                ".card {\n  color: red;\n  margin: 0;\n}",
                "SELECT id, name FROM users WHERE id = 1",
                "select * from users",
                "#include <stdio.h>\nint main() {\n  return 0;\n}",
                "public static void Main(string[] args)\n{\n    Run();\n}",
                "import os\nfrom sys import argv\n\nfor a in argv:\n    print(a)\nx = f(a)",
                "// add one\nfn add(n: u32) -> u32 {\n    n + 1\n}",
            ],
        );
    }

    #[test]
    fn prose_is_not_code() {
        all(
            Kind::Text,
            &[
                "Hallo Welt",
                "For example, this is a sentence; it goes on.",
                "Please select one from the list.",
                "let me know if you want to come",
                "1. die Firma;\n2. der Sitz;\n3. der Gegenstand des Unternehmens;",
                "  a) die Firma;\n  b) der Sitz;\n  c) das Kapital;",
                "Mitarbeiter(innen);\nKund(inn)en;",
                "Siehe § 5 Abs. 2 (neu); dazu auch § 6.",
                "A -> B",
                "a = b",
                "Preis (inkl. MwSt.) = 5 €",
                "Hi,\n\nif you want, call me (or write).\n\nThanks;",
                "- eins\n- zwei\n- drei",
                "{Name}",
                "[1] Quelle",
                "<3",
                "<- da lang",
                "1 < 2 && ja",
                "# Titel\n\nEin Absatz mit `code()` darin und noch viel mehr Text.\n\nNoch ein Absatz.",
                "Use the function foo() to get the current value of it.",
                "Das Ergebnis kommt heute.\nlet x = 5;\nDas war die Zeile, die nicht ging.\nKannst du bitte schauen?",
                "npm install",
                "x",
                "日本語のテキスト。",
            ],
        );
    }
}
