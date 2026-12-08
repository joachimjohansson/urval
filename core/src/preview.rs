//! Förhandsvisningar i nivåerna T (miniatyr), S (skärmstorlek) och F (full inbäddad bild), SPEC 4.5.
//! R1 visade att helbildsvyn måste få S och inte F: grafikkortet hinner inte ta emot 20 MP per bildbyte.
//! RAW: kamerans inbäddade JPEG via LibRaw. JPEG: själva filen. Allt roteras enligt orienteringen.
use crate::cache::Cache;
use crate::sched::{Io, Prio, Scheduler, P_BACKGROUND, P_NEIGHBOR, P_VISIBLE};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const THUMB_EDGE: u32 = 320;
pub const SCREEN_EDGE: u32 = 2560;
const QUALITY: i32 = 85;
/// Höjs när utseendet på förhandsvisningarna ändras, så att gamla cachefiler inte används.
const VERSION: u32 = 2;

/// RAW-filändelser (en lista för hela kärnan). ORI är Olympus högupplösta råfil i ORF-format.
pub const RAW_EXT: &[&str] = &["cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "raf", "orf", "rw2", "pef", "srw", "dng", "3fr", "iiq", "x3f", "rwl", "ori"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Level {
    Thumb,
    Screen,
    Full,
}

impl Level {
    pub fn parse(s: &str) -> Option<Level> {
        match s {
            "thumb" | "t" => Some(Level::Thumb),
            "screen" | "s" => Some(Level::Screen),
            "full" | "f" => Some(Level::Full),
            _ => None,
        }
    }
    fn tag(self) -> &'static str {
        match self {
            Level::Thumb => "t",
            Level::Screen => "s",
            Level::Full => "f6", // 6: RAW-avkodad med kamerans färger, en JPEG-kodning, så äldre cache gäller inte
        }
    }
}

/// En bild som ska få förhandsvisningar.
#[derive(Clone, Debug)]
pub struct Item {
    pub id: i64,
    pub path: PathBuf,
    /// Innehållets identitet, normalt katalogens xxh3-128 för filen.
    pub content: String,
    /// Fysisk enhet som filen läses från (volym-id), för att läsningar per enhet ska gå i följd.
    pub device: String,
}

extern "C" {
    fn fu_jpeg_preview(input: *const u8, len: std::os::raw::c_ulong, max_edge: i32, orientation: i32, quality: i32, out: *mut *mut u8, out_len: *mut std::os::raw::c_ulong, w: *mut i32, h: *mut i32) -> i32;
    fn fu_jpeg_encode_rgb(rgb: *const u8, w: i32, h: i32, quality: i32, out: *mut *mut u8, out_len: *mut std::os::raw::c_ulong) -> i32;
    #[cfg(windows)]
    fn fu_raw_thumb(path: *const u16, out: *mut *mut u8, out_len: *mut std::os::raw::c_ulong, orientation: *mut i32, sensor_long: *mut i32, mono_dng: *mut i32) -> i32;
    #[cfg(windows)]
    fn fu_raw_jxl_preview(path: *const u16, out: *mut *mut u8, out_len: *mut std::os::raw::c_ulong) -> i32;
    fn fu_free(p: *mut std::os::raw::c_void);
    fn fu_jpeg_decode_rgb(input: *const u8, len: std::os::raw::c_ulong, w: *mut i32, h: *mut i32) -> *mut u8;
    fn fu_jpeg_decode_social_rgb(input: *const u8, len: std::os::raw::c_ulong, orientation: i32, w: *mut i32, h: *mut i32) -> *mut u8;
    fn fu_resize_social_rgb(input: *const u8, w: i32, h: i32, nw: i32, nh: i32) -> *mut u8;
}

pub(crate) fn decode_social_rgb(jpeg: &[u8], orientation: u8) -> Result<(Vec<u8>, u32, u32), String> {
    let (mut w, mut h) = (0, 0);
    let p = unsafe { fu_jpeg_decode_social_rgb(jpeg.as_ptr(), jpeg.len() as _, orientation.into(), &mut w, &mut h) };
    if p.is_null() {
        return Err("kunde inte avkoda bilden för social export (högst 100 megapixlar)".into());
    }
    Ok((take(p, (w * h * 3) as _), w as u32, h as u32))
}

