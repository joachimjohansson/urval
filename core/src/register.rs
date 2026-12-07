//! Bildregistret: all metadata om alla bilder i en egen SQLite-fil utanför programdata
//! (docs/superpowers/specs/2026-12-07-bildregister-design.md). Bildfilerna är facit; registret ska aldrig tappa
//! något som skrivits in: en äldre kopia fyller bara luckor, en försvunnen katalog tömmer ingenting, och det
//! som skrivs över sparas i `history`.
pub mod scan;

use crate::fields::TEXT_FIELDS;
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Saknad nyckel = källan vet inte; tom sträng = fältet är tomt där.
pub type Fields = BTreeMap<String, String>;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Source {
    Catalog,
    Sidecar,
    Embedded,
}

/// En fil så som den såg ut när mappen lästes.
#[derive(Debug, Clone)]
pub struct Seen {
    /// `volume::identity`: volymens serienummer och sökvägen inom volymen.
    pub volume: String,
    pub path: String,
    pub name: String,
    /// Filnamnet före eventuellt namnbyte.
    pub original: String,
    pub size: i64,
    pub mtime_ns: i64,
    pub sidecar_mtime_ns: i64,
    pub capture_ns: i64,
    pub estimated: bool,
    pub make: String,
    pub model: String,
    pub serial: String,
    pub video: bool,
    /// Samma värde = samma bild (RAW+JPEG).
    pub unit: Option<String>,
    pub source: Source,
    /// Får ett tomt värde härifrån rensa registrets?
    pub authoritative: bool,
    pub fields: Fields,
}

/// Registrets fält: betyg, färg, Vald/Avvisad och alla textfält.
pub fn keys() -> impl Iterator<Item = &'static str> {
    ["rating", "color", "flag"].into_iter().chain(TEXT_FIELDS.iter().map(|f| f.key))
}

