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
        tx.execute("INSERT OR IGNORE INTO camera (make, model, serial) VALUES (?1, ?2, ?3)", params![m.make, m.model, m.serial]).map_err(|e| e.to_string())?;
        let cam: i64 = tx
            .query_row("SELECT id FROM camera WHERE make = ?1 AND model = ?2 AND serial = ?3", params![m.make, m.model, m.serial], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        tx.execute(
            "INSERT INTO file (source_id, rel_path, name, size, mtime_ns, state, camera_id, capture_ns, capture_estimated, duration_ms, codec)
             VALUES (?1, ?2, ?3, ?4, ?5, 'queued', ?6, ?7, ?8, ?9, ?10)",
            params![source, rel, name, size, mt, cam, m.capture_ns, m.estimated, m.video.as_ref().map_or(0, |v| v.0), m.video.as_ref().map_or("", |v| v.1.as_str())],
        )
        .map_err(|e| e.to_string())?;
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
    let mut c = db::open(dir).map_err(|e| e.to_string())?;
    let (vol, root) = volume::identity(dir);
    let sources: Vec<(String, String)> = c.prepare("SELECT volume, root FROM source").and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()).map_err(|e| e.to_string())?;
    if sources.iter().any(|s| *s != (vol.clone(), root.clone())) {
        return Ok(None);
    }
    let source = register(&c, dir).map_err(|e| e.to_string())?;
    let mut files = vec![];
    walk(dir, &mut files).map_err(|e| format!("{}: {e}", dir.display()))?;
    // XMP-filerna här är bildernas sidecars (appen skriver dem själv), inte egna bilder.
    files.retain(|p| !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xmp")));
    // Original som konverterats till DNG ligger kvar i RAW-original/ men är inte längre egna bilder.
    files.retain(|p| !p.strip_prefix(dir).is_ok_and(|r| r.starts_with(crate::dng::ORIGINALS)));
    files.sort();
    let known: std::collections::HashMap<String, (i64, i64, i64)> = c
        .prepare("SELECT dest_rel, id, size, mtime_ns FROM file WHERE source_id = ?1")
        .and_then(|mut s| s.query_map([source], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))?.collect())
        .map_err(|e| e.to_string())?;
    let mut seen = std::collections::HashSet::new();
    let (mut changed, mut new) = (vec![], vec![]);
    for p in files {
        let md = std::fs::metadata(&p).map_err(|e| e.to_string())?;
        if volume::cloud_only(&md) {
            continue; // laddas inte ner i tysthet; appen varnar med cloud_only()
        }
        let rel = p.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/");
        let (size, mt) = (md.len() as i64, mtime_ns(&md));
        match known.get(&rel) {
            Some(&(id, s, m)) => {
                seen.insert(id);
                if (s, m) != (size, mt) {
                    changed.push((id, size, mt));
                }
            }
            None => new.push((meta::read(&p, mt), p, rel, size, mt)),
        }
    }
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
    for &(id, ..) in known.values() {
        let state = if seen.contains(&id) { "committed" } else { "missing" };
        tx.execute("UPDATE file SET state = ?1 WHERE id = ?2", params![state, id]).map_err(|e| e.to_string())?;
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
            "INSERT INTO file (source_id, rel_path, name, size, mtime_ns, state, camera_id, capture_ns, capture_estimated, duration_ms, codec, dest_rel)
             VALUES (?1, ?2, ?3, ?4, ?5, 'committed', ?6, ?7, ?8, ?9, ?10, ?2)",
            params![source, rel, name, size, mt, cam, m.capture_ns, m.estimated, m.video.as_ref().map_or(0, |v| v.0), m.video.as_ref().map_or("", |v| v.1.as_str())],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(Some(added))
}