pub(crate) fn resize_social_rgb(rgb: &[u8], w: u32, h: u32, nw: u32, nh: u32) -> Result<Vec<u8>, String> {
    assert_eq!(rgb.len(), (w * h * 3) as usize);
    let p = unsafe { fu_resize_social_rgb(rgb.as_ptr(), w as i32, h as i32, nw as i32, nh as i32) };
    if p.is_null() {
        return Err("kunde inte skala bilden".into());
    }
    Ok(take(p, (nw * nh * 3) as _))
}

/// Avkodar en JPEG till RGB8. Returnerar (pixlar, bredd, höjd).
pub fn decode_rgb(jpeg: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    let (mut w, mut h) = (0, 0);
    let p = unsafe { fu_jpeg_decode_rgb(jpeg.as_ptr(), jpeg.len() as _, &mut w, &mut h) };
    if p.is_null() {
        return Err("kunde inte avkoda JPEG".into());
    }
    Ok((take(p, (w * h * 3) as _), w as u32, h as u32))
}

pub(crate) fn take(p: *mut u8, n: std::os::raw::c_ulong) -> Vec<u8> {
    let v = unsafe { std::slice::from_raw_parts(p, n as usize) }.to_vec();
    unsafe { fu_free(p.cast()) };
    v
}

/// Kodar RGB8 som JPEG (används av tester och för bitmap-miniatyrer).
pub fn encode_rgb(rgb: &[u8], w: u32, h: u32, quality: i32) -> Result<Vec<u8>, String> {
    assert_eq!(rgb.len(), (w * h * 3) as usize);
    let (mut out, mut n) = (std::ptr::null_mut(), 0);
    match unsafe { fu_jpeg_encode_rgb(rgb.as_ptr(), w as i32, h as i32, quality, &mut out, &mut n) } {
        0 => Ok(take(out, n)),
        e => Err(format!("JPEG-kodning misslyckades ({e})")),
    }
}

/// Skalar en JPEG så att långsidan är högst `max_edge` (0 = full storlek) och roterar. Returnerar (jpeg, bredd, höjd).
pub fn scale_jpeg(jpeg: &[u8], max_edge: u32, orientation: u8) -> Result<(Vec<u8>, u32, u32), String> {
    scale_jpeg_q(jpeg, max_edge, orientation, QUALITY)
}

/// Som `scale_jpeg` men med vald JPEG-kvalitet (export).
pub fn scale_jpeg_q(jpeg: &[u8], max_edge: u32, orientation: u8, quality: i32) -> Result<(Vec<u8>, u32, u32), String> {
    let (mut out, mut n, mut w, mut h) = (std::ptr::null_mut(), 0, 0, 0);
    match unsafe { fu_jpeg_preview(jpeg.as_ptr(), jpeg.len() as _, max_edge as i32, orientation as i32, quality, &mut out, &mut n, &mut w, &mut h) } {
        0 => Ok((take(out, n), w as u32, h as u32)),
        e => Err(format!("kunde inte skala bilden ({e})")),
    }
}

/// EXIF-orientering ur en JPEG (1 om den saknas).
pub(crate) fn jpeg_orientation(jpeg: &[u8]) -> u8 {
    exif::Reader::new()
        .read_from_container(&mut std::io::Cursor::new(jpeg))
        .ok()
        .and_then(|e| e.get_field(exif::Tag::Orientation, exif::In::PRIMARY).and_then(|f| f.value.get_uint(0)))
        .map_or(1, |v| v as u8)
}

/// Källbilden som JPEG + orientering. Läsningen sker under enhetens lås.
pub(crate) fn source_jpeg(path: &Path, io: &Io) -> Result<(Vec<u8>, u8), String> {
    let ext = path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
    if RAW_EXT.contains(&ext.as_str()) {
        return io.read(|| raw_thumb(path));
    }
    if crate::video::is_video(&path.to_string_lossy()) {
        // ffmpeg vrider bildrutan enligt klippets rotation, så orienteringen är redan 1.
        let info = io.read(|| crate::video::probe(path))?;
        return io.read(|| crate::video::frame_jpeg(path, info.duration_ms)).map(|b| (b, 1));
    }
    if ext == "jpg" || ext == "jpeg" {
        let b = io.read(|| std::fs::read(path)).map_err(|e| format!("{}: {e}", path.display()))?;
        let o = jpeg_orientation(&b);
        return Ok((b, o));
    }
    if is_ffmpeg_still(path) {
        // FFmpeg vänder själv bilden enligt filens orientering (HEIF irot, TIFF Orientation), så den blir 1 här.
        // shortcut: en FFmpeg-process per bild (cirka 0,3 s för 12 MP HEIC); libheif m.fl. om rutnätet blir för långsamt.
        let tiff = ext == "tif" || ext == "tiff";
        return io.read(|| if tiff { crate::video::tiff_to_jpeg(path) } else { crate::video::frame_jpeg(path, 0) }).map(|b| (b, 1));
    }
    Err(format!("{}: formatet har ingen förhandsvisning än", path.display()))
}

