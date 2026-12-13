//! Image intake: validate, de-duplicate, store, thumbnail and read.

use crate::db::{Db, Quote, Result};
use crate::{ocr, text};
use image::DynamicImage;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

pub const MAX_BYTES: u64 = 30 * 1024 * 1024;
const EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp"];

pub struct Library {
    pub dir: PathBuf,
    db: Mutex<Db>,
}

pub enum Added {
    New(i64),
    /// The picture is already in the library, under this quote.
    Duplicate(i64),
}

pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Expands folders into the images inside them (including sub-folders).
pub fn collect(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack: Vec<(PathBuf, u8)> = paths.iter().map(|p| (p.clone(), 0)).collect();
    while let Some((path, depth)) = stack.pop() {
        if path.is_dir() {
            if depth < 6 {
                if let Ok(entries) = fs::read_dir(&path) {
                    stack.extend(entries.flatten().map(|e| (e.path(), depth + 1)));
                }
            }
        } else if is_image(&path) {
            out.push(path);
        }
    }
    out.sort();
    out
}

impl Library {
    pub fn open(dir: PathBuf) -> Result<Self> {
        for sub in ["images", "thumbs"] {
            fs::create_dir_all(dir.join(sub)).map_err(|e| format!("Cannot create data folder: {e}"))?;
        }
        let db = Db::open(&dir.join("library.db"))?;
        Ok(Self { dir, db: Mutex::new(db) })
    }

    pub fn db(&self) -> MutexGuard<'_, Db> {
        self.db.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn image_path(&self, name: &str) -> PathBuf {
        self.dir.join("images").join(name)
    }

    /// Stores one image and reads its text. `seed` carries known fields
    /// (source URL, original name, or an already-written quote).
    pub fn add_image(&self, bytes: &[u8], mut seed: Quote, lang: &str) -> Result<Added> {
        if bytes.len() as u64 > MAX_BYTES {
            return Err("Image is larger than 30 MB.".into());
        }
        let hash = digest(bytes);
        if let Some(id) = self.db().id_by_hash(&hash)? {
            return Ok(Added::Duplicate(id));
        }
        let (name, img) = self.store(bytes, &hash)?;

        if seed.quote.is_empty() {
            match ocr::read(&img, lang) {
                Ok(lines) => {
                    seed.raw_ocr = lines.join("\n");
                    let d = text::draft(&lines);
                    seed.quote = d.quote;
                    seed.character = d.character;
                    seed.anime = d.anime;
                }
                Err(e) => seed.ocr_error = e,
            }
        }
        seed.image = Some(name);
        seed.image_hash = Some(hash);
        let db = self.db();
        // Checked again: another import may have finished while OCR ran.
        if let Some(id) = db.id_by_hash(seed.image_hash.as_deref().unwrap_or_default())? {
            return Ok(Added::Duplicate(id));
        }
        db.insert(&seed).map(Added::New)
    }

    /// Writes a picture and its thumbnail, named after its contents.
    fn store(&self, bytes: &[u8], hash: &str) -> Result<(String, DynamicImage)> {
        let format = image::guess_format(bytes).map_err(|_| "Not a supported image.".to_string())?;
        let img = image::load_from_memory(bytes).map_err(|e| format!("Cannot open image: {e}"))?;
        let ext = format.extensions_str().first().copied().unwrap_or("img");
        let name = format!("{hash}.{ext}");

        fs::write(self.image_path(&name), bytes).map_err(|e| format!("Cannot save image: {e}"))?;
        img.thumbnail(520, 520)
            .to_rgb8()
            .save(self.dir.join("thumbs").join(format!("{hash}.jpg")))
            .map_err(|e| format!("Cannot save thumbnail: {e}"))?;
        Ok((name, img))
    }

    /// Removes a picture once no quote uses it any more.
    fn discard(&self, name: &str) -> Result<()> {
        if !self.db().file_in_use(name)? {
            let _ = fs::remove_file(self.image_path(name));
            if let Some((stem, _)) = name.split_once('.') {
                let _ = fs::remove_file(self.dir.join("thumbs").join(format!("{stem}.jpg")));
            }
        }
        Ok(())
    }

    /// Gives a quote a picture, or takes it away with `None`.
    pub fn set_art(&self, id: i64, bytes: Option<&[u8]>, source: &str) -> Result<()> {
        let old = self.db().get(id)?.art;
        let new = match bytes {
            Some(bytes) if bytes.len() as u64 > MAX_BYTES => return Err("Image is larger than 30 MB.".into()),
            Some(bytes) => Some(self.store(bytes, &digest(bytes))?.0),
            None => None,
        };
        self.db().set_art(id, new.as_deref(), source)?;
        old.map_or(Ok(()), |name| self.discard(&name))
    }

    pub fn reread(&self, id: i64, lang: &str) -> Result<Quote> {
        let q = self.db().get(id)?;
        let name = q.image.ok_or("This quote has no image.")?;
        let img = image::open(self.image_path(&name)).map_err(|e| format!("Cannot open image: {e}"))?;
        let lines = ocr::read(&img, lang)?;
        let d = text::draft(&lines);
        let db = self.db();
        db.set_ocr(id, &lines.join("\n"), &d.quote, "")?;
        db.get(id)
    }

    pub fn delete(&self, id: i64) -> Result<()> {
        let files = self.db().delete(id)?;
        files.iter().try_for_each(|name| self.discard(name))
    }
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_artwork_survives_until_the_last_quote_goes() {
        let dir = std::env::temp_dir().join(format!("aqm-art-{}", std::process::id()));
        let lib = Library::open(dir.clone()).unwrap();
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(8, 8).write_to(&mut png, image::ImageFormat::Png).unwrap();
        // Separate statements: each call locks the database.
        let a = lib.db().insert(&Quote::default()).unwrap();
        let b = lib.db().insert(&Quote::default()).unwrap();
        lib.set_art(a, Some(png.get_ref()), "here").unwrap();
        lib.set_art(b, Some(png.get_ref()), "here").unwrap();
        let files = || fs::read_dir(dir.join("images")).unwrap().count();
        lib.delete(a).unwrap();
        assert_eq!(files(), 1);
        lib.set_art(b, None, "").unwrap();
        assert_eq!(files(), 0);
        drop(lib);
        let _ = fs::remove_dir_all(dir);
    }

    /// Real end-to-end check of the built-in OCR on a rendered image.
    /// `AQM_TEST_IMAGE` must point at an image containing the sample sentence.
    #[test]
    #[ignore]
    fn reads_a_real_image_once() {
        let path = std::env::var("AQM_TEST_IMAGE").expect("set AQM_TEST_IMAGE");
        let dir = std::env::temp_dir().join(format!("aqm-test-{}", std::process::id()));
        let lib = Library::open(dir.clone()).unwrap();
        let bytes = fs::read(path).unwrap();
        let Added::New(id) = lib.add_image(&bytes, Quote::default(), "").unwrap() else {
            panic!("first import is new")
        };
        let q = lib.db().get(id).unwrap();
        println!("{q:#?}");
        assert!(q.quote.contains("never give up"), "got: {}", q.quote);
        assert_eq!(q.character, "Naruto Uzumaki");
        assert!(matches!(lib.add_image(&bytes, Quote::default(), "").unwrap(), Added::Duplicate(_)));
        lib.delete(id).unwrap();
        assert_eq!(fs::read_dir(dir.join("images")).unwrap().count(), 0);
        let _ = fs::remove_dir_all(dir);
    }
}
