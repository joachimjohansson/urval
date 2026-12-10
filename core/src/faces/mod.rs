//! Ansiktsförslag: lagring och gruppering. Bara i det egna bygget (feature `faces`).
//! Avtrycken är biometriska uppgifter och ligger därför aldrig i jobbmappen eller i bildfilerna.
mod model;
pub use model::{Found, Models};

use rusqlite::Connection;
use std::path::{Path, PathBuf};

/// En mapps ansiktsfil. Andra värdet: automatisk analys är påslagen för mappar utan eget val.
pub struct Store(Connection, bool);

#[derive(Clone, Default)]
pub struct Face {
    pub id: i64,
    /// Bildens nyckel i jobbet, se `images`.
    pub image: String,
    pub quality: f32,
    pub yaw: f32,
    pub embedding: Vec<f32>,
    pub person: String,
    pub excluded: bool,
}

pub struct Group {
    /// Tom = onamngiven. I en namngiven grupp är ansikten utan eget `person` förslag som inte bekräftats.
    pub person: String,
    pub ids: Vec<i64>,
}

/// Avtryckets längd i tal. Avtryck från en äldre modell har en annan längd och jämförs aldrig.
const DIM: usize = 512;
/// Kalibrerat för AuraFace 2026-12-09 (se specen): bara säkra ansikten bildar grupper.
const SURE_QUALITY: f32 = 13.4;
const SAME: f32 = 0.35;
// Uppmätt på namngivna, osäkra ansikten (vända eller suddiga): 0,34 med 0,05 marginal ger 98 % rätt av de som får förslag.
const UNSURE_SAME: f32 = 0.34;
const UNSURE_MARGIN: f32 = 0.05;
const UNSURE_NEEDS: usize = 5;
/// Så många bekräftade ansikten från ett år krävs för att året ska få ett eget genomsnitt (uppmätt: fem räcker).
const YEAR_NEEDS: usize = 5;
const MIN_UNNAMED: usize = 3;

fn text<E: std::fmt::Display>(e: E) -> String {
    format!("ansiktsdata: {e}")
}

impl Store {
    pub fn open(job: &Path) -> Result<Store, String> {
        Store::open_in(&dir(), job)
    }

    /// En fil per jobb, namngiven efter jobbmappens sökväg.
    fn open_in(dir: &Path, job: &Path) -> Result<Store, String> {
        std::fs::create_dir_all(dir).map_err(text)?;
        let c = Connection::open(file_in(dir, job)?).map_err(text)?;
        c.busy_timeout(std::time::Duration::from_secs(30)).map_err(text)?;
        // secure_delete: borttagna avtryck ska skrivas över, inte ligga kvar i filen.
        c.execute_batch(
            "PRAGMA secure_delete = ON;
             CREATE TABLE IF NOT EXISTS setting (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS done (image TEXT PRIMARY KEY);
             CREATE TABLE IF NOT EXISTS face (id INTEGER PRIMARY KEY, image TEXT NOT NULL, x REAL, y REAL, w REAL, h REAL,
                 quality REAL NOT NULL, yaw REAL NOT NULL, embedding BLOB NOT NULL, crop BLOB NOT NULL,
                 person TEXT NOT NULL DEFAULT '', excluded INTEGER NOT NULL DEFAULT 0);",
        )
        .map_err(text)?;
        Ok(Store(c, auto_in(dir) == Some(true)))
    }

    /// Mappens eget val gäller; utan val avgör den automatiska analysen.
    pub fn enabled(&self) -> bool {
        self.0.query_row("SELECT value = 'on' FROM setting WHERE key = 'enabled'", [], |r| r.get(0)).unwrap_or(self.1)
    }

    /// Avstängning raderar också mappens avtryck; valet sparas, så att den automatiska analysen låter mappen vara.
    pub fn set_enabled(&self, on: bool) -> Result<(), String> {
        if !on {
            self.0.execute_batch("DELETE FROM face; DELETE FROM done;").map_err(text)?;
        }
        self.0.execute("INSERT OR REPLACE INTO setting (key, value) VALUES ('enabled', ?1)", [if on { "on" } else { "off" }]).map(|_| ()).map_err(text)
    }

    /// Bilder som inte analyserats: (bildens nyckel, sökväg). Ett par RAW+JPEG räknas en gång, video och sidofiler inte alls.
    pub fn pending(&self, catalog: &Connection, job: &Path) -> Result<Vec<(String, PathBuf)>, String> {
        let rows = images(catalog, job)?;
        // En gång per mapp: TIFF-filer utan ansikten prövas om, eftersom vissa inte gick att avkoda före 0.4.58.
        if self.0.execute("INSERT OR IGNORE INTO setting (key, value) VALUES ('tiff', '1')", []).map_err(text)? > 0 {
            for r in rows.iter().filter(|r| r.path.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("tif") || x.eq_ignore_ascii_case("tiff"))) {
                self.0.execute("DELETE FROM done WHERE image = ?1 AND NOT EXISTS (SELECT 1 FROM face WHERE image = ?1)", [&r.key]).map_err(text)?;
            }
        }
        // En gång per mapp: bilder utan ansikten prövas om, eftersom detektorn sedan 0.5.8 också tar profiler.
        if self.0.execute("INSERT OR IGNORE INTO setting (key, value) VALUES ('profiles', '1')", []).map_err(text)? > 0 {
            for r in &rows {
                self.0.execute("DELETE FROM done WHERE image = ?1 AND NOT EXISTS (SELECT 1 FROM face WHERE image = ?1)", [&r.key]).map_err(text)?;
            }
        }
        let done: std::collections::HashSet<String> =
            self.0.prepare("SELECT image FROM done").and_then(|mut s| s.query_map([], |r| r.get(0))?.collect()).map_err(text)?;
        // Är någon fil i paret analyserad räknas hela paret som klart.
        let seen: std::collections::HashSet<i64> = rows.iter().filter(|r| done.contains(&r.key)).map(|r| r.lead).collect();
        Ok(rows
            .into_iter()
            .filter(|r| r.id == r.lead && !seen.contains(&r.lead) && !r.path.extension().is_some_and(|x| x.eq_ignore_ascii_case("wav")))
            // Analysen får inte ladda ner filer som bara finns i molnet; de tas när de finns på datorn.
            .filter(|r| !r.path.metadata().is_ok_and(|m| crate::volume::cloud_only(&m)))
            .map(|r| (r.key, r.path))
            .collect())
    }

