//! Export av ett urval till en leveransmapp (SPEC 2, v1).
//! - Original: filerna kopieras med verifiering. Bildtext, nyckelord, kreatör och upphovsrätt bäddas in i kopior av
//!   JPEG/TIFF/DNG; RAW får en XMP-fil bredvid sig (jobbets sidecar kopieras om den finns, katalogens värden skrivs in).
//! - JPEG: en fil per bild-enhet (RAW+JPEG blir en), långsida och kvalitet efter val, sRGB. För RAW används
//!   kamerans inbäddade bild om den är stor nog, annars avkodas RAW-filen med LibRaw och kamerans vitbalans.
//!   EXIF följer med från originalet, orienteringen sätts till 1 (pixlarna är redan rättvända) och
//!   textfälten skrivs som både IPTC och XMP, så att Lightroom och andra program läser dem.
//! - Originalen i jobbet ändras aldrig. Ingen fil i leveransmappen skrivs över.
use crate::copy::{self, move_no_replace, Buf};
use crate::exiftool::ExifTool;
use crate::preview::{self, jpeg_orientation, take};
use crate::fields::{self, TEXT_FIELDS};
use crate::profile::{ascii_name, Issue, Profile};
use crate::social;
use crate::xmp;
use rusqlite::{params, Connection};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use crate::preview::RAW_EXT;
/// Vid export i full storlek räcker kamerans inbäddade bild om långsidan är minst så här stor.
pub(crate) const FULL_EMBEDDED_MIN: u32 = 3000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Original,
    /// `max_edge` 0 = full storlek. `watermark`: lägg på vattenmärket (crate::watermark).
    Jpeg { max_edge: u32, quality: i32, watermark: bool },
    Social { preset: &'static social::Preset, watermark: bool },
}

/// Vilka bilder som exporteras; alla villkor måste gälla.
#[derive(Default, Clone, Debug)]
pub struct Selection {
    pub ids: Option<Vec<i64>>,
    pub picks: bool,
    pub min_rating: i64,
    pub not_rejected: bool,
    pub color: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct Text {
    /// Alla textfält (fields::TEXT_FIELDS) som de levereras.
    values: BTreeMap<String, String>,
    rating: i64,
    color: String,
    reject: bool,
    /// Vid leverans med profil: skapad-tid (korrigerad tagningstid) som skrivs som IPTC/XMP DateCreated.
    date: Option<i64>,
}

/// Mottagarprofil och rättelsetext (tom = ingen rättelse) för en leverans.
pub struct Delivery<'a> {
    pub profile: &'a Profile,
    pub correction: &'a str,
}

#[derive(Clone, Debug)]
pub struct Planned {
    /// Filens id i katalogen.
    pub id: i64,
    pub src: String,
    pub out: String,
    raw: bool,
    /// Original-RAW: XMP-filen bredvid kopian.
    pub sidecar: Option<String>,
    text: Text,
}

#[derive(Debug, Default)]
pub struct Plan {
    pub items: Vec<Planned>,
    pub problems: Vec<String>,
    pub photos: usize,
    /// Videoklipp som inte tas med vid JPEG-export.
    pub skipped: Vec<String>,
    /// Kontroll mot mottagarprofilen; fel stoppar leveransen, varningar visas.
    pub issues: Vec<Issue>,
    /// Profilens minsta långsida (0 = ingen gräns), kontrolleras på de färdiga bilderna.
    pub min_edge: u32,
}

#[derive(Debug, Default)]
pub struct Report {
    pub exported: usize,
    pub decoded_raw: usize,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
}

fn is_raw(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| RAW_EXT.contains(&e.to_ascii_lowercase().as_str()))
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

fn is_jpeg(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"))
}

/// Planerar exporten utan att skriva något.
pub fn plan(c: &Connection, job: &Path, dest: &Path, sel: &Selection, mode: Mode) -> Result<Plan, String> {
    plan_for(c, job, dest, sel, mode, None)
}