/// Stillbilder som avkodas med FFmpeg, som appen redan har för video: HEIC/HEIF, TIFF, PNG, WebP, AVIF och JPEG XL.
const FFMPEG_STILL: &[&str] = &["heic", "heif", "hif", "tif", "tiff", "png", "webp", "avif", "jxl"];

pub(crate) fn is_raw(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| RAW_EXT.contains(&e.to_ascii_lowercase().as_str()))
}

pub(crate) fn is_ffmpeg_still(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| FFMPEG_STILL.contains(&e.to_ascii_lowercase().as_str()))
}

pub(crate) fn raw_thumb(path: &Path) -> Result<(Vec<u8>, u8), String> {
    raw_thumb_sized(path).map(|(j, o, _, _)| (j, o))
}

/// Den inbäddade bilden, dess orientering, sensorns långsida och om filen är en monokrom DNG.
#[cfg(windows)]
pub(crate) fn raw_thumb_sized(path: &Path) -> Result<(Vec<u8>, u8, u32, bool), String> {
    use std::os::windows::ffi::OsStrExt;
    let w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let (mut out, mut n, mut o, mut long, mut mono) = (std::ptr::null_mut(), 0, 1, 0, 0);
    match unsafe { fu_raw_thumb(w.as_ptr(), &mut out, &mut n, &mut o, &mut long, &mut mono) } {
        0 => Ok((take(out, n), o as u8, long.max(0) as u32, mono != 0)),
        e => Err(format!("{}: LibRaw kunde inte läsa förhandsvisningen ({e})", path.display())),
    }
}

#[cfg(not(windows))]
pub(crate) fn raw_thumb_sized(path: &Path) -> Result<(Vec<u8>, u8, u32, bool), String> {
    Err(format!("{}: RAW-förhandsvisning är bara byggd för Windows än", path.display()))
}

/// Som `raw_thumb_sized`, men en DNG vars inbäddade bild är mindre än 90 % av sensorn får sin största förhandsvisning om
/// den är JPEG XL. Så sparar Adobes förlustiga DNG sina förhandsvisningar, och LibRaw kan varken avkoda dem eller
/// bilddatan; de görs om till JPEG med FFmpeg (några tiondels sekunder per bild, och resultatet hamnar i cachen).
/// Bara filläsningen sker under enhetens lås. JPEG XL-avkodningen tar över en sekund och får köras parallellt.
pub(crate) fn raw_thumb_best(path: &Path, io: &Io) -> Result<(Vec<u8>, u8, u32, bool), String> {
    let (jpeg, orientation, sensor, mono) = io.read(|| raw_thumb_sized(path))?;
    let long = crate::export::jpeg_long_edge(&jpeg);
    let small = sensor > 0 && (long as u64) * 10 < (sensor as u64) * 9;
    if small && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("dng")) {
        if let Ok(big) = dng_jxl_preview(path, io) {
            if crate::export::jpeg_long_edge(&big) > long {
                return Ok((big, orientation, sensor, mono));
            }
        }
    }
    Ok((jpeg, orientation, sensor, mono))
}

#[cfg(windows)]
fn dng_jxl_preview(path: &Path, io: &Io) -> Result<Vec<u8>, String> {
    use std::os::windows::ffi::OsStrExt;
    let w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let (mut out, mut n) = (std::ptr::null_mut(), 0);
    match io.read(|| unsafe { fu_raw_jxl_preview(w.as_ptr(), &mut out, &mut n) }) {
        0 => crate::video::jxl_to_jpeg(&take(out, n)),
        e => Err(format!("{}: ingen JPEG XL-förhandsvisning ({e})", path.display())),
    }
}

#[cfg(not(windows))]
fn dng_jxl_preview(path: &Path, _io: &Io) -> Result<Vec<u8>, String> {
    Err(format!("{}: JPEG XL-förhandsvisning är bara byggd för Windows än", path.display()))
}

/// Kommentar (JPEG COM) i början av en RAW-avkodad bild, så att gränssnittet kan säga varifrån 100 % kommer.
pub const RAW_MARK: &[u8] = b"Urval L2 RAW";

