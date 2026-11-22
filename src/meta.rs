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
}

// shortcut: läser bara de första 512 kB (där EXIF ligger i JPEG/CR2/NEF/ARW/DNG) och faller sedan tillbaka på hela filen;
// RAF och CR3 stöds inte av kamadak-exif och får mtime som uppskattad tid tills en egen läsare finns (se SPEC, R3).
const HEAD: u64 = 512 * 1024;

pub fn read(path: &Path, mtime_ns: i64) -> Meta {
    let head = File::open(path).and_then(|f| {
        let mut b = Vec::new();
        f.take(HEAD).read_to_end(&mut b)?;
        Ok(b)
    });
    let ex = head.ok().and_then(|b| parse(&b)).or_else(|| {
        let mut f = std::io::BufReader::new(File::open(path).ok()?);
        exif::Reader::new().read_from_container(&mut f).ok()
    });
    let Some(ex) = ex else {
        return Meta { make: String::new(), model: String::new(), serial: String::new(), capture_ns: mtime_ns, estimated: true };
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
        .and_then(|f| match &f.value {
            exif::Value::Ascii(v) => v.first().and_then(|s| exif::DateTime::from_ascii(s).ok()),
            _ => None,
        });
    let subsec_ns = sub_ns(&ascii(exif::Tag::SubSecTimeOriginal));
    let (capture_ns, estimated) = match time {
        Some(t) => (civil_ns(t.year as i64, t.month as i64, t.day as i64, t.hour as i64, t.minute as i64, t.second as i64) + subsec_ns, false),
        None => (mtime_ns, true),
    };
    Meta { make: ascii(exif::Tag::Make), model: ascii(exif::Tag::Model), serial: ascii(exif::Tag::BodySerialNumber), capture_ns, estimated }
}

fn parse(b: &[u8]) -> Option<exif::Exif> {
    let r = exif::Reader::new();
    if b.starts_with(b"II*\0") || b.starts_with(b"MM\0*") {
        r.read_raw(b.to_vec()).ok()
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

/// ns → "ÅÅÅÅ-MM-DD hh:mm:ss.mmm" (omvänt mot civil_ns).
pub fn format_ns(ns: i64) -> String {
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
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}.{:03}", sod / 3600, sod % 3600 / 60, sod % 60, frac / 1_000_000)
}

#[cfg(test)]
mod tests {
    use super::*;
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