/// Som `plan`, men med en mottagarprofil: fasta värden, bildtextformel och rättelse tillämpas på de levererade
/// kopiorna (katalogen ändras inte), och varje bild kontrolleras mot profilen.
pub fn plan_for(c: &Connection, job: &Path, dest: &Path, sel: &Selection, mode: Mode, delivery: Option<&Delivery>) -> Result<Plan, String> {
    let mut p = Plan::default();
    if let (Ok(a), Ok(b)) = (std::fs::canonicalize(job), std::fs::canonicalize(dest)) {
        if a == b || b.starts_with(&a) {
            p.problems.push("leveransmappen får inte ligga i jobbmappen".into());
        }
    }
    let mut s = c
        .prepare(&format!(
            "SELECT f.id, f.dest_rel, f.name, f.camera_id, f.capture_ns, f.rating, f.color, f.flag, {}
             FROM file f JOIN camera c ON c.id = f.camera_id
             WHERE f.state = 'committed' AND (?1 = 0 OR f.flag = 'pick') AND f.rating >= ?2 AND (?3 = 0 OR f.flag <> 'reject')
               AND (?4 IS NULL OR f.color = ?4)
             ORDER BY f.capture_ns + c.clock_offset_ms * 1000000, c.serial, f.name, f.id",
            TEXT_FIELDS.iter().map(|f| format!("f.{}", f.key)).collect::<Vec<_>>().join(", ")
        ))
        .map_err(|e| e.to_string())?;
    // Valda bilder tar med hela sin bild-enhet (RAW+JPEG), så att original-exporten får båda filerna.
    let only: Option<HashSet<i64>> = match &sel.ids {
        Some(v) => Some(crate::query::with_members(c, v).map_err(|e| e.to_string())?.into_iter().collect()),
        None => None,
    };
    type Row = (i64, String, String, i64, i64, Text);
    let rows: Vec<Row> = s
        .query_map(params![sel.picks, sel.min_rating, sel.not_rejected, sel.color], |r| {
            let flag: String = r.get(7)?;
            let values = TEXT_FIELDS.iter().enumerate().map(|(i, f)| Ok((f.key.to_string(), r.get(8 + i)?))).collect::<rusqlite::Result<_>>()?;
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, Text { values, rating: r.get(5)?, color: r.get(6)?, reject: flag == "reject", date: None }))
        })
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| e.to_string())?;
    let mut rows: Vec<Row> = rows.into_iter().filter(|r| only.as_ref().is_none_or(|o| o.contains(&r.0))).collect();
    if let Some(d) = delivery {
        let job_name = job.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        for r in &mut rows {
            let mut ctx = fields::context(c, r.0, &job_name).map_err(|e| e.to_string())?;
            d.profile.apply(&mut ctx, d.correction).map_err(|e| format!("{}: {e}", r.1))?;
            r.5.values = ctx.values;
            r.5.date = Some(ctx.capture_ns);
        }
        p.min_edge = d.profile.min_edge;
        if let Mode::Jpeg { max_edge, .. } = mode {
            if max_edge > 0 && max_edge < p.min_edge {
                p.problems.push(format!("långsidan {max_edge} px är mindre än profilens minsta {} px", p.min_edge));
            }
        }
    }

    // Bild-enheter (query::units), samma som i rutnätet och namnbytet.
    let units = crate::query::units(c).map_err(|e| e.to_string())?;
    let mut order: Vec<i64> = vec![];
    let mut members: HashMap<i64, Vec<&Row>> = HashMap::new();
    for r in &rows {
        let key = units.get(&r.0).copied().unwrap_or(r.0);
        let m = members.entry(key.clone()).or_default();
        if m.is_empty() {
            order.push(key);
        }
        m.push(r);
    }
    p.photos = order.len();
    for key in &order {
        let m = &members[key];
        match mode {
            Mode::Original => {
                for r in m {
                    let raw = is_raw(&r.1);
                    p.items.push(Planned { id: r.0, src: r.1.clone(), out: r.1.clone(), raw, sidecar: raw.then(|| xmp::sidecar_rel(&r.1)), text: r.5.clone() });
                }
            }
            Mode::Jpeg { .. } | Mode::Social { .. } => {
                // Kamerans JPEG om paret har en, annars RAW-filen, annars en annan stillbild (HEIC, TIFF, PNG …).
                let pick = m.iter().find(|r| is_jpeg(&r.1)).or_else(|| m.iter().find(|r| is_raw(&r.1))).or_else(|| m.iter().find(|r| preview::is_ffmpeg_still(Path::new(&r.1))));
                match pick {
                    Some(r) => p.items.push(Planned { id: r.0, src: r.1.clone(), out: format!("{}.jpg", stem(&r.1)), raw: is_raw(&r.1), sidecar: None, text: r.5.clone() }),
                    None if m.iter().all(|r| crate::video::is_video(&r.1)) => p.skipped.extend(m.iter().map(|r| r.1.clone())),
                    None => p.problems.push(format!("{}: formatet kan inte exporteras som JPEG än", m[0].1)),
                }
            }
        }
    }
    if let Some(d) = delivery {
        for it in &mut p.items {
            if d.profile.ascii_names {
                it.out = ascii_name(&it.out);
                it.sidecar = it.sidecar.as_deref().map(ascii_name);
            }
            p.issues.extend(d.profile.check(&it.out, &it.text.values));
        }
    }
    let existing: HashSet<String> = std::fs::read_dir(dest).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_lowercase()).collect()).unwrap_or_default();
    let mut seen = HashSet::new();
    for it in &p.items {
        for name in std::iter::once(&it.out).chain(it.sidecar.as_ref()) {
            let k = name.to_lowercase();
            if !seen.insert(k.clone()) {
                p.problems.push(format!("två bilder skulle båda heta \"{name}\" i leveransmappen"));
            }
            if existing.contains(&k) {
                p.problems.push(format!("\"{name}\" finns redan i leveransmappen"));
            }
        }
    }
    if p.items.is_empty() && p.problems.is_empty() {
        p.problems.push(if p.skipped.is_empty() { "urvalet är tomt".into() } else { format!("urvalet har bara videoklipp ({}), som inte kan exporteras som JPEG; välj originalfiler", p.skipped.len()) });
    }
    Ok(p)
}

