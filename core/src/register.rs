//! Bildregistret: all metadata om alla bilder i en egen SQLite-fil utanför programdata
//! (docs/superpowers/specs/2026-12-07-bildregister-design.md). Bildfilerna är facit; registret ska aldrig tappa
//! något som skrivits in: en äldre kopia fyller bara luckor, en försvunnen katalog tömmer ingenting, och det
//! som skrivs över sparas i `history`.
pub mod scan;

use crate::exiftool::ExifTool;
use crate::fields::TEXT_FIELDS;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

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
        let tx = self.c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(text)?;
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
        if changes > 0 {
            tx.execute(DIRTY, []).map_err(text)?;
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

    /// Tar med en mapp i registret. Täcks den redan händer ingenting; en känd mapp kan bli rekursiv.
    pub fn add_root(&mut self, dir: &Path, recursive: bool) -> Result<(), String> {
        let (volume, path) = crate::volume::identity(dir);
        let covered = self.roots()?.iter().any(|r| r.volume == volume && r.recursive && r.path != path && Path::new(&path).starts_with(&r.path));
        if !covered {
            self.c
                .execute(
                    "INSERT INTO root (volume, path, dir, recursive) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (volume, path) DO UPDATE SET dir = ?3, recursive = max(recursive, ?4)",
                    params![volume, path, dir.to_string_lossy(), recursive],
                )
                .map_err(text)?;
        }
        Ok(())
    }

    /// Slutar läsa mappen. Bilderna ligger kvar i registret.
    pub fn remove_root(&mut self, volume: &str, path: &str) -> Result<(), String> {
        self.c.execute("DELETE FROM root WHERE volume = ?1 AND path = ?2", [volume, path]).map(|_| ()).map_err(text)
    }

    pub fn roots(&self) -> Result<Vec<Root>, String> {
        let rows: Vec<(String, String, String, bool)> = self
            .c
            .prepare("SELECT volume, path, dir, recursive FROM root ORDER BY dir")
            .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect())
            .map_err(text)?;
        Ok(rows
            .into_iter()
            .map(|(volume, path, dir, recursive)| {
                let found = locate(&volume, &path, Path::new(&dir));
                Root { connected: found.is_some(), dir: found.unwrap_or_else(|| dir.into()), volume, path, recursive }
            })
            .collect())
    }

    /// Platserna direkt i en mapp, så som de såg ut förra gången.
    fn known(&self, volume: &str, folder: &str) -> Result<HashMap<String, Seen>, String> {
        let prefix = Path::new(folder).join("").to_string_lossy().into_owned();
        let mut s = self
            .c
            .prepare(
                "SELECT path, name, original, size, mtime_ns, sidecar_mtime_ns, capture_ns, estimated, make, model, serial, video, kind, seen
                 FROM location WHERE volume = ?1 AND path >= ?2 AND path < ?2 || char(1114111)",
            )
            .map_err(text)?;
        let rows = s
            .query_map([volume, prefix.as_str()], |r| {
                Ok(Seen {
                    volume: volume.to_string(),
                    path: r.get(0)?,
                    name: r.get(1)?,
                    original: r.get(2)?,
                    size: r.get(3)?,
                    mtime_ns: r.get(4)?,
                    sidecar_mtime_ns: r.get(5)?,
                    capture_ns: r.get(6)?,
                    estimated: r.get(7)?,
                    make: r.get(8)?,
                    model: r.get(9)?,
                    serial: r.get(10)?,
                    video: r.get(11)?,
                    unit: None,
                    source: match r.get::<_, String>(12)?.as_str() {
                        "Catalog" => Source::Catalog,
                        "Sidecar" => Source::Sidecar,
                        _ => Source::Embedded,
                    },
                    authoritative: false,
                    fields: serde_json::from_str(&r.get::<_, String>(13)?).unwrap_or_default(),
                })
            })
            .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
            .map_err(text)?;
        Ok(rows.into_iter().filter(|s| Path::new(&s.path).parent() == Some(Path::new(folder))).map(|s| (s.path.clone(), s)).collect())
    }

    /// Läser en mapp (och vid behov undermapparna) och markerar det som försvunnit. En mapp som inte går att
    /// läsa, eller ett avbrott, markerar ingenting som saknat.
    pub fn update(&mut self, dir: &Path, recursive: bool, et: &mut ExifTool, stop: &AtomicBool) -> Result<Report, String> {
        let mut rep = Report::default();
        let (volume, top) = crate::volume::identity(dir);
        let mut folders = vec![dir.to_path_buf()];
        let (mut present, mut failed) = (HashSet::new(), vec![]);
        while let Some(folder) = folders.pop() {
            if stop.load(Ordering::Relaxed) {
                return Ok(rep);
            }
            let path = crate::volume::identity(&folder).1;
            let listing = match scan::folder(&folder, et, &self.known(&volume, &path)?) {
                Ok(l) => l,
                Err(e) => {
                    rep.errors.push(e);
                    failed.push(path);
                    continue;
                }
            };
            rep.changed += self.apply(&listing.seen)?;
            rep.errors.extend(listing.errors);
            present.extend(listing.present);
            if recursive {
                folders.extend(listing.subfolders);
            }
        }
        if failed.contains(&top) {
            return Ok(rep);
        }
        let prefix = Path::new(&top).join("").to_string_lossy().into_owned();
        let old: Vec<String> = self
            .c
            .prepare("SELECT path FROM location WHERE volume = ?1 AND missing = 0 AND path >= ?2 AND path < ?2 || char(1114111)")
            .and_then(|mut s| s.query_map([&volume, &prefix], |r| r.get(0))?.collect())
            .map_err(text)?;
        let tx = self.c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(text)?;
        for p in old {
            let gone = !present.contains(&p)
                && (recursive || Path::new(&p).parent() == Some(Path::new(&top)))
                && !failed.iter().any(|f| Path::new(&p).starts_with(f));
            if gone {
                rep.missing += tx.execute("UPDATE location SET missing = 1 WHERE volume = ?1 AND path = ?2", [&volume, &p]).map_err(text)?;
            }
        }
        if rep.missing > 0 {
            tx.execute(DIRTY, []).map_err(text)?;
        }
        tx.commit().map_err(text)?;
        Ok(rep)
    }

    /// Molnmappen för ögonblicksbilderna; `FU_REGISTER_SYNC` går före (tester).
    pub fn sync_dir(&self) -> Option<PathBuf> {
        if let Some(d) = std::env::var_os("FU_REGISTER_SYNC") {
            return Some(d.into());
        }
        self.c.query_row("SELECT value FROM setting WHERE key = 'sync'", [], |r| r.get::<_, String>(0)).optional().ok().flatten().map(PathBuf::from)
    }

    /// Har något hänt sedan förra kopian, i registret eller i inställningarna?
    pub fn needs_copy(&self) -> bool {
        self.needs_copy_with(&settings())
    }

    pub fn needs_copy_with(&self, settings: &[(PathBuf, &str)]) -> bool {
        let get = |key: &str| self.c.query_row("SELECT value FROM setting WHERE key = ?1", [key], |r| r.get::<_, String>(0)).optional().ok().flatten();
        get("dirty").is_some() || get("copied-settings") != Some(fingerprint(settings))
    }

    pub fn set_sync_dir(&mut self, dir: Option<&Path>) -> Result<(), String> {
        self.c.execute(DIRTY, []).map_err(text)?;
        match dir {
            Some(d) => self.c.execute("INSERT OR REPLACE INTO setting (key, value) VALUES ('sync', ?1)", [d.to_string_lossy()]),
            None => self.c.execute("DELETE FROM setting WHERE key = 'sync'", []),
        }
        .map(|_| ())
        .map_err(text)
    }

    /// Allt i registret, en JSON-rad per bild: läsbart utan Urval och utan SQLite.
    pub fn jsonl(&self) -> Result<String, String> {
        let columns: Vec<&str> = ["id", "capture_ns", "estimated", "make", "model", "serial", "video"].into_iter().chain(keys()).collect();
        let sql = format!("SELECT {} FROM image ORDER BY id", columns.join(", "));
        let mut s = self.c.prepare(&sql).map_err(text)?;
        let mut locations = self.c.prepare("SELECT volume, path, name, size, missing FROM location WHERE image_id = ?1 ORDER BY volume, path").map_err(text)?;
        let mut history = self.c.prepare("SELECT field, old, new, changed_at FROM history WHERE image_id = ?1 ORDER BY rowid").map_err(text)?;
        let mut rows = s.query([]).map_err(text)?;
        let mut out = String::new();
        while let Some(r) = rows.next().map_err(text)? {
            let id: i64 = r.get(0).map_err(text)?;
            let ns: i64 = r.get(1).map_err(text)?;
            let mut o = json!({
                "time": crate::meta::format_ns(ns),
                "time_estimated": r.get::<_, bool>(2).map_err(text)?,
                "make": r.get::<_, String>(3).map_err(text)?,
                "model": r.get::<_, String>(4).map_err(text)?,
                "serial": r.get::<_, String>(5).map_err(text)?,
                "video": r.get::<_, bool>(6).map_err(text)?,
            });
            for (i, k) in keys().enumerate() {
                let v: String = r.get(7 + i).map_err(text)?;
                if !v.is_empty() {
                    o[k] = json!(v);
                }
            }
            o["files"] = locations
                .query_map([id], |r| Ok(json!({"volume": r.get::<_, String>(0)?, "path": r.get::<_, String>(1)?, "name": r.get::<_, String>(2)?, "size": r.get::<_, i64>(3)?, "missing": r.get::<_, bool>(4)?})))
                .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
                .map_err(text)?
                .into();
            let old = history
                .query_map([id], |r| Ok(json!({"field": r.get::<_, String>(0)?, "old": r.get::<_, String>(1)?, "new": r.get::<_, String>(2)?, "at": r.get::<_, i64>(3)?})))
                .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
                .map_err(text)?;
            if !old.is_empty() {
                o["history"] = old.into();
            }
            out.push_str(&o.to_string());
            out.push('\n');
        }
        Ok(out)
    }

    /// Skriver en daterad kopia av registret, textfilen och inställningarna till molnmappen. `false` när
    /// registret är tomt: ett nytt register får aldrig skriva över det som redan ligger där.
    pub fn snapshot(&self, to: &Path, computer: &str, today: &str) -> Result<bool, String> {
        self.snapshot_with(to, computer, today, &settings())
    }

    pub fn snapshot_with(&self, to: &Path, computer: &str, today: &str, settings: &[(PathBuf, &str)]) -> Result<bool, String> {
        if self.images()? == 0 {
            return Ok(false);
        }
        let dir = to.join(FOLDER);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let computer = crate::profile::ascii_name(computer);
        let conf = dir.join(format!("{computer}-{today}-inställningar"));
        for (from, name) in settings {
            copy_tree(from, &conf.join(name), false)?;
        }
        let tmp = dir.join(format!("{computer}.db.tmp"));
        std::fs::remove_file(&tmp).ok();
        self.c.execute("VACUUM INTO ?1", [tmp.to_string_lossy()]).map_err(text)?;
        replace(&tmp, &dir.join(format!("{computer}-{today}.db")))?;
        let tmp = dir.join(format!("{computer}.jsonl.tmp"));
        std::fs::write(&tmp, self.jsonl()?).map_err(|e| format!("{}: {e}", tmp.display()))?;
        replace(&tmp, &dir.join(format!("{computer}.jsonl")))?;
        let own: Vec<PathBuf> = snapshots(to).into_iter().filter(|p| parts(p).is_some_and(|(c, _)| c == computer)).collect();
        for old in own.iter().skip(KEEP) {
            std::fs::remove_file(old).ok();
            std::fs::remove_dir_all(old.with_file_name(format!("{}-inställningar", old.file_stem().unwrap_or_default().to_string_lossy()))).ok();
        }
        self.c.execute("DELETE FROM setting WHERE key = 'dirty'", []).map_err(text)?;
        self.c.execute("INSERT OR REPLACE INTO setting (key, value) VALUES ('copied-settings', ?1)", [fingerprint(settings)]).map_err(text)?;
        Ok(true)
    }

    /// Överskrivna värden: (fält, gammalt, nytt), äldst först.
    pub fn history(&self) -> Result<Vec<(String, String, String)>, String> {
        self.c
            .prepare("SELECT field, old, new FROM history ORDER BY rowid")
            .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect())
            .map_err(text)
    }
}

