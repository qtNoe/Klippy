"""Boils the Unicode emoji list and the CLDR names down to `crates/core/data/emoji.txt`.

    python -I tools/emoji.py <folder>

The folder holds `emoji-test.txt` (unicode.org/Public/emoji) and, from the npm packages
`cldr-annotations-full` and `cldr-annotations-derived-full`, the annotations of German and English as
`de.json`, `en.json`, `de-derived.json` and `en-derived.json`. Needs no network and nothing but Python.

One line per emoji: the emoji, its German name, its English name, more words to find it by. In the emoji,
`^` is where a skin tone can go, and `~` where one goes instead of the variation selector.
"""

import json
import sys
from pathlib import Path

VS = "\ufe0f"
TONES = [chr(c) for c in range(0x1F3FB, 0x1F400)]
# Flags of countries are left out: Windows shows them as letters.
LEFT_OUT = {"country-flag", "subdivision-flag"}
GERMAN = {
    "Smileys & Emotion": "Smileys und Gefühle",
    "People & Body": "Menschen und Körper",
    "Animals & Nature": "Tiere und Natur",
    "Food & Drink": "Essen und Trinken",
    "Travel & Places": "Reisen und Orte",
    "Activities": "Aktivitäten",
    "Objects": "Gegenstände",
    "Symbols": "Symbole",
}
# Whoever looks for a heart means this one, and not the playing card. German, English, more words.
NAMES = {
    "\u2764": ("Herz", "heart", ["rotes herz", "red heart"]),
    "\u2665": ("Herz (Spielkarte)", "heart suit", []),
}
OUT = Path(__file__).resolve().parent.parent / "crates" / "core" / "data" / "emoji.txt"


def emoji(file):
    """(group, emoji) in the order of keyboards, and every emoji with a skin tone."""
    plain, toned = [], set()
    group = subgroup = ""
    for line in file.read_text("utf-8").splitlines():
        if line.startswith("# group:"):
            group = line.split(":", 1)[1].strip()
        elif line.startswith("# subgroup:"):
            subgroup = line.split(":", 1)[1].strip()
        elif "; fully-qualified" in line:
            text = "".join(chr(int(c, 16)) for c in line.split(";")[0].split())
            if any(t in text for t in TONES):
                toned.add(text)
            elif subgroup not in LEFT_OUT:
                plain.append((group, text))
    return plain, toned


def template(text, toned):
    """Where tones go: after the first person, or after all of them if one is not enough."""
    chars = list(text)
    for places in ([0], [i for i, c in enumerate(chars) if c in "🧑👩👨"], [0, len(chars) - 1]):
        out = []
        skip = False
        for i, c in enumerate(chars):
            if skip:
                skip = False
                continue
            out.append(c)
            if i in places:
                skip = i + 1 < len(chars) and chars[i + 1] == VS
                out.append("~" if skip else "^")
        t = "".join(out)
        if places and all(t.replace("^", tone).replace("~", tone) in toned for tone in TONES):
            return t
    return text


def words(folder, language):
    """Name and keywords of an emoji in one language."""
    known = {}
    for name, root in ((f"{language}.json", "annotations"), (f"{language}-derived.json", "annotationsDerived")):
        for text, a in json.loads((folder / name).read_text("utf-8"))[root]["annotations"].items():
            known[text.replace(VS, "")] = (a.get("tts", [""])[0], a.get("default", []))
    return known


def main():
    folder = Path(sys.argv[1])
    plain, toned = emoji(folder / "emoji-test.txt")
    de, en = words(folder, "de"), words(folder, "en")
    lines, group, nameless = [], None, []
    for g, text in plain:
        # What is left of the flags is not worth a group of its own.
        g = "Symbols" if g == "Flags" else g
        if g != group:
            group = g
            lines.append(f"# {GERMAN[g]}\t{g.replace('&', 'and')}\t\t\t")
        bare = text.replace(VS, "")
        (de_name, de_words), (en_name, en_words) = de.get(bare, ("", [])), en.get(bare, ("", []))
        if bare in NAMES:
            de_name, en_name, extra = NAMES[bare]
            de_words = extra + de_words
        if not de_name or not en_name:
            nameless.append(text)
            continue
        named = set(f"{de_name} {en_name}".lower().replace(":", " ").replace(",", " ").split())
        more = []
        for w in (w.lower() for w in de_words + en_words):
            if w not in more and not set(w.split()) <= named:
                more.append(w)
        cells = [template(text, toned), de_name, en_name, "|".join(more)]
        assert not any(c in cell for cell in cells for c in "\t\n\r"), text
        lines.append("\t".join(cells))
    head = "\n".join(
        [
            "% Made by tools/emoji.py from Unicode data, version " + next(l.split(":")[1].strip() for l in (folder / "emoji-test.txt").read_text("utf-8").splitlines() if l.startswith("# Version:")),
            "% © Unicode, Inc. See UNICODE-LICENSE.txt",
        ]
    )
    OUT.write_text(head + "\n" + "\n".join(lines) + "\n", "utf-8", newline="\n")
    print(f"{OUT}: {len(lines)} lines, {OUT.stat().st_size} bytes, {sum('^' in l or '~' in l for l in lines)} with skin tones, {len(nameless)} without a name")


if __name__ == "__main__":
    main()