/// `FU_REGISTER`, annars `%USERPROFILE%\Urval-register` (utanför programdata, så att avinstallationen inte rör det).
pub fn dir() -> PathBuf {
    if let Some(d) = std::env::var_os("FU_REGISTER") {
        return d.into();
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    home.join("Urval-register")
}

const DB: &str = "register.db";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS image (
    id         INTEGER PRIMARY KEY,
    capture_ns INTEGER NOT NULL,
    estimated  INTEGER NOT NULL,
    make       TEXT NOT NULL,
    model      TEXT NOT NULL,
    serial     TEXT NOT NULL,
    video      INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS location (
    volume     TEXT NOT NULL,
    path       TEXT NOT NULL,
    image_id   INTEGER NOT NULL REFERENCES image(id),
    name       TEXT NOT NULL,
    original   TEXT NOT NULL,
    stem       TEXT NOT NULL,
    size       INTEGER NOT NULL,
    mtime_ns   INTEGER NOT NULL,
    sidecar_mtime_ns INTEGER NOT NULL,
    capture_ns INTEGER NOT NULL,
    estimated  INTEGER NOT NULL,
    make       TEXT NOT NULL,
    model      TEXT NOT NULL,
    serial     TEXT NOT NULL,
    video      INTEGER NOT NULL,
    unit       TEXT,
    kind       TEXT NOT NULL,
    missing    INTEGER NOT NULL DEFAULT 0,
    seen       TEXT NOT NULL,
    PRIMARY KEY (volume, path)
);
CREATE INDEX IF NOT EXISTS location_identity ON location (stem, serial);
CREATE INDEX IF NOT EXISTS location_unit ON location (unit);
CREATE INDEX IF NOT EXISTS location_image ON location (image_id);
CREATE TABLE IF NOT EXISTS history (
    image_id   INTEGER NOT NULL,
    field      TEXT NOT NULL,
    old        TEXT NOT NULL,
    new        TEXT NOT NULL,
    changed_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS root (
    volume    TEXT NOT NULL,
    path      TEXT NOT NULL,
    dir       TEXT NOT NULL,
    recursive INTEGER NOT NULL,
    PRIMARY KEY (volume, path)
);
CREATE TABLE IF NOT EXISTS setting (key TEXT PRIMARY KEY, value TEXT NOT NULL);
";

pub struct Register {
    c: Connection,
}

fn text<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

fn stem(name: &str) -> String {
    Path::new(name).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default()
}

impl Register {
    pub fn open(dir: &Path) -> Result<Register, String> {
        std::fs::create_dir_all(dir).map_err(text)?;
        let c = Connection::open(dir.join(DB)).map_err(text)?;
        c.busy_timeout(std::time::Duration::from_secs(30)).map_err(text)?;
        c.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA user_version = 1;").map_err(text)?;
        c.execute_batch(SCHEMA).map_err(text)?;
        let have: BTreeSet<String> = c.prepare("SELECT name FROM pragma_table_info('image')").and_then(|mut s| s.query_map([], |r| r.get(0))?.collect()).map_err(text)?;
        for k in keys().filter(|k| !have.contains(*k)) {
            c.execute_batch(&format!("ALTER TABLE image ADD COLUMN {k} TEXT NOT NULL DEFAULT ''")).map_err(text)?;
        }
        Ok(Register { c })
    }

    /// Slår ihop inlästa filer med registret. Returnerar antalet filer som ändrade något.
    pub fn apply(&mut self, seen: &[Seen]) -> Result<usize, String> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let tx = self.c.transaction().map_err(text)?;
        // Kända platser först, så att en ny fil i samma par hittar sin partners aktuella `unit`.
        let (mut known, mut new) = (vec![], vec![]);
        for s in seen {
            let at: Option<(i64, String)> = tx
                .query_row("SELECT image_id, seen FROM location WHERE volume = ?1 AND path = ?2", params![s.volume, s.path], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()
                .map_err(text)?;
            match at {
                Some((image, prev)) => known.push((s, image, serde_json::from_str::<Fields>(&prev).unwrap_or_default())),
                None => new.push(s),
            }
        }
        let mut changes = 0;
        for (s, image, mut prev) in known {
            let mut changed = false;
            for (key, value) in &s.fields {
                let old = prev.get(key);
                if old == Some(value)
                    || (value.is_empty() && (old.is_none() || !s.authoritative))
                    || (key == "flag" && value.is_empty() && old.is_some_and(|o| o == "pick") && s.source != Source::Catalog)
                {
                    continue;
                }
                changed |= set(&tx, image, key, value, false, now)?;
                prev.insert(key.clone(), value.clone());
            }
            changed |= put_location(&tx, s, image, &prev)?;
            changes += changed as usize;
        }
        for s in new {
            let image = match find(&tx, s)? {
                Some(id) => id,
                None => {
                    tx.execute(
                        "INSERT INTO image (capture_ns, estimated, make, model, serial, video) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![s.capture_ns, s.estimated, s.make, s.model, s.serial, s.video],
                    )
                    .map_err(text)?;
                    tx.last_insert_rowid()
                }
            };
            tx.execute("UPDATE image SET serial = ?1 WHERE id = ?2 AND serial = ''", params![s.serial, image]).map_err(text)?;
            for (key, value) in s.fields.iter().filter(|(_, v)| !v.is_empty()) {
                set(&tx, image, key, value, true, now)?;
            }
            put_location(&tx, s, image, &s.fields)?;
            changes += 1;
        }
        tx.commit().map_err(text)?;
        Ok(changes)
    }

    pub fn images(&self) -> Result<usize, String> {
        self.c.query_row("SELECT count(*) FROM image", [], |r| r.get::<_, i64>(0)).map(|n| n as usize).map_err(text)
    }

    /// Bilden på en plats: (id, ifyllda fält).
    pub fn image(&self, volume: &str, path: &str) -> Result<Option<(i64, Fields)>, String> {
        let id: Option<i64> = self.c.query_row("SELECT image_id FROM location WHERE volume = ?1 AND path = ?2", params![volume, path], |r| r.get(0)).optional().map_err(text)?;
        let Some(id) = id else { return Ok(None) };
        let sql = format!("SELECT {} FROM image WHERE id = ?1", keys().collect::<Vec<_>>().join(", "));
        let f = self
            .c
            .query_row(&sql, [id], |r| keys().enumerate().map(|(i, k)| Ok((k.to_string(), r.get::<_, String>(i)?))).collect::<rusqlite::Result<Fields>>())
            .map_err(text)?;
        Ok(Some((id, f.into_iter().filter(|(_, v)| !v.is_empty()).collect())))
    }

    /// Överskrivna värden: (fält, gammalt, nytt), äldst först.
    pub fn history(&self) -> Result<Vec<(String, String, String)>, String> {
        self.c
            .prepare("SELECT field, old, new FROM history ORDER BY rowid")
            .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect())
            .map_err(text)
    }
}

/// Bilden som en ny plats hör till: partnern i samma par, annars samma tid, kamera (serienummer) och
/// ursprungliga namn. Saknas tid eller serienummer blir det hellre två poster än att olika bilder slås ihop.
fn find(tx: &Transaction, s: &Seen) -> Result<Option<i64>, String> {
    if let Some(unit) = &s.unit {
        let id = tx.query_row("SELECT image_id FROM location WHERE unit = ?1 LIMIT 1", [unit], |r| r.get(0)).optional().map_err(text)?;
        if id.is_some() {
            return Ok(id);
        }
    }
    if s.estimated || s.serial.is_empty() {
        return Ok(None);
    }
    tx.query_row(
        "SELECT image_id FROM location WHERE stem = ?1 AND serial = ?2 AND video = ?3 AND estimated = 0 AND capture_ns / 1000000000 = ?4 / 1000000000 LIMIT 1",
        params![stem(&s.original), s.serial, s.video, s.capture_ns],
        |r| r.get(0),
    )
    .optional()
    .map_err(text)
}

/// Sätter ett fält på en bild; ett överskrivet värde sparas i historiken.
fn set(tx: &Transaction, image: i64, key: &str, value: &str, only_if_empty: bool, now: i64) -> Result<bool, String> {
    if !keys().any(|k| k == key) {
        return Ok(false);
    }
    let old: String = tx.query_row(&format!("SELECT {key} FROM image WHERE id = ?1"), [image], |r| r.get(0)).map_err(text)?;
    if old == value || (only_if_empty && !old.is_empty()) {
        return Ok(false);
    }
    if !old.is_empty() {
        tx.execute("INSERT INTO history (image_id, field, old, new, changed_at) VALUES (?1, ?2, ?3, ?4, ?5)", params![image, key, old, value, now]).map_err(text)?;
    }
    tx.execute(&format!("UPDATE image SET {key} = ?1 WHERE id = ?2"), params![value, image]).map_err(text)?;
    Ok(true)
}

/// Sparar platsen. Returnerar om något hos platsen ändrades.
fn put_location(tx: &Transaction, s: &Seen, image: i64, seen: &Fields) -> Result<bool, String> {
    let kind = format!("{:?}", s.source);
    let seen = serde_json::to_string(seen).map_err(text)?;
    tx.execute(
        "INSERT INTO location (volume, path, image_id, name, original, stem, size, mtime_ns, sidecar_mtime_ns, capture_ns, estimated, make, model, serial, video, unit, kind, missing, seen)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, 0, ?18)
         ON CONFLICT (volume, path) DO UPDATE SET name = ?4, original = ?5, stem = ?6, size = ?7, mtime_ns = ?8, sidecar_mtime_ns = ?9,
             capture_ns = ?10, estimated = ?11, make = ?12, model = ?13, serial = ?14, video = ?15, unit = ?16, kind = ?17, missing = 0, seen = ?18
         WHERE name != ?4 OR original != ?5 OR size != ?7 OR mtime_ns != ?8 OR sidecar_mtime_ns != ?9 OR unit IS NOT ?16 OR kind != ?17 OR missing != 0 OR seen != ?18",
        params![s.volume, s.path, image, s.name, s.original, stem(&s.original), s.size, s.mtime_ns, s.sidecar_mtime_ns, s.capture_ns, s.estimated, s.make, s.model, s.serial, s.video, s.unit, kind, seen],
    )
    .map(|n| n > 0)
    .map_err(text)
}
