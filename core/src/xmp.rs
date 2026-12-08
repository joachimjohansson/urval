//! XMP-sidecars (SPEC 4.7). Katalogen är sanningen medan man arbetar; `sync` skriver ändringar till sidecars,
//! hämtar in ändringar som andra program gjort och slår ihop per fält i tre vägar:
//! bas = senast överenskommet värde, vår = katalogen, deras = filen.
//! - deras == bas → skriv vårt; vår == bas → ta deras; lika → inget; annars konflikt (inget skrivs över).
//! - RAW-filer ändras aldrig, utom DNG. JPEG, HEIC, TIFF och DNG får dessutom samma fält inbäddade i filen,
//!   eftersom Lightroom Classic inte läser sidecars för dem; bilddatan rörs inte (ExifTool skriver via en temporär fil) och katalogen får filens
//!   nya storlek, tid och kontrollsumma. shortcut: bara åt ena hållet; ändringar som andra program bäddar in i filen
//!   hämtas inte in, bara de i sidecars.
//! - Fält vi inte hanterar (Lightroom-inställningar, andra namnrymder) lämnas orörda.
//! - Sidecar: `IMG_0001.xmp` för RAW (Adobes konvention), `IMG_0001.JPG.xmp` för andra format, så att RAW+JPEG aldrig delar fil.
use crate::exiftool::ExifTool;
use crate::fields::{self, TEXT_FIELDS};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::UNIX_EPOCH;
use xxhash_rust::xxh3::xxh3_128;

/// (fält, XMP-tagg, JSON-nyckel): betyg och etikett, sedan alla textfält i registret.
fn spec() -> Vec<(&'static str, &'static str, &'static str)> {
    let mut v = vec![("rating", "XMP-xmp:Rating", "Rating"), ("label", "XMP-xmp:Label", "Label")];
    v.extend(TEXT_FIELDS.iter().map(|f| (f.key, f.xmp, f.json)));
    v
}
/// Lightrooms standardetiketter. Andra etikettsträngar lämnas orörda i filen men visas inte som färg.
pub(crate) const LABELS: [(&str, &str); 5] = [("red", "Red"), ("yellow", "Yellow"), ("green", "Green"), ("blue", "Blue"), ("purple", "Purple")];
use crate::preview::RAW_EXT;

type Fields = BTreeMap<String, String>;

pub fn sidecar_rel(dest_rel: &str) -> String {
    match dest_rel.rsplit_once('.') {
        Some((stem, ext)) if RAW_EXT.contains(&ext.to_ascii_lowercase().as_str()) => format!("{stem}.xmp"),
        _ => format!("{dest_rel}.xmp"),
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub created: usize,
    pub written: usize,
    pub pulled: usize,
    pub conflicts: usize,
    pub errors: Vec<String>,
}

struct Row {
    id: i64,
    dest_rel: String,
    ours: Fields,
    dirty: bool,
    state: Option<State>,
}

struct State {
    size: i64,
    mtime_ns: i64,
    hash: String,
    seen: Fields,
    base: Fields,
}

fn ours_from(rating: i64, color: &str, flag: &str, text: Vec<String>) -> Fields {
    let rating = if flag == "reject" { "-1".to_string() } else if rating > 0 { rating.to_string() } else { String::new() };
    let label = LABELS.iter().find(|(c, _)| *c == color).map(|(_, l)| l.to_string()).unwrap_or_default();
    spec().iter().map(|s| s.0.to_string()).zip([rating, label].into_iter().chain(text)).collect()
}

fn to_json(f: &Fields) -> String {
    serde_json::to_string(f).unwrap()
}

fn from_json(s: &str) -> Fields {
    serde_json::from_str(s).unwrap_or_default()
}

fn mtime_ns(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as i64)
}

fn file_hash(p: &Path) -> Option<String> {
    std::fs::read(p).ok().map(|b| format!("{:032x}", xxh3_128(&b)))
}

fn norm_path(s: &str) -> String {
    s.replace('\\', "/").to_lowercase()
}