    /// Sparar en bilds ansikten. En redan analyserad bild rörs inte, så att namn aldrig skrivs över.
    pub fn put(&self, image: &str, found: &[Found]) -> Result<(), String> {
        let tx = self.0.unchecked_transaction().map_err(text)?;
        if tx.execute("INSERT OR IGNORE INTO done (image) VALUES (?1)", [image]).map_err(text)? > 0 {
            for f in found {
                let blob: Vec<u8> = f.embedding.iter().flat_map(|x| x.to_le_bytes()).collect();
                tx.execute(
                    "INSERT INTO face (image, x, y, w, h, quality, yaw, embedding, crop) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    rusqlite::params![image, f.rect[0], f.rect[1], f.rect[2], f.rect[3], f.quality, f.yaw, blob, f.crop],
                )
                .map_err(text)?;
            }
        }
        tx.commit().map_err(text)
    }

    pub fn faces(&self) -> Result<Vec<Face>, String> {
        let mut s = self.0.prepare("SELECT id, image, quality, yaw, embedding, person, excluded FROM face ORDER BY id").map_err(text)?;
        let rows = s
            .query_map([], |r| {
                let (quality, embedding) = current(r.get(2)?, &r.get::<_, Vec<u8>>(4)?);
                Ok(Face { id: r.get(0)?, image: r.get(1)?, quality, yaw: r.get(3)?, embedding, person: r.get(5)?, excluded: r.get(6)? })
            })
            .map_err(text)?;
        rows.collect::<rusqlite::Result<_>>().map_err(text)
    }

    pub fn crop(&self, id: i64) -> Result<Vec<u8>, String> {
        self.0.query_row("SELECT crop FROM face WHERE id = ?1", [id], |r| r.get(0)).map_err(text)
    }

    /// Tomt namn tar bort namnet. Ett utsorterat ansikte kommer med igen.
    pub fn set_person(&self, ids: &[i64], name: &str) -> Result<(), String> {
        self.update("UPDATE face SET person = ?2, excluded = 0 WHERE id = ?1", ids, |id| vec![id.into(), name.trim().to_string().into()])
    }

    pub fn exclude(&self, ids: &[i64]) -> Result<(), String> {
        self.update("UPDATE face SET excluded = 1, person = '' WHERE id = ?1", ids, |id| vec![id.into()])
    }

    /// Namnger ansiktena (tomt namn tar bort namnet, `exclude` tar dem ur förslagen) och skriver det i deras bilder.
    /// Ett gammalt namn tas bort ur en bild bara om inget annat ansikte där har det.
    pub fn rename(&self, catalog: &mut Connection, job: &Path, ids: &[i64], name: &str, exclude: bool) -> Result<(), String> {
        let name = name.trim();
        if name.contains([',', ';']) {
            return Err("ett namn får inte innehålla komma eller semikolon".into());
        }
        let all = self.faces()?;
        let photos = photos(catalog, job)?;
        let (chosen, rest): (Vec<_>, Vec<_>) = all.iter().partition(|f| ids.contains(&f.id));
        for face in chosen {
            let Some(images) = photos.get(&face.image).map(std::slice::from_ref) else { continue };
            let old = face.person.as_str();
            if !old.is_empty() && old != name && !rest.iter().any(|f| f.image == face.image && f.person == old) {
                crate::query::edit_persons(catalog, images, None, Some(old))?;
            }
            if !name.is_empty() {
                crate::query::edit_persons(catalog, images, Some(name), None)?;
            }
        }
        if exclude {
            self.exclude(ids)
        } else {
            self.set_person(ids, name)
        }
    }

    fn update(&self, sql: &str, ids: &[i64], values: impl Fn(i64) -> Vec<rusqlite::types::Value>) -> Result<(), String> {
        let tx = self.0.unchecked_transaction().map_err(text)?;
        for &id in ids {
            tx.execute(sql, rusqlite::params_from_iter(values(id))).map_err(text)?;
        }
        tx.commit().map_err(text)
    }
}

fn file_in(dir: &Path, job: &Path) -> Result<PathBuf, String> {
    let key = std::path::absolute(job).map_err(text)?.to_string_lossy().to_lowercase();
    let key = xxhash_rust::xxh3::xxh3_128(key.trim_end_matches(['\\', '/']).as_bytes());
    Ok(dir.join(format!("{key:032x}.db")))
}