#[derive(Debug, Clone)]
pub struct Root {
    pub volume: String,
    pub path: String,
    pub dir: PathBuf,
    pub recursive: bool,
    pub connected: bool,
}

#[derive(Debug, Default)]
pub struct Report {
    pub changed: usize,
    pub missing: usize,
    pub errors: Vec<String>,
}

/// Var mappen finns nu. Har disken fått en annan enhetsbokstav hittas den på volymens serienummer.
fn locate(volume: &str, path: &str, last: &Path) -> Option<PathBuf> {
    let same = |d: &Path| d.is_dir() && crate::volume::identity(d).0 == volume;
    if same(last) {
        return Some(last.to_path_buf());
    }
    ('A'..='Z').map(|l| PathBuf::from(format!("{l}:{path}"))).find(|d| same(d))
}

const FOLDER: &str = "Urval-register";
const KEEP: usize = 30;

/// Inställningarna i programdata som ska överleva en avinstallation. Lösenorden ligger i Windows
/// autentiseringshanterare och följer inte med.
fn settings() -> Vec<(PathBuf, &'static str)> {
    vec![
        (crate::codes::path(), "kodersättningar.txt"),
        (crate::profile::config_dir("FU_WATERMARK", "vattenmärke.json"), "vattenmärke.json"),
        (crate::profile::dir(), "profiles"),
        (crate::dest::dir(), "destinations"),
        (crate::stamp::path(), "upphovsrätt.json"),
    ]
}