/// Efter en krasch: ta bort `.part`-filer och avgör varje fil som stod i `copying`.
fn recover(c: &Connection, job: &Path, buf: &mut Buf) -> Result<(), String> {
    for e in std::fs::read_dir(job).map_err(|e| e.to_string())?.flatten() {
        if e.file_name().to_string_lossy().ends_with(copy::PART_SUFFIX) {
            std::fs::remove_file(e.path()).map_err(|e| e.to_string())?;
        }
    }
    let rows: Vec<(i64, String, String, String)> = c
        .prepare("SELECT f.id, f.dest_rel, s.path, f.rel_path FROM file f JOIN source s ON s.id = f.source_id WHERE f.state = 'copying'")
        .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect())
        .map_err(|e| e.to_string())?;
    for (id, dest, src_root, rel) in rows {
        let (fin, src) = (job.join(&dest), Path::new(&src_root).join(&rel));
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
        match c.execute("UPDATE file SET state = 'copying', dest_rel = ?1 WHERE id = ?2", params![cand, id]) {
            Ok(_) => return Ok(Reserve::Name(cand)),
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::ConstraintViolation => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    unreachable!()
}

fn worker(job: &Path, source: i64, root: &Path, faults: &Faults, counters: &Counters, stop: &AtomicBool) -> Result<(), String> {
    let c = db::open(job).map_err(|e| e.to_string())?;
    let mut buf = Buf::new();
    let label = root.to_string_lossy().into_owned();
    let mut done = 0usize;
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
        let next: Option<(i64, String, String, i64, i64)> = c
            .query_row(
                "SELECT id, rel_path, name, size, attempts FROM file WHERE source_id = ?1 AND state = 'queued' ORDER BY id LIMIT 1",
                [source],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((id, rel, name, size, attempts)) = next else {
            set_status(&c, source, "done", None).map_err(|e| e.to_string())?;
            return Ok(());
        };
        let src = root.join(&rel);
        let dest = match reserve(&c, job, id, &name, &src, size, &mut buf) {
            Ok(Reserve::Name(d)) => d,
            Ok(Reserve::Handled) => {
                done += 1;
                continue;
            }
            Err(e) => {
                c.execute("UPDATE file SET attempts = attempts + 1, error = ?1, state = CASE WHEN attempts + 1 >= ?2 THEN 'failed' ELSE 'queued' END WHERE id = ?3", params![e, MAX_ATTEMPTS, id])
                    .map_err(|e| e.to_string())?;
                continue;
            }
        };
        let mut hook = |s: Step| -> io::Result<()> {
            let i = s as usize;
            if s == Step::Copied {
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
                } else {
                    c.execute("UPDATE file SET attempts = attempts + 1 WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
                }
            }
        }
    }
}

/// Importerar alla `sources` till jobbmappen `job`, parallellt med en tråd per källa.
pub fn run(job: &Path, sources: &[PathBuf], force: bool, faults: &Faults) -> Result<Vec<SourceReport>, String> {
    std::fs::create_dir_all(job).map_err(|e| e.to_string())?;
    let c = db::open(job).map_err(|e| e.to_string())?;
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
        let hs: Vec<_> = active.iter().map(|(id, root)| { let (c, s) = (&counters, &stop); sc.spawn(move || worker(job, *id, root, faults, c, s)) }).collect();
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
/// katalogens kontrollsumma. Filer som redan finns där med samma storlek hoppas över, så att den kan köras om
/// efter ett avbrott. Ingenting skrivs över.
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
            if md.len() as i64 == size {
                m.present += 1;
            } else {
                m.errors.push(format!("{rel}: finns redan i säkerhetskopian med en annan storlek; den rörs inte"));
            }
            continue;
        }
        let r = (|| -> Result<(), String> {
            if let Some(d) = dst.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            let (h, _) = copy::copy_verified(&job.join(&rel), &dst, &mut buf, &mut |_| Ok(())).map_err(|e| e.to_string())?;
            if hash.as_deref().is_some_and(|k| k != h) {
                return Err("kopian stämmer inte med kontrollsumman från importen".into());
            }
            Ok(())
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