/// Läser våra fält ur sidecars. Saknade taggar blir "".
fn read_theirs(et: &mut ExifTool, paths: &[PathBuf]) -> Result<HashMap<String, Fields>, String> {
    let mut out = HashMap::new();
    for chunk in paths.chunks(50) {
        let mut args: Vec<String> = ["-j", "-n", "-sep", ", "].iter().map(|s| s.to_string()).collect();
        args.extend(spec().iter().map(|s| format!("-{}", s.1)));
        args.extend(chunk.iter().map(|p| p.to_string_lossy().into_owned()));
        let o = et.run(&args).map_err(|e| e.to_string())?;
        if o.stdout.trim().is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(&o.stdout).map_err(|e| format!("ExifTool-JSON: {e}"))?;
        for obj in v.as_array().into_iter().flatten() {
            let src = obj.get("SourceFile").and_then(Value::as_str).unwrap_or_default();
            let mut f = Fields::new();
            for (field, _, key) in spec() {
                let s = match obj.get(key) {
                    None | Some(Value::Null) => String::new(),
                    Some(Value::Number(n)) => n.to_string(),
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Array(a)) => a.iter().map(|x| x.as_str().map(str::to_string).unwrap_or_else(|| x.to_string())).collect::<Vec<_>>().join(", "),
                    Some(x) => x.to_string(),
                };
                let s = match field {
                    "rating" if s == "0" => String::new(),
                    "rating" | "label" => s.trim().to_string(),
                    _ => fields::normalize(field, &s),
                };
                f.insert(field.to_string(), s);
            }
            out.insert(norm_path(src), f);
        }
    }
    Ok(out)
}

fn write(et: &mut ExifTool, path: &Path, fields: &Fields) -> Result<(), String> {
    write_many(et, &[path], fields).map_err(|e| format!("{}: {e}", path.display()))
}

/// Samma fält till flera filer i ett ExifTool-anrop.
fn write_many(et: &mut ExifTool, paths: &[&Path], fields: &Fields) -> Result<(), String> {
    let mut args: Vec<String> = ["-overwrite_original", "-sep", ", "].iter().map(|s| s.to_string()).collect();
    let spec = spec();
    for (f, v) in fields {
        let tag = spec.iter().find(|s| s.0 == f).unwrap().1;
        args.push(format!("-{tag}={v}"));
        // Under upphovsrätt, som Lightroom visar det.
        if f == "rights" && !v.is_empty() {
            args.push("-XMP-xmpRights:Marked=True".into());
        }
    }
    // I själva bildfilen även EXIF- och IPTC-taggarna, där många program letar efter fotografen.
    let image = paths.first().is_some_and(|p| !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("xmp")));
    for key in ["creator", "rights"] {
        let Some(v) = fields.get(key) else { continue };
        if key == "creator" {
            args.push(format!("-XMP-exifEX:Photographer={v}"));
        }
        if image {
            args.extend(fields::get(key).unwrap().iim.iter().map(|t| format!("-{t}={v}")));
            if key == "creator" {
                args.push(format!("-ExifIFD:Photographer={v}"));
            }
            if !v.is_ascii() {
                args.push("-IPTC:CodedCharacterSet=UTF8".into()); // annars blir å, ä och ö fel i IPTC
            }
        }
    }
    args.extend(paths.iter().map(|p| p.to_string_lossy().into_owned()));
    let o = et.run(&args).map_err(|e| e.to_string())?;
    let errs: Vec<&String> = o.errors.iter().filter(|e| !e.starts_with("Warning")).collect();
    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("; "))
    }
}

/// För in ett värde från filen i katalogen.
fn apply_theirs(c: &Connection, id: i64, field: &str, v: &str) -> rusqlite::Result<()> {
    match field {
        "rating" if v == "-1" => c.execute("UPDATE file SET rating = 0, flag = 'reject' WHERE id = ?1", [id]),
        "rating" => {
            let n = v.parse::<i64>().unwrap_or(0).clamp(0, 5);
            c.execute("UPDATE file SET rating = ?1, flag = CASE WHEN flag = 'reject' THEN '' ELSE flag END WHERE id = ?2", params![n, id])
        }
        "label" => {
            let color = LABELS.iter().find(|(_, l)| l.eq_ignore_ascii_case(v)).map(|(c, _)| *c).unwrap_or("");
            c.execute("UPDATE file SET color = ?1 WHERE id = ?2", params![color, id])
        }
        f if fields::get(f).is_some() => c.execute(&format!("UPDATE file SET {f} = ?1 WHERE id = ?2"), params![v, id]),
        _ => Ok(0),
    }
    .map(|_| ())
}