extern "C" {
    #[cfg(windows)]
    fn fu_raw_decode_rgb(path: *const u16, flags: i32, rgb: *mut *mut u8, w: *mut i32, h: *mut i32) -> i32;
    fn fu_free(p: *mut std::os::raw::c_void);
    fn fu_rgb_to_jpeg(rgb: *mut u8, w: i32, h: i32, max_edge: i32, quality: i32, out: *mut *mut u8, out_len: *mut std::os::raw::c_ulong, ow: *mut i32, oh: *mut i32) -> i32;
}

#[cfg(windows)]
/// `fast`: X-Trans med ett pass, för förhandsvisning; exporten använder full kvalitet.
pub(crate) fn decode_raw_jpeg(path: &Path, max_edge: u32, quality: i32, fast: bool) -> Result<Vec<u8>, String> {
    use std::os::windows::ffi::OsStrExt;
    let w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let (mut rgb, mut iw, mut ih) = (std::ptr::null_mut(), 0, 0);
    // Halv storlek räcker oftast vid nedskalad export och är flera gånger snabbare; blir den för liten
    // avkodas filen igen i full storlek.
    if max_edge > 0 && unsafe { fu_raw_decode_rgb(w.as_ptr(), 1 | if fast { 2 } else { 0 }, &mut rgb, &mut iw, &mut ih) } == 0 && (iw.max(ih) as u32) < max_edge {
        unsafe { fu_free(rgb.cast()) };
        rgb = std::ptr::null_mut();
    }
    if rgb.is_null() {
        match unsafe { fu_raw_decode_rgb(w.as_ptr(), if fast { 2 } else { 0 }, &mut rgb, &mut iw, &mut ih) } {
            0 => {}
            e => return Err(format!("{}: RAW-avkodningen misslyckades ({e})", path.display())),
        }
    }
    let (mut out, mut n, mut ow, mut oh) = (std::ptr::null_mut(), 0, 0, 0);
    // fu_rgb_to_jpeg tar över och frigör rgb.
    match unsafe { fu_rgb_to_jpeg(rgb, iw, ih, max_edge as i32, quality, &mut out, &mut n, &mut ow, &mut oh) } {
        0 => Ok(take(out, n)),
        e => Err(format!("{}: JPEG-kodningen misslyckades ({e})", path.display())),
    }
}

