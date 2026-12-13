//! SQLite storage. One row per quote; a row may have an image.

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub type Result<T> = std::result::Result<T, String>;

fn e(x: rusqlite::Error) -> String {
    format!("Database: {x}")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Quote {
    pub id: i64,
    pub image: Option<String>,
    pub image_hash: Option<String>,
    pub original_name: String,
    pub source_url: String,
    pub raw_ocr: String,
    pub quote: String,
    pub character: String,
    pub anime: String,
    pub tags: String,
    pub favorite: bool,
    pub status: String,
    pub ocr_error: String,
    pub created_at: String,
    /// Picture chosen to go with the quote, separate from the image it was read from.
    pub art: Option<String>,
    pub art_source: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Filter {
    pub search: String,
    pub status: String,
    pub anime: String,
    pub favorite: bool,
    pub sort: String,
}

#[derive(Serialize)]
pub struct Stats {
    pub total: i64,
    pub pending: i64,
    pub approved: i64,
    pub rejected: i64,
    pub favorite: i64,
    pub animes: Vec<(String, i64)>,
    pub characters: Vec<String>,
}

const COLS: &str = "id, image, image_hash, original_name, source_url, raw_ocr, quote, character, anime, tags, favorite, status, ocr_error, created_at, art, art_source";

fn from_row(r: &Row) -> rusqlite::Result<Quote> {
    Ok(Quote {
        id: r.get(0)?,
        image: r.get(1)?,
        image_hash: r.get(2)?,
        original_name: r.get(3)?,
        source_url: r.get(4)?,
        raw_ocr: r.get(5)?,
        quote: r.get(6)?,
        character: r.get(7)?,
        anime: r.get(8)?,
        tags: r.get(9)?,
        favorite: r.get(10)?,
        status: r.get(11)?,
        ocr_error: r.get(12)?,
        created_at: r.get(13)?,
        art: r.get(14)?,
        art_source: r.get(15)?,
    })
}

pub struct Db(Connection);

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path).map_err(e)?)
    }

    fn init(c: Connection) -> Result<Self> {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS quotes (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                image TEXT,
                image_hash TEXT UNIQUE,
                original_name TEXT NOT NULL DEFAULT '',
                source_url TEXT NOT NULL DEFAULT '',
                raw_ocr TEXT NOT NULL DEFAULT '',
                quote TEXT NOT NULL DEFAULT '',
                character TEXT NOT NULL DEFAULT '',
                anime TEXT NOT NULL DEFAULT '',
                tags TEXT NOT NULL DEFAULT '',
                favorite INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','approved','rejected')),
                ocr_error TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
            );",
        )
        .map_err(e)?;
        // Libraries made before artwork existed gain the two columns.
        let has_art: bool = c
            .query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('quotes') WHERE name='art')", [], |r| r.get(0))
            .map_err(e)?;
        if !has_art {
            c.execute_batch(
                "ALTER TABLE quotes ADD COLUMN art TEXT;
                 ALTER TABLE quotes ADD COLUMN art_source TEXT NOT NULL DEFAULT '';",
            )
            .map_err(e)?;
        }
        Ok(Self(c))
    }

    pub fn insert(&self, q: &Quote) -> Result<i64> {
        let status = if q.status.is_empty() { "pending" } else { &q.status };
        self.0
            .execute(
                "INSERT INTO quotes (image, image_hash, original_name, source_url, raw_ocr, quote, character, anime, tags, favorite, status, ocr_error)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
                params![q.image, q.image_hash, q.original_name, q.source_url, q.raw_ocr, q.quote, q.character, q.anime, q.tags, q.favorite, status, q.ocr_error],
            )
            .map_err(e)?;
        Ok(self.0.last_insert_rowid())
    }

    pub fn get(&self, id: i64) -> Result<Quote> {
        self.0
            .query_row(&format!("SELECT {COLS} FROM quotes WHERE id=?1"), [id], from_row)
            .optional()
            .map_err(e)?
            .ok_or_else(|| "That quote no longer exists.".into())
    }

    pub fn has_text(&self, text: &str) -> Result<bool> {
        Ok(self.id_by_text(text)?.is_some())
    }

    pub fn id_by_text(&self, text: &str) -> Result<Option<i64>> {
        self.0
            .query_row("SELECT id FROM quotes WHERE quote=?1 LIMIT 1", [text], |r| r.get(0))
            .optional()
            .map_err(e)
    }

    pub fn id_by_hash(&self, hash: &str) -> Result<Option<i64>> {
        self.0
            .query_row("SELECT id FROM quotes WHERE image_hash=?1", [hash], |r| r.get(0))
            .optional()
            .map_err(e)
    }

    pub fn list(&self, f: &Filter) -> Result<Vec<Quote>> {
        let like = format!(
            "%{}%",
            f.search.trim().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
        );
        let order = match f.sort.as_str() {
            "oldest" => "id ASC",
            "anime" => "anime COLLATE NOCASE, character COLLATE NOCASE, id",
            _ => "id DESC",
        };
        let sql = format!(
            "SELECT {COLS} FROM quotes WHERE
               (quote LIKE ?1 ESCAPE '\\' OR character LIKE ?1 ESCAPE '\\' OR anime LIKE ?1 ESCAPE '\\' OR tags LIKE ?1 ESCAPE '\\')
               AND (?2 = '' OR status = ?2)
               AND (?3 = '' OR anime = ?3)
               AND (?4 = 0 OR favorite = 1)
             ORDER BY {order}"
        );
        let mut st = self.0.prepare(&sql).map_err(e)?;
        let rows = st
            .query_map(params![like, f.status, f.anime, f.favorite], from_row)
            .map_err(e)?;
        rows.collect::<rusqlite::Result<_>>().map_err(e)
    }

    /// Saves the fields a person can edit.
    pub fn update(&self, q: &Quote) -> Result<()> {
        self.0
            .execute(
                "UPDATE quotes SET quote=?2, character=?3, anime=?4, tags=?5, favorite=?6, status=?7 WHERE id=?1",
                params![q.id, q.quote.trim(), q.character.trim(), q.anime.trim(), q.tags.trim(), q.favorite, q.status],
            )
            .map_err(e)?;
        Ok(())
    }

    pub fn set_ocr(&self, id: i64, raw: &str, quote: &str, error: &str) -> Result<()> {
        self.0
            .execute(
                "UPDATE quotes SET raw_ocr=?2, quote=?3, ocr_error=?4 WHERE id=?1",
                params![id, raw, quote, error],
            )
            .map_err(e)?;
        Ok(())
    }

    /// Removes a row and returns the files it used.
    pub fn delete(&self, id: i64) -> Result<Vec<String>> {
        let q = self.get(id)?;
        self.0.execute("DELETE FROM quotes WHERE id=?1", [id]).map_err(e)?;
        Ok(q.image.into_iter().chain(q.art).collect())
    }

    pub fn set_art(&self, id: i64, art: Option<&str>, source: &str) -> Result<()> {
        self.0
            .execute("UPDATE quotes SET art=?2, art_source=?3 WHERE id=?1", params![id, art, source])
            .map_err(e)?;
        Ok(())
    }

    pub fn file_in_use(&self, name: &str) -> Result<bool> {
        self.0
            .query_row("SELECT EXISTS(SELECT 1 FROM quotes WHERE image=?1 OR art=?1)", [name], |r| r.get(0))
            .map_err(e)
    }

    pub fn stats(&self) -> Result<Stats> {
        let (total, pending, approved, rejected, favorite) = self
            .0
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(status='pending'),0), COALESCE(SUM(status='approved'),0),
                        COALESCE(SUM(status='rejected'),0), COALESCE(SUM(favorite),0) FROM quotes",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .map_err(e)?;
        let mut st = self
            .0
            .prepare("SELECT anime, COUNT(*) FROM quotes WHERE anime<>'' GROUP BY anime ORDER BY anime COLLATE NOCASE")
            .map_err(e)?;
        let animes = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)?;
        let mut st = self
            .0
            .prepare("SELECT DISTINCT character FROM quotes WHERE character<>'' ORDER BY character COLLATE NOCASE")
            .map_err(e)?;
        let characters = st
            .query_map([], |r| r.get(0))
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)?;
        Ok(Stats { total, pending, approved, rejected, favorite, animes, characters })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_library_gains_art_columns() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE quotes (id INTEGER PRIMARY KEY, image TEXT, image_hash TEXT UNIQUE,
             original_name TEXT DEFAULT '', source_url TEXT DEFAULT '', raw_ocr TEXT DEFAULT '', quote TEXT DEFAULT '',
             character TEXT DEFAULT '', anime TEXT DEFAULT '', tags TEXT DEFAULT '', favorite INTEGER DEFAULT 0,
             status TEXT DEFAULT 'pending', ocr_error TEXT DEFAULT '', created_at TEXT DEFAULT '');
             INSERT INTO quotes (quote) VALUES ('Kept');",
        )
        .unwrap();
        let db = Db::init(c).unwrap();
        let q = db.get(1).unwrap();
        assert_eq!((q.quote.as_str(), q.art), ("Kept", None));
    }

    #[test]
    fn search_filter_and_duplicates() {
        let db = Db::init(Connection::open_in_memory().unwrap()).unwrap();
        let q = Quote {
            quote: "100% effort".into(),
            anime: "Haikyu".into(),
            image_hash: Some("abc".into()),
            ..Default::default()
        };
        let id = db.insert(&q).unwrap();
        assert_eq!(db.id_by_hash("abc").unwrap(), Some(id));
        assert!(db.insert(&q).is_err(), "same image twice");
        let find = |s: &str| db.list(&Filter { search: s.into(), ..Default::default() }).unwrap().len();
        assert_eq!(find("100%"), 1);
        assert_eq!(find("1_0"), 0, "wildcards are literal");
        assert_eq!(find("haik"), 1);
        assert_eq!(db.stats().unwrap().pending, 1);
        db.delete(id).unwrap();
        assert_eq!(db.stats().unwrap().total, 0);
    }
}