/// Alla importerade filer, eller bara `only`.
fn load(c: &Connection, only: Option<i64>) -> rusqlite::Result<Vec<Row>> {
    let mut s = c.prepare(&format!(
        "SELECT f.id, f.dest_rel, f.rating, f.color, f.flag, f.xmp_dirty,
                x.size, x.mtime_ns, x.hash, x.seen, x.base, {}
         FROM file f LEFT JOIN xmp_state x ON x.file_id = f.id WHERE f.state = 'committed' {} ORDER BY f.id",
        TEXT_FIELDS.iter().map(|f| format!("f.{}", f.key)).collect::<Vec<_>>().join(", "),
        only.map_or(String::new(), |id| format!("AND f.id = {id}"))
    ))?;
    let rows = s.query_map([], |r| {
        let state = match r.get::<_, Option<i64>>(6)? {
            Some(size) => Some(State { size, mtime_ns: r.get(7)?, hash: r.get(8)?, seen: from_json(&r.get::<_, String>(9)?), base: from_json(&r.get::<_, String>(10)?) }),
            None => None,
        };
        let text = (0..TEXT_FIELDS.len()).map(|i| r.get(11 + i)).collect::<rusqlite::Result<Vec<String>>>()?;
        Ok(Row {
            id: r.get(0)?,
            dest_rel: r.get(1)?,
            ours: ours_from(r.get(2)?, &r.get::<_, String>(3)?, &r.get::<_, String>(4)?, text),
            dirty: r.get(5)?,
            state,
        })
    })?;
    rows.collect()
}

