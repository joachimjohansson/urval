//! Konvertering av RAW-filer till DNG med Adobe DNG Converter (förlustfri eller förlustig, förhandsvisning i full
//! storlek eller mellanstor, se `Options`).
//! Per fil: XMP-synken körs först (konverteraren läser sidecarn, så märkningen följer med), konverteringen görs
//! till en tillfällig mapp, DNG-filen kontrolleras mot originalet (pixelstorlek, kamera och tid enligt ExifTool,
//! och att LibRaw kan öppna den), läggs bredvid originalet, katalogens rad pekar om till den, och originalet
//! flyttas till `RAW-original/` i jobbet. Ingenting skrivs över och inga original tas bort.
use crate::exiftool::ExifTool;
use crate::{db, preview, xmp};
use rusqlite::params;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Mappen i jobbet där originalen hamnar efter konverteringen. Öppningen av mappen (import::adopt) hoppar över den.
pub const ORIGINALS: &str = "RAW-original";

/// `FU_DNG_CONVERTER`, annars Adobes standardplats på Windows.
pub fn find() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("FU_DNG_CONVERTER") {
        return Some(PathBuf::from(p)).filter(|p| p.is_file());
    }
    // shortcut: bara Windows-sökvägen; på macOS ligger den i /Applications/Adobe DNG Converter.app.
    Some(PathBuf::from(r"C:\Program Files\Adobe\Adobe DNG Converter\Adobe DNG Converter.exe")).filter(|p| p.is_file())
}

#[derive(Debug, Default)]
pub struct Report {
    pub converted: usize,
    pub bytes_before: u64,
    pub bytes_after: u64,
    pub skipped: Vec<String>,
    pub errors: Vec<String>,
    /// Filer som inte konverterades för att man stoppade.
    pub stopped: usize,
}

/// Pixelstorlekar, kamera och tid enligt ExifTool, för att jämföra original och DNG. Storlekarna är beskärningen
/// (DefaultCropSize, finns i DNG) och sedan ImageSize. Originalets ImageSize motsvarar DNG-filens beskärning i vissa
/// format (CR2 4992×3328, RAF) och hela sensorytan i andra (NEF 8288×5520 mot beskärningen 8256×5504, ORF). En
/// förlustig DNG har bara beskärningen kvar.
fn identity(et: &mut ExifTool, p: &Path) -> Result<(Vec<String>, String, String), String> {
    let args: Vec<String> = ["-j", "-Composite:ImageSize", "-DefaultCropSize", "-Model", "-DateTimeOriginal"].iter().map(|s| s.to_string()).chain([p.to_string_lossy().into_owned()]).collect();
    let o = et.run(&args).map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&o.stdout).map_err(|e| format!("ExifTool-JSON: {e}"))?;
    let s = |k: &str| v[0][k].as_str().map(str::to_string).unwrap_or_default();
    let sizes = [s("DefaultCropSize").replace(' ', "x"), s("ImageSize")].into_iter().filter(|c| !c.is_empty()).collect();
    Ok((sizes, s("Model"), s("DateTimeOriginal")))
}

/// DNG-filen är originalet: samma kamera och tid, och en av DNG-filens storlekar är originalets eller som mest 3 %
/// mindre per sida (kanter som beskärs bort; störst bland provade kameror är ORF, 5240×3912 mot 5184×3888).
fn same_picture(original: &(Vec<String>, String, String), dng: &(Vec<String>, String, String)) -> bool {
    let wh = |s: &String| s.split_once('x').and_then(|(w, h)| Some((w.trim().parse::<u64>().ok()?, h.trim().parse::<u64>().ok()?)));
    let Some((ow, oh)) = original.0.first().and_then(wh) else { return false };
    let close = |d: u64, o: u64| d <= o && d * 100 >= o * 97;
    dng.0.iter().filter_map(wh).any(|(w, h)| close(w, ow) && close(h, oh)) && (&original.1, &original.2) == (&dng.1, &dng.2)
}

