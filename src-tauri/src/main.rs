#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod db;
mod export;
mod library;
mod ocr;
mod online;
mod text;

use base64::Engine;
use db::{Filter, Quote, Result, Stats};
use library::{Added, Library};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

type Lib<'a> = State<'a, Arc<Library>>;

/// Runs slow work (OCR, network, dialogs) away from the window thread.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| format!("Task failed: {e}"))?
}

#[derive(Serialize, Default)]
struct Report {
    added: usize,
    duplicates: usize,
    /// The quotes for the pictures that were given, new or not.
    ids: Vec<i64>,
    failed: Vec<String>,
}

#[derive(Serialize, Clone)]
struct Progress {
    done: usize,
    total: usize,
    name: String,
}

impl Report {
    fn take(&mut self, name: &str, result: Result<Added>) {
        match result {
            Ok(Added::New(id)) => {
                self.added += 1;
                self.ids.push(id);
            }
            Ok(Added::Duplicate(id)) => {
                self.duplicates += 1;
                self.ids.push(id);
            }
            Err(e) => self.failed.push(format!("{name}: {e}")),
        }
    }
}

#[tauri::command]
fn info(lib: Lib) -> serde_json::Value {
    serde_json::json!({ "dir": lib.dir, "languages": ocr::languages() })
}

#[tauri::command]
fn list(lib: Lib, filter: Filter) -> Result<Vec<Quote>> {
    lib.db().list(&filter)
}

#[tauri::command]
fn stats(lib: Lib) -> Result<Stats> {
    lib.db().stats()
}

#[tauri::command]
fn get(lib: Lib, id: i64) -> Result<Quote> {
    lib.db().get(id)
}

/// Saves a quote and returns its id. A new quote whose text is already saved
/// is left as it was.
#[tauri::command]
fn keep(lib: Lib, mut quote: Quote) -> Result<i64> {
    let db = lib.db();
    if quote.id == 0 {
        if let Some(id) = db.id_by_text(quote.quote.trim())? {
            if quote.favorite {
                db.update(&Quote { favorite: true, ..db.get(id)? })?;
            }
            return Ok(id);
        }
        quote.quote = quote.quote.trim().to_string();
        return db.insert(&quote);
    }
    db.update(&quote)?;
    Ok(quote.id)
}

#[tauri::command]
fn remove(lib: Lib, ids: Vec<i64>) -> Result<()> {
    ids.into_iter().try_for_each(|id| lib.delete(id))
}

#[tauri::command]
async fn pick(app: AppHandle, folder: bool) -> Result<Vec<PathBuf>> {
    blocking(move || {
        let dialog = app.dialog().file();
        let picked = if folder {
            dialog.blocking_pick_folder().map(|f| vec![f])
        } else {
            dialog
                .add_filter("Images", &["png", "jpg", "jpeg", "gif", "webp", "bmp"])
                .blocking_pick_files()
        };
        Ok(picked.unwrap_or_default().into_iter().filter_map(|f| f.into_path().ok()).collect())
    })
    .await
}

#[tauri::command]
async fn import_paths(app: AppHandle, lib: Lib<'_>, paths: Vec<PathBuf>, lang: String) -> Result<Report> {
    let lib = lib.inner().clone();
    blocking(move || {
        let files = library::collect(&paths);
        let mut report = Report::default();
        for (i, path) in files.iter().enumerate() {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let _ = app.emit("progress", Progress { done: i, total: files.len(), name: name.clone() });
            let result = match std::fs::metadata(path) {
                Ok(m) if m.len() > library::MAX_BYTES => Err("Image is larger than 30 MB.".into()),
                _ => std::fs::read(path).map_err(|e| e.to_string()).and_then(|bytes| {
                    let seed = Quote { original_name: name.clone(), ..Default::default() };
                    lib.add_image(&bytes, seed, &lang)
                }),
            };
            report.take(&name, result);
        }
        Ok(report)
    })
    .await
}

#[tauri::command]
async fn import_data(lib: Lib<'_>, data: String, name: String, lang: String) -> Result<Report> {
    let lib = lib.inner().clone();
    blocking(move || {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| "Pasted image could not be decoded.".to_string())?;
        let mut report = Report::default();
        let seed = Quote { original_name: name.clone(), ..Default::default() };
        report.take(&name, lib.add_image(&bytes, seed, &lang));
        Ok(report)
    })
    .await
}

#[derive(serde::Deserialize)]
struct Link {
    url: String,
    #[serde(default)]
    page: String,
}

#[tauri::command]
async fn import_urls(app: AppHandle, lib: Lib<'_>, links: Vec<Link>, lang: String) -> Result<Report> {
    let lib = lib.inner().clone();
    blocking(move || {
        let mut report = Report::default();
        let total = links.len();
        for (done, link) in links.into_iter().enumerate() {
            let tail = link.url.split(['?', '#']).next().unwrap_or_default();
            let name: String = tail.rsplit('/').next().unwrap_or_default().chars().take(80).collect();
            let _ = app.emit("progress", Progress { done, total, name: name.clone() });
            let result = online::download(&link.url).and_then(|bytes| {
                let source_url = if link.page.is_empty() { link.url.clone() } else { link.page };
                let seed = Quote { original_name: name.clone(), source_url, ..Default::default() };
                lib.add_image(&bytes, seed, &lang)
            });
            report.take(&name, result);
        }
        Ok(report)
    })
    .await
}

