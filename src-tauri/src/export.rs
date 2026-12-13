//! Export to JSON, CSV, Markdown or a ZIP with the images, plus import from
//! the original Python version.

use crate::db::{Quote, Result};
use crate::library::{Added, Library};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::Path;

fn io<E: std::fmt::Display>(e: E) -> String {
    format!("Export failed: {e}")
}

fn file_name(q: &Quote) -> String {
    if q.original_name.is_empty() {
        q.image.clone().unwrap_or_default()
    } else {
        q.original_name.clone()
    }
}

/// Keeps the old `{file_name, quote}` shape and adds the new fields.
pub fn to_json(quotes: &[Quote]) -> String {
    let rows: Vec<Value> = quotes
        .iter()
        .map(|q| {
            json!({
                "file_name": file_name(q), "quote": q.quote, "character": q.character,
                "anime": q.anime, "tags": q.tags, "favorite": q.favorite,
                "status": q.status, "source_url": q.source_url, "image": q.image,
                "artwork": q.art, "artwork_source": q.art_source,
            })
        })
        .collect();
    serde_json::to_string_pretty(&rows).unwrap_or_else(|_| "[]".into())
}

fn csv_cell(s: &str) -> String {
    // Stop spreadsheets from running text that looks like a formula.
    let guard = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) { "'" } else { "" };
    format!("\"{guard}{}\"", s.replace('"', "\"\""))
}

pub fn to_csv(quotes: &[Quote]) -> String {
    let mut out = String::from("\u{feff}quote,character,anime,tags,favorite,status,file_name,source_url\r\n");
    for q in quotes {
        let cells = [&q.quote, &q.character, &q.anime, &q.tags].map(|s| csv_cell(s));
        out.push_str(&format!(
            "{},{},{},{},{}\r\n",
            cells.join(","),
            q.favorite,
            q.status,
            csv_cell(&file_name(q)),
            csv_cell(&q.source_url)
        ));
    }
    out
}

pub fn to_markdown(quotes: &[Quote]) -> String {
    let mut sorted: Vec<&Quote> = quotes.iter().filter(|q| !q.quote.is_empty()).collect();
    sorted.sort_by_key(|q| (q.anime.to_lowercase(), q.id));
    let mut out = String::from("# Anime quotes\n");
    let mut current: Option<&str> = None;
    for q in sorted {
        if current != Some(q.anime.as_str()) {
            current = Some(&q.anime);
            let heading = if q.anime.is_empty() { "Unsorted" } else { &q.anime };
            out.push_str(&format!("\n## {heading}\n"));
        }
        out.push_str(&format!("\n> {}\n", q.quote.replace('\n', "\n> ")));
        if !q.character.is_empty() {
            out.push_str(&format!(">\n> — {}\n", q.character));
        }
    }
    out
}

pub fn write(lib: &Library, quotes: &[Quote], format: &str, path: &Path) -> Result<()> {
    match format {
        "json" => fs::write(path, to_json(quotes)).map_err(io),
        "csv" => fs::write(path, to_csv(quotes)).map_err(io),
        "md" => fs::write(path, to_markdown(quotes)).map_err(io),
        "zip" => {
            let mut zip = zip::ZipWriter::new(fs::File::create(path).map_err(io)?);
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file("quotes.json", options).map_err(io)?;
            zip.write_all(to_json(quotes).as_bytes()).map_err(io)?;
            let names: std::collections::BTreeSet<&str> = quotes.iter().flat_map(|q| [q.image.as_deref(), q.art.as_deref()]).flatten().collect();
            for name in names {
                if let Ok(bytes) = fs::read(lib.image_path(name)) {
                    // Images are already compressed.
                    zip.start_file(format!("images/{name}"), options.compression_method(zip::CompressionMethod::Stored))
                        .map_err(io)?;
                    zip.write_all(&bytes).map_err(io)?;
                }
            }
            zip.finish().map_err(io)?;
            Ok(())
        }
        _ => Err("Unknown export format.".into()),
    }
}

/// Reads rows from the old `quotes.db` or `quotes_export.json`.
fn legacy_rows(path: &Path) -> Result<Vec<(String, String)>> {
    let bad = |e: &dyn std::fmt::Display| format!("Cannot read old library: {e}");
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")) {
        let text = fs::read_to_string(path).map_err(|e| bad(&e))?;
        let rows: Vec<Value> = serde_json::from_str(&text).map_err(|e| bad(&e))?;
        let get = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
        return Ok(rows.iter().map(|v| (get(v, "file_name"), get(v, "quote"))).collect());
    }
    let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| bad(&e))?;
    let mut st = c.prepare("SELECT COALESCE(file_name,''), COALESCE(quote,'') FROM quotes").map_err(|e| bad(&e))?;
    let rows = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| bad(&e))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| bad(&e))?;
    Ok(rows)
}

