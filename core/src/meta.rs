//! Det som sorteringsnyckeln behöver, läst direkt i Rust (R3: ExifTool är för långsamt för importen).
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct Meta {
    pub make: String,
    pub model: String,
    pub serial: String,
    /// Kamerans väggklocka som om den vore UTC, i ns sedan 1970. OffsetTime ignoreras med flit:
    /// regeln är att alla kameror utan uttrycklig korrigering antas gå i samma lokala tid.
    pub capture_ns: i64,
    pub estimated: bool,
    /// För video: längd i ms och kodek (från ffprobe).
    pub video: Option<(i64, String)>,
}

// shortcut: läser bara de första 512 kB (där EXIF ligger i JPEG/CR2/NEF/ARW/DNG) och faller sedan tillbaka på hela filen;
// RAF och CR3 stöds inte av kamadak-exif och får mtime som uppskattad tid tills en egen läsare finns (se SPEC, R3).
const HEAD: u64 = 512 * 1024;

use crate::preview::RAW_EXT;

/// EXIF först (har delsekunder och samma märkessträngar oavsett format); för RAW-filer fyller LibRaw i
/// det som saknas: tid för RAF/CR3 och serienummer som bara finns i tillverkarens MakerNotes (Canon, Fuji).
pub fn read(path: &Path, mtime_ns: i64) -> Meta {
    if crate::video::is_video(&path.to_string_lossy()) {
        // shortcut: utan ffprobe får video mtime som uppskattad tid och okänd längd.
        let v = crate::video::probe(path).unwrap_or_default();
        return Meta {
            make: v.make,
            model: v.model,
            serial: String::new(),
            capture_ns: v.capture_ns.unwrap_or(mtime_ns),
            estimated: v.capture_ns.is_none(),
            video: Some((v.duration_ms, v.codec)),
        };
    }
    let mut m = read_exif(path, mtime_ns);
    let is_raw = path.extension().and_then(|e| e.to_str()).is_some_and(|e| RAW_EXT.contains(&e.to_ascii_lowercase().as_str()));
    if is_raw && (m.estimated || m.serial.is_empty() || m.make.is_empty()) {
        if let Some(r) = raw::read(path) {
            if m.estimated {
                if let Some((y, mo, d, h, mi, s)) = r.time {
                    m.capture_ns = civil_ns(y, mo, d, h, mi, s);
                    m.estimated = false;
                }
            }
            if m.make.is_empty() {
                (m.make, m.model) = (r.make, r.model);
            }
            if m.serial.is_empty() {
                m.serial = if r.body_serial.is_empty() { r.internal_serial } else { r.body_serial };
            }
        }
    }
    if m.estimated {
        if let Some(ns) = xmp_time(path) {
            (m.capture_ns, m.estimated) = (ns, false);
        }
    }
    m
}

/// Tagningstid ur filens inbäddade XMP, för bilder som ett program sparat om utan EXIF-tid.
/// Ändringsdatum (xmp:ModifyDate) säger inget om när bilden togs och används aldrig.
// shortcut: bara filens början läses; XMP som ligger sist i en stor TIFF hittas inte.
fn xmp_time(path: &Path) -> Option<i64> {
    let mut b = Vec::new();
    File::open(path).ok()?.take(HEAD).read_to_end(&mut b).ok()?;
    let text = String::from_utf8_lossy(&b);
    ["exif:DateTimeOriginal", "photoshop:DateCreated", "xmp:CreateDate"].iter().find_map(|tag| {
        // Värdet står antingen som attribut (tag="…") eller som element (<tag>…).
        text.match_indices(tag).find_map(|(i, _)| {
            let rest = &text[i + tag.len()..];
            civil_text(rest.strip_prefix("=\"").or_else(|| rest.strip_prefix("='")).or_else(|| rest.strip_prefix('>'))?)
        })
    })
}