/// RAW-avkodad bild som RGB8 (rättvänd), utan JPEG emellan. `half`: halv storlek (snabbt, för nedskalad export).
#[cfg(windows)]
pub(crate) fn decode_raw_rgb(path: &Path, half: bool, fast: bool) -> Result<(Vec<u8>, u32, u32), String> {
    use std::os::windows::ffi::OsStrExt;
    let w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let (mut rgb, mut iw, mut ih) = (std::ptr::null_mut(), 0, 0);
    let flags = if half { 1 } else { 0 } | if fast { 2 } else { 0 };
    match unsafe { fu_raw_decode_rgb(w.as_ptr(), flags, &mut rgb, &mut iw, &mut ih) } {
        0 => Ok((take(rgb, (iw as std::os::raw::c_ulong) * (ih as std::os::raw::c_ulong) * 3), iw as u32, ih as u32)),
        e => Err(format!("{}: RAW-avkodningen misslyckades ({e})", path.display())),
    }
}

#[cfg(not(windows))]
pub(crate) fn decode_raw_rgb(path: &Path, _: bool, _: bool) -> Result<(Vec<u8>, u32, u32), String> {
    Err(format!("{}: RAW-avkodning är bara byggd för Windows än", path.display()))
}

#[cfg(not(windows))]
pub(crate) fn decode_raw_jpeg(path: &Path, _: u32, _: i32, _: bool) -> Result<Vec<u8>, String> {
    Err(format!("{}: RAW-avkodning är bara byggd för Windows än", path.display()))
}

pub(crate) fn jpeg_long_edge(j: &[u8]) -> u32 {
    let mut i = 2;
    while i + 9 < j.len() {
        if j[i] != 0xFF {
            return 0;
        }
        let (m, len) = (j[i + 1], u16::from_be_bytes([j[i + 2], j[i + 3]]) as usize);
        if (0xC0..=0xCF).contains(&m) && ![0xC4, 0xC8, 0xCC].contains(&m) {
            let (h, w) = (u16::from_be_bytes([j[i + 5], j[i + 6]]) as u32, u16::from_be_bytes([j[i + 7], j[i + 8]]) as u32);
            return w.max(h);
        }
        i += 2 + len;
    }
    0
}

/// RAW-avkodad JPEG med den inbäddade bildens färger (crate::look), nedskalad till `max_edge` (0 = full storlek).
/// Halv storlek avkodas när den räcker, som i decode_raw_jpeg. Full kvalitet (X-Trans med tre pass).
fn decode_raw_with_look(path: &Path, embedded: &[u8], orientation: u8, max_edge: u32, quality: i32) -> Result<Vec<u8>, String> {
    let half = (max_edge > 0).then(|| decode_raw_rgb(path, true, false).ok()).flatten().filter(|(_, w, h)| (*w).max(*h) >= max_edge);
    let (mut rgb, mut w, mut h) = match half {
        Some(r) => r,
        None => decode_raw_rgb(path, false, false)?,
    };
    preview::with_camera_look(&mut rgb, w, h, embedded, orientation).ok_or("färgerna kunde inte matchas")?;
    if max_edge > 0 && w.max(h) > max_edge {
        let (tw, th) = if w >= h { (max_edge, (h as u64 * max_edge as u64 / w as u64) as u32) } else { ((w as u64 * max_edge as u64 / h as u64) as u32, max_edge) };
        rgb = crate::look::downscale(&rgb, w, h, tw, th);
        (w, h) = (tw, th);
    }
    preview::encode_rgb(&rgb, w, h, quality)
}