/// Returns (added, skipped). Images are picked up from a `downloads` folder
/// next to the old file, or from the same folder.
pub fn import_legacy(lib: &Library, path: &Path) -> Result<(usize, usize)> {
    let folder = path.parent().unwrap_or(Path::new("."));
    let (mut added, mut skipped) = (0, 0);
    for (name, quote) in legacy_rows(path)? {
        let quote = quote.trim().to_string();
        // The old app stored OCR failures as quotes.
        if quote.is_empty() || quote.starts_with("Error:") || lib.db().has_text(&quote)? {
            skipped += 1;
            continue;
        }
        let seed = Quote { quote, original_name: name.clone(), ..Default::default() };
        // Only a plain file name is followed, never a path from the old data.
        let image = Path::new(&name)
            .file_name()
            .and_then(|n| [folder.join("downloads").join(n), folder.join(n)].into_iter().find(|p| p.is_file()));
        match image.and_then(|p| fs::read(p).ok()) {
            Some(bytes) => match lib.add_image(&bytes, seed.clone(), "") {
                Ok(Added::New(_)) => added += 1,
                // Same picture under another quote: keep the text without it.
                Ok(Added::Duplicate(_)) | Err(_) => {
                    lib.db().insert(&seed)?;
                    added += 1;
                }
            },
            None => {
                lib.db().insert(&seed)?;
                added += 1;
            }
        }
    }
    Ok((added, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(quote: &str) -> Quote {
        Quote { quote: quote.into(), character: "A".into(), ..Default::default() }
    }

    #[test]
    fn csv_is_escaped_and_formula_safe() {
        let csv = to_csv(&[q("=1+1"), q("say \"hi\", ok")]);
        assert!(csv.contains("\"'=1+1\""));
        assert!(csv.contains("\"say \"\"hi\"\", ok\""));
    }

    #[test]
    fn writes_every_format_and_zips_images() {
        let dir = std::env::temp_dir().join(format!("aqm-export-{}", std::process::id()));
        let lib = Library::open(dir.clone()).unwrap();
        fs::write(lib.image_path("x.png"), b"pixels").unwrap();
        let quotes = [Quote { image: Some("x.png".into()), ..q("Onward") }];
        for format in ["json", "csv", "md", "zip"] {
            let path = dir.join(format!("out.{format}"));
            write(&lib, &quotes, format, &path).unwrap();
            assert!(fs::metadata(path).unwrap().len() > 0);
        }
        let mut zip = zip::ZipArchive::new(fs::File::open(dir.join("out.zip")).unwrap()).unwrap();
        assert!(zip.by_name("quotes.json").is_ok());
        assert!(zip.by_name("images/x.png").is_ok());
        drop((zip, lib));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn imports_old_database_with_nulls_and_images() {
        let dir = std::env::temp_dir().join(format!("aqm-olddb-{}", std::process::id()));
        let lib = Library::open(dir.join("new")).unwrap();
        fs::create_dir_all(dir.join("downloads")).unwrap();
        image::RgbImage::new(40, 40).save(dir.join("downloads/000001.png")).unwrap();
        let old = dir.join("quotes.db");
        let c = Connection::open(&old).unwrap();
        c.execute_batch(
            "CREATE TABLE quotes (file_name TEXT, quote TEXT);
             INSERT INTO quotes VALUES ('000001.png','Keep going'), ('000001.png','Keep going'),
               (NULL,'No file'), ('2.png',NULL), ('3.png','Error: boom');",
        )
        .unwrap();
        drop(c);
        assert_eq!(import_legacy(&lib, &old).unwrap(), (2, 3));
        let rows = lib.db().list(&Default::default()).unwrap();
        assert_eq!(rows.iter().filter(|q| q.image.is_some()).count(), 1);
        drop(lib);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn imports_old_json_once_and_skips_errors() {
        let dir = std::env::temp_dir().join(format!("aqm-legacy-{}", std::process::id()));
        let lib = Library::open(dir.clone()).unwrap();
        let old = dir.join("quotes_export.json");
        fs::write(&old, r#"[{"file_name":"1.jpg","quote":"Keep going"},{"file_name":"2.jpg","quote":"Error: boom"}]"#).unwrap();
        assert_eq!(import_legacy(&lib, &old).unwrap(), (1, 1));
        assert_eq!(import_legacy(&lib, &old).unwrap(), (0, 2));
        drop(lib);
        let _ = fs::remove_dir_all(dir);
    }
}
