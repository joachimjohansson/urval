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

/// Kamera, tid och pixelstorlek enligt ExifTool, för att jämföra original och DNG. DNG anger hela sensorytan som
/// ImageSize (t.ex. 5568×3708 för Canon 6D) och bildens beskärning som DefaultCropSize (5472×3648, som i CR2).
fn identity(et: &mut ExifTool, p: &Path) -> Result<(String, String, String), String> {
    let args: Vec<String> = ["-j", "-Composite:ImageSize", "-DefaultCropSize", "-Model", "-DateTimeOriginal"].iter().map(|s| s.to_string()).chain([p.to_string_lossy().into_owned()]).collect();
    let o = et.run(&args).map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&o.stdout).map_err(|e| format!("ExifTool-JSON: {e}"))?;
    let s = |k: &str| v[0][k].as_str().map(str::to_string).unwrap_or_default();
    let size = Some(s("DefaultCropSize").replace(' ', "x")).filter(|c| !c.is_empty()).unwrap_or_else(|| s("ImageSize"));
    Ok((size, s("Model"), s("DateTimeOriginal")))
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

/// Konverterar de valda bildernas RAW-filer (hela bild-enheter; DNG och andra format hoppas över).
/// `stop` kontrolleras mellan filerna: den fil som håller på blir klar, resten lämnas orörda.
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
    for (i, (id, rel, had_hash, _)) in todo.iter().enumerate() {
        if stop.load(Ordering::SeqCst) {
            rep.stopped = todo.len() - i;
            break;
        }
        report(i, rel, &rep);
        if let Err(e) = convert_one(&exe, opt, &mut et, &c, job, &tmp, *id, rel, *had_hash, &mut rep) {
            rep.errors.push(format!("{rel}: {e}"));
        }
    }
    report(todo.len() - rep.stopped, "", &rep);
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(rep)
}

#[allow(clippy::too_many_arguments)]
fn convert_one(exe: &Path, opt: Options, et: &mut ExifTool, c: &rusqlite::Connection, job: &Path, tmp: &Path, id: i64, rel: &str, had_hash: bool, rep: &mut Report) -> Result<(), String> {
    let src = job.join(rel);
    let new_rel = format!("{}.dng", rel.rsplit_once('.').map_or(rel, |(s, _)| s));
    let dst = job.join(&new_rel);
    let moved = job.join(ORIGINALS).join(rel);
    if dst.exists() || moved.exists() {
        rep.skipped.push(format!("{rel}: {} finns redan", if dst.exists() { &new_rel } else { "originalet i RAW-original" }));
        return Ok(());
    }
    let _ = std::fs::remove_dir_all(tmp);
    std::fs::create_dir_all(tmp).map_err(|e| e.to_string())?;
    // -c: komprimerad, -lossy: förlustig; -p2/-p1: förhandsvisning i full storlek eller mellanstor.
    let mut cmd = Command::new(exe);
    cmd.arg("-c").args(opt.lossy.then_some("-lossy")).arg(if opt.preview_full { "-p2" } else { "-p1" });
    let out = cmd.arg("-d").arg(tmp).arg(&src).output().map_err(|e| format!("konverteraren: {e}"))?;
    let made = tmp.join(Path::new(&new_rel).file_name().unwrap());
    if !made.is_file() {
        return Err(format!("ingen DNG skapades ({})", String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("").trim()));
    }
    let (a, b) = (identity(et, &src)?, identity(et, &made)?);
    if a != b || a.0.is_empty() {
        return Err(format!("DNG-filen stämmer inte med originalet (storlek, kamera, tid: {a:?} mot {b:?})"));
    }
    preview::raw_thumb(&made).map_err(|e| format!("DNG-filen går inte att öppna: {e}"))?;

    // Ordning: DNG på plats, katalogen pekar om, originalet flyttas. Avbrott däremellan lämnar båda filerna kvar.
    // shortcut: ingen journal; ett avbrutet steg syns som "finns redan" vid nästa körning och reds ut för hand.
    std::fs::rename(&made, &dst).map_err(|e| format!("{}: {e}", dst.display()))?;
    let m = std::fs::metadata(&dst).map_err(|e| e.to_string())?;
    let hash = if had_hash { Some(crate::copy::hash_file(&dst, &mut crate::copy::Buf::new(), false).map_err(|e| e.to_string())?.0) } else { None };
    let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as i64);
    let name = Path::new(&new_rel).file_name().unwrap().to_string_lossy().into_owned();
    c.execute(
        "UPDATE file SET dest_rel = ?1, name = ?2, size = ?3, mtime_ns = ?4, hash = COALESCE(?5, hash) WHERE id = ?6",
        params![new_rel, name, m.len() as i64, mtime, hash, id],
    )
    .map_err(|e| e.to_string())?;
    std::fs::create_dir_all(moved.parent().unwrap()).map_err(|e| e.to_string())?;
    let before = std::fs::metadata(&src).map(|m| m.len()).unwrap_or(0);
    std::fs::rename(&src, &moved).map_err(|e| format!("originalet kunde inte flyttas till {ORIGINALS}: {e}"))?;
    rep.converted += 1;
    rep.bytes_before += before;
    rep.bytes_after += m.len();
    Ok(())
}