/// Bildens nyckel innehåller tagningstiden: ändras den, (id, gammal, ny), flyttas ansiktena och namnen med.
pub fn retime(job: &Path, changes: &[(i64, i64, i64)]) -> Result<(), String> {
    retime_in(&dir(), job, changes)
}

fn retime_in(dir: &Path, job: &Path, changes: &[(i64, i64, i64)]) -> Result<(), String> {
    if changes.is_empty() || !file_in(dir, job)?.is_file() {
        return Ok(());
    }
    let s = Store::open_in(dir, job)?;
    let tx = s.0.unchecked_transaction().map_err(text)?;
    for &(id, old, new) in changes {
        let keys = [format!("{id}:{old}"), format!("{id}:{new}")];
        tx.execute("UPDATE face SET image = ?2 WHERE image = ?1", rusqlite::params_from_iter(&keys)).map_err(text)?;
        tx.execute("UPDATE OR REPLACE done SET image = ?2 WHERE image = ?1", rusqlite::params_from_iter(&keys)).map_err(text)?;
    }
    tx.commit().map_err(text)
}

fn files_in(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "db")).collect()
}

/// Automatisk analys och minne mellan mappar: None tills användaren svarat.
pub fn auto() -> Option<bool> {
    auto_in(&dir())
}

fn auto_in(dir: &Path) -> Option<bool> {
    std::fs::read_to_string(dir.join("automatiskt")).ok().map(|s| s == "on")
}

pub fn set_auto(on: bool) -> Result<(), String> {
    set_auto_in(&dir(), on)
}

fn set_auto_in(dir: &Path, on: bool) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(text)?;
    std::fs::write(dir.join("automatiskt"), if on { "on" } else { "off" }).map_err(text)
}

/// Minnet: namngivna ansikten ur andra mappar än de öppna. Mappar där funktionen stängts av räknas inte.
/// Läses direkt ur mapparnas filer, så att det aldrig kan bli inaktuellt.
pub fn known(open: &[PathBuf]) -> Vec<Face> {
    known_in(&dir(), open)
}

fn known_in(dir: &Path, open: &[PathBuf]) -> Vec<Face> {
    let skip: Vec<PathBuf> = open.iter().filter_map(|j| file_in(dir, j).ok()).collect();
    let read = |file: &Path| -> rusqlite::Result<Vec<Face>> {
        let c = Connection::open(file)?;
        c.busy_timeout(std::time::Duration::from_secs(5))?;
        let mut s = c.prepare(
            "SELECT quality, yaw, embedding, person, image FROM face
             WHERE person != '' AND NOT EXISTS (SELECT 1 FROM setting WHERE key = 'enabled' AND value = 'off')",
        )?;
        let rows = s.query_map([], |r| {
            let (quality, embedding) = current(r.get(0)?, &r.get::<_, Vec<u8>>(2)?);
            Ok(Face { quality, yaw: r.get(1)?, embedding, person: r.get(3)?, image: r.get(4)?, ..Face::default() })
        })?;
        rows.collect()
    };
    // En trasig fil hoppas över; minnet är bara förslag.
    files_in(dir).iter().filter(|f| !skip.contains(f)).filter_map(|f| read(f).ok()).flatten().collect()
}

/// Raderar personens avtryck i alla mappar. Namn som redan står i bilderna rörs inte.
pub fn forget(name: &str) -> Result<(), String> {
    forget_in(&dir(), name)
}

fn forget_in(dir: &Path, name: &str) -> Result<(), String> {
    for file in files_in(dir) {
        let c = Connection::open(file).map_err(text)?;
        c.busy_timeout(std::time::Duration::from_secs(30)).map_err(text)?;
        c.execute_batch("PRAGMA secure_delete = ON").map_err(text)?;
        c.execute("DELETE FROM face WHERE person = ?1", [name]).map_err(text)?;
    }
    Ok(())
}

/// (säkerhet, avtryck). Ett avtryck från en äldre modell blir tomt och osäkert tills det räknats om.
fn current(quality: f32, blob: &[u8]) -> (f32, Vec<f32>) {
    if blob.len() != DIM * 4 {
        return (0.0, vec![]);
    }
    (quality, blob.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect())
}

/// Mappfiler med avtryck från en äldre modell: (fil, antal ansikten). Den öppna mappens fil först.
pub fn outdated(first: &Path) -> Vec<(PathBuf, usize)> {
    outdated_in(&dir(), first)
}

fn outdated_in(dir: &Path, first: &Path) -> Vec<(PathBuf, usize)> {
    let count = |file: &Path| -> rusqlite::Result<usize> {
        let c = Connection::open(file)?;
        c.busy_timeout(std::time::Duration::from_secs(5))?;
        c.query_row("SELECT COUNT(*) FROM face WHERE length(embedding) != ?1", [DIM * 4], |r| r.get(0))
    };
    let first = file_in(dir, first).ok();
    let mut out: Vec<(PathBuf, usize)> = files_in(dir).into_iter().filter_map(|f| count(&f).ok().filter(|&n| n > 0).map(|n| (f, n))).collect();
    out.sort_by_key(|(f, _)| Some(f) != first.as_ref());
    out
}

