# Klippy

A fast, good-looking clipboard history for Windows 11, with emoji, emoticons and symbols. Press **Win+V**, type, Enter.

<p align="center"><img src="docs/images/list-dark.png" width="40%" alt="The list over a colourful background, dark"> <img src="docs/images/preview-light.png" width="57%" alt="A text with its preview, light"></p>
<p align="center"><img src="docs/images/emoji-dark.png" width="32%" alt="Emoji, dark"> <img src="docs/images/emoticons-light.png" width="32%" alt="Emoticons, light"> <img src="docs/images/symbols-dark.png" width="32%" alt="Symbols, dark"></p>

- Texts, links, colours, code, pictures and files, each with a fitting preview
- Search as you type, filter by kind, pin what you want to keep
- 1,000 entries or 30 days (adjustable), still there after a restart
- 1,650 emoji, 150 emoticons and nearly 500 symbols (dashes, quotes, arrows, maths, accents …), found by their English and German names
- Skin tones for one emoji or for all, what you used lately comes first, several can be inserted at once
- Emoji and the like are typed, not pasted: what you copied stays on the clipboard
- Opens at the mouse pointer, in the middle or in a corner of the screen; everything works from the keyboard
- Light and dark, follows your accent colour; English and German, as Windows or as chosen in the settings

## Keys

| Key | |
|---|---|
| Win+V | open, close |
| type | search |
| Enter / Shift+Enter / Ctrl+Enter | paste / paste as plain text / only copy |
| Ctrl+1 … 9 | paste directly |
| → / ← | preview |
| Tab | next filter, next section |
| Ctrl+P / Del | pin / delete |
| Ctrl+O / Ctrl+, | open link / settings |
| **Ctrl+Tab** | emoji, emoticons, symbols and back to the clipboard |

With emoji, emoticons and symbols:

| Key | |
|---|---|
| arrows, Page Up / Down, Home, End | choose |
| Enter / Ctrl+Enter | insert / only copy |
| Shift+Enter, Shift+click | collect several, then Enter inserts them all; Backspace takes the last one away |
| Ctrl+T, right click | skin tones of an emoji; the hand at the bottom sets the usual one |

## Privacy

Everything stays on your computer, in `%LOCALAPPDATA%\Klippy`. No account, no telemetry, no network access.
What password managers mark as private is never read, and you can exclude programs or pause recording.
The history is not encrypted: programs running under your account can read it.

## Limits

- While a program with administrator rights is in front, Windows does not hand the shortcut to Klippy and opens its own list. Klippy cannot paste there either.
- Programs that do not paste on Ctrl+V (PuTTY, mintty) only get the clip on the clipboard.
- Search covers the first 5,000 characters of an entry.
- Emoji look the way Windows draws them, and those its font does not know yet are left out. So are the flags of countries, which Windows shows as two letters, and GIFs, which would need the network. Win+. still opens the panel of Windows.
- A few programs, mostly games and old consoles, ignore characters that are typed without a key. Ctrl+Enter puts them on the clipboard instead.
- The first time, painting the emoji takes a moment. They are kept in `%LOCALAPPDATA%\Klippy` (about 12 MB at 125 % scaling) and are there at once from then on.