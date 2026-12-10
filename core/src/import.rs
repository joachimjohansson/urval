//! Import från flera källor till ett jobb (SPEC 4.2). Varje källa har en egen tråd och egen status;
//! varje fil går queued → copying → committed (eller duplicate/failed) och tillståndet skrivs till
//! katalogen med synchronous=FULL innan nästa steg, så att en krasch var som helst går att återuppta.
use crate::copy::{self, Buf, Step};
use crate::{db, meta, volume};
use rusqlite::{params, Connection, OptionalExtension};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::UNIX_EPOCH;

mod named;
pub use named::{preview_named, run_named, NamedPreview, NamedReport};

const MEDIA_EXT: &[&str] = &[
    "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "raf", "orf", "rw2", "pef", "srw", "dng", "3fr", "iiq", "x3f", "rwl", "ori",
    "jpg", "jpeg", "heic", "heif", "hif", "tif", "tiff", "png", "webp", "avif", "jxl", "mp4", "mov", "mts", "m2ts", "avi", "mxf",
    "wav", "xmp",
];
const MAX_ATTEMPTS: i64 = 3;
/// Marginal utöver filernas storlek vid kontrollen av ledigt utrymme.
const SPACE_MARGIN: u64 = 256 << 20;

/// Felinjektion för krasch-testerna, läses från miljövariabler:
/// `FU_CRASH=<n>:<steg>` dödar processen vid n:te händelsen av steget (copied, synced, verified, linked, committed),
/// `FU_FAIL_SOURCE=<del av sökvägen>:<n>` låter källan "försvinna" efter n klara filer,
/// `FU_DISK_FULL_AFTER=<n>` ger full disk efter n kopierade filer.
#[derive(Default)]
pub struct Faults {
    crash: Option<(usize, String)>,
    fail_source: Option<(String, usize)>,
    disk_full_after: Option<usize>,
}

impl Faults {
    pub fn from_env() -> Self {
        let pair = |v: String| v.rsplit_once(':').and_then(|(a, b)| Some((a.to_string(), b.parse::<usize>().ok()?)));
        Faults {
            crash: std::env::var("FU_CRASH").ok().and_then(|v| v.split_once(':').and_then(|(n, s)| Some((n.parse().ok()?, s.to_string())))),
            fail_source: std::env::var("FU_FAIL_SOURCE").ok().and_then(pair),
            disk_full_after: std::env::var("FU_DISK_FULL_AFTER").ok().and_then(|v| v.parse().ok()),
        }
    }
}

#[derive(Default)]
struct Counters {
    events: [AtomicUsize; 5],
}

fn step_name(i: usize) -> &'static str {
    ["copied", "synced", "verified", "linked", "committed"][i]
}

impl Counters {
    /// Räknar en händelse och dödar processen om felinjektionen säger det.
    fn event(&self, faults: &Faults, i: usize) {
        let n = self.events[i].fetch_add(1, Ordering::SeqCst) + 1;
        if let Some((at, step)) = &faults.crash {
            if *at == n && step == step_name(i) {
                eprintln!("FU_CRASH: avbryter vid {step} nr {n}");
                std::process::abort();
            }
        }
    }
}

#[derive(Debug)]
pub struct SourceReport {
    pub path: String,
    pub status: String,
    pub last_error: Option<String>,
    pub committed: i64,
    pub duplicate: i64,
    pub failed: i64,
    pub remaining: i64,
}

fn mtime_ns(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as i64)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let p = e.path();
        let hidden = e.file_name().to_string_lossy().starts_with('.');
        if e.file_type()?.is_dir() {
            if !hidden {
                walk(&p, out)?;
            }
        } else if !hidden
            && p.extension().and_then(|x| x.to_str()).is_some_and(|x| MEDIA_EXT.contains(&x.to_ascii_lowercase().as_str()))
        {
            out.push(p);
        }
    }
    Ok(())
}

/// Bildfiler vid vanlig mappöppning, med storlek och tid från mapplistningen (i Windows utan att varje fil öppnas;
/// det tog cirka 70 µs per fil). Sidofiler och DNG-konverteringens arkiv är inte egna bilder.
fn browse(dir: &Path, recursive: bool, out: &mut Vec<(PathBuf, std::fs::Metadata)>) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            if recursive && !name.eq_ignore_ascii_case(crate::dng::ORIGINALS) {
                browse(&path, true, out)?;
            }
        } else if kind.is_file() && is_media(&path) && !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("xmp")) {
            out.push((path, entry.metadata()?));
        }
    }
    Ok(())
}

/// Mappar i trädet som själva innehåller synlig media, i stabil sökvägsordning.
pub fn media_folders(dir: &Path) -> Result<Vec<PathBuf>, String> {
    media_scan(dir).map(|(folders, _)| folders)
}

/// Som `media_folders`, med antalet mediafiler i trädet (underlag för förloppet vid öppning).
pub fn media_scan(dir: &Path) -> Result<(Vec<PathBuf>, usize), String> {
    let mut files = Vec::new();
    browse(dir, true, &mut files).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut folders: Vec<_> = files.iter().filter_map(|(path, _)| path.parent().map(Path::to_path_buf)).collect();
    folders.sort();
    folders.dedup();
    Ok((folders, files.len()))
}