/// JPEG-bytes för en bild. Returnerar (bytes, RAW-avkodad, varning).
fn render(path: &Path, raw: bool, max_edge: u32, quality: i32) -> Result<(Vec<u8>, bool, Option<String>), String> {
    if raw {
        let emb = preview::raw_thumb_best(path, &crate::sched::Io::none()).ok();
        // Full storlek betyder full upplösning: den inbäddade bilden räcker bara om den är minst 90 % av sensorns
        // långsida (som 100 %), annars avkodas RAW-filen. Nedskalat räcker den om den är minst så stor som målet.
        let sensor = emb.as_ref().map_or(0, |e| e.2);
        let need = if max_edge > 0 { max_edge } else { FULL_EMBEDDED_MIN.max((sensor as u64 * 9).div_ceil(10) as u32) };
        if let Some((e, o, _, mono)) = &emb {
            if jpeg_long_edge(e) >= need {
                return preview::scale_jpeg_q(e, max_edge, *o, quality).map(|r| (r.0, false, None));
            }
            // RAW-avkodad export får kamerans färger (samma inställning som 100 %), annars LibRaws neutrala tolkning.
            if preview::camera_look() && !mono {
                if let Ok(j) = decode_raw_with_look(path, e, *o, max_edge, quality) {
                    return Ok((j, true, None));
                }
            }
        }
        return decode_raw_jpeg(path, max_edge, quality, false).map(|b| (b, true, None));
    }
    let (bytes, o) = if preview::is_ffmpeg_still(path) {
        preview::source_jpeg(path, &crate::sched::Io::none())?
    } else {
        let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let o = jpeg_orientation(&b);
        (b, o)
    };
    if max_edge == 0 && o == 1 {
        return Ok((bytes, false, None)); // redan rätt: kopiera pixlarna orörda
    }
    let long = jpeg_long_edge(&bytes);
    let warn = (max_edge > 0 && long > 0 && long < max_edge).then(|| format!("{}: originalet är bara {long} px, mindre än {max_edge}", path.display()));
    preview::scale_jpeg_q(&bytes, max_edge, o, quality).map(|r| (r.0, false, warn))
}

fn render_social(
    path: &Path, raw: bool, preset: &social::Preset, wm: Option<&(crate::watermark::Watermark, crate::watermark::Logo)>,
) -> Result<(Vec<u8>, bool, Option<String>), String> {
    let (jpeg, orientation, decoded_raw) = if raw {
        let (jpeg, decoded_raw, _) = render(path, true, 0, 98)?;
        (jpeg, 1, decoded_raw)
    } else {
        let (jpeg, orientation) = preview::source_jpeg(path, &crate::sched::Io::none())?;
        (jpeg, orientation, false)
    };
    let (out, enlarged) = preset.encode(&jpeg, orientation, wm)
        .map_err(|err| format!("{}: {err}", path.display()))?;
    let warning = enlarged.then(|| format!("{}: bilden har förstorats till {} × {} px", path.display(), preset.width, preset.height));
    Ok((out, decoded_raw, warning))
}

/// Skriver en ny fil via `.part` och en flytt som vägrar skriva över.
fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let part = copy::part_path(path);
    let r = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&part)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        move_no_replace(&part, path)
    })();
    r.map_err(|e| {
        std::fs::remove_file(&part).ok();
        format!("{}: {e}", path.display())
    })
}