/// RAW-filer (inte DNG) bland de valda bildernas hela bild-enheter: (id, sökväg i jobbet, har kontrollsumma, storlek).
fn todo(c: &rusqlite::Connection, ids: &[i64]) -> Result<Vec<(i64, String, bool, u64)>, String> {
    let ids = crate::query::with_members(c, ids).map_err(|e| e.to_string())?;
    let mut out = vec![];
    for id in ids {
        let Some((rel, had_hash, size)): Option<(String, bool, i64)> =
            c.query_row("SELECT dest_rel, hash IS NOT NULL, size FROM file WHERE id = ?1 AND state = 'committed'", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).ok()
        else {
            continue;
        };
        let p = Path::new(&rel);
        if preview::is_raw(p) && !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dng")) {
            out.push((id, rel, had_hash, size as u64));
        }
    }
    Ok(out)
}

/// Hur många RAW-filer som skulle konverteras och hur stora de är, för frågan innan man börjar.
pub fn plan(job: &Path, ids: &[i64]) -> Result<(usize, u64), String> {
    let t = todo(&db::open(job).map_err(|e| e.to_string())?, ids)?;
    Ok((t.len(), t.iter().map(|t| t.3).sum()))
}

/// Läget under konverteringen: klara av totalt, filen som konverteras nu och storleken före och efter för de klara.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
    pub current: String,
    pub bytes_before: u64,
    pub bytes_after: u64,
}

/// Val för konverteringen (Inställningar > DNG).
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Förhandsvisning i full storlek (100 % utan RAW-avkodning), annars mellanstor.
    pub preview_full: bool,
    /// Förlustig komprimering: mycket mindre filer, men RAW-datan reduceras för gott.
    pub lossy: bool,
}
impl Default for Options {
    fn default() -> Self {
        Options { preview_full: true, lossy: false }
    }
}

/// Filer per körning av konverteraren. Varje start kostar cirka 2,5 s (AI-modeller och GPU-koll), så en körning per fil
/// tog 94 s för 30 CR2 mot cirka 40 s med flera filer i en körning. Stopp väntar på den pågående körningen, därför inte fler.
const BATCH: usize = 10;

/// DNG-filens namn i den tillfälliga mappen: konverteraren behåller originalets namn och byter ändelsen.
fn dng_name(rel: &str) -> String {
    let rel = Path::new(rel);
    format!("{}.dng", rel.file_stem().unwrap_or(rel.as_os_str()).to_string_lossy())
}

/// Delar upp filerna i körningar om högst `BATCH`, i ordning. Konverteraren skriver alla i samma mapp, så två filer
/// med samma namn i olika undermappar (a/IMG_1.CR2, b/IMG_1.CR2) hamnar i olika körningar.
fn batches(rels: &[&str]) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = vec![];
    let mut names = std::collections::HashSet::new();
    for (i, rel) in rels.iter().enumerate() {
        let name = dng_name(rel).to_lowercase();
        if out.last().is_none_or(|b| b.len() == BATCH) || names.contains(&name) {
            out.push(vec![]);
            names.clear();
        }
        names.insert(name);
        out.last_mut().unwrap().push(i);
    }
    out
}

/// Kör konverteraren på filerna med utdata i `tmp`; en fil som inte går att konvertera hoppas över utan att de andra
/// påverkas. Filerna konverteras en i taget (`-mp` gav bara 10 % mer fart, men alla filer blev klara på en gång i slutet),
/// så medan den kör anropas `tick` några gånger i sekunden med hur många DNG-filer som hunnit dyka upp i `tmp` (den
/// sista är den som konverteras just nu) och namnet på den senaste.
fn run(exe: &Path, opt: Options, tmp: &Path, files: &[PathBuf], tick: &dyn Fn(usize, Option<String>)) -> Result<std::process::Output, String> {
    // -c: komprimerad, -lossy: förlustig; -p2/-p1: förhandsvisning i full storlek eller mellanstor.
    let mut cmd = Command::new(exe);
    cmd.arg("-c").args(opt.lossy.then_some("-lossy")).arg(if opt.preview_full { "-p2" } else { "-p1" });
    cmd.arg("-d").arg(tmp).args(files);
    let child = std::thread::spawn(move || cmd.output());
    while !child.is_finished() {
        std::thread::sleep(std::time::Duration::from_millis(250));
        let mut made: Vec<_> = std::fs::read_dir(tmp).into_iter().flatten().flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("dng")))
            .map(|e| (e.metadata().and_then(|m| m.modified()).ok(), e.file_name().to_string_lossy().into_owned()))
            .collect();
        made.sort();
        tick(made.len(), made.pop().map(|m| m.1));
    }
    child.join().map_err(|_| "konverteraren avbröts".to_string())?.map_err(|e| format!("konverteraren: {e}"))
}