/// Filtyper som importen tar med.
pub fn is_media(p: &Path) -> bool {
    p.extension().and_then(|x| x.to_str()).is_some_and(|x| MEDIA_EXT.contains(&x.to_ascii_lowercase().as_str()))
}

fn set_status(c: &Connection, source: i64, status: &str, err: Option<&str>) -> rusqlite::Result<()> {
    c.execute("UPDATE source SET status = ?1, last_error = ?2 WHERE id = ?3", params![status, err, source]).map(|_| ())
}

fn register(c: &Connection, path: &Path) -> rusqlite::Result<i64> {
    let (vol, root) = volume::identity(path);
    c.execute(
        "INSERT INTO source (volume, root, path) VALUES (?1, ?2, ?3)
         ON CONFLICT (volume, root) DO UPDATE SET path = excluded.path",
        params![vol, root, path.to_string_lossy()],
    )?;
    c.query_row("SELECT id FROM source WHERE volume = ?1 AND root = ?2", params![vol, root], |r| r.get(0))
}

fn insert_discovered(c: &Connection, source: i64, rel: &str, name: &str, size: i64, mt: i64, m: &meta::Meta) -> rusqlite::Result<i64> {
    c.execute("INSERT OR IGNORE INTO camera (make, model, serial) VALUES (?1, ?2, ?3)", params![m.make, m.model, m.serial])?;
    let cam: i64 = c.query_row("SELECT id FROM camera WHERE make = ?1 AND model = ?2 AND serial = ?3", params![m.make, m.model, m.serial], |r| r.get(0))?;
    c.execute(
        "INSERT INTO file (source_id, rel_path, name, size, mtime_ns, state, camera_id, capture_ns, capture_estimated, duration_ms, codec, date_v)
         VALUES (?1, ?2, ?3, ?4, ?5, 'queued', ?6, ?7, ?8, ?9, ?10, 1)",
        params![source, rel, name, size, mt, cam, m.capture_ns, m.estimated, m.video.as_ref().map_or(0, |v| v.0), m.video.as_ref().map_or("", |v| v.1.as_str())],
    )?;
    Ok(c.last_insert_rowid())
}