/// Räknar om filens gamla avtryck ur de sparade utsnitten. Namnen rörs inte. Ett ansikte i taget,
/// så att ett avbrott bara kostar det pågående. `done` anropas efter varje ansikte.
pub fn upgrade(file: &Path, print: impl Fn(&[u8]) -> Result<(f32, Vec<f32>), String>, done: impl Fn()) -> Result<(), String> {
    let c = Connection::open(file).map_err(text)?;
    c.busy_timeout(std::time::Duration::from_secs(30)).map_err(text)?;
    c.execute_batch("PRAGMA secure_delete = ON").map_err(text)?;
    let ids: Vec<i64> = c
        .prepare("SELECT id FROM face WHERE length(embedding) != ?1")
        .and_then(|mut s| s.query_map([DIM * 4], |r| r.get(0))?.collect())
        .map_err(text)?;
    for id in ids {
        // Ansiktet kan ha raderats sedan listan lästes.
        if let Ok(crop) = c.query_row("SELECT crop FROM face WHERE id = ?1", [id], |r| r.get::<_, Vec<u8>>(0)) {
            // Ett trasigt utsnitt får ett tomt avtryck, så att det inte prövas om vid varje start.
            let (quality, v) = print(&crop).unwrap_or_else(|_| (0.0, vec![0.0; DIM]));
            let blob: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
            c.execute("UPDATE face SET embedding = ?2, quality = ?3 WHERE id = ?1 AND length(embedding) != ?4", rusqlite::params![id, blob, quality, DIM * 4]).map_err(text)?;
        }
        done();
    }
    Ok(())
}

struct Image {
    id: i64,
    /// Filen som visas för paret.
    lead: i64,
    key: String,
    path: PathBuf,
}

/// Jobbets bildfiler. Nyckeln är katalogradens id och tagningstid: kontrollsumman duger inte, för den ändras när
/// metadata bäddas in i filen. Tiden skyddar mot att ett återanvänt id ärver en annan bilds ansikten.
fn images(catalog: &Connection, job: &Path) -> Result<Vec<Image>, String> {
    let units = crate::query::units(catalog).map_err(text)?;
    let mut s = catalog.prepare("SELECT id, capture_ns, dest_rel FROM file WHERE state = 'committed' ORDER BY capture_ns, id").map_err(text)?;
    let rows = s.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?))).map_err(text)?;
    let mut out = vec![];
    for row in rows {
        let (id, time, rel) = row.map_err(text)?;
        if let Some(&lead) = units.get(&id) {
            out.push(Image { id, lead, key: format!("{id}:{time}"), path: job.join(rel) });
        }
    }
    Ok(out)
}

/// Bildens nyckel → katalogens id för den fil som visas.
pub fn photos(catalog: &Connection, job: &Path) -> Result<std::collections::HashMap<String, i64>, String> {
    Ok(images(catalog, job)?.into_iter().map(|r| (r.key, r.lead)).collect())
}

fn dir() -> PathBuf {
    if let Ok(d) = std::env::var("FU_FACES_DIR") {
        return PathBuf::from(d);
    }
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
    Path::new(&base).join(crate::legacy::APP_DIR).join("faces")
}

/// Hur mycket varje ansikte liknar personens bekräftade ansikten, för att kunna lägga de troligaste överst.
pub fn likeness(faces: &[Face], person: &str) -> Vec<f32> {
    let mut c = Cluster { person: person.into(), ..Cluster::default() };
    faces.iter().filter(|f| !f.excluded && f.person == person).for_each(|f| c.add(f));
    faces.iter().map(|f| c.likeness(&f.embedding)).collect()
}

#[derive(Default)]
struct Cluster {
    person: String,
    sum: Vec<f32>,
    sure: usize,
    ids: Vec<i64>,
    /// Bekräftade säkra ansikten per fotograferingsår: (år, summa, antal). Barn ser olika ut i olika åldrar,
    /// och några få namn från ett nytt år drunknar annars i genomsnittet av alla äldre.
    years: Vec<(i64, Vec<f32>, usize)>,
}

/// Tagningsåret (räknat från 1970) ur bildens nyckel "id:nanosekunder".
fn year(image: &str) -> Option<i64> {
    const NS: i64 = 31_557_600_000_000_000;
    image.split_once(':')?.1.parse::<i64>().ok().map(|t| t.div_euclid(NS))
}

fn cosine(sum: &[f32], v: &[f32]) -> f32 {
    let len = sum.iter().map(|x| x * x).sum::<f32>().sqrt();
    if len == 0.0 { return 0.0; }
    sum.iter().zip(v).map(|(a, b)| a * b).sum::<f32>() / len
}

impl Cluster {
    /// Likheten mot hela gruppen eller mot det år som liknar mest.
    fn likeness(&self, v: &[f32]) -> f32 {
        self.years.iter().filter(|y| y.2 >= YEAR_NEEDS).map(|y| cosine(&y.1, v)).fold(cosine(&self.sum, v), f32::max)
    }

    fn add(&mut self, f: &Face) {
        if is_sure(f) {
            if self.sum.is_empty() {
                self.sum = vec![0.0; f.embedding.len()];
            }
            self.sum.iter_mut().zip(&f.embedding).for_each(|(a, b)| *a += b);
            self.sure += 1;
            // Bara bekräftade namn: förslag får inte flytta ett års genomsnitt.
            if let Some(year) = year(&f.image).filter(|_| !f.person.is_empty()) {
                let i = self.years.iter().position(|y| y.0 == year).unwrap_or_else(|| {
                    self.years.push((year, vec![0.0; f.embedding.len()], 0));
                    self.years.len() - 1
                });
                self.years[i].1.iter_mut().zip(&f.embedding).for_each(|(a, b)| *a += b);
                self.years[i].2 += 1;
            }
        }
        self.ids.push(f.id);
    }
}