/// Konverterar de valda bildernas RAW-filer (hela bild-enheter; DNG och andra format hoppas över).
/// `stop` kontrolleras mellan körningarna: den pågående körningen blir klar, resten lämnas orörda.
pub fn convert(job: &Path, ids: &[i64], opt: Options, stop: &std::sync::atomic::AtomicBool, progress: &dyn Fn(&Progress)) -> Result<Report, String> {
    use std::sync::atomic::Ordering;
    let exe = find().ok_or("Adobe DNG Converter hittades inte (installera den eller sätt FU_DNG_CONVERTER)")?;
    let mut et = ExifTool::start().map_err(|e| format!("ExifTool: {e}"))?;
    let mut c = db::open(job).map_err(|e| e.to_string())?;
    // Märkningen ska ligga i sidecarn innan konverteraren läser den.
    // Vakten hålls under hela konverteringen, så att bakgrundssynken inte skriver sidecars samtidigt.
    let _g = xmp::exclusive();
    xmp::sync_held(&mut c, job, &mut et)?;
    let todo = todo(&c, ids)?;
    let mut rep = Report::default();
    let tmp = job.join(db::CATALOG_DIR).join("dng-tmp");
    let report = |done: usize, current: &str, rep: &Report| {
        progress(&Progress { done, total: todo.len(), current: current.to_string(), bytes_before: rep.bytes_before, bytes_after: rep.bytes_after })
    };
    let work: Vec<_> = todo.iter().filter(|(id, rel, ..)| !skip(&c, job, *id, rel, &mut rep)).collect();
    let mut done = todo.len() - work.len();
    // En DNG som redan ligger i mappen (t.ex. efter en avbruten körning) kontrolleras mot originalet och slutförs utan ny konvertering.
    let (placed, work): (Vec<_>, Vec<_>) = work.into_iter().partition(|w| job.join(dng_rel(&w.1)).is_file());
    for (id, rel, had_hash, _) in placed {
        if stop.load(Ordering::SeqCst) {
            rep.stopped = todo.len() - done;
            break;
        }
        report(done, rel, &rep);
        if let Err(e) = finish(&exe, opt, &mut et, &c, job, &tmp, *id, rel, *had_hash, &mut rep) {
            rep.errors.push(format!("{rel}: {e}"));
        }
        done += 1;
    }
    for batch in batches(&work.iter().map(|w| w.1.as_str()).collect::<Vec<_>>()) {
        if rep.stopped > 0 {
            break;
        }
        if stop.load(Ordering::SeqCst) {
            rep.stopped = todo.len() - done;
            break;
        }
        report(done, &work[batch[0]].1, &rep);
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        let files: Vec<PathBuf> = batch.iter().map(|&i| job.join(&work[i].1)).collect();
        let names: std::collections::HashMap<String, &str> = batch.iter().map(|&i| (dng_name(&work[i].1).to_lowercase(), work[i].1.as_str())).collect();
        let before = done;
        let out = run(&exe, opt, &tmp, &files, &|n, newest| {
            let current = newest.and_then(|f| names.get(&f.to_lowercase()).copied()).unwrap_or(&work[batch[0]].1);
            report(before + n.saturating_sub(1).min(batch.len()), current, &rep);
        });
        for &i in &batch {
            let (id, rel, had_hash, _) = work[i];
            report(before + batch.len(), rel, &rep);
            let r = out.as_ref().map_err(String::clone).and_then(|_| finish(&exe, opt, &mut et, &c, job, &tmp, *id, rel, *had_hash, &mut rep));
            if let Err(e) = r {
                rep.errors.push(format!("{rel}: {e}"));
            }
            done += 1;
        }
    }
    report(todo.len() - rep.stopped, "", &rep);
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(rep)
}