const DIRTY: &str = "INSERT OR REPLACE INTO setting (key, value) VALUES ('dirty', '1')";

/// Inställningsfilernas namn, storlek och ändringstid.
fn fingerprint(settings: &[(PathBuf, &str)]) -> String {
    fn walk(p: &Path, out: &mut Vec<String>) {
        if p.is_dir() {
            for e in std::fs::read_dir(p).into_iter().flatten().flatten() {
                walk(&e.path(), out);
            }
        } else if let Ok(m) = p.metadata() {
            out.push(format!("{}|{}|{:?}", p.display(), m.len(), m.modified().ok()));
        }
    }
    let mut out = vec![];
    for (p, _) in settings {
        walk(p, &mut out);
    }
    out.sort();
    out.join("\n")
}

/// Kopierar en fil eller mapp om den finns. `keep_old`: en fil som skiljer sig sparas först undan.
fn copy_tree(from: &Path, to: &Path, keep_old: bool) -> Result<(), String> {
    if from.is_dir() {
        for e in std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?.flatten() {
            copy_tree(&e.path(), &to.join(e.file_name()), keep_old)?;
        }
    } else if from.is_file() {
        let fail = |e: std::io::Error| format!("{}: {e}", to.display());
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(fail)?;
        }
        if keep_old && to.is_file() && std::fs::read(to).ok() != std::fs::read(from).ok() {
            let mut old = to.as_os_str().to_owned();
            old.push(".före-återställning");
            std::fs::copy(to, old).map_err(fail)?;
        }
        std::fs::copy(from, to).map_err(fail)?;
    }
    Ok(())
}