fn is_sure(f: &Face) -> bool {
    f.quality >= SURE_QUALITY && (0.15..=0.85).contains(&f.yaw)
}

/// Närmaste grupp över `threshold`; med `margin` ska den också vara tydligt närmare än näst närmaste, så att syskon inte förväxlas.
fn closest(clusters: &[Cluster], v: &[f32], min_sure: usize, threshold: f32, margin: f32) -> Option<usize> {
    let mut scored: Vec<(usize, f32)> = clusters.iter().enumerate().filter(|(_, c)| c.sure >= min_sure).map(|(i, c)| (i, c.likeness(v))).collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    let (best, likeness) = *scored.first()?;
    let second = scored.get(1).map_or(f32::MIN, |s| s.1);
    (likeness >= threshold && likeness - second >= margin).then_some(best)
}

/// Samma namn blir en grupp; onamngivna ansikten läggs till den grupp de liknar, annars bildar de säkra egna grupper.
pub fn group(faces: &[Face]) -> Vec<Group> {
    let mut clusters: Vec<Cluster> = vec![];
    let new = |person: &str| Cluster { person: person.into(), sum: vec![], sure: 0, ids: vec![], years: vec![] };
    let kept = || faces.iter().filter(|f| !f.excluded);
    for f in kept().filter(|f| !f.person.is_empty()) {
        let i = clusters.iter().position(|c| c.person == f.person).unwrap_or_else(|| {
            clusters.push(new(&f.person));
            clusters.len() - 1
        });
        clusters[i].add(f);
    }
    for f in kept().filter(|f| f.person.is_empty() && is_sure(f)) {
        let i = closest(&clusters, &f.embedding, 1, SAME, 0.0).unwrap_or_else(|| {
            clusters.push(new(""));
            clusters.len() - 1
        });
        clusters[i].add(f);
    }
    for f in kept().filter(|f| f.person.is_empty() && !is_sure(f)) {
        if let Some(i) = closest(&clusters, &f.embedding, UNSURE_NEEDS, UNSURE_SAME, UNSURE_MARGIN) {
            clusters[i].add(f);
        }
    }
    clusters.retain(|c| !c.person.is_empty() || c.ids.len() >= MIN_UNNAMED);
    clusters.sort_by_key(|c| std::cmp::Reverse(c.ids.len()));
    clusters.into_iter().map(|c| Group { person: c.person, ids: c.ids }).collect()
}

pub fn delete_all() -> Result<(), String> {
    delete_all_in(&dir())
}