/// Namnet på DNG-filen som ersätter `rel`.
fn dng_rel(rel: &str) -> String {
    format!("{}.dng", rel.rsplit_once('.').map_or(rel, |(s, _)| s))
}

/// Katalograden som redan har namnet `new_rel`, om en annan rad än `id` har det: (id, tillstånd).
fn name_holder(c: &rusqlite::Connection, new_rel: &str, id: i64) -> Option<(i64, String)> {
    c.query_row("SELECT id, state FROM file WHERE dest_rel = ?1 AND id != ?2", params![new_rel, id], |r| Ok((r.get(0)?, r.get(1)?))).ok()
}

/// Gör namnet fritt i katalogen. En gammal rad för en DNG som försvunnit ("missing") reserverar annars namnet för alltid
/// (dest_rel är unik); en rad för en bild som finns får inte röras.
fn free_name(c: &rusqlite::Connection, new_rel: &str, id: i64) -> Result<(), String> {
    match name_holder(c, new_rel, id) {
        None => Ok(()),
        Some((old, state)) if state == "missing" => {
            c.execute("DELETE FROM xmp_state WHERE file_id = ?1", [old]).map_err(|e| e.to_string())?;
            c.execute("DELETE FROM file WHERE id = ?1", [old]).map(|_| ()).map_err(|e| e.to_string())
        }
        Some(_) => Err(format!("katalogen har redan en annan bild med namnet {new_rel}")),
    }
}

/// Finns en DNG med namnet (i mappen och katalogen) eller det flyttade originalet redan hoppas filen över.
/// En DNG som bara ligger på disken, utan rad i katalogen, slutförs i stället (se `convert`).
fn skip(c: &rusqlite::Connection, job: &Path, id: i64, rel: &str, rep: &mut Report) -> bool {
    let new_rel = dng_rel(rel);
    let taken = name_holder(c, &new_rel, id).is_some_and(|(_, state)| state != "missing");
    // Ett avbrott efter att katalogen pekats om men före flytten lämnar originalet kvar i mappen, där en omläsning gör det till
    // en ny rad bredvid DNG:n. Då flyttas originalet nu och dubblettraden tas bort.
    let moved = job.join(ORIGINALS).join(rel);
    if taken && job.join(&new_rel).is_file() && job.join(rel).is_file() && !moved.exists() {
        let healed = std::fs::create_dir_all(moved.parent().unwrap()).and_then(|_| std::fs::rename(job.join(rel), &moved)).is_ok()
            && [("xmp_state", "file_id"), ("rename_step", "file_id"), ("send", "file_id"), ("xmp_conflict", "file_id"), ("sharpness", "file_id")]
                .iter()
                .all(|(t, col)| c.execute(&format!("DELETE FROM {t} WHERE {col} = ?1"), [id]).is_ok())
            && c.execute("DELETE FROM file WHERE id = ?1", [id]).is_ok();
        if healed {
            rep.skipped.push(format!("{rel}: originalet låg kvar bredvid {new_rel} och flyttades till {ORIGINALS}"));
            return true;
        }
    }
    let what = if job.join(&new_rel).exists() && taken { new_rel.as_str() } else if job.join(ORIGINALS).join(rel).exists() { "originalet i RAW-original" } else { return false };
    rep.skipped.push(format!("{rel}: {what} finns redan"));
    true
}