/// Namnbyte över en befintlig fil. Håller synkprogrammet den ligger den förra kvar.
fn replace(tmp: &Path, to: &Path) -> Result<(), String> {
    std::fs::rename(tmp, to).map_err(|e| format!("{}: {e}", to.display()))
}

/// (dator, datum) ur `<dator>-ÅÅÅÅ-MM-DD.db`.
fn parts(p: &Path) -> Option<(String, String)> {
    let stem = p.file_name()?.to_str()?.strip_suffix(".db")?;
    let at = stem.len().checked_sub(11)?;
    let (computer, date) = (stem.get(..at)?, stem.get(at..)?.strip_prefix('-')?);
    date.bytes().all(|b| b.is_ascii_digit() || b == b'-').then(|| (computer.to_string(), date.to_string()))
}

/// Ögonblicksbilderna i molnmappen, nyast först.
/// Alla värden i ett textfält i registret, för förslagen.
pub fn values(dir: &Path, key: &str) -> Result<Vec<String>, String> {
    // Namnet sätts in i SQL-satsen, så bara kända fält släpps igenom.
    let key = crate::fields::get(key).ok_or_else(|| format!("okänt fält: {key}"))?.key;
    let r = Register::open(dir)?;
    let mut s = r.c.prepare(&format!("SELECT {key} FROM image WHERE {key} != ''")).map_err(text)?;
    let rows = s.query_map([], |r| r.get(0)).map_err(text)?;
    rows.collect::<rusqlite::Result<_>>().map_err(text)
}