/// Lägger till filer som inte redan finns i katalogen. Kända filer (samma relativa sökväg, storlek och mtime) rörs inte.
/// Filer som bara finns i molnet hoppas över i stället för att laddas ner i tysthet; returnerar hur många.
fn discover(job: &Path, source: i64, root: &Path) -> Result<usize, String> {
    let mut c = db::open(job).map_err(|e| e.to_string())?;
    let mut files = vec![];
    walk(root, &mut files).map_err(|e| format!("{}: {e}", root.display()))?;
    files.sort();
    // Metadata läses utan lås; sedan skrivs allt i en kort IMMEDIATE-transaktion. En vanlig (deferred) transaktion
    // som uppgraderas till skrivning får SQLITE_BUSY direkt i WAL-läge när en annan källa skriver samtidigt.
    let (mut new, mut cloud) = (vec![], 0);
    for p in files {
        let md = std::fs::metadata(&p).map_err(|e| e.to_string())?;
        if volume::cloud_only(&md) {
            cloud += 1;
            continue;
        }
        let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
        let (size, mt) = (md.len() as i64, mtime_ns(&md));
        let known: Option<i64> = c
            .query_row("SELECT id FROM file WHERE source_id = ?1 AND rel_path = ?2 AND size = ?3 AND mtime_ns = ?4", params![source, rel, size, mt], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        if known.is_none() {
            new.push((meta::read(&p, mt), p, rel, size, mt));
        }
    }
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
    for (m, p, rel, size, mt) in new {
        insert_discovered(&tx, source, &rel, &p.file_name().unwrap().to_string_lossy(), size, mt, &m).map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(cloud)
}

/// Öppnar en vanlig mapp som jobb utan att kopiera: filerna registreras där de ligger (`dest_rel` = sökvägen i mappen).
/// Körs varje gång mappen öppnas: nya filer läggs till, ändrade får ny storlek och tid (märkningen behålls),
/// borttagna blir `missing` och kommer tillbaka om de dyker upp igen.
/// En mapp som redan är ett importerat jobb (katalog med andra källor) lämnas orörd; returnerar då `None`.
/// Ingen kontrollsumma räknas, så att öppningen inte läser alla bilder; `hash` är NULL för de här filerna.
pub fn adopt(dir: &Path) -> Result<Option<usize>, String> {
    adopt_scope(dir, true, &|_| {})
}

/// Öppnar en fysisk bildmapp med egen katalog. Undermappar kan öppnas som egna jobb.
pub fn adopt_local(dir: &Path) -> Result<Option<usize>, String> {
    adopt_scope(dir, false, &|_| {})
}

/// Som `adopt_local`; `step(n)` anropas när n filer är genomgångna (kända filer på en gång, nya en i taget).
pub fn adopt_local_with(dir: &Path, step: &(dyn Fn(usize) + Sync)) -> Result<Option<usize>, String> {
    adopt_scope(dir, false, step)
}

fn adopt_scope(dir: &Path, recursive: bool, step: &(dyn Fn(usize) + Sync)) -> Result<Option<usize>, String> {
    let mut c = db::open(dir).map_err(|e| e.to_string())?;
    let (vol, root) = volume::identity(dir);
    let mut sources: Vec<(String, String)> = c.prepare("SELECT volume, root FROM source").and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()).map_err(|e| e.to_string())?;
    // En mappkatalog som flyttats eller kopierats med mappen (t.ex. från E: till D:) har kvar sin gamla källa. Den
    // känns igen på att den har en enda källa och att varje fil har samma relativa sökväg i källan som i mappen (eller
    // inga filer alls); källan följer då med mappen. En importkatalog (kopierad från ett kort) har andra sökvägar i
    // källan och lämnas orörd nedan.
    if sources.len() == 1 && sources[0] != (vol.clone(), root.clone()) {
        let moved: bool = c
            .query_row("SELECT NOT EXISTS (SELECT 1 FROM file WHERE dest_rel IS NULL OR rel_path != dest_rel)", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if moved {
            c.execute("UPDATE source SET volume = ?1, root = ?2, path = ?3", params![vol, root, dir.to_string_lossy()]).map_err(|e| e.to_string())?;
            sources = vec![(vol.clone(), root.clone())];
        }
    }
    if sources.iter().any(|s| *s != (vol.clone(), root.clone())) {
        // Imported catalogues are preserved as-is, except for originals restored from the Recycle Bin.
        let recycled: Vec<(i64, String)> = c.prepare("SELECT id, dest_rel FROM file WHERE state = 'recycled'")
            .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
            .map_err(|e| e.to_string())?;
        if !recycled.is_empty() {
            let tx = c.transaction().map_err(|e| e.to_string())?;
            for (id, name) in recycled {
                let relative = Path::new(&name);
                if relative.components().all(|part| matches!(part, std::path::Component::Normal(_)))
                    && std::fs::symlink_metadata(dir.join(relative)).is_ok_and(|m| m.is_file() && !volume::cloud_only(&m))
                {
                    tx.execute("UPDATE file SET state = 'committed' WHERE id = ?1 AND state = 'recycled'", [id]).map_err(|e| e.to_string())?;
                }
            }
            tx.commit().map_err(|e| e.to_string())?;
        }
        return Ok(None);
    }
    let source = register(&c, dir).map_err(|e| e.to_string())?;
    let mut files = vec![];
    if recursive {
        let mut paths = vec![];
        walk(dir, &mut paths).map_err(|e| format!("{}: {e}", dir.display()))?;
        paths.retain(|p| !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xmp")));
        paths.retain(|p| !p.strip_prefix(dir).is_ok_and(|r| r.starts_with(crate::dng::ORIGINALS)));
        for p in paths {
            let md = std::fs::metadata(&p).map_err(|e| e.to_string())?;
            files.push((p, md));
        }
    } else {
        browse(dir, false, &mut files).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let listed = files.len();
    let known: std::collections::HashMap<String, (i64, i64, i64, String)> = c
        .prepare("SELECT dest_rel, id, size, mtime_ns, state FROM file WHERE source_id = ?1")
        .and_then(|mut s| s.query_map([source], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))))?.collect())
        .map_err(|e| e.to_string())?;
    let mut seen = std::collections::HashSet::new();
    let (mut changed, mut unread) = (vec![], vec![]);
    for (p, md) in files {
        if volume::cloud_only(&md) {
            continue; // laddas inte ner i tysthet; appen varnar med cloud_only()
        }
        let rel = p.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/");
        let (size, mt) = (md.len() as i64, mtime_ns(&md));
        match known.get(&rel) {
            Some(&(id, s, m, _)) => {
                seen.insert(id);
                if (s, m) != (size, mt) {
                    changed.push((id, size, mt));
                }
            }
            None => unread.push((p, rel, size, mt)),
        }
    }
    step(listed - unread.len());
    let new = read_meta_parallel(unread, step);
    // Migrera vid första lokala indexeringen. Nya filer som senare får ett gammalt
    // filnamn ska inte ärva metadata från en äldre övermappskatalog.
    let first_local_scan = !recursive && !known.keys().any(|rel| !rel.contains(['/','\\']));
    let ancestors = if first_local_scan && !new.is_empty() { ancestor_catalogs(dir).map_err(|e| e.to_string())? } else { vec![] };
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
    // Bara rader vars tillstånd ändras skrivs; att skriva om alla tog 1,1 s för 10 000 bilder vid varje öppning.
    for (id, .., old) in known.values() {
        let state = if seen.contains(id) { "committed" } else { "missing" };
        if old != state {
            tx.execute("UPDATE file SET state = ?1 WHERE id = ?2", params![state, id]).map_err(|e| e.to_string())?;
        }
    }
    for (id, size, mt) in changed {
        tx.execute("UPDATE file SET size = ?1, mtime_ns = ?2 WHERE id = ?3", params![size, mt, id]).map_err(|e| e.to_string())?;
    }
    let added = new.len();
    for (m, p, rel, size, mt) in new {
        tx.execute("INSERT OR IGNORE INTO camera (make, model, serial) VALUES (?1, ?2, ?3)", params![m.make, m.model, m.serial]).map_err(|e| e.to_string())?;
        let cam: i64 = tx
            .query_row("SELECT id FROM camera WHERE make = ?1 AND model = ?2 AND serial = ?3", params![m.make, m.model, m.serial], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        tx.execute(
            "INSERT INTO file (source_id, rel_path, name, size, mtime_ns, state, camera_id, capture_ns, capture_estimated, duration_ms, codec, dest_rel, date_v)
             VALUES (?1, ?2, ?3, ?4, ?5, 'committed', ?6, ?7, ?8, ?9, ?10, ?2, 1)",
            params![source, rel, name, size, mt, cam, m.capture_ns, m.estimated, m.video.as_ref().map_or(0, |v| v.0), m.video.as_ref().map_or("", |v| v.1.as_str())],
        )
        .map_err(|e| e.to_string())?;
        if !ancestors.is_empty() {
            inherit_folder_metadata(&tx, tx.last_insert_rowid(), &rel, &ancestors).map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    redate(&mut c, dir)?;
    Ok(Some(added))
}

/// En gång per fil utan tagningstid: den läses om, så att kataloger från före XMP-datumen också får rätt tidsordning.
fn redate(c: &mut Connection, dir: &Path) -> Result<(), String> {
    let rows: Vec<(i64, String, i64, i64)> = c
        .prepare("SELECT id, dest_rel, capture_ns, mtime_ns FROM file WHERE state = 'committed' AND capture_estimated = 1 AND date_v = 0 AND duration_ms = 0")
        .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect())
        .map_err(|e| e.to_string())?;
    if rows.is_empty() {
        return Ok(());
    }
    // Filer som saknas eller bara finns i molnet väntar tills de finns på datorn.
    let rows: Vec<_> = rows.into_iter().filter(|r| std::fs::metadata(dir.join(&r.1)).is_ok_and(|m| !volume::cloud_only(&m))).collect();
    let metas = read_meta_parallel(rows.iter().map(|(_, rel, _, mt)| (dir.join(rel), rel.clone(), 0, *mt)).collect(), &|_| {});
    let (mut read, mut found) = (vec![], vec![]);
    for ((id, _, old, _), (m, ..)) in rows.into_iter().zip(metas) {
        if !m.estimated {
            found.push((id, old, m.capture_ns));
        }
        read.push(id);
    }
    // Ansiktena och namnen flyttas före katalogen. Går det inte (filen är upptagen) görs allt om vid nästa öppning.
    #[cfg(feature = "faces")]
    if crate::faces::retime(dir, &found).is_err() {
        return Ok(());
    }
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
    for (id, _, new) in found {
        tx.execute("UPDATE file SET capture_ns = ?1, capture_estimated = 0 WHERE id = ?2", params![new, id]).map_err(|e| e.to_string())?;
    }
    for id in read {
        tx.execute("UPDATE file SET date_v = 1 WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

/// Läser metadata för nya filer på flera trådar (EXIF-läsningen är I/O- och avkodningsbunden: 4 000 filer tog minuter i följd).
/// Ordningen bevaras.
fn read_meta_parallel(files: Vec<(PathBuf, String, i64, i64)>, step: &(dyn Fn(usize) + Sync)) -> Vec<(meta::Meta, PathBuf, String, i64, i64)> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8);
    let chunk = files.len().div_ceil(threads).max(1);
    std::thread::scope(|sc| {
        let jobs: Vec<_> = files
            .chunks(chunk)
            .map(|part| sc.spawn(move || part.iter().map(|(p, rel, size, mt)| { let m = meta::read(p, *mt); step(1); (m, p.clone(), rel.clone(), *size, *mt) }).collect::<Vec<_>>()))
            .collect();
        jobs.into_iter().flat_map(|j| j.join().expect("metadatatråd")).collect()
    })
}

struct AncestorCatalog {
    conn: Connection,
    /// Relativ katalogväg från den gamla rotmappen till den här bildmappen.
    prefix: String,
    select: String,
    update: String,
    fields: usize,
    xmp_state: bool,
    xmp_conflict: bool,
}

/// Tidigare versioner registrerade undermappar i katalogen där öppningen började.
/// Läs bara befintliga kataloger, närmaste först. En katalog i en övermapp lämnas orörd.
fn ancestor_catalogs(dir: &Path) -> rusqlite::Result<Vec<AncestorCatalog>> {
    let dir = std::fs::canonicalize(dir).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    let mut out = Vec::new();
    for parent in dir.ancestors().skip(1) {
        let Some(path) = [db::CATALOG_DIR, ".fotourval"].into_iter().map(|name| parent.join(name).join("catalog.db")).find(|p| p.is_file()) else { continue };
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(std::time::Duration::from_secs(30))?;
        conn.execute_batch("BEGIN")?;
        let cols = conn.prepare("SELECT name FROM pragma_table_info('file')")?
            .query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
        if !cols.contains("dest_rel") {
            continue;
        }
        let fields: Vec<_> = ["rating", "color", "flag", "xmp_dirty"].into_iter()
            .chain(crate::fields::TEXT_FIELDS.iter().map(|f| f.key))
            .filter(|f| cols.contains(*f)).collect();
        let selection = std::iter::once("id").chain(fields.iter().copied()).collect::<Vec<_>>().join(", ");
        let select = format!("SELECT {selection} FROM file WHERE dest_rel = ?1");
        let assignments = fields.iter().map(|col| format!("{col} = ?")).collect::<Vec<_>>().join(", ");
        let update = format!("UPDATE file SET {assignments} WHERE id = ?");
        let has_table = |name| -> rusqlite::Result<bool> {
            conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name = ?1)", [name], |r| r.get(0))
        };
        let xmp_state = has_table("xmp_state")?;
        let xmp_conflict = has_table("xmp_conflict")?;
        let prefix = dir.strip_prefix(parent).unwrap().to_string_lossy().replace('\\', "/");
        out.push(AncestorCatalog { conn, prefix, select, update, fields: fields.len(), xmp_state, xmp_conflict });
    }
    Ok(out)
}

fn inherit_folder_metadata(c: &Connection, id: i64, rel: &str, ancestors: &[AncestorCatalog]) -> rusqlite::Result<()> {
    for a in ancestors {
        let path = format!("{}/{rel}", a.prefix);
        let old: Option<(i64, Vec<rusqlite::types::Value>)> = a.conn.prepare_cached(&a.select)?.query_row(
            [&path], |r| Ok((r.get(0)?, (1..=a.fields).map(|i| r.get(i)).collect::<rusqlite::Result<_>>()?)),
        ).optional()?;
        let Some((old_id, values)) = old else { continue };
        if !values.is_empty() {
            c.prepare_cached(&a.update)?.execute(rusqlite::params_from_iter(values.into_iter().chain([id.into()])))?;
        }
        if a.xmp_state {
            let state: Option<(String, i64, i64, String, String)> = a.conn.prepare_cached(
                "SELECT hash, size, mtime_ns, seen, base FROM xmp_state WHERE file_id = ?1",
            )?.query_row([old_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            ).optional()?;
            if let Some((hash, size, mtime, seen, base)) = state {
                c.execute("INSERT INTO xmp_state (file_id, sidecar, hash, size, mtime_ns, seen, base) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![id, crate::xmp::sidecar_rel(rel), hash, size, mtime, seen, base])?;
            }
        }
        if a.xmp_conflict {
            let mut s = a.conn.prepare_cached("SELECT field, ours, theirs FROM xmp_conflict WHERE file_id = ?1")?;
            let rows = s.query_map([old_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
            for row in rows {
                let (field, ours, theirs) = row?;
                c.execute("INSERT INTO xmp_conflict (file_id, field, ours, theirs) VALUES (?1, ?2, ?3, ?4)", params![id, field, ours, theirs])?;
            }
        }
        break;
    }
    Ok(())
}

/// Efter en krasch: ta bort temporärfiler för rader som stod i `copying`.
fn recover(c: &Connection, job: &Path, buf: &mut Buf) -> Result<(), String> {
    let rows: Vec<(i64, String, String, String)> = c
        .prepare("SELECT f.id, f.dest_rel, s.path, f.rel_path FROM file f JOIN source s ON s.id = f.source_id WHERE f.state = 'copying'")
        .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect())
        .map_err(|e| e.to_string())?;
    for (id, dest, src_root, rel) in rows {
        let (fin, src) = (job.join(&dest), Path::new(&src_root).join(&rel));
        if let Err(e) = std::fs::remove_file(copy::part_path(&fin)) {
            if e.kind() != io::ErrorKind::NotFound {
                return Err(e.to_string());
            }
        }
        if !fin.exists() {
            c.execute("UPDATE file SET state = 'queued', dest_rel = NULL WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
        } else if src.exists() {
            // Kraschen kom efter hårdlänken men före katalogen hann uppdateras: kontrollera innehållet.
            let a = copy::hash_file(&fin, buf, true).map_err(|e| e.to_string())?;
            let b = copy::hash_file(&src, buf, false).map_err(|e| e.to_string())?;
            if a == b {
                c.execute("UPDATE file SET state = 'committed', hash = ?1 WHERE id = ?2", params![a.0, id]).map_err(|e| e.to_string())?;
            } else {
                // Filen med det namnet är inte vår. Den lämnas orörd och vi väljer ett nytt namn senare.
                c.execute("UPDATE file SET state = 'queued', dest_rel = NULL WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
            }
        }
        // Källan saknas: kan inte avgöras nu. Raden står kvar i `copying` tills källan sätts i igen.
    }
    Ok(())
}

enum Reserve {
    Name(String),
    Handled,
}

/// Reserverar ett namn i jobbmappen som varken används av en annan fil i katalogen eller finns på disk.
/// En identisk fil som redan finns räknas som redan importerad; en identisk fil från en annan källa som dubblett.
fn reserve(c: &Connection, job: &Path, id: i64, name: &str, src: &Path, size: i64, buf: &mut Buf) -> Result<Reserve, String> {
    let (stem, ext) = match name.rfind('.') {
        Some(i) => (&name[..i], &name[i..]),
        None => (name, ""),
    };
    let mut src_hash: Option<String> = None;
    let mut hash_src = |buf: &mut Buf| -> Result<String, String> {
        if src_hash.is_none() {
            src_hash = Some(copy::hash_file(src, buf, false).map_err(|e| e.to_string())?.0);
        }
        Ok(src_hash.clone().unwrap())
    };
    for k in 0.. {
        let cand = if k == 0 { name.to_string() } else { format!("{stem}-{k}{ext}") };
        let owner: Option<(String, Option<String>, i64)> = c
            .query_row("SELECT state, hash, size FROM file WHERE dest_rel = ?1", [&cand], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some((state, hash, osize)) = owner {
            if state == "committed" && osize == size && hash.as_deref() == Some(hash_src(buf)?.as_str()) {
                c.execute("UPDATE file SET state = 'duplicate', hash = ?1 WHERE id = ?2", params![hash, id]).map_err(|e| e.to_string())?;
                return Ok(Reserve::Handled);
            }
            continue;
        }
        let fin = job.join(&cand);
        if fin.exists() {
            if std::fs::metadata(&fin).map(|m| m.len() as i64 == size).unwrap_or(false) {
                let (h, _) = copy::hash_file(&fin, buf, true).map_err(|e| e.to_string())?;
                if h == hash_src(buf)? {
                    c.execute("UPDATE file SET state = 'committed', dest_rel = ?1, hash = ?2 WHERE id = ?3", params![cand, h, id]).map_err(|e| e.to_string())?;
                    return Ok(Reserve::Handled);
                }
            }
            continue;
        }
        if copy::part_path(&fin).symlink_metadata().is_ok() {
            continue;
        }
        match c.execute("UPDATE file SET state = 'copying', dest_rel = ?1 WHERE id = ?2", params![cand, id]) {
            Ok(_) => return Ok(Reserve::Name(cand)),
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::ConstraintViolation => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    unreachable!()
}

struct Selected<'a> {
    ids: &'a [i64],
    progress: &'a (dyn Fn() + Sync),
}

fn worker(job: &Path, source: i64, root: &Path, faults: &Faults, counters: &Counters, stop: &AtomicBool, selected: Option<Selected<'_>>) -> Result<(), String> {
    let c = db::open(job).map_err(|e| e.to_string())?;
    let mut buf = Buf::new();
    let label = root.to_string_lossy().into_owned();
    let (mut done, mut index) = (0usize, 0usize);
    let mut advance = || {
        index += 1;
        if let Some(selected) = &selected {
            (selected.progress)();
        }
        selected.as_ref().and_then(|s| s.ids.get(index).copied())
    };
    let mut selected_id = selected.as_ref().and_then(|s| s.ids.first().copied());
    set_status(&c, source, "importing", None).map_err(|e| e.to_string())?;
    loop {
        if stop.load(Ordering::SeqCst) {
            set_status(&c, source, "paused", Some("disken är full")).map_err(|e| e.to_string())?;
            return Ok(());
        }
        let simulated_gone = faults.fail_source.as_ref().is_some_and(|(part, n)| label.contains(part.as_str()) && done >= *n);
        if simulated_gone || !root.exists() {
            set_status(&c, source, "disconnected", Some("källan är inte tillgänglig")).map_err(|e| e.to_string())?;
            return Ok(());
        }
        let next: Option<(i64, String, String, i64, i64, i64, Option<String>)> = c
            .query_row(
                "SELECT id, rel_path, name, size, attempts, mtime_ns, import_name FROM file
                 WHERE source_id = ?1 AND state = 'queued' AND (?2 = 0 OR id = ?3) ORDER BY id LIMIT 1",
                params![source, selected.is_some(), selected_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((id, rel, name, size, attempts, mt, planned)) = next else {
            set_status(&c, source, "done", None).map_err(|e| e.to_string())?;
            return Ok(());
        };
        let src = root.join(&rel);
        let unchanged = || {
            std::fs::symlink_metadata(&src).is_ok_and(|m| m.is_file() && m.len() as i64 == size && mtime_ns(&m) == mt)
        };
        let reservation = if let Some(dest) = planned.as_ref() {
            if !unchanged() {
                Err("källfilen ändrades eller försvann efter skanningen".into())
            } else if job.join(dest).symlink_metadata().is_ok() {
                Err(format!("{dest} finns redan i målmappen"))
            } else {
                c.execute("UPDATE file SET state = 'copying', dest_rel = ?1 WHERE id = ?2", params![dest, id])
                    .map(|_| Reserve::Name(dest.clone()))
                    .map_err(|e| e.to_string())
            }
        } else {
            reserve(&c, job, id, &name, &src, size, &mut buf)
        };
        let dest = match reservation {
            Ok(Reserve::Name(d)) => d,
            Ok(Reserve::Handled) => {
                done += 1;
                selected_id = advance();
                continue;
            }
            Err(e) => {
                c.execute("UPDATE file SET attempts = attempts + 1, error = ?1, state = CASE WHEN attempts + 1 >= ?2 THEN 'failed' ELSE 'queued' END WHERE id = ?3", params![e, MAX_ATTEMPTS, id])
                    .map_err(|e| e.to_string())?;
                if attempts + 1 >= MAX_ATTEMPTS {
                    if !root.exists() {
                        set_status(&c, source, "disconnected", Some(&e)).map_err(|e| e.to_string())?;
                        return Ok(());
                    }
                    selected_id = advance();
                }
                continue;
            }
        };
        let mut hook = |s: Step| -> io::Result<()> {
            let i = s as usize;
            if s == Step::Copied {
                if planned.is_some() && !unchanged() {
                    return Err(io::Error::other("källfilen ändrades under kopieringen"));
                }
                if let Some(n) = faults.disk_full_after {
                    if counters.events[0].load(Ordering::SeqCst) >= n {
                        return Err(io::Error::from(io::ErrorKind::StorageFull));
                    }
                }
            }
            counters.event(faults, i);
            Ok(())
        };
        match copy::copy_verified(&src, &job.join(&dest), &mut buf, &mut hook) {
            Ok((hash, _)) => {
                c.execute("UPDATE file SET state = 'committed', hash = ?1, error = NULL WHERE id = ?2", params![hash, id]).map_err(|e| e.to_string())?;
                counters.event(faults, 4);
                done += 1;
                selected_id = advance();
            }
            Err(e) => {
                let msg = e.to_string();
                c.execute("UPDATE file SET state = 'queued', dest_rel = NULL, error = ?1 WHERE id = ?2", params![msg, id]).map_err(|e| e.to_string())?;
                if e.kind() == io::ErrorKind::StorageFull {
                    stop.store(true, Ordering::SeqCst);
                    set_status(&c, source, "paused", Some("disken är full")).map_err(|e| e.to_string())?;
                    return Ok(());
                }
                if !root.exists() {
                    set_status(&c, source, "disconnected", Some(&msg)).map_err(|e| e.to_string())?;
                    return Ok(());
                }
                if attempts + 1 >= MAX_ATTEMPTS {
                    c.execute("UPDATE file SET state = 'failed', attempts = attempts + 1 WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
                    selected_id = advance();
                } else {
                    c.execute("UPDATE file SET attempts = attempts + 1 WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
                }
            }
        }
    }
}

/// Importerar alla `sources` till jobbmappen `job`, parallellt med en tråd per källa.
fn import_lock(job: &Path) -> Result<std::fs::File, String> {
    let path = job.join(db::CATALOG_DIR).join("import.lock");
    let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false)
        .open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    file.try_lock().map_err(|e| format!("En annan import kan pågå till målmappen: {e}"))?;
    Ok(file)
}

pub fn run(job: &Path, sources: &[PathBuf], force: bool, faults: &Faults) -> Result<Vec<SourceReport>, String> {
    std::fs::create_dir_all(job).map_err(|e| e.to_string())?;
    let c = db::open(job).map_err(|e| e.to_string())?;
    let _lock = import_lock(job)?;
    let mut ids = vec![];
    for s in sources {
        let id = register(&c, s).map_err(|e| e.to_string())?;
        ids.push((id, s.clone()));
    }
    recover(&c, job, &mut Buf::new())?;

    // Upptäckt, parallellt per källa. En källa som saknas markeras och hoppas över.
    let found: Vec<Result<usize, String>> = std::thread::scope(|sc| {
        let hs: Vec<_> = ids.iter().map(|(id, root)| sc.spawn(move || if root.exists() { discover(job, *id, root) } else { Err("källan är inte tillgänglig".into()) })).collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let (mut active, mut cloud) = (vec![], vec![]);
    for ((id, root), r) in ids.iter().zip(found) {
        match r {
            Ok(n) => {
                cloud.push((*id, n));
                active.push((*id, root.clone()))
            }
            Err(e) => set_status(&c, *id, "disconnected", Some(&e)).map_err(|e| e.to_string())?,
        }
    }

    let mut need = 0i64;
    for (id, _) in &active {
        need += c
            .query_row("SELECT COALESCE(SUM(size), 0) FROM file WHERE state IN ('queued', 'copying') AND source_id = ?1", [id], |r| r.get::<_, i64>(0))
            .map_err(|e| e.to_string())?;
    }
    if let Some(free) = volume::free_bytes(job) {
        if !force && (need as u64) + SPACE_MARGIN > free {
            return Err(format!("För lite ledigt utrymme: importen behöver {:.1} GB, ledigt är {:.1} GB (--force för att ändå börja)", need as f64 / 1e9, free as f64 / 1e9));
        }
    }

    let (counters, stop) = (Counters::default(), AtomicBool::new(false));
    let errs: Vec<String> = std::thread::scope(|sc| {
        let hs: Vec<_> = active.iter().map(|(id, root)| { let (c, s) = (&counters, &stop); sc.spawn(move || worker(job, *id, root, faults, c, s, None)) }).collect();
        hs.into_iter().filter_map(|h| h.join().unwrap().err()).collect()
    });
    if let Some(e) = errs.first() {
        return Err(e.clone());
    }
    for (id, n) in cloud.into_iter().filter(|(_, n)| *n > 0) {
        let msg = format!("{n} filer finns bara i molnet och hoppades över; gör dem tillgängliga offline och importera igen");
        c.execute("UPDATE source SET last_error = ?1 WHERE id = ?2", params![msg, id]).map_err(|e| e.to_string())?;
    }
    report(&c, &ids.iter().map(|(i, _)| *i).collect::<Vec<_>>())
}

/// Resultatet av en säkerhetskopiering: kopierade, redan där, och fel per fil.
#[derive(Debug, Default)]
pub struct Mirror {
    pub copied: usize,
    pub present: usize,
    pub errors: Vec<String>,
}

/// Andra kopian: varje importerad fil i jobbet kopieras till samma plats under `backup`, verifierad mot
/// katalogens kontrollsumma. Filer som redan finns verifieras så att den kan köras om efter ett avbrott.
/// Ingenting skrivs över.
pub fn mirror(job: &Path, backup: &Path) -> Result<Mirror, String> {
    let c = db::open(job).map_err(|e| e.to_string())?;
    let rows: Vec<(String, i64, Option<String>)> = c
        .prepare("SELECT dest_rel, size, hash FROM file WHERE state = 'committed' AND dest_rel IS NOT NULL ORDER BY id")
        .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect())
        .map_err(|e| e.to_string())?;
    let mut m = Mirror::default();
    let mut buf = Buf::new();
    for (rel, size, hash) in rows {
        let dst = backup.join(&rel);
        if let Ok(md) = std::fs::metadata(&dst) {
            let verified = if md.len() as i64 != size {
                false
            } else if let Some(expected) = hash.as_deref() {
                copy::hash_file(&dst, &mut buf, true).is_ok_and(|(actual, _)| actual == expected)
            } else {
                let source_hash = copy::hash_file(&job.join(&rel), &mut buf, false);
                let backup_hash = copy::hash_file(&dst, &mut buf, true);
                matches!((source_hash, backup_hash), (Ok((source, _)), Ok((copy, _))) if source == copy)
            };
            if verified {
                m.present += 1;
            } else {
                m.errors.push(format!("{rel}: finns redan i säkerhetskopian men innehållet stämmer inte; den rörs inte"));
            }
            continue;
        }
        let r = (|| -> Result<(), String> {
            if let Some(d) = dst.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            copy::copy_backup(&job.join(&rel), &dst, &mut buf, hash.as_deref()).map_err(|e| e.to_string())
        })();
        match r {
            Ok(()) => m.copied += 1,
            Err(e) => m.errors.push(format!("{rel}: {e}")),
        }
    }
    Ok(m)
}

/// Bildfiler i mappen som bara finns i molnet. Bara attributen läses, så inget laddas ner.
pub fn cloud_only(dir: &Path) -> Vec<PathBuf> {
    let mut files = vec![];
    let _ = walk(dir, &mut files);
    files.into_iter().filter(|p| std::fs::metadata(p).is_ok_and(|m| volume::cloud_only(&m))).collect()
}

pub fn report(c: &Connection, ids: &[i64]) -> Result<Vec<SourceReport>, String> {
    ids.iter()
        .map(|id| {
            c.query_row(
                "SELECT s.path, s.status, s.last_error,
                        SUM(f.state = 'committed'), SUM(f.state = 'duplicate'), SUM(f.state = 'failed'), SUM(f.state IN ('queued', 'copying'))
                 FROM source s LEFT JOIN file f ON f.source_id = s.id WHERE s.id = ?1 GROUP BY s.id",
                [id],
                |r| {
                    Ok(SourceReport {
                        path: r.get(0)?,
                        status: r.get(1)?,
                        last_error: r.get(2)?,
                        committed: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                        duplicate: r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                        failed: r.get::<_, Option<i64>>(5)?.unwrap_or(0),
                        remaining: r.get::<_, Option<i64>>(6)?.unwrap_or(0),
                    })
                },
            )
            .map_err(|e| e.to_string())
        })
        .collect()
}

#[cfg(test)]
mod redate_tests {
    #[test]
    fn a_new_file_without_any_date_is_not_read_a_second_time() {
        let dir = std::env::temp_dir().join(format!("urval-redate-once-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.jpg"), [0xff, 0xd8, 0xff, 0xd9]).unwrap();
        // Utlösaren räknar omläsningarna: bara `redate` uppdaterar date_v.
        crate::db::open(&dir).unwrap().execute_batch("CREATE TABLE reread (n); CREATE TRIGGER t AFTER UPDATE OF date_v ON file BEGIN INSERT INTO reread VALUES (1); END;").unwrap();
        super::adopt_local(&dir).unwrap();
        let row: (bool, i64) = crate::db::open(&dir).unwrap().query_row("SELECT capture_estimated, (SELECT count(*) FROM reread) FROM file", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(row, (true, 0));
    }

    #[test]
    fn a_file_cataloged_without_a_date_gets_it_from_its_xmp_when_the_folder_opens_again() {
        let dir = std::env::temp_dir().join(format!("urval-redate-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let body = [b"http://ns.adobe.com/xap/1.0/\0".as_slice(), br#"<x photoshop:DateCreated="2010-05-19T16:50:47"/>"#].concat();
        let jpeg = [&[0xff, 0xd8, 0xff, 0xe1][..], &(body.len() as u16 + 2).to_be_bytes(), &body, &[0xff, 0xd9]].concat();
        std::fs::write(dir.join("a.jpg"), jpeg).unwrap();
        super::adopt_local(&dir).unwrap();
        // Så såg raden ut i en katalog från före 0.5.14.
        crate::db::open(&dir).unwrap().execute("UPDATE file SET capture_ns = mtime_ns, capture_estimated = 1, date_v = 0", []).unwrap();
        super::adopt_local(&dir).unwrap();
        let row: (i64, bool) = crate::db::open(&dir).unwrap().query_row("SELECT capture_ns, capture_estimated FROM file", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(row, (crate::meta::civil_ns(2010, 5, 19, 16, 50, 47), false));
    }
}