fn mark_raw(j: &[u8]) -> Vec<u8> {
    let mut o = vec![0xFF, 0xD8, 0xFF, 0xFE];
    o.extend(((RAW_MARK.len() + 2) as u16).to_be_bytes());
    o.extend(RAW_MARK);
    o.extend(&j[2..]);
    o
}

/// Skapar en förhandsvisning utan cache och schemaläggare. Nivån full är äkta 100 %: RAW-filen avkodas (L2) när
/// den inbäddade bilden är mindre än 90 % av sensorns långsida (SPEC 4.5), t.ex. Fuji, äldre Canon, Olympus och Hasselblad.
pub fn render(path: &Path, level: Level, screen_edge: u32, io: &Io) -> Result<Vec<u8>, String> {
    render_with(path, level, screen_edge, io, true, camera_look())
}

/// Om RAW-avkodade bilder (100 % och JPEG-export) ska få kamerans färger (crate::look). På från början; kryssrutan i
/// appen ändrar det.
static CAMERA_LOOK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn camera_look() -> bool {
    CAMERA_LOOK.load(std::sync::atomic::Ordering::SeqCst)
}

pub fn set_camera_look(on: bool) {
    CAMERA_LOOK.store(on, std::sync::atomic::Ordering::SeqCst);
}

/// Nivåns del av cachenyckeln. Full utan kamerans färger får en egen, så att de två varianterna inte blandas.
fn level_tag(level: Level, look: bool) -> String {
    if level == Level::Full && !look { format!("{}n", level.tag()) } else { level.tag().to_string() }
}

/// Full upplösning för skärpebedömningen: den arbetar på cirka 3000 px, så RAW avkodas bara när den inbäddade bilden
/// är mindre än så (samma regel som exporten). Annars skulle t.ex. Hasselblads 100 MP avkodas för varje bild i bakgrunden.
pub fn render_for_analysis(path: &Path, io: &Io) -> Result<Vec<u8>, String> {
    render_with(path, Level::Full, SCREEN_EDGE, io, false, false)
}

/// Ger den RAW-avkodade bilden (RGB) den inbäddade bildens färger (crate::look). `None` om det inte går, t.ex. annan
/// beskärning; bilden är då orörd.
pub(crate) fn with_camera_look(rgb: &mut [u8], w: u32, h: u32, embedded: &[u8], orientation: u8) -> Option<()> {
    let (small, _, _) = scale_jpeg(embedded, 256, orientation).ok()?;
    let (reference, rw, rh) = decode_rgb(&small).ok()?;
    crate::look::match_look(rgb, w, h, &reference, rw, rh).then_some(())
}

/// Långsidan som 100 % får när RAW-filen behöver avkodas (L2), så att gränssnittet kan visa förhandsvisningen i rätt
/// storlek medan avkodningen pågår. `None` när 100 % går fort (inbäddad bild i full storlek, JPEG m.fl.) eller är okänd.
pub fn decoded_long_edge(path: &Path) -> Option<u32> {
    if !is_raw(path) {
        return None;
    }
    let (jpeg, _, sensor, _) = raw_thumb_best(path, &Io::none()).ok()?;
    let long = crate::export::jpeg_long_edge(&jpeg);
    (sensor > 0 && (long < crate::export::FULL_EMBEDDED_MIN || (long as u64) * 10 < (sensor as u64) * 9)).then_some(sensor)
}