pub fn snapshots(from: &Path) -> Vec<PathBuf> {
    let mut found: Vec<(String, PathBuf)> = std::fs::read_dir(from.join(FOLDER))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((parts(&e.path())?.1, e.path())))
        .collect();
    found.sort_by(|a, b| b.cmp(a));
    found.into_iter().map(|(_, p)| p).collect()
}

/// Antalet bilder i en ögonblicksbild, utan att ändra den.
pub fn snapshot_images(snapshot: &Path) -> Result<usize, String> {
    let c = Connection::open_with_flags(snapshot, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(text)?;
    c.query_row("SELECT count(*) FROM image", [], |r| r.get::<_, i64>(0)).map(|n| n as usize).map_err(text)
}

/// Ersätter registret med en ögonblicksbild, och lägger tillbaka inställningarna som hörde till.
pub fn restore(local: &Path, snapshot: &Path) -> Result<usize, String> {
    restore_with(local, snapshot, &settings())
}

pub fn restore_with(local: &Path, snapshot: &Path, settings: &[(PathBuf, &str)]) -> Result<usize, String> {
    // Det som redan finns läggs åt sidan, och dess mappar följer med in i det återställda (de läses in på nytt).
    let mut roots = vec![];
    if local.join(DB).is_file() {
        let now = Register::open(local)?;
        roots = now.roots()?;
        if now.images()? > 0 {
            let ns = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
            let aside = local.join(format!("register-före-återställning-{ns}.db"));
            now.c.execute("VACUUM INTO ?1", [aside.to_string_lossy()]).map_err(text)?;
        }
    }
    std::fs::create_dir_all(local).map_err(|e| format!("{}: {e}", local.display()))?;
    let tmp = local.join("register.db.tmp");
    std::fs::copy(snapshot, &tmp).map_err(|e| format!("{}: {e}", snapshot.display()))?;
    // En kvarliggande logg skulle spelas upp över den återställda filen: går den inte att ta bort avbryts allt.
    for extra in ["register.db-wal", "register.db-shm"] {
        match std::fs::remove_file(local.join(extra)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("registret används, försök igen: {e}")),
            _ => {}
        }
    }
    replace(&tmp, &local.join(DB))?;
    let conf = snapshot.with_file_name(format!("{}-inställningar", snapshot.file_stem().unwrap_or_default().to_string_lossy()));
    for (to, name) in settings {
        copy_tree(&conf.join(name), to, true)?;
    }
    let mut restored = Register::open(local)?;
    for r in roots {
        restored.add_root(&r.dir, r.recursive)?;
    }
    restored.images()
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
