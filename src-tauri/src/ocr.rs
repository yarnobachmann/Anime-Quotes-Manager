//! Offline OCR. PaddleOCR models built into the program read English and most
//! Latin lettering; the engine built into Windows covers other languages.

use image::{imageops::FilterType, DynamicImage, RgbImage};
use oar_ocr::oarocr::{OAROCRBuilder, OAROCR};
use std::sync::OnceLock;
use windows::core::HSTRING;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

fn err(e: windows::core::Error) -> String {
    format!("Windows OCR: {}", e.message())
}

/// Installed OCR languages as (tag, display name).
pub fn languages() -> Vec<(String, String)> {
    let Ok(list) = OcrEngine::AvailableRecognizerLanguages() else {
        return Vec::new();
    };
    list.into_iter()
        .filter_map(|l| Some((l.LanguageTag().ok()?.to_string(), l.DisplayName().ok()?.to_string())))
        .collect()
}

fn engine(lang: &str) -> Result<OcrEngine, String> {
    if !lang.is_empty() {
        let language = Language::CreateLanguage(&HSTRING::from(lang)).map_err(err)?;
        if let Ok(e) = OcrEngine::TryCreateFromLanguage(&language) {
            return Ok(e);
        }
    }
    OcrEngine::TryCreateFromUserProfileLanguages()
        .map_err(|_| "No Windows OCR language is installed. Add one under Settings > Time & language.".into())
}

fn recognise(engine: &OcrEngine, img: &DynamicImage) -> Result<Vec<String>, String> {
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut bgra = rgba.into_raw();
    for px in bgra.chunks_exact_mut(4) {
        // Flatten transparency onto white, then swap to BGRA.
        let a = px[3] as u32;
        for c in &mut px[..3] {
            *c = ((*c as u32 * a + 255 * (255 - a)) / 255) as u8;
        }
        px[3] = 255;
        px.swap(0, 2);
    }
    let writer = DataWriter::new().map_err(err)?;
    writer.WriteBytes(&bgra).map_err(err)?;
    let buffer = writer.DetachBuffer().map_err(err)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, w as i32, h as i32)
        .map_err(err)?;
    let result = engine.RecognizeAsync(&bitmap).map_err(err)?.get().map_err(err)?;
    let mut lines = Vec::new();
    for line in result.Lines().map_err(err)? {
        lines.push(line.Text().map_err(err)?.to_string());
    }
    Ok(lines)
}

fn letters(lines: &[String]) -> usize {
    lines.iter().flat_map(|l| l.chars()).filter(|c| c.is_alphanumeric()).count()
}

/// Loaded on first use and then kept, as loading takes a moment.
fn paddle() -> Result<&'static OAROCR, String> {
    static ENGINE: OnceLock<Result<OAROCR, String>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            OAROCRBuilder::new(
                include_bytes!("../models/pp-ocrv5_mobile_det.onnx").as_slice(),
                include_bytes!("../models/en_pp-ocrv5_mobile_rec.onnx").as_slice(),
                "",
            )
            .character_dict_content(include_str!("../models/ppocrv5_en_dict.txt"))
            .build()
            .map_err(|e| format!("Text reader could not start: {e}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// A recognised piece of text and where it sits.
struct Piece {
    left: f32,
    middle: f32,
    height: f32,
    text: String,
}

/// Puts pieces in reading order, joining those that share a line.
fn into_lines(mut pieces: Vec<Piece>) -> Vec<String> {
    pieces.sort_by(|a, b| a.middle.total_cmp(&b.middle));
    let mut rows: Vec<Vec<Piece>> = Vec::new();
    for piece in pieces {
        match rows.last_mut() {
            Some(row) if (piece.middle - row[0].middle).abs() < 0.5 * piece.height.min(row[0].height) => row.push(piece),
            _ => rows.push(vec![piece]),
        }
    }
    rows.into_iter()
        .map(|mut row| {
            row.sort_by(|a, b| a.left.total_cmp(&b.left));
            row.into_iter().map(|p| p.text).collect::<Vec<_>>().join(" ")
        })
        .collect()
}

/// Transparent areas become white, so dark lettering stays visible.
fn flatten(img: &DynamicImage) -> RgbImage {
    let rgba = img.to_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let mix = |c: u8| ((c as u32 * a as u32 + 255 * (255 - a as u32)) / 255) as u8;
        image::Rgb([mix(r), mix(g), mix(b)])
    })
}

fn read_paddle(img: &DynamicImage) -> Result<Vec<String>, String> {
    let results = paddle()?
        .predict(vec![flatten(img)])
        .map_err(|e| format!("Text reading failed: {e}"))?;
    let pieces = results
        .iter()
        .flat_map(|page| &page.text_regions)
        .filter_map(|region| {
            let (text, score) = region.text_with_confidence()?;
            let b = &region.bounding_box;
            (score >= 0.5).then(|| Piece {
                left: b.x_min(),
                middle: (b.y_min() + b.y_max()) / 2.0,
                height: b.y_max() - b.y_min(),
                text: text.to_string(),
            })
        })
        .collect();
    Ok(into_lines(pieces))
}

/// Returns the recognised lines. An empty `lang` uses the built-in models;
/// a language tag uses Windows, where small images are enlarged and an
/// inverted pass is tried when little text is found.
pub fn read(img: &DynamicImage, lang: &str) -> Result<Vec<String>, String> {
    if lang.is_empty() {
        return read_paddle(img);
    }
    let engine = engine(lang)?;
    let max = OcrEngine::MaxImageDimension().map_err(err)?.min(4000);
    let longest = img.width().max(img.height()).max(1);
    let target = if longest < 1600 { (longest * 2).min(max) } else { longest.min(max) };
    let scaled = if target == longest {
        img.clone()
    } else {
        img.resize(target, target, FilterType::CatmullRom)
    };

    let first = recognise(&engine, &scaled)?;
    if letters(&first) >= 24 {
        return Ok(first);
    }
    let mut inverted = scaled.grayscale();
    inverted.invert();
    let second = recognise(&engine, &inverted)?;
    Ok(if letters(&second) > letters(&first) { second } else { first })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_pieces_by_line_then_left_to_right() {
        let piece = |left, middle, text: &str| Piece { left, middle, height: 20.0, text: text.into() };
        let lines = into_lines(vec![piece(0.0, 50.0, "second"), piece(90.0, 12.0, "line"), piece(0.0, 10.0, "first")]);
        assert_eq!(lines, ["first line", "second"]);
    }
}
