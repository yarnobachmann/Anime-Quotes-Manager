# Anime Quotes Manager

![Quote pictures made with the app](screenshots/thumbnail.jpg)

Make anime quote pictures: find a quote, set it on artwork, save the image. Or read the quote
off a picture you already have.
A Rust and Tauri rewrite of the original Python app, which lives on the
[`python-version`](https://github.com/yarnobachmann/Anime-Quotes-Manager/tree/python-version) branch.

![Finding a quote and putting it on artwork](screenshots/screen-create.jpg)

| Words under the picture | Library |
| --- | --- |
| ![Square layout](screenshots/screen-under.jpg) | ![Library](screenshots/screen-library.jpg) |

## Run

Windows 10 or 11 with Rust (MSVC toolchain). The first build downloads ONNX Runtime.

```powershell
cd src-tauri
cargo run --release
```

The built program is `src-tauri\target\release\anime-quote-manager.exe`. Keep `DirectML.dll`
from the same folder next to it. It also needs the WebView2 runtime, which Windows 11 includes.

## What it does

Two tabs.

**Create**

- Get a quote: search by character, anime or both (Animechan and Yurippe), type it, or read it from an image
  (drop, paste with `Ctrl+V`, choose files or a folder, or give a web address).
- Artwork from AniList, Wallhaven and Safebooru is picked for a new quote; choose another, or use
  your own picture. Artwork belongs to its artists.
- Set the text on the picture or under it, in wide, square or portrait, and drag to move the picture.
- `Ctrl+S` saves the image as PNG. `Ctrl+Enter` adds the quote to your library.

**Library**

- Search, filter by anime, favorites, and the quotes still waiting for a text check.
- Export to JSON (keeps `file_name` and `quote`), CSV, Markdown, or a ZIP with pictures.
- Import the Python app's `quotes.db` or `quotes_export.json`.

Text in images is read offline by PaddleOCR models built into the program. For other languages,
pick a Windows OCR language under "Web address, folder or language".

Data lives in `%APPDATA%\nl.yarnobachmann.animequotes`. Set `AQM_DATA_DIR` to use another folder.

## Network use

Only when you ask: quote search (animechan.io, 100 requests a day,
and yurippe.vercel.app), artwork (wallhaven.cc,
safebooru.org and anilist.co) and reading from a web address.

## Test

```powershell
cd src-tauri
cargo test
```

Two extra tests are ignored by default: a real OCR run (set `AQM_TEST_IMAGE`) and a live
check of the online services. Run them with `cargo test -- --include-ignored`.

## Credits

- Text recognition: PaddleOCR PP-OCRv5 mobile models (Apache License 2.0), run through
  [oar-ocr](https://github.com/GreatV/oar-ocr) and ONNX Runtime.
- Quotes: [Animechan](https://animechan.io) and [Yurippe](https://yurippe.vercel.app).
- Artwork: [AniList](https://anilist.co), [Wallhaven](https://wallhaven.cc) and
  [Safebooru](https://safebooru.org).
- The anime artwork in the screenshots belongs to its artists and rights holders.