#[tauri::command]
async fn find_quotes(character: String, anime: String, page: u32) -> Result<online::Quotes> {
    blocking(move || online::quotes(&character, &anime, page)).await
}

#[tauri::command]
async fn random_quote() -> Result<Vec<online::Found>> {
    blocking(online::random_quote).await
}

#[tauri::command]
async fn find_art(character: String, anime: String, page: u32) -> Result<Vec<online::Art>> {
    blocking(move || online::artwork(&character, &anime, page)).await
}

fn decode(data: &str) -> Result<Vec<u8>> {
    base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|_| "The picture could not be decoded.".to_string())
}

fn data_url(bytes: &[u8]) -> Result<String> {
    let format = image::guess_format(bytes).map_err(|_| "Not a supported image.".to_string())?;
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(format!("data:{};base64,{data}", format.to_mime_type()))
}

/// Downloads a picture for the preview. Nothing is stored until it is kept.
#[tauri::command]
async fn fetch_picture(url: String) -> Result<String> {
    blocking(move || data_url(&online::download(&url)?)).await
}

#[tauri::command]
async fn set_art(lib: Lib<'_>, id: i64, data: String, source: String) -> Result<()> {
    let lib = lib.inner().clone();
    blocking(move || lib.set_art(id, Some(&decode(&data)?), &source)).await
}

#[tauri::command]
fn remove_art(lib: Lib, id: i64) -> Result<()> {
    lib.set_art(id, None, "")
}

#[tauri::command]
async fn reread(lib: Lib<'_>, id: i64, lang: String) -> Result<Quote> {
    let lib = lib.inner().clone();
    blocking(move || lib.reread(id, &lang)).await
}

/// The quote's stored picture as a data URL. `original` asks for the image the
/// text was read from instead of the chosen artwork.
#[tauri::command]
async fn image_data(lib: Lib<'_>, id: i64, original: bool) -> Result<String> {
    let lib = lib.inner().clone();
    blocking(move || {
        let q = lib.db().get(id)?;
        let name = if original { q.image } else { q.art.or(q.image) };
        let name = name.ok_or("This quote has no picture.")?;
        data_url(&std::fs::read(lib.image_path(&name)).map_err(|e| e.to_string())?)
    })
    .await
}

fn ask_save(app: &AppHandle, name: &str, ext: &str) -> Option<PathBuf> {
    app.dialog()
        .file()
        .set_file_name(name)
        .add_filter(ext.to_uppercase(), &[ext])
        .blocking_save_file()
        .and_then(|f| f.into_path().ok())
}

/// `scope` is "approved", "favorites" or "all". Returns the saved path.
#[tauri::command]
async fn export_library(app: AppHandle, lib: Lib<'_>, format: String, scope: String) -> Result<Option<PathBuf>> {
    let lib = lib.inner().clone();
    blocking(move || {
        let filter = Filter {
            status: if scope == "approved" { "approved".into() } else { String::new() },
            favorite: scope == "favorites",
            sort: "oldest".into(),
            ..Default::default()
        };
        let quotes = lib.db().list(&filter)?;
        if quotes.is_empty() {
            return Err("There are no quotes in that selection yet.".into());
        }
        if !["json", "csv", "md", "zip"].contains(&format.as_str()) {
            return Err("Unknown export format.".into());
        }
        let Some(path) = ask_save(&app, &format!("anime-quotes.{format}"), &format) else {
            return Ok(None);
        };
        export::write(&lib, &quotes, &format, &path)?;
        Ok(Some(path))
    })
    .await
}

#[tauri::command]
async fn save_card(app: AppHandle, data: String) -> Result<Option<PathBuf>> {
    blocking(move || {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| "Card could not be encoded.".to_string())?;
        let Some(path) = ask_save(&app, "quote-card.png", "png") else {
            return Ok(None);
        };
        std::fs::write(&path, bytes).map_err(|e| format!("Cannot save card: {e}"))?;
        Ok(Some(path))
    })
    .await
}

#[tauri::command]
async fn import_legacy(app: AppHandle, lib: Lib<'_>) -> Result<Option<(usize, usize)>> {
    let lib = lib.inner().clone();
    blocking(move || {
        let picked = app
            .dialog()
            .file()
            .add_filter("Old library (quotes.db or JSON)", &["db", "json"])
            .blocking_pick_file()
            .and_then(|f| f.into_path().ok());
        picked.map(|path| export::import_legacy(&lib, &path)).transpose()
    })
    .await
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let dir = match std::env::var_os("AQM_DATA_DIR") {
                Some(d) => PathBuf::from(d),
                None => app.path().app_data_dir()?,
            };
            let lib = Library::open(dir.clone())?;
            // The window may only load files from these two folders.
            app.asset_protocol_scope().allow_directory(dir.join("images"), false)?;
            app.asset_protocol_scope().allow_directory(dir.join("thumbs"), false)?;
            app.manage(Arc::new(lib));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            info, list, stats, get, keep, remove, pick, import_paths, import_data, import_urls,
            find_quotes, random_quote, find_art, fetch_picture, set_art, remove_art, reread,
            image_data, export_library, save_card, import_legacy
        ])
        .run(tauri::generate_context!())
        .expect("failed to start Anime Quote Manager");
}