fn render_with(path: &Path, level: Level, screen_edge: u32, io: &Io, true_100: bool, look: bool) -> Result<Vec<u8>, String> {
    if level == Level::Full && is_raw(path) {
        let (jpeg, orientation, sensor, mono) = raw_thumb_best(path, io)?;
        let long = crate::export::jpeg_long_edge(&jpeg);
        let small = long < crate::export::FULL_EMBEDDED_MIN || (true_100 && (long as u64) * 10 < (sensor as u64) * 9);
        if small {
            // shortcut: LibRaw läser filen själv utanför enhetens lås och hela bilden avkodas (sekunder); cropbox och
            // uppackning i förväg (SPEC R2) behövs om 100 % ska gå under 0,5 s direkt.
            // Klarar inte LibRaw filen (t.ex. en kamera som är nyare än biblioteket) visas den inbäddade bilden i stället.
            // 100 % får kamerans färger (den inbäddade bildens look) direkt på LibRaws bildpunkter, så att bilden bara
            // kodas till JPEG en gång; skärpebedömningen behåller den neutrala.
            if true_100 && look && !mono {
                if let Ok((mut rgb, w, h)) = crate::export::decode_raw_rgb(path, false, true) {
                    let _ = with_camera_look(&mut rgb, w, h, &jpeg, orientation);
                    if let Ok(j) = encode_rgb(&rgb, w, h, 92) {
                        return Ok(mark_raw(&j));
                    }
                }
            } else if let Ok(j) = crate::export::decode_raw_jpeg(path, 0, 92, true) {
                return Ok(mark_raw(&j));
            }
        }
        return if orientation == 1 { Ok(jpeg) } else { scale_jpeg(&jpeg, 0, orientation).map(|r| r.0) };
    }
    if level == Level::Screen && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("dng")) {
        let (jpeg, orientation, _, mono) = raw_thumb_best(path, io)?;
        if mono && crate::export::jpeg_long_edge(&jpeg) < screen_edge {
            if let Ok(decoded) = crate::export::decode_raw_jpeg(path, screen_edge, QUALITY, true) {
                return Ok(decoded);
            }
        }
        return scale_jpeg(&jpeg, screen_edge, orientation).map(|r| r.0);
    }
    let (jpeg, orientation) = source_jpeg(path, io)?;
    match level {
        Level::Full if orientation == 1 => Ok(jpeg),
        Level::Full => scale_jpeg(&jpeg, 0, orientation).map(|r| r.0),
        Level::Screen => scale_jpeg(&jpeg, screen_edge, orientation).map(|r| r.0),
        Level::Thumb => scale_jpeg(&jpeg, THUMB_EDGE, orientation).map(|r| r.0),
    }
}

pub type Done = Box<dyn FnOnce(Result<PathBuf, String>) + Send>;
struct Waiting {
    prio: Prio,
    done: Vec<Done>,
}

type Waiters = Arc<Mutex<HashMap<String, Waiting>>>;

/// Följer med uppgiften i kön. Tas uppgiften bort utan att köras (avbruten) får alla väntande ett fel,
/// så att t.ex. en bildbegäran från gränssnittet aldrig blir hängande.
struct Pending {
    waiters: Waiters,
    key: String,
    ran: bool,
}

impl Pending {
    fn finish(mut self, r: Result<PathBuf, String>) {
        self.ran = true;
        let waiting = self.waiters.lock().unwrap().remove(&self.key);
        if let Some(waiting) = waiting {
            for w in waiting.done {
                w(r.clone());
            }
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.ran {
            let waiting = self.waiters.lock().unwrap().remove(&self.key);
            if let Some(waiting) = waiting {
                for w in waiting.done {
                    w(Err("avbruten".into()));
                }
            }
        }
    }
}

pub struct Previews {
    cache: Arc<Cache>,
    pub sched: Scheduler,
    screen_edge: u32,
    waiters: Waiters,
}

impl Previews {
    pub fn new(cache: Cache, threads: usize, screen_edge: u32) -> Self {
        Previews { cache: Arc::new(cache), sched: Scheduler::new(threads), screen_edge, waiters: Waiters::default() }
    }

    fn key(&self, item: &Item, level: Level, look: bool) -> String {
        let edge = if level == Level::Screen { self.screen_edge } else { 0 };
        format!("{}|{}|{edge}|v{VERSION}", item.content, level_tag(level, look))
    }

    fn task_key(item: &Item, level: Level) -> String {
        format!("preview:{}:{}", item.id, level_tag(level, camera_look()))
    }

    /// Sökvägen om förhandsvisningen redan finns i cachen.
    pub fn cached(&self, item: &Item, level: Level) -> Option<PathBuf> {
        self.cache.get(&self.key(item, level, camera_look()))
    }