/// Kontrollerar en konverterad fil i `tmp` och lägger den på plats. Saknas den körs filen ensam igen, för felmeddelandet.
#[allow(clippy::too_many_arguments)]
fn finish(exe: &Path, opt: Options, et: &mut ExifTool, c: &rusqlite::Connection, job: &Path, tmp: &Path, id: i64, rel: &str, had_hash: bool, rep: &mut Report) -> Result<(), String> {
    if skip(c, job, id, rel, rep) {
        return Ok(());
    }
    let src = job.join(rel);
    let new_rel = format!("{}.dng", rel.rsplit_once('.').map_or(rel, |(s, _)| s));
    let dst = job.join(&new_rel);
    let moved = job.join(ORIGINALS).join(rel);
    let preplaced = dst.is_file(); // lades dit av en tidigare körning som inte hann uppdatera katalogen
    let made = if preplaced { dst.clone() } else { tmp.join(dng_name(rel)) };
    if !made.is_file() {
        let out = run(exe, opt, tmp, std::slice::from_ref(&src), &|_, _| {})?;
        if !made.is_file() {
            // Adobes egna rader om saknade AI-modeller (*** …) säger inget om filen.
            let why = String::from_utf8_lossy(&out.stderr).lines().rfind(|l| !l.trim_start().starts_with("***")).unwrap_or("").trim().to_string();
            return Err(format!("ingen DNG skapades ({why})"));
        }
    }
    let (a, b) = (identity(et, &src)?, identity(et, &made)?);
    if !same_picture(&a, &b) {
        return Err(format!("DNG-filen stämmer inte med originalet (storlek, kamera, tid: {a:?} mot {b:?})"));
    }
    preview::raw_thumb(&made).map_err(|e| format!("DNG-filen går inte att öppna: {e}"))?;

    // Ordning: DNG på plats, katalogen pekar om, originalet flyttas. Avbrott däremellan lämnar båda filerna kvar.
    // shortcut: ingen journal; ett avbrutet steg syns som "finns redan" vid nästa körning och reds ut för hand.
    free_name(c, &new_rel, id)?;
    if !preplaced {
        std::fs::rename(&made, &dst).map_err(|e| format!("{}: {e}", dst.display()))?;
    }
    let m = std::fs::metadata(&dst).map_err(|e| e.to_string())?;
    let hash = if had_hash { Some(crate::copy::hash_file(&dst, &mut crate::copy::Buf::new(), false).map_err(|e| e.to_string())?.0) } else { None };
    let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as i64);
    let name = Path::new(&new_rel).file_name().unwrap().to_string_lossy().into_owned();
    let updated = c.execute(
        "UPDATE file SET dest_rel = ?1, name = ?2, size = ?3, mtime_ns = ?4, hash = COALESCE(?5, hash) WHERE id = ?6",
        params![new_rel, name, m.len() as i64, mtime, hash, id],
    );
    if let Err(e) = updated {
        // Katalogen gick inte att uppdatera: en DNG som vi nyss lade dit tas bort igen, originalet är orört.
        if !preplaced {
            let _ = std::fs::rename(&dst, &made);
        }
        return Err(e.to_string());
    }
    std::fs::create_dir_all(moved.parent().unwrap()).map_err(|e| e.to_string())?;
    let before = std::fs::metadata(&src).map(|m| m.len()).unwrap_or(0);
    std::fs::rename(&src, &moved).map_err(|e| format!("originalet kunde inte flyttas till {ORIGINALS}: {e}"))?;
    rep.converted += 1;
    rep.bytes_before += before;
    rep.bytes_after += m.len();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_dng_row_frees_its_name_but_a_real_one_does_not() {
        let dir = std::env::temp_dir().join(format!("urval-dng-name-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let c = db::open(&dir).unwrap();
        c.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
        let add = |id: i64, rel: &str, state: &str| {
            c.execute("INSERT INTO file (id, source_id, rel_path, name, size, mtime_ns, state, capture_ns, capture_estimated, dest_rel) VALUES (?1, 1, ?2, ?2, 1, ?1, ?3, 0, 0, ?2)", params![id, rel, state]).unwrap();
        };
        add(1, "a.cr2", "committed");
        add(2, "a.dng", "missing");
        add(3, "b.cr2", "committed");
        add(4, "b.dng", "committed");
        free_name(&c, "a.dng", 1).unwrap();
        assert!(name_holder(&c, "a.dng", 1).is_none());
        assert!(free_name(&c, "b.dng", 3).is_err());
        assert_eq!(c.query_row("SELECT COUNT(*) FROM file", [], |r| r.get::<_, i64>(0)).unwrap(), 3);
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_original_left_beside_its_finished_dng_is_moved_and_its_duplicate_row_dropped() {
        let dir = std::env::temp_dir().join(format!("urval-dng-heal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let c = db::open(&dir).unwrap();
        c.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
        for (id, rel) in [(1, "a.dng"), (2, "a.cr2")] {
            c.execute("INSERT INTO file (id, source_id, rel_path, name, size, mtime_ns, state, capture_ns, capture_estimated, dest_rel) VALUES (?1, 1, ?2, ?2, 1, ?1, 'committed', 0, 0, ?2)", params![id, rel]).unwrap();
            std::fs::write(dir.join(rel), b"x").unwrap();
        }
        let mut rep = Report::default();
        assert!(skip(&c, &dir, 2, "a.cr2", &mut rep));
        assert!(dir.join(ORIGINALS).join("a.cr2").is_file() && !dir.join("a.cr2").exists());
        assert_eq!(c.query_row("SELECT COUNT(*) FROM file", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batches_keep_order_and_never_share_a_dng_name() {
        let rels: Vec<String> = (0..23).map(|i| format!("IMG_{i}.CR2")).collect();
        let rels: Vec<&str> = rels.iter().map(String::as_str).collect();
        assert_eq!(batches(&rels).iter().map(Vec::len).collect::<Vec<_>>(), [10, 10, 3]);
        assert_eq!(batches(&rels).concat(), (0..23).collect::<Vec<_>>());
        // Samma namn i två undermappar (och olika skiftläge) skulle skriva över varandra i den tillfälliga mappen.
        assert_eq!(batches(&["a/IMG_1.CR2", "a/IMG_2.CR2", "b/img_1.cr2", "b/IMG_3.NEF"]), [vec![0, 1], vec![2, 3]]);
        assert_eq!(dng_name("a/b/IMG_1.CR2"), "IMG_1.dng");
        assert!(batches(&[]).is_empty());
    }

    #[test]
    fn the_original_matches_the_dng_crop_or_full_size() {
        let id = |sizes: &[&str], model: &str| (sizes.iter().map(|s| s.to_string()).collect::<Vec<_>>(), model.to_string(), "2017:10:15 17:35:25".to_string());
        let nef_dng = id(&["8256x5504", "8288x5520"], "NIKON D850");
        assert!(same_picture(&id(&["8288x5520"], "NIKON D850"), &nef_dng));
        assert!(same_picture(&id(&["4992x3328"], "Canon EOS-1Ds Mark II"), &id(&["4992x3328", "5108x3349"], "Canon EOS-1Ds Mark II")));
        assert!(!same_picture(&id(&["8288x5520"], "NIKON Z 7"), &nef_dng));
        assert!(!same_picture(&id(&["4000x3000"], "NIKON D850"), &nef_dng));
        // Förlustig DNG: bara beskärningen finns kvar. Större än originalet eller mer än 3 % mindre duger inte.
        assert!(same_picture(&id(&["5240x3912"], "E-M1MarkII"), &id(&["5184x3888", "5184x3888"], "E-M1MarkII")));
        assert!(!same_picture(&id(&["5240x3912"], "E-M1MarkII"), &id(&["5000x3888"], "E-M1MarkII")));
        assert!(!same_picture(&id(&["5240x3912"], "E-M1MarkII"), &id(&["5244x3912"], "E-M1MarkII")));
        assert!(!same_picture(&id(&[], "NIKON D850"), &nef_dng));
    }
}