/// "2010-05-19T16:50:47+01:00" → väggklockan, som EXIF-tiden; tidszonen räknas inte in.
fn civil_text(s: &str) -> Option<i64> {
    let num = |from: usize, len: usize| s.get(from..from + len)?.parse::<u32>().ok().map(i64::from);
    let (y, mo, d) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    if y < 1900 || !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    let time = s.get(10..11) == Some("T");
    let part = |from| if time { num(from, 2).unwrap_or(0) } else { 0 };
    Some(civil_ns(y, mo, d, part(11), part(14), if s.get(16..17) == Some(":") { part(17) } else { 0 }))
}

mod raw {
    use std::path::Path;

    #[repr(C)]
    struct FuRawMeta {
        has_time: i32,
        year: i32,
        mon: i32,
        day: i32,
        hour: i32,
        min: i32,
        sec: i32,
        make: [u8; 64],
        model: [u8; 64],
        body_serial: [u8; 64],
        internal_serial: [u8; 64],
        iso: f32,
        aperture: f32,
        shutter: f32,
        focal: f32,
        lens: [u8; 64],
    }

    extern "C" {
        fn fu_raw_meta_read(path: *const u16, out: *mut FuRawMeta) -> i32;
    }

    pub struct Raw {
        pub time: Option<(i64, i64, i64, i64, i64, i64)>,
        pub make: String,
        pub model: String,
        pub body_serial: String,
        pub internal_serial: String,
        /// ISO, bländare, slutartid (s), brännvidd (mm); 0 = okänt.
        pub exposure: [f64; 4],
        pub lens: String,
    }

    fn s(b: &[u8; 64]) -> String {
        let n = b.iter().position(|&c| c == 0).unwrap_or(64);
        String::from_utf8_lossy(&b[..n]).trim().to_string()
    }

    #[cfg(windows)]
    pub fn read(path: &Path) -> Option<Raw> {
        use std::os::windows::ffi::OsStrExt;
        let w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut m = std::mem::MaybeUninit::<FuRawMeta>::uninit();
        if unsafe { fu_raw_meta_read(w.as_ptr(), m.as_mut_ptr()) } != 0 {
            return None;
        }
        let m = unsafe { m.assume_init() };
        Some(Raw {
            time: (m.has_time != 0).then(|| (m.year as i64, m.mon as i64, m.day as i64, m.hour as i64, m.min as i64, m.sec as i64)),
            make: s(&m.make),
            model: s(&m.model),
            body_serial: s(&m.body_serial),
            internal_serial: s(&m.internal_serial),
            exposure: [m.iso as f64, m.aperture as f64, m.shutter as f64, m.focal as f64],
            lens: s(&m.lens),
        })
    }

    #[cfg(not(windows))]
    pub fn read(_: &Path) -> Option<Raw> {
        None // shortcut: libraw_open_file med UTF-8-sökväg när kärnan byggs på macOS/Linux
    }
}

pub(crate) fn exif_of(path: &Path) -> Option<exif::Exif> {
    let head = File::open(path).and_then(|f| {
        let mut b = Vec::new();
        f.take(HEAD).read_to_end(&mut b)?;
        Ok(b)
    });
    head.ok().and_then(|b| parse(&b).or_else(|| with_tail(path, &b).and_then(|t| parse(&t)))).or_else(|| {
        let mut f = std::io::BufReader::new(File::open(path).ok()?);
        exif::Reader::new().read_from_container(&mut f).ok()
    })
}

/// Exponering och objektiv för mallarnas variabler, färdiga att skriva ut. Tomt när uppgiften saknas.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Shooting {
    pub iso: String,
    pub aperture: String,
    pub shutter: String,
    pub focal: String,
    pub lens: String,
}