fn text_args(t: &Text, iptc: bool, xmp_marks: bool) -> Vec<String> {
    let mut a: Vec<String> = vec![];
    let mut set = |tags: &[&str], v: &str| {
        if !v.is_empty() {
            a.extend(tags.iter().map(|t| format!("-{t}={v}")));
        }
    };
    for f in TEXT_FIELDS {
        let v = t.values.get(f.key).map(String::as_str).unwrap_or("");
        set(&[f.xmp], v);
        if iptc {
            set(f.iim, v);
        }
    }
    if t.values.get("rights").is_some_and(|v| !v.is_empty()) {
        set(&["XMP-xmpRights:Marked"], "True");
    }
    if let Some(ns) = t.date {
        set(&["XMP-photoshop:DateCreated"], &fields::format_date(ns, "YYYY:MM:DD hh:mm:ss"));
        if iptc {
            set(&["IPTC:DateCreated"], &fields::format_date(ns, "YYYY:MM:DD"));
            set(&["IPTC:TimeCreated"], &fields::format_date(ns, "hh:mm:ss"));
        }
    }
    if xmp_marks {
        let rating = if t.reject { "-1".to_string() } else if t.rating > 0 { t.rating.to_string() } else { String::new() };
        set(&["XMP-xmp:Rating"], &rating);
        let label = match t.color.as_str() {
            "red" => "Red",
            "yellow" => "Yellow",
            "green" => "Green",
            "blue" => "Blue",
            "purple" => "Purple",
            _ => "",
        };
        set(&["XMP-xmp:Label"], label);
    }
    if iptc && !a.is_empty() {
        a.push("-IPTC:CodedCharacterSet=UTF8".into()); // annars blir å, ä och ö fel i IPTC
    }
    a
}