fn save_state(c: &Connection, id: i64, rel: &str, p: &Path, seen: &Fields, base: &Fields) -> Result<(), String> {
    let m = std::fs::metadata(p).map_err(|e| e.to_string())?;
    let hash = file_hash(p).ok_or("kunde inte läsa sidecar")?;
    c.execute(
        "INSERT OR REPLACE INTO xmp_state (file_id, sidecar, hash, size, mtime_ns, seen, base) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![id, rel, hash, m.len() as i64, mtime_ns(&m), to_json(seen), to_json(base)],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Synkar alla importerade filer mot sina sidecars. Säker att köra ofta: gör bara något för filer som är
/// ändrade i katalogen eller vars sidecar ändrats utanför appen.
/// Bara en synk åt gången i processen: bakgrundssynken väntar medan en DNG-konvertering håller vakten.
static RUNNING: Mutex<()> = Mutex::new(());

pub fn exclusive() -> MutexGuard<'static, ()> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn sync(c: &mut Connection, job: &Path, et: &mut ExifTool) -> Result<Report, String> {
    let _g = exclusive();
    sync_held(c, job, et)
}

/// Som `sync`; `progress` får antalet filer varje gång ett paket är skrivet och sparat i katalogen.
pub fn sync_with(c: &mut Connection, job: &Path, et: &mut ExifTool, progress: &mut dyn FnMut(usize)) -> Result<Report, String> {
    let _g = exclusive();
    sync_files(c, job, et, progress)
}

/// Som `sync`, för den som redan håller `exclusive()`.
pub fn sync_held(c: &mut Connection, job: &Path, et: &mut ExifTool) -> Result<Report, String> {
    sync_files(c, job, et, &mut |_| {})
}

fn sync_files(c: &mut Connection, job: &Path, et: &mut ExifTool, progress: &mut dyn FnMut(usize)) -> Result<Report, String> {
    // Under ett namnbyte flyttas filerna; en sidecar får inte skrivas till ett namn som håller på att ändras.
    if crate::rename::lock_path(job).exists() {
        return Ok(Report::default());
    }
    let rows = load(c, None).map_err(|e| e.to_string())?;
    let mut rep = Report::default();
    // (rad, relativ sökväg, full sökväg, finns, ändrad utanför appen)
    let mut work = vec![];
    for r in rows {
        let rel = sidecar_rel(&r.dest_rel);
        let p = job.join(&rel);
        let md = std::fs::metadata(&p).ok();
        let changed = match (&md, &r.state) {
            (Some(_), None) => true, // fanns innan vi kände till den, t.ex. från Lightroom
            (Some(m), Some(s)) if m.len() as i64 != s.size || mtime_ns(m) != s.mtime_ns => {
                // Bara rörd (samma innehåll)? Uppdatera tiden och gå vidare.
                if file_hash(&p).as_deref() == Some(s.hash.as_str()) {
                    c.execute("UPDATE xmp_state SET mtime_ns = ?1 WHERE file_id = ?2", params![mtime_ns(m), r.id]).map_err(|e| e.to_string())?;
                    false
                } else {
                    true
                }
            }
            _ => false,
        };
        let missing_again = md.is_none() && r.state.is_some();
        if r.dirty || changed || missing_again {
            work.push((r, rel, p, md.is_some(), changed));
        }
    }
    let to_read: Vec<PathBuf> = work.iter().filter(|w| w.4).map(|w| w.2.clone()).collect();
    let theirs_map = read_theirs(et, &to_read)?;

    // Steg 1: slå ihop per fält och för in andra programs ändringar i katalogen. Skrivningarna samlas och görs i steg 2.
    let tx = c.transaction().map_err(|e| e.to_string())?;
    let mut pending: Vec<Pending> = vec![];
    for (r, rel, p, exists, changed) in work {
        let c = &*tx;
        let theirs: Option<Fields> = if !exists {
            None
        } else if changed {
            match theirs_map.get(&norm_path(&p.to_string_lossy())) {
                Some(t) => Some(t.clone()),
                None => {
                    rep.errors.push(format!("{}: kunde inte läsas", p.display()));
                    continue;
                }
            }
        } else {
            r.state.as_ref().map(|s| s.seen.clone())
        };
        let base = r.state.as_ref().map(|s| s.base.clone());
        let (mut to_write, mut new_base, mut conflicts) = (Fields::new(), Fields::new(), vec![]);
        let mut pulled = false;
        for (f, _, _) in spec() {
            let t = theirs.as_ref().map(|t| t.get(f).cloned().unwrap_or_default());
            let mut o = r.ours.get(f).cloned().unwrap_or_default();
            // En etikett som inte är en av våra färger (t.ex. Bridges "Select") ägs av det andra programmet:
            // katalogen kan inte visa den, men den får inte raderas för det.
            if f == "label" && o.is_empty() && t.as_ref().is_some_and(|t| !t.is_empty() && !LABELS.iter().any(|(_, l)| l.eq_ignore_ascii_case(t))) {
                o = t.clone().unwrap();
            }
            let b = base.as_ref().map(|b| b.get(f).cloned().unwrap_or_default());
            let nb = match (&b, t) {
                (_, None) => {
                    if !o.is_empty() {
                        to_write.insert(f.into(), o.clone());
                    }
                    o
                }
                // Sidecarfilen har redan vårt värde men basen inte: förra skrivningen kan ha avbrutits före bildfilen.
                (b, Some(t)) if r.dirty && t == o && b.as_ref() != Some(&o) && (b.is_some() || !o.is_empty()) && embeds(&r.dest_rel) => {
                    to_write.insert(f.into(), o.clone());
                    o
                }
                (_, Some(t)) if t == o => t,
                (None, Some(t)) if o.is_empty() => {
                    apply_theirs(c, r.id, f, &t).map_err(|e| e.to_string())?;
                    pulled = true;
                    t
                }
                (None, Some(t)) if t.is_empty() => {
                    to_write.insert(f.into(), o.clone());
                    o
                }
                (Some(b), Some(t)) if &t == b => {
                    to_write.insert(f.into(), o.clone());
                    o
                }
                (Some(b), Some(t)) if &o == b => {
                    apply_theirs(c, r.id, f, &t).map_err(|e| e.to_string())?;
                    pulled = true;
                    t
                }
                (b, Some(t)) => {
                    conflicts.push((f, o.clone(), t));
                    b.clone().unwrap_or_default() // basen står kvar tills användaren valt
                }
            };
            new_base.insert(f.into(), nb);
        }
        c.execute("DELETE FROM xmp_conflict WHERE file_id = ?1", [r.id]).map_err(|e| e.to_string())?;
        for (f, o, t) in &conflicts {
            c.execute("INSERT INTO xmp_conflict (file_id, field, ours, theirs) VALUES (?1, ?2, ?3, ?4)", params![r.id, f, o, t]).map_err(|e| e.to_string())?;
        }
        rep.conflicts += conflicts.len();
        rep.pulled += pulled as usize;
        let seen = theirs.clone().unwrap_or_else(|| spec().iter().map(|s| (s.0.to_string(), String::new())).collect());
        let embed = embeds(&r.dest_rel).then(|| job.join(&r.dest_rel));
        pending.push(Pending { id: r.id, rel, sidecar: p, exists, embed, to_write, seen, new_base, ours: r.ours });
    }
    tx.commit().map_err(|e| e.to_string())?;

    // Steg 2: filer med exakt samma ändring (t.ex. betyg 3 på 1 000 bilder) skrivs i samma ExifTool-anrop.
    // Misslyckas ett gemensamt anrop skrivs filerna en och en, så att felet hamnar på rätt fil.
    let mut groups: BTreeMap<&Fields, Vec<usize>> = BTreeMap::new();
    for (i, w) in pending.iter().enumerate().filter(|(_, w)| !w.to_write.is_empty()) {
        groups.entry(&w.to_write).or_default().push(i);
    }
    let chunks: Vec<(&Fields, &[usize])> = groups.iter().flat_map(|(f, idx)| idx.chunks(25).map(move |c| (*f, c))).collect();
    // Ett paket: sidecars, sedan själva filen för dem som bäddar in. Fel per fil, i paketets ordning.
    let run = |et: &mut ExifTool, (fields, chunk): (&Fields, &[usize])| -> Vec<(usize, String)> {
        let mut errs = vec![];
        let sidecars: Vec<&Path> = chunk.iter().map(|&i| pending[i].sidecar.as_path()).collect();
        let mut ok = vec![];
        for (&i, r) in chunk.iter().zip(write_each(et, &sidecars, fields)) {
            match r {
                Ok(()) => ok.push(i),
                Err(e) => errs.push((i, e)), // katalogen står kvar som ändrad och försöker igen nästa gång
            }
        }
        let embeds: Vec<usize> = ok.into_iter().filter(|&i| pending[i].embed.is_some()).collect();
        let files: Vec<&Path> = embeds.iter().map(|&i| pending[i].embed.as_deref().unwrap()).collect();
        for (&i, r) in embeds.iter().zip(write_each(et, &files, fields)) {
            if let Err(e) = r {
                errs.push((i, e)); // sidecarn är skriven men filen inte: försök igen nästa gång
            }
        }
        errs
    };
    // Det som inte ska skrivas är klart direkt.
    let unchanged: Vec<usize> = (0..pending.len()).filter(|&i| pending[i].to_write.is_empty()).collect();
    commit(c, &pending, &unchanged, vec![], &mut rep)?;
    // ExifTool skriver en fil i taget (cirka 8 ms för en sidecar och 18 ms för en JPEG med realtidsskydd på), så stora
    // mängder fördelas på fler ExifTool-processer. Under 200 filer lönar det sig inte att starta dem.
    // Varje paket sparas i katalogen när det är skrivet, så att ett avbrott inte kostar allt.
    let total: usize = chunks.iter().map(|c| c.1.len()).sum();
    if total < 200 {
        for chunk in &chunks {
            let errs = run(et, *chunk);
            commit(c, &pending, chunk.1, errs, &mut rep)?;
            progress(chunk.1.len());
        }
    } else {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let (send, results) = std::sync::mpsc::channel::<(&[usize], Vec<(usize, String)>)>();
        std::thread::scope(|s| -> Result<(), String> {
            for _ in 0..4.min(chunks.len()) {
                let (send, run, chunks, next) = (send.clone(), &run, &chunks, &next);
                s.spawn(move || {
                    let mut own = match ExifTool::start() {
                        Ok(e) => e,
                        Err(e) => return drop(send.send((&[], vec![(usize::MAX, format!("ExifTool: {e}"))]))),
                    };
                    while let Some(chunk) = chunks.get(next.fetch_add(1, std::sync::atomic::Ordering::SeqCst)) {
                        if send.send((chunk.1, run(&mut own, *chunk))).is_err() {
                            break; // katalogen gick inte att spara: skriv inte mer
                        }
                    }
                });
            }
            drop(send);
            for (idx, errs) in results {
                commit(c, &pending, idx, errs, &mut rep)?;
                progress(idx.len());
            }
            Ok(())
        })?;
    }
    Ok(rep)
}

/// För in de skrivna filerna (`idx` i `pending`) i katalogen i en transaktion. De med fel står kvar som ändrade.
fn commit(c: &mut Connection, pending: &[Pending], idx: &[usize], errs: Vec<(usize, String)>, rep: &mut Report) -> Result<(), String> {
    let failed: Vec<usize> = errs.iter().map(|e| e.0).collect();
    rep.errors.extend(errs.into_iter().map(|e| e.1));
    let tx = c.transaction().map_err(|e| e.to_string())?;
    for w in idx.iter().filter(|i| !failed.contains(i)).map(|&i| &pending[i]) {
        let mut seen = w.seen.clone();
        if !w.to_write.is_empty() {
            if w.exists { rep.written += 1 } else { rep.created += 1 }
            if let Some(f) = &w.embed {
                embedded(&tx, w.id, f)?;
            }
            seen.extend(w.to_write.clone());
        }
        if w.sidecar.exists() {
            save_state(&tx, w.id, &w.rel, &w.sidecar, &seen, &w.new_base)?;
        }
        // Det som sparats medan filen skrevs är inte skrivet: då står den kvar som ändrad till nästa varv.
        if load(&tx, Some(w.id)).map_err(|e| e.to_string())?.first().is_some_and(|now| now.ours == w.ours) {
            tx.execute("UPDATE file SET xmp_dirty = 0 WHERE id = ?1", [w.id]).map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())
}

/// En fil som synken ska skriva och sedan föra in i katalogen.
struct Pending {
    id: i64,
    rel: String,
    sidecar: PathBuf,
    exists: bool,
    /// Själva filen, när märkningen också bäddas in (JPEG, HEIC, TIFF, DNG).
    embed: Option<PathBuf>,
    to_write: Fields,
    seen: Fields,
    new_base: Fields,
    /// Katalogens värden när filen lästes.
    ours: Fields,
}

/// Skriver samma fält till alla filerna i ett ExifTool-anrop; vid fel en och en. Ett resultat per fil.
fn write_each(et: &mut ExifTool, paths: &[&Path], fields: &Fields) -> Vec<Result<(), String>> {
    match paths {
        [] => vec![],
        [p] => vec![write(et, p, fields)],
        _ if write_many(et, paths, fields).is_ok() => paths.iter().map(|_| Ok(())).collect(),
        _ => paths.iter().map(|p| write(et, p, fields)).collect(),
    }
}

/// Format där märkningen också bäddas in i själva filen: Lightroom Classic läser inte sidecars för dem
/// (JPEG, HEIC, TIFF och DNG; DNG är den enda RAW-filen som ändras).
pub(crate) fn embeds(dest_rel: &str) -> bool {
    dest_rel.rsplit_once('.').is_some_and(|(_, e)| ["jpg", "jpeg", "heic", "heif", "hif", "tif", "tiff", "dng"].contains(&e.to_ascii_lowercase().as_str()))
}

/// För in den inbäddade filens nya storlek, tid och (för importerade filer) kontrollsumma i katalogen,
/// så att `verify` och öppningen av mappen inte ser filen som ändrad utifrån.
fn embedded(c: &Connection, id: i64, path: &Path) -> Result<(), String> {
    let m = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let had_hash: bool = c.query_row("SELECT hash IS NOT NULL FROM file WHERE id = ?1", [id], |r| r.get(0)).map_err(|e| e.to_string())?;
    let hash = if had_hash { Some(crate::copy::hash_file(path, &mut crate::copy::Buf::new(), false).map_err(|e| format!("{}: {e}", path.display()))?.0) } else { None };
    c.execute("UPDATE file SET size = ?1, mtime_ns = ?2, hash = COALESCE(?3, hash) WHERE id = ?4", params![m.len() as i64, mtime_ns(&m), hash, id]).map_err(|e| e.to_string())?;
    Ok(())
}

pub struct Conflict {
    pub file_id: i64,
    pub name: String,
    pub field: String,
    pub ours: String,
    pub theirs: String,
}

pub fn conflicts(c: &Connection) -> rusqlite::Result<Vec<Conflict>> {
    let mut s = c.prepare("SELECT x.file_id, f.dest_rel, x.field, x.ours, x.theirs FROM xmp_conflict x JOIN file f ON f.id = x.file_id WHERE f.state = 'committed' ORDER BY f.dest_rel, x.field")?;
    let rows = s.query_map([], |r| Ok(Conflict { file_id: r.get(0)?, name: r.get(1)?, field: r.get(2)?, ours: r.get(3)?, theirs: r.get(4)? }))?;
    rows.collect()
}

/// Löser en konflikt. `keep_theirs`: filens värde tas in i katalogen; annars skrivs katalogens värde vid nästa synk.
/// I båda fallen blir filens värde ny bas, så att nästa synk ser det som överenskommet.
pub fn resolve(c: &Connection, file_id: i64, field: &str, keep_theirs: bool) -> Result<(), String> {
    let theirs: String = c
        .query_row("SELECT theirs FROM xmp_conflict WHERE file_id = ?1 AND field = ?2", params![file_id, field], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?
        .ok_or("ingen sådan konflikt")?;
    let base: String = c.query_row("SELECT base FROM xmp_state WHERE file_id = ?1", [file_id], |r| r.get(0)).map_err(|e| e.to_string())?;
    let mut base = from_json(&base);
    base.insert(field.into(), theirs.clone());
    if keep_theirs {
        apply_theirs(c, file_id, field, &theirs).map_err(|e| e.to_string())?;
    }
    c.execute("UPDATE xmp_state SET base = ?1 WHERE file_id = ?2", params![to_json(&base), file_id]).map_err(|e| e.to_string())?;
    c.execute("DELETE FROM xmp_conflict WHERE file_id = ?1 AND field = ?2", params![file_id, field]).map_err(|e| e.to_string())?;
    c.execute("UPDATE file SET xmp_dirty = 1 WHERE id = ?1", [file_id]).map_err(|e| e.to_string())?;
    Ok(())
}

/// (filer med ändringar som inte skrivits, olösta konflikter)
pub fn pending(c: &Connection) -> rusqlite::Result<(i64, i64)> {
    c.query_row("SELECT (SELECT COUNT(*) FROM file WHERE state = 'committed' AND xmp_dirty = 1),
        (SELECT COUNT(*) FROM xmp_conflict x JOIN file f ON f.id = x.file_id WHERE f.state = 'committed')", [], |r| Ok((r.get(0)?, r.get(1)?)))
}

/// Bilder vars ändringar väntar på att skrivas. Ett RAW/JPEG-par räknas som den bild som visas.
pub fn dirty(c: &Connection) -> rusqlite::Result<Vec<i64>> {
    let units = crate::query::units(c)?;
    let mut s = c.prepare("SELECT id FROM file WHERE state = 'committed' AND xmp_dirty = 1")?;
    let mut ids = s.query_map([], |r| r.get::<_, i64>(0))?.map(|id| id.map(|id| units.get(&id).copied().unwrap_or(id))).collect::<rusqlite::Result<Vec<_>>>()?;
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// All metadata i en fil (EXIF, IPTC, XMP, MakerNotes) som (grupp:tagg, värde), för metadatapanelen.
pub fn all_tags(et: &mut ExifTool, path: &Path) -> Result<Vec<(String, String)>, String> {
    let o = et.run(&["-j".into(), "-G1".into(), path.to_string_lossy().into_owned()]).map_err(|e| e.to_string())?;
    if !o.errors.is_empty() && o.stdout.trim().is_empty() {
        return Err(o.errors.join("; "));
    }
    let v: Value = serde_json::from_str(&o.stdout).map_err(|e| e.to_string())?;
    let obj = v.as_array().and_then(|a| a.first()).and_then(Value::as_object).ok_or("tomt svar från ExifTool")?;
    Ok(obj
        .iter()
        .filter(|(k, _)| *k != "SourceFile" && !k.starts_with("ExifTool:"))
        .map(|(k, v)| (k.clone(), v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())))
        .collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn sidecar_names_never_collide_for_raw_and_jpeg_pairs() {
        assert_eq!(super::sidecar_rel("IMG_0001.CR2"), "IMG_0001.xmp");
        assert_eq!(super::sidecar_rel("IMG_0001.JPG"), "IMG_0001.JPG.xmp");
        assert_eq!(super::sidecar_rel("utan_andelse"), "utan_andelse.xmp");
    }
}