/// Läser exponeringen ur EXIF och, för RAW som kamadak-exif inte läser (RAF, CR3), ur LibRaw.
pub fn shooting(path: &Path) -> Shooting {
    let mut v = [0.0f64; 4];
    let mut lens = String::new();
    if let Some(ex) = exif_of(path) {
        let num = |tag| {
            ex.get_field(tag, exif::In::PRIMARY).and_then(|f| match &f.value {
                exif::Value::Rational(r) => r.first().map(|r| r.to_f64()),
                _ => f.value.get_uint(0).map(f64::from),
            })
        };
        v = [exif::Tag::PhotographicSensitivity, exif::Tag::FNumber, exif::Tag::ExposureTime, exif::Tag::FocalLength].map(|t| num(t).unwrap_or(0.0));
        if let Some(exif::Value::Ascii(a)) = ex.get_field(exif::Tag::LensModel, exif::In::PRIMARY).map(|f| &f.value) {
            lens = a.first().map(|s| String::from_utf8_lossy(s).trim().trim_end_matches('\0').to_string()).unwrap_or_default();
        }
    }
    if v.contains(&0.0) || lens.is_empty() {
        if let Some(r) = raw::read(path) {
            for (a, b) in v.iter_mut().zip(r.exposure) {
                if *a == 0.0 {
                    *a = b;
                }
            }
            if lens.is_empty() {
                lens = r.lens;
            }
        }
    }
    let trim = |x: f64, dec: usize| {
        let s = format!("{x:.dec$}");
        if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
    };
    let [iso, f, t, mm] = v;
    Shooting {
        iso: if iso > 0.0 { format!("{iso:.0}") } else { String::new() },
        aperture: if f > 0.0 { format!("f/{}", trim(f, 1)) } else { String::new() },
        shutter: match t {
            t if t <= 0.0 => String::new(),
            t if t < 1.0 => format!("1/{:.0}", 1.0 / t),
            t => format!("{} s", trim(t, 1)),
        },
        focal: if mm > 0.0 { format!("{mm:.0} mm") } else { String::new() },
        lens,
    }
}

fn read_exif(path: &Path, mtime_ns: i64) -> Meta {
    let ex = exif_of(path);
    let Some(ex) = ex else {
        return Meta { make: String::new(), model: String::new(), serial: String::new(), capture_ns: mtime_ns, estimated: true, video: None };
    };
    let ascii = |tag| {
        ex.get_field(tag, exif::In::PRIMARY)
            .and_then(|f| match &f.value {
                exif::Value::Ascii(v) => v.first().map(|s| String::from_utf8_lossy(s).trim().trim_end_matches('\0').to_string()),
                _ => None,
            })
            .unwrap_or_default()
    };
    let time = ex
        .get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)
        .or_else(|| ex.get_field(exif::Tag::DateTimeDigitized, exif::In::PRIMARY))
        .and_then(|f| match &f.value {
            exif::Value::Ascii(v) => v.first().and_then(|s| exif::DateTime::from_ascii(s).ok()),
            _ => None,
        });
    let subsec_ns = sub_ns(&ascii(exif::Tag::SubSecTimeOriginal));
    let (capture_ns, estimated) = match time {
        Some(t) => (civil_ns(t.year as i64, t.month as i64, t.day as i64, t.hour as i64, t.minute as i64, t.second as i64) + subsec_ns, false),
        None => (mtime_ns, true),
    };
    Meta { make: ascii(exif::Tag::Make), model: ascii(exif::Tag::Model), serial: ascii(exif::Tag::BodySerialNumber), capture_ns, estimated, video: None }
}

/// TIFF-baserad fil (CR2 m.fl.) vars första IFD ligger efter början: program som skrivit om metadata lägger den sist i
/// filen. Ger filens början och slut (från IFD:n, minst 64 kB) på rätt platser, nollor emellan; None när IFD:n inte ligger där.
fn with_tail(path: &Path, head: &[u8]) -> Option<Vec<u8>> {
    use std::io::{Seek, SeekFrom};
    const TAIL: u64 = 64 << 10;
    let ofs = match head.get(..8)? {
        [b'I', b'I', 42, 0, o @ ..] => u32::from_le_bytes(o.try_into().ok()?),
        [b'M', b'M', 0, 42, o @ ..] => u32::from_be_bytes(o.try_into().ok()?),
        _ => return None,
    } as u64;
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = ofs.min(len.saturating_sub(TAIL)).max(head.len() as u64);
    if ofs < head.len() as u64 || ofs >= len || len - start > 8 << 20 {
        return None;
    }
    let mut b = Vec::with_capacity(len as usize);
    b.extend_from_slice(head);
    b.resize(start as usize, 0);
    f.seek(SeekFrom::Start(start)).ok()?;
    f.read_to_end(&mut b).ok()?;
    Some(b)
}