/// Kör en plan. `threads` arbetare skapar filerna; metadata skrivs sedan med en ExifTool-process.
/// `progress(klara, totalt)` anropas efter varje fil.
pub fn run(job: &Path, dest: &Path, plan: &Plan, mode: Mode, threads: usize, progress: &(dyn Fn(usize, usize) + Sync)) -> Result<Report, String> {
    if let Some(p) = plan.problems.first() {
        return Err(format!("exporten kördes inte: {p}"));
    }
    if let Some(i) = plan.issues.iter().find(|i| i.error) {
        return Err(format!("exporten kördes inte: {}: {}", i.file, i.message));
    }
    std::fs::create_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    // Vattenmärket läses en gång; saknas bilden stoppas exporten innan något skrivs.
    let wm = match mode {
        Mode::Jpeg { watermark: true, .. } | Mode::Social { watermark: true, .. } => {
            let w = crate::watermark::load();
            if w.image.is_empty() {
                return Err("välj en bild för vattenmärket under Inställningar".into());
            }
            let logo = crate::watermark::Logo::read(std::path::Path::new(&w.image))?;
            Some((w, logo))
        }
        _ => None,
    };
    let mut et = if matches!(mode, Mode::Social { .. }) {
        None
    } else {
        Some(ExifTool::start().map_err(|e| format!("metadata kan inte skrivas: {e}"))?)
    };
    let rep = Mutex::new(Report::default());
    let (next, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let ok: Vec<Mutex<bool>> = plan.items.iter().map(|_| Mutex::new(false)).collect();
    std::thread::scope(|s| {
        let workers = if matches!(mode, Mode::Social { .. }) { threads.clamp(1, 2) } else { threads.max(1) };
        for _ in 0..workers {
            s.spawn(|| {
                let mut buf = Buf::new();
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some(it) = plan.items.get(i) else { break };
                    let (src, out) = (job.join(&it.src), dest.join(&it.out));
                    let r = match mode {
                        Mode::Original => copy::copy_verified(&src, &out, &mut buf, &mut |_| Ok(())).map(|_| (false, None)).map_err(|e| format!("{}: {e}", it.src)),
                        Mode::Social { preset, .. } => render_social(&src, it.raw, preset, wm.as_ref())
                            .and_then(|(bytes, decoded_raw, warning)| write_new(&out, &bytes).map(|_| (decoded_raw, warning))),
                        Mode::Jpeg { max_edge, quality, .. } => render(&src, it.raw, max_edge, quality).and_then(|(b, dec, w)| {
                            let b = match &wm {
                                Some((wm, logo)) => crate::watermark::apply(&b, wm, logo, quality).map_err(|e| format!("{}: {e}", it.src))?,
                                None => b,
                            };
                            let long = jpeg_long_edge(&b);
                            if long < plan.min_edge {
                                return Err(format!("{}: bara {long} px på långsidan, mottagaren kräver minst {} px", it.src, plan.min_edge));
                            }
                            write_new(&out, &b).map(|_| (dec, w))
                        }),
                    };
                    let mut g = rep.lock().unwrap();
                    match r {
                        Ok((dec, warn)) => {
                            g.decoded_raw += dec as usize;
                            g.warnings.extend(warn);
                            *ok[i].lock().unwrap() = true;
                        }
                        Err(e) => g.errors.push(e),
                    }
                    drop(g);
                    progress(done.fetch_add(1, Ordering::SeqCst) + 1, plan.items.len());
                }
            });
        }
    });
    let mut rep = rep.into_inner().unwrap();
    for (it, ok) in plan.items.iter().zip(&ok) {
        if !*ok.lock().unwrap() {
            continue;
        }
        let Some(et) = et.as_mut() else {
            rep.exported += 1;
            continue;
        };
        let out = dest.join(&it.out);
        let mut args: Vec<String> = ["-overwrite_original", "-sep", ", "].iter().map(|s| s.to_string()).collect();
        let target = match (mode, &it.sidecar) {
            (Mode::Jpeg { .. }, _) => {
                args.extend(["-tagsFromFile".into(), job.join(&it.src).to_string_lossy().into_owned(), "-all:all".into()]);
                args.extend(["--ExifIFD:ExifImageWidth", "--ExifIFD:ExifImageHeight", "-ThumbnailImage=", "-PreviewImage=", "-Orientation#=1"].map(String::from));
                args.extend(text_args(&it.text, true, false));
                out.clone()
            }
            (Mode::Original, Some(sc)) => {
                // RAW: jobbets sidecar (med t.ex. Lightroom-inställningar) följer med, katalogens värden skrivs in.
                let (from, to) = (job.join(sc), dest.join(sc));
                if from.exists() {
                    if let Err(e) = std::fs::read(&from).map_err(|e| e.to_string()).and_then(|b| write_new(&to, &b)) {
                        rep.errors.push(e);
                        continue;
                    }
                }
                args.extend(text_args(&it.text, false, true));
                to
            }
            (Mode::Original, None) if crate::video::is_video(&it.src) => {
                // shortcut: ExifTool kan skriva XMP i MP4/MOV men inte i MTS/AVI; video kopieras orörd tills vidare.
                rep.exported += 1;
                continue;
            }
            (Mode::Original, None) => {
                args.extend(text_args(&it.text, true, false));
                out.clone()
            }
            (Mode::Social { .. }, _) => unreachable!(),
        };
        if args.len() > 3 || matches!(mode, Mode::Jpeg { .. }) {
            args.push(target.to_string_lossy().into_owned());
            match et.run(&args) {
                Ok(o) => {
                    let errs: Vec<String> = o.errors.into_iter().filter(|e| !e.starts_with("Warning")).collect();
                    if !errs.is_empty() {
                        rep.errors.push(format!("{}: metadata: {}", it.out, errs.join("; ")));
                        continue;
                    }
                }
                Err(e) => {
                    rep.errors.push(format!("{}: metadata: {e}", it.out));
                    continue;
                }
            }
        }
        rep.exported += 1;
    }
    Ok(rep)
}