    /// Ber om en förhandsvisning. `done` anropas alltid exakt en gång: direkt vid cacheträff, när bilden är
    /// skapad, eller med fel om uppgiften avbryts. Flera begäranden av samma bild och nivå delar en uppgift;
    /// en senare begäran med högre prioritet flyttar fram den.
    pub fn request(&self, item: &Item, level: Level, prio: Prio, done: Done) {
        let look = camera_look();
        let key = self.key(item, level, look);
        if let Some(p) = self.cache.get(&key) {
            return done(Ok(p));
        }
        let tk = Self::task_key(item, level);
        {
            let mut w = self.waiters.lock().unwrap();
            if let Some(waiting) = w.get_mut(&tk) {
                waiting.prio = waiting.prio.min(prio);
                waiting.done.push(done);
                drop(w);
                self.sched.promote(&tk, prio);
                return;
            }
            // En körning kan ha sparat bilden och levererat sina svar efter den första cachekontrollen.
            if let Some(p) = self.cache.get(&key) {
                drop(w);
                return done(Ok(p));
            }
            w.insert(tk.clone(), Waiting { prio, done: vec![done] });
        }
        let pending = Pending { waiters: self.waiters.clone(), key: tk.clone(), ran: false };
        let (cache, it, edge) = (self.cache.clone(), item.clone(), self.screen_edge);
        self.sched.submit(&tk, prio, Some(&item.device), move |io| {
            let r = match cache.get(&key) {
                Some(p) => Ok(p),
                None => render_with(&it.path, level, edge, io, true, look).and_then(|b| cache.put(&key, &b).map_err(|e| e.to_string())),
            };
            pending.finish(r);
        });
        // En begäran med högre prioritet kan ha kommit innan uppgiften var köad.
        let queued_prio = self.waiters.lock().unwrap().get(&tk).map(|w| w.prio);
        if let Some(queued_prio) = queued_prio.filter(|p| *p < prio) {
            self.sched.promote(&tk, queued_prio);
        }
    }

    /// Bygg skärmbilder i tidsordning på en bakgrundstråd. Högst en begäran väntar åt gången.
    pub fn warm_screens(&self, items: &[Item], mut keep_going: impl FnMut() -> bool) {
        let (tx, rx) = std::sync::mpsc::channel();
        for item in items {
            if !keep_going() {
                break;
            }
            let key = self.key(item, Level::Screen, false);
            if self.cache.path(&key).is_file() {
                continue; // En bakgrundsskanning ska inte påverka vad som räknas som nyligen använt.
            }
            let tx = tx.clone();
            self.request(item, Level::Screen, P_BACKGROUND, Box::new(move |_| { let _ = tx.send(()); }));
            let _ = rx.recv();
        }
    }

    /// Användaren tittar på `current`: S för den med P0 och för grannarna med P1 (i bläddringsriktningen först).
    /// Köade P0/P1-uppgifter för andra bilder avbryts, eftersom de inte längre är det användaren väntar på.
    pub fn focus(&self, current: &Item, neighbors: &[Item], on_current: Done) {
        let mut keep: std::collections::HashSet<String> = std::iter::once(current).chain(neighbors).map(|i| Self::task_key(i, Level::Screen)).collect();
        // RAW: full upplösning för bilden man står på görs i förväg, så att Z inte väntar på L2-avkodningen.
        // Den avbryts (om den inte hunnit börja) när man bläddrar vidare. För RAW med stor inbäddad bild är det en kopia.
        let raw = is_raw(&current.path);
        if raw {
            keep.insert(Self::task_key(current, Level::Full));
        }
        // Grannarnas 100 %, som gränssnittet begär inzoomat, får ligga kvar i kön.
        keep.extend(neighbors.iter().map(|i| Self::task_key(i, Level::Full)));
        self.sched.cancel_where(|k, p| p <= P_NEIGHBOR && !keep.contains(k));
        self.request(current, Level::Screen, P_VISIBLE, on_current);
        for n in neighbors {
            self.request(n, Level::Screen, P_NEIGHBOR, Box::new(|_| {}));
        }
        if raw {
            self.request(current, Level::Full, P_NEIGHBOR, Box::new(|_| {}));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn full_without_camera_colours_has_its_own_cache_key() {
        use super::{level_tag, Level};
        assert_ne!(level_tag(Level::Full, true), level_tag(Level::Full, false));
        assert_eq!(level_tag(Level::Screen, true), level_tag(Level::Screen, false), "bara full påverkas");
    }

    #[test]
    fn raw_mark_is_a_valid_jpeg_comment_and_still_decodes() {
        let rgb: Vec<u8> = (0..64 * 48 * 3).map(|i| (i % 251) as u8).collect();
        let j = super::encode_rgb(&rgb, 64, 48, 90).unwrap();
        let m = super::mark_raw(&j);
        assert!(m.windows(super::RAW_MARK.len()).take(16).any(|w| w == super::RAW_MARK), "märket ska ligga i början");
        let (_, w, h) = super::decode_rgb(&m).unwrap();
        assert_eq!((w, h), (64, 48));
    }
}