fn parse(b: &[u8]) -> Option<exif::Exif> {
    let mut r = exif::Reader::new();
    if b.starts_with(b"II*\0") || b.starts_with(b"MM\0*") {
        // I CR2 m.fl. pekar en del IFD-värden förbi början, så läsningen blir ofullständig och hela filen lästes
        // (25 MB, 0,3 s från en USB-disk). Tid, kamera och serienummer ligger i början: delresultatet duger när tiden finns.
        r.continue_on_error(true);
        r.read_raw(b.to_vec())
            .or_else(|e| {
                e.distill_partial_result(|_| ())
                    .ok()
                    .filter(|ex| ex.get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY).is_some())
                    .ok_or(())
            })
            .ok()
    } else {
        r.read_from_container(&mut Cursor::new(b)).ok()
    }
}

/// "123" → 0,123 s. Längre strängar är högre precision.
fn sub_ns(s: &str) -> i64 {
    let d: String = s.chars().take_while(|c| c.is_ascii_digit()).take(9).collect();
    if d.is_empty() {
        return 0;
    }
    d.parse::<i64>().unwrap_or(0) * 10i64.pow(9 - d.len() as u32)
}

/// Dagar sedan 1970-01-01 för ett gregorianskt datum (Howard Hinnant, days_from_civil).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn civil_ns(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64) -> i64 {
    ((days_from_civil(y, mo, d) * 86400) + h * 3600 + mi * 60 + s) * 1_000_000_000
}

/// ns → (år, månad, dag, timme, minut, sekund, millisekund); omvänt mot civil_ns (Howard Hinnant, civil_from_days).
pub fn civil(ns: i64) -> (i64, i64, i64, i64, i64, i64, i64) {
    let (secs, frac) = (ns.div_euclid(1_000_000_000), ns.rem_euclid(1_000_000_000));
    let (days, sod) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m, d, sod / 3600, sod % 3600 / 60, sod % 60, frac / 1_000_000)
}