fn delete_all_in(dir: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(text(e)),
        _ => std::fs::create_dir_all(dir).map_err(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Enhetsvektor som pekar mest längs axel `axis`, med en liten egen avvikelse per `n`.
    fn near(axis: usize, n: usize) -> Vec<f32> {
        let mut v = vec![0.0; DIM];
        v[axis] = 1.0;
        v[64 + n] = 0.2;
        let len = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter().map(|x| x / len).collect()
    }

    fn face(id: i64, axis: usize, quality: f32, person: &str) -> Face {
        Face { id, image: format!("h{id}"), quality, yaw: 0.5, embedding: near(axis, id as usize % 60), person: person.into(), excluded: false }
    }

    #[test]
    fn a_new_capture_time_takes_the_faces_and_their_names_along() {
        let t = Temp::new("retime");
        let job = t.0.join("jobb");
        let s = Store::open_in(&t.0, &job).unwrap();
        s.put("1:5", &[found(0)]).unwrap();
        s.set_person(&[s.faces().unwrap()[0].id], "Anna").unwrap();
        retime_in(&t.0, &job, &[(1, 5, 9)]).unwrap();
        let f = &s.faces().unwrap()[0];
        assert_eq!((f.image.as_str(), f.person.as_str()), ("1:9", "Anna"));
        // Bilden räknas fortfarande som analyserad.
        s.put("1:9", &[found(1)]).unwrap();
        assert_eq!(s.faces().unwrap().len(), 1);
    }

    fn found(axis: usize) -> Found {
        Found { rect: [0.1, 0.2, 0.3, 0.4], quality: 20.0, yaw: 0.5, embedding: near(axis, 0), crop: vec![1, 2, 3] }
    }

    struct Temp(PathBuf);
    impl Temp {
        fn new(name: &str) -> Temp {
            let d = std::env::temp_dir().join(format!("urval-faces-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&d).ok();
            std::fs::create_dir_all(&d).unwrap();
            Temp(d)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn same_name_is_one_group_and_excluded_never_returns() {
        let mut faces = vec![face(1, 0, 20.0, "Anna"), face(2, 1, 20.0, "Anna"), face(3, 0, 20.0, ""), face(4, 0, 5.0, "")];
        let g = group(&faces);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].person, "Anna");
        assert!(g[0].ids.contains(&1) && g[0].ids.contains(&2) && g[0].ids.contains(&3), "säkert likt ansikte föreslås: {:?}", g[0].ids);
        assert!(!g[0].ids.contains(&4), "osäkert ansikte kräver fem säkra");

        faces[1].excluded = true;
        faces[2].excluded = true;
        let g = group(&faces);
        assert_eq!(g.iter().map(|g| g.ids.clone()).collect::<Vec<_>>(), [vec![1]]);
    }

    #[test]
    fn unsure_faces_join_only_groups_with_five_sure() {
        let mut faces: Vec<Face> = (1..=5).map(|i| face(i, 0, 20.0, "")).collect();
        faces.extend((11..=14).map(|i| face(i, 1, 20.0, "")));
        faces.push(face(20, 0, 5.0, "")); // suddigt
        faces.push(face(21, 1, 5.0, ""));
        faces.push(Face { yaw: 0.95, ..face(22, 0, 20.0, "") }); // profil
        faces.extend((31..=32).map(|i| face(i, 2, 20.0, ""))); // för få för en grupp
        let sizes: Vec<_> = group(&faces).iter().map(|g| g.ids.len()).collect();
        assert_eq!(sizes, [7, 4]);
    }

    #[test]
    fn an_unsure_face_between_two_groups_joins_neither() {
        let mut faces: Vec<Face> = (1..=5).map(|i| face(i, 0, 20.0, "")).collect();
        faces.extend((11..=15).map(|i| face(i, 1, 20.0, "")));
        // Lika nära båda grupperna: kan vara vilket syskon som helst.
        let mixed: Vec<f32> = near(0, 3).iter().zip(near(1, 3)).map(|(a, b)| (a + b) / 2.0_f32.sqrt()).collect();
        faces.push(Face { embedding: mixed, ..face(30, 0, 5.0, "") });
        let sizes: Vec<_> = group(&faces).iter().map(|g| g.ids.len()).collect();
        assert_eq!(sizes, [5, 5]);
    }

    #[test]
    fn a_few_names_from_a_new_year_are_enough_to_recognise_that_age() {
        const YEAR: i64 = 31_557_600_000_000_000;
        let at = |id: i64, axis: usize, quality: f32, person: &str, year: i64| Face { image: format!("{id}:{}", year * YEAR), ..face(id, axis, quality, person) };
        // Många bilder på barnet som litet (axel 0), fem som äldre (axel 1).
        let mut faces: Vec<Face> = (1..=40).map(|i| at(i, 0, 20.0, "Anna", 40)).collect();
        faces.extend((41..=45).map(|i| at(i, 1, 20.0, "Anna", 46)));
        faces.push(at(50, 1, 5.0, "", 46));
        let g = group(&faces);
        assert_eq!(g.len(), 1);
        assert!(g[0].ids.contains(&50), "det omärkta ansiktet från det nya året ska bli ett förslag");
    }

    #[test]
    fn likeness_puts_the_faces_most_like_one_person_first() {
        let faces = vec![face(1, 0, 20.0, "Anna"), face(2, 1, 20.0, "Bo"), face(3, 0, 5.0, ""), face(4, 1, 5.0, "")];
        let anna = likeness(&faces, "Anna");
        assert!(anna[2] > 0.9 && anna[3] < 0.1);
        assert!(likeness(&faces, "Okänd").iter().all(|&l| l == 0.0));
    }

    #[test]
    fn store_lives_outside_job_and_follows_the_image() {
        let (data, job) = (Temp::new("data"), Temp::new("job"));
        let c = crate::db::open(&job.0).unwrap();
        c.execute_batch(
            "INSERT INTO source (id, volume, root, path) VALUES (1, 'local', 'k', 'k');
             INSERT INTO camera (id, make, model, serial) VALUES (1, 'M', 'X', '1');",
        )
        .unwrap();
        for (id, name, hash, ms) in [(1, "A.CR3", "raw", 0), (2, "A.JPG", "h1", 0), (3, "B.MP4", "film", 900), (4, "B.WAV", "ljud", 0), (5, "A.xmp", "sido", 0)] {
            c.execute(
                "INSERT INTO file (id, source_id, rel_path, name, size, mtime_ns, state, camera_id, capture_ns, capture_estimated, hash, dest_rel, duration_ms)
                 VALUES (?1, 1, ?2, ?2, 1, 1, 'committed', 1, 0, 0, ?3, ?2, ?4)",
                rusqlite::params![id, name, hash, ms],
            )
            .unwrap();
        }
        let before = files(&job.0);
        let s = Store::open_in(&data.0, &job.0).unwrap();
        assert!(!s.enabled());
        s.set_enabled(true).unwrap();
        assert!(s.enabled());
        assert_eq!(s.pending(&c, &job.0).unwrap(), [("2:0".to_string(), job.0.join("A.JPG"))], "bara parets huvudbild");
        s.put("2:0", &[found(0)]).unwrap();
        let id = s.faces().unwrap()[0].id;
        s.set_person(&[id], " Anna ").unwrap();
        s.put("2:0", &[found(1)]).unwrap(); // redan analyserad: namnet får inte försvinna
        c.execute("UPDATE file SET name = 'C.JPG', dest_rel = 'C.JPG', hash = 'ny', size = 9 WHERE id = 2", []).unwrap();
        drop(s);

        let s = Store::open_in(&data.0, &job.0).unwrap();
        let f = s.faces().unwrap();
        assert_eq!((f.len(), f[0].image.as_str(), f[0].person.as_str()), (1, "2:0", "Anna"));
        assert_eq!(f[0].embedding, near(0, 0));
        assert_eq!(s.crop(id).unwrap(), [1, 2, 3]);
        assert!(s.pending(&c, &job.0).unwrap().iter().all(|(k, _)| k != "2:0"));
        // En JPEG som kommer efter att RAW-filen analyserats: paret analyseras inte en gång till.
        c.execute(
            "INSERT INTO file (id, source_id, rel_path, name, size, mtime_ns, state, camera_id, capture_ns, capture_estimated, hash, dest_rel)
             VALUES (6, 1, 'D.CR3', 'D.CR3', 1, 1, 'committed', 1, 5000000000, 0, 'r', 'D.CR3')",
            [],
        )
        .unwrap();
        s.put("6:5000000000", &[]).unwrap();
        c.execute(
            "INSERT INTO file (id, source_id, rel_path, name, size, mtime_ns, state, camera_id, capture_ns, capture_estimated, hash, dest_rel)
             VALUES (7, 1, 'D.JPG', 'D.JPG', 1, 1, 'committed', 1, 5000000000, 0, 'j', 'D.JPG')",
            [],
        )
        .unwrap();
        assert!(s.pending(&c, &job.0).unwrap().iter().all(|(_, p)| !p.ends_with("D.JPG")));
        assert_eq!(photos(&c, &job.0).unwrap()["6:5000000000"], 7);
        s.exclude(&[id]).unwrap();
        let f = s.faces().unwrap();
        assert!(f[0].excluded && f[0].person.is_empty());
        s.set_person(&[id], "Bo").unwrap();
        let f = s.faces().unwrap();
        assert!(!f[0].excluded, "ett utsorterat ansikte som får ett namn är med igen");
        assert_eq!(group(&f)[0].person, "Bo");
        assert_eq!(files(&job.0).iter().filter(|p| !p.contains("catalog.db")).collect::<Vec<_>>(), before.iter().filter(|p| !p.contains("catalog.db")).collect::<Vec<_>>(), "inget nytt i jobbmappen");
    }

    #[test]
    fn a_name_leaves_an_image_only_when_no_other_face_there_has_it() {
        let (data, job) = (Temp::new("namn-data"), Temp::new("namn-jobb"));
        let mut c = crate::db::open(&job.0).unwrap();
        c.execute_batch(
            "INSERT INTO source (id, volume, root, path) VALUES (1, 'local', 'k', 'k');
             INSERT INTO camera (id, make, model, serial) VALUES (1, 'M', 'X', '1');
             INSERT INTO file (id, source_id, rel_path, name, size, mtime_ns, state, camera_id, capture_ns, capture_estimated, hash, dest_rel, persons)
                 VALUES (1, 1, 'A.JPG', 'A.JPG', 1, 1, 'committed', 1, 0, 0, 'h1', 'A.JPG', 'Skriven för hand');",
        )
        .unwrap();
        let s = Store::open_in(&data.0, &job.0).unwrap();
        s.put("1:0", &[found(0), found(1)]).unwrap();
        let ids: Vec<i64> = s.faces().unwrap().iter().map(|f| f.id).collect();
        let persons = |c: &Connection| c.query_row("SELECT persons FROM file WHERE id = 1", [], |r| r.get::<_, String>(0)).unwrap();

        s.rename(&mut c, &job.0, &ids, "Anna", false).unwrap();
        assert_eq!(persons(&c), "Skriven för hand, Anna");
        s.rename(&mut c, &job.0, &ids[..1], "Bo", false).unwrap();
        assert_eq!(persons(&c), "Skriven för hand, Anna, Bo", "det andra ansiktet heter fortfarande Anna");
        s.rename(&mut c, &job.0, &ids[1..], "", true).unwrap();
        assert_eq!(persons(&c), "Skriven för hand, Bo");
        assert!(s.rename(&mut c, &job.0, &ids[..1], "Ek, Eva", false).is_err());
        assert_eq!(persons(&c), "Skriven för hand, Bo");
        s.rename(&mut c, &job.0, &ids[..1], "", false).unwrap();
        assert_eq!(persons(&c), "Skriven för hand");
        assert!(s.faces().unwrap().iter().all(|f| f.person.is_empty()));
    }

    fn files(d: &Path) -> Vec<String> {
        let mut out = vec![];
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(files(&p));
            } else {
                out.push(p.to_string_lossy().into_owned());
            }
        }
        out.sort();
        out
    }

    #[test]
    fn memory_follows_names_between_folders_and_can_be_forgotten() {
        let (data, job) = (Temp::new("minne-data"), Temp::new("minne-jobb"));
        let [a, b, c] = ["a", "b", "c"].map(|n| job.0.join(n));
        let open = |dir: &PathBuf| Store::open_in(&data.0, dir).unwrap();
        assert_eq!(auto_in(&data.0), None, "inte tillfrågad än");
        assert!(!open(&a).enabled());
        set_auto_in(&data.0, true).unwrap();
        assert!(open(&a).enabled(), "automatiskt gäller mappar utan eget val");
        for (dir, axis, name) in [(&a, 0, "Anna"), (&b, 1, "Bo"), (&c, 2, "Cia")] {
            let s = open(dir);
            s.put("h", &[found(axis), found(axis + 10)]).unwrap();
            let id = s.faces().unwrap()[0].id;
            s.set_person(&[id], name).unwrap();
        }
        open(&c).set_enabled(false).unwrap();
        assert!(!open(&c).enabled(), "en avstängd mapp förblir avstängd");
        assert!(open(&c).faces().unwrap().is_empty(), "avstängning raderar mappens avtryck");
        let done: i64 = open(&c).0.query_row("SELECT count(*) FROM done", [], |r| r.get(0)).unwrap();
        assert_eq!(done, 0, "slås den på igen analyseras bilderna på nytt");
        let names = |skip: &[PathBuf]| {
            let mut n: Vec<String> = known_in(&data.0, skip).into_iter().map(|f| f.person).collect();
            n.sort();
            n
        };
        assert_eq!(names(&[]), ["Anna", "Bo"], "bara namngivna ansikten, och inte ur avstängda mappar");
        assert_eq!(names(&[a.clone()]), ["Bo"], "det öppna jobbet räknas inte två gånger");
        forget_in(&data.0, "Bo").unwrap();
        assert_eq!(names(&[]), ["Anna"]);
        assert_eq!(open(&b).faces().unwrap().len(), 1, "avtrycket raderas, inte bara namnet");
        delete_all_in(&data.0).unwrap();
        assert_eq!(auto_in(&data.0), None);
    }

    #[test]
    fn a_tiff_without_faces_is_tried_once_more() {
        let (data, job) = (Temp::new("tiff-data"), Temp::new("tiff-jobb"));
        let c = crate::db::open(&job.0).unwrap();
        c.execute_batch(
            "INSERT INTO source (id, volume, root, path) VALUES (1, 'local', 'k', 'k');
             INSERT INTO camera (id, make, model, serial) VALUES (1, 'M', 'X', '1');
             INSERT INTO file (id, source_id, rel_path, name, size, mtime_ns, state, camera_id, capture_ns, capture_estimated, hash, dest_rel)
                 VALUES (1, 1, 'A.tiff', 'A.tiff', 1, 1, 'committed', 1, 0, 0, 'h', 'A.tiff');",
        )
        .unwrap();
        let s = Store::open_in(&data.0, &job.0).unwrap();
        s.put("1:0", &[]).unwrap();
        assert_eq!(s.pending(&c, &job.0).unwrap().len(), 1);
        s.put("1:0", &[]).unwrap();
        assert!(s.pending(&c, &job.0).unwrap().is_empty(), "bara en gång");
    }

    #[test]
    fn images_without_faces_are_tried_again_once_for_profiles() {
        let (data, job) = (Temp::new("profil-data"), Temp::new("profil-jobb"));
        let c = crate::db::open(&job.0).unwrap();
        c.execute_batch(
            "INSERT INTO source (id, volume, root, path) VALUES (1, 'local', 'k', 'k');
             INSERT INTO camera (id, make, model, serial) VALUES (1, 'M', 'X', '1');
             INSERT INTO file (id, source_id, rel_path, name, size, mtime_ns, state, camera_id, capture_ns, capture_estimated, hash, dest_rel)
                 VALUES (1, 1, 'A.jpg', 'A.jpg', 1, 1, 'committed', 1, 0, 0, 'h', 'A.jpg');",
        )
        .unwrap();
        let s = Store::open_in(&data.0, &job.0).unwrap();
        s.put("1:0", &[]).unwrap();
        assert_eq!(s.pending(&c, &job.0).unwrap().len(), 1);
        s.put("1:0", &[]).unwrap();
        assert!(s.pending(&c, &job.0).unwrap().is_empty(), "bara en gång");
    }

    #[test]
    fn delete_all_removes_files() {
        let (data, job) = (Temp::new("radera"), Temp::new("radera-jobb"));
        for sub in ["a", "b"] {
            let s = Store::open_in(&data.0, &job.0.join(sub)).unwrap();
            s.put("h", &[found(0)]).unwrap();
        }
        assert_eq!(files(&data.0).len(), 2, "en fil per jobb");
        delete_all_in(&data.0).unwrap();
        assert!(files(&data.0).is_empty());
        delete_all_in(&data.0.join("finns-inte")).unwrap();
    }

    #[test]
    fn old_model_prints_are_never_compared_and_are_recomputed_with_names_kept() {
        let dir = std::env::temp_dir().join(format!("urval-faces-upgrade-{}", std::process::id()));
        let job = dir.join("jobb");
        let store = Store::open_in(&dir, &job).unwrap();
        store.put("a", &[found(0), found(0), found(0)]).unwrap();
        // Så ser en rad från den förra modellen ut: 128 tal.
        let old: Vec<u8> = (0..128).flat_map(|_| 1f32.to_le_bytes()).collect();
        store.0.execute("UPDATE face SET embedding = ?1, quality = 12.0", [&old]).unwrap();
        store.0.execute("UPDATE face SET person = 'Kim' WHERE id = 1", []).unwrap();
        let faces = store.faces().unwrap();
        assert!(faces.iter().all(|f| f.embedding.is_empty() && f.quality == 0.0));
        // Namnet står kvar, men inga förslag byggs på gamla avtryck.
        assert_eq!(group(&faces).iter().map(|g| g.ids.len()).sum::<usize>(), 1);
        assert_eq!(outdated_in(&dir, &job).iter().map(|x| x.1).sum::<usize>(), 3);
        let done = std::cell::Cell::new(0);
        upgrade(&outdated_in(&dir, &job)[0].0, |_| Ok((20.0, near(0, 0))), || done.set(done.get() + 1)).unwrap();
        assert_eq!(done.get(), 3);
        assert!(outdated_in(&dir, &job).is_empty());
        let faces = store.faces().unwrap();
        assert_eq!(faces[0].person, "Kim");
        assert_eq!(group(&faces).iter().map(|g| (g.person.as_str(), g.ids.len())).collect::<Vec<_>>(), [("Kim", 3)]);
        drop(store);
        std::fs::remove_dir_all(&dir).ok();
    }
}