/// ns → "ÅÅÅÅ-MM-DD hh:mm:ss.mmm".
pub fn format_ns(ns: i64) -> String {
    let (y, m, d, h, mi, s, ms) = civil(ns);
    format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02}.{ms:03}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg_with_xmp(name: &str, xmp: &str) -> std::path::PathBuf {
        let body = [b"http://ns.adobe.com/xap/1.0/\0".as_slice(), xmp.as_bytes()].concat();
        let jpeg = [&[0xff, 0xd8, 0xff, 0xe1][..], &(body.len() as u16 + 2).to_be_bytes(), &body, &[0xff, 0xd9]].concat();
        let p = std::env::temp_dir().join(format!("urval-meta-{}-{name}.jpg", std::process::id()));
        std::fs::write(&p, jpeg).unwrap();
        p
    }

    #[test]
    fn a_picture_without_exif_time_is_dated_from_its_xmp_but_never_from_the_modify_date() {
        // Så ser en fil ut som Photoshop sparat om: datumet finns bara i XMP.
        let p = jpeg_with_xmp("elem", "<xmp:ModifyDate>2012-02-26T13:16:14+01:00</xmp:ModifyDate><photoshop:DateCreated>2010-05-19T16:50:47+01:00</photoshop:DateCreated>");
        let m = read(&p, 1);
        assert_eq!((m.capture_ns, m.estimated), (civil_ns(2010, 5, 19, 16, 50, 47), false));
        let p = jpeg_with_xmp("attr", r#"<rdf:Description xmp:CreateDate="2010-05-19T16:51"/>"#);
        assert_eq!(read(&p, 1).capture_ns, civil_ns(2010, 5, 19, 16, 51, 0));
        let p = jpeg_with_xmp("modify", r#"<rdf:Description xmp:ModifyDate="2012-02-26T13:16:14"/>"#);
        let m = read(&p, 1);
        assert_eq!((m.capture_ns, m.estimated), (1, true));
    }
    /// Början av filen ska ge samma EXIF-fält som hela filen (utom de som pekar förbi början, t.ex. MakerNote).
    /// `URVAL_RAW_DIRS="C:\a;D:\b" cargo test --release --lib exif_head -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn exif_head_matches_the_whole_file() {
        let dirs = std::env::var("URVAL_RAW_DIRS").expect("URVAL_RAW_DIRS");
        let (mut n, mut partial, mut tails, mut diffs) = (0, 0, 0, std::collections::BTreeMap::<String, usize>::new());
        for d in dirs.split(';') {
            for p in std::fs::read_dir(d).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_file()).take(1000) {
                let Ok(full) = exif::Reader::new().read_from_container(&mut std::io::BufReader::new(File::open(&p).unwrap())) else { continue };
                let mut head = vec![];
                File::open(&p).unwrap().take(HEAD).read_to_end(&mut head).unwrap();
                let tail = parse(&head).is_none();
                let Some(h) = parse(&head).or_else(|| with_tail(&p, &head).and_then(|t| parse(&t))) else { continue };
                if tail { tails += 1; }
                n += 1;
                if exif::Reader::new().read_raw(head.clone()).is_err() && (head.starts_with(b"II*\0") || head.starts_with(b"MM\0*")) {
                    partial += 1;
                }
                for f in full.fields().filter(|f| f.ifd_num == exif::In::PRIMARY) {
                    let same = h.get_field(f.tag, f.ifd_num).is_some_and(|g| format!("{:?}", g.value) == format!("{:?}", f.value));
                    if !same {
                        *diffs.entry(format!("{} ({})", f.tag, p.extension().unwrap().to_string_lossy())).or_default() += 1;
                    }
                }
            }
        }
        println!("{n} filer, {partial} delresultat, {tails} med slutet; fält som skiljer: {diffs:#?}");
        assert!(diffs.is_empty());
    }

    /// Metadata som ett program flyttat till slutet av en stor TIFF-fil läses utan att hela filen läses.
    #[test]
    fn exif_at_the_end_of_a_tiff_is_found() {
        let a = 600_000u32; // IFD0 efter HEAD
        let (b, c) = (a + 18, a + 36); // Exif-IFD, tidssträngen
        let mut f = vec![0u8; a as usize];
        f[..4].copy_from_slice(b"II*\0");
        f[4..8].copy_from_slice(&a.to_le_bytes());
        let ifd = |tag: u16, typ: u16, count: u32, value: u32| {
            [&1u16.to_le_bytes()[..], &tag.to_le_bytes(), &typ.to_le_bytes(), &count.to_le_bytes(), &value.to_le_bytes(), &0u32.to_le_bytes()].concat()
        };
        f.extend(ifd(0x8769, 4, 1, b));
        f.extend(ifd(0x9003, 2, 20, c));
        f.extend(b"2018:10:03 12:34:56\0");
        let path = std::env::temp_dir().join(format!("urval-exif-tail-{}.tif", std::process::id()));
        std::fs::write(&path, &f).unwrap();
        let m = read_exif(&path, 0);
        std::fs::remove_file(&path).unwrap();
        assert!(!m.estimated);
        assert_eq!(m.capture_ns, civil_ns(2018, 10, 3, 12, 34, 56));
    }

    #[test]
    fn civil_roundtrip_and_subsec() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11017);
        let ns = civil_ns(2026, 6, 14, 15, 4, 59) + sub_ns("07");
        assert_eq!(format_ns(ns), "2026-06-14 15:04:59.070");
        assert_eq!(sub_ns(""), 0);
        assert_eq!(sub_ns("123456789123"), 123_456_789);
    }
}
