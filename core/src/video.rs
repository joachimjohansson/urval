//! Video via ffprobe/ffmpeg som separata processer (SPEC 3: LGPL-build vid distribution, separat process).
//! - `probe`: tid, längd, upplösning, kodek, container och kamera vid import.
//! - `frame_jpeg`: en bildruta som JPEG, för miniatyr och skärmbild.
//! - `make_proxy`: H.264/AAC i MP4 för klipp som systemets uppspelning inte klarar (t.ex. AVCHD, ProRes, MPEG-2).
use crate::meta;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const VIDEO_EXT: &[&str] = &["mp4", "mov", "m4v", "mts", "m2ts", "avi", "mxf", "mkv", "webm", "3gp"];

pub fn is_video(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| VIDEO_EXT.contains(&e.to_ascii_lowercase().as_str()))
}

/// `FU_FFMPEG` (sökväg till ffmpeg; ffprobe antas ligga bredvid), annars PATH.
fn tool(name: &str) -> Option<PathBuf> {
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    if let Ok(p) = std::env::var("FU_FFMPEG") {
        let p = PathBuf::from(p).with_file_name(&exe);
        if p.is_file() {
            return Some(p);
        }
    }
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).map(|d| d.join(&exe)).find(|p| p.is_file())
}

pub fn available() -> bool {
    tool("ffmpeg").is_some() && tool("ffprobe").is_some()
}

fn command(name: &str) -> Result<Command, String> {
    let mut c = Command::new(tool(name).ok_or_else(|| format!("{name} hittades inte (installera FFmpeg eller sätt FU_FFMPEG)"))?);
    c.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    Ok(c)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    pub duration_ms: i64,
    pub width: u32,
    pub height: u32,
    pub codec: String,
    pub container: String,
    /// Kamerans väggklocka i ns (som `meta::Meta::capture_ns`), om klippet har en tid.
    pub capture_ns: Option<i64>,
    pub make: String,
    pub model: String,
    /// Grader medurs som bilden ska vridas vid visning (0, 90, 180, 270).
    pub rotation: i32,
}

/// "2026-06-14T12:00:05.000000Z" → ns. Tider med Z (UTC) räknas om till datorns lokala tid, eftersom
/// bilderna sorteras på kamerans lokala väggklocka; tider med offset (+02:00) räknas om med den.
/// shortcut: om en kamera skriver lokal tid men märker den UTC hamnar klippet fel med tidszonen;
/// det rättas med klockkorrigeringen för kamerahuset.
fn parse_time(s: &str, local_offset_s: i64) -> Option<i64> {
    let s = s.trim();
    let (date, rest) = s.split_once(['T', ' '])?;
    let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, mo, da) = (d.next()??, d.next()??, d.next()??);
    let (time, tz) = match rest.find(['Z', '+', '-']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let mut t = time.split(':');
    let (h, mi) = (t.next()?.parse::<i64>().ok()?, t.next()?.parse::<i64>().ok()?);
    let sec_s = t.next().unwrap_or("0");
    let (sec, frac) = sec_s.split_once('.').unwrap_or((sec_s, ""));
    let frac_ns = format!("{:0<9}", frac.chars().take(9).collect::<String>()).parse::<i64>().unwrap_or(0);
    let wall = meta::civil_ns(y, mo, da, h, mi, sec.parse().ok()?) + frac_ns;
    let to_local = match tz {
        "" => 0,
        "Z" => local_offset_s,
        z => {
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let hm: Vec<i64> = z[1..].split(':').filter_map(|x| x.parse().ok()).collect();
            let off = match hm.as_slice() {
                [h, m] => h * 3600 + m * 60,
                [hm] if *hm > 99 => hm / 100 * 3600 + hm % 100 * 60,
                [h] => h * 3600,
                _ => 0,
            } * sign;
            local_offset_s - off
        }
    };
    Some(wall + to_local * 1_000_000_000)
}

/// Datorns nuvarande avstånd till UTC i sekunder.
// shortcut: använder dagens offset, inte offseten på inspelningsdagen (sommartid kan ge en timmes fel för gamla klipp).
pub fn local_offset_s() -> i64 {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct Tzi {
            bias: i32,
            _rest: [u8; 168],
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetTimeZoneInformation(tz: *mut Tzi) -> u32;
        }
        let mut tz = Tzi { bias: 0, _rest: [0; 168] };
        let r = unsafe { GetTimeZoneInformation(&mut tz) };
        // TIME_ZONE_INFORMATION: Bias, StandardName[32], StandardDate, StandardBias (byte 84), DaylightName[32],
        // DaylightDate, DaylightBias (byte 168). UTC = lokal + Bias + StandardBias/DaylightBias, i minuter.
        let at = |off: usize| i32::from_le_bytes(tz._rest[off - 4..off].try_into().unwrap()) as i64;
        let extra = if r == 2 { at(168) } else { at(84) };
        -(tz.bias as i64 + extra) * 60
    }
    #[cfg(not(windows))]
    {
        0
    }
}

pub fn probe(path: &Path) -> Result<Info, String> {
    let out = command("ffprobe")?
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(path)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!("{}: {}", path.display(), String::from_utf8_lossy(&out.stderr).trim()));
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let fmt = &v["format"];
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    let vs = streams.iter().find(|s| s["codec_type"] == "video").ok_or_else(|| format!("{}: inget videospår", path.display()))?;
    let tag = |obj: &Value, k: &str| obj["tags"].as_object().and_then(|t| t.iter().find(|(key, _)| key.eq_ignore_ascii_case(k)).and_then(|(_, v)| v.as_str()).map(str::to_string));
    let off = local_offset_s();
    // Apples tid har offset och är därför säkrast; annars containerns eller videospårets creation_time.
    let capture_ns = tag(fmt, "com.apple.quicktime.creationdate").and_then(|t| parse_time(&t, off)).or_else(|| tag(fmt, "creation_time").or_else(|| tag(vs, "creation_time")).and_then(|t| parse_time(&t, off)));
    let rotation = tag(vs, "rotate")
        .and_then(|r| r.parse::<i32>().ok())
        .or_else(|| vs["side_data_list"].as_array().and_then(|l| l.iter().find_map(|d| d["rotation"].as_f64())).map(|r| -r as i32))
        .unwrap_or(0)
        .rem_euclid(360);
    Ok(Info {
        duration_ms: fmt["duration"].as_str().and_then(|d| d.parse::<f64>().ok()).map_or(0, |d| (d * 1000.0) as i64),
        width: vs["width"].as_u64().unwrap_or(0) as u32,
        height: vs["height"].as_u64().unwrap_or(0) as u32,
        codec: vs["codec_name"].as_str().unwrap_or("").to_string(),
        container: fmt["format_name"].as_str().unwrap_or("").to_string(),
        capture_ns,
        make: tag(fmt, "com.apple.quicktime.make").or_else(|| tag(fmt, "make")).unwrap_or_default(),
        model: tag(fmt, "com.apple.quicktime.model").or_else(|| tag(fmt, "model")).unwrap_or_default(),
        rotation,
    })
}

/// En bildruta som JPEG i klippets visningsorientering (ffmpeg vrider automatiskt enligt rotationen).
/// Tas en bit in i klippet, så att svarta inledningsbilder undviks.
pub fn frame_jpeg(path: &Path, duration_ms: i64) -> Result<Vec<u8>, String> {
    let at = if duration_ms > 2000 { (duration_ms as f64 / 1000.0 * 0.1).min(5.0) } else { 0.0 };
    let out = command("ffmpeg")?
        .args(["-v", "error", "-ss", &format!("{at:.2}"), "-i"])
        .arg(path)
        .args(["-frames:v", "1", "-q:v", "2", "-f", "mjpeg", "-pix_fmt", "yuvj420p", "pipe:1"])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() || out.stdout.is_empty() {
        return Err(format!("{}: ingen bildruta ({})", path.display(), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(out.stdout)
}

/// Tar bort `bytes_to_jpeg`s tillfälliga filer som blivit kvar för att programmet stängdes mitt i en avkodning.
/// Åldersgränsen skyddar filer som ett annat Urval just nu avkodar.
pub fn remove_stale_jxl(dir: &Path, min_age: std::time::Duration) {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name();
        let ours = name.to_str().and_then(|n| n.strip_prefix("urval-")?.rsplit_once('.').filter(|(_, e)| ["jxl", "tif"].contains(e))?.0.split_once('-')).is_some_and(|(pid, n)| digits(pid) && digits(n));
        let old = || e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a >= min_age);
        if ours && old() {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// En JPEG XL-bild som JPEG, via FFmpeg (Adobes förlustiga DNG har sina förhandsvisningar i JPEG XL).
pub(crate) fn jxl_to_jpeg(jxl: &[u8]) -> Result<Vec<u8>, String> {
    bytes_to_jpeg(jxl, "jxl").map_err(|e| format!("JPEG XL kunde inte avkodas ({e})"))
}

/// TIFF utan RowsPerStrip (278) är giltig, med hela bilden i en remsa, men FFmpeg avvisar den. Ger en kopia i minnet
/// där uppgiften är tillagd; originalet läses bara. None = filen har inte det felet.
fn with_rows_per_strip(file: &[u8]) -> Option<Vec<u8>> {
    let le = match file.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let u16_at = |o: usize| file.get(o..o + 2).map(|b| if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) });
    let u32_at = |o: usize| file.get(o..o + 4).map(|b| if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) });
    let ifd = u32_at(4)? as usize;
    let count = u16_at(ifd)? as usize;
    let entry = |i: usize| ifd + 2 + 12 * i;
    let mut entries = (0..count).map(|i| Some((u16_at(entry(i))?, file.get(entry(i)..entry(i + 1))?.to_vec()))).collect::<Option<Vec<_>>>()?;
    let find = |tag: u16| (0..count).map(entry).find(|&o| u16_at(o) == Some(tag));
    let strips = find(273)?;
    if find(278).is_some() || u32_at(strips + 4)? != 1 {
        return None;
    }
    let length = find(257)?;
    let height = if u16_at(length + 2)? == 3 { u16_at(length + 8)? as u32 } else { u32_at(length + 8)? };
    let next = file.get(entry(count)..entry(count) + 4)?;
    let b16 = |v: u16| if le { v.to_le_bytes() } else { v.to_be_bytes() };
    let b32 = |v: u32| if le { v.to_le_bytes() } else { v.to_be_bytes() };
    entries.push((278, [&b16(278)[..], &b16(4), &b32(1), &b32(height)].concat()));
    entries.sort_by_key(|e| e.0);
    let mut out = file.to_vec();
    out.resize(out.len() + out.len() % 2, 0); // en IFD börjar på jämn adress
    let at = u32::try_from(out.len()).ok()?;
    out[4..8].copy_from_slice(&b32(at));
    out.extend_from_slice(&b16(entries.len() as u16));
    entries.iter().for_each(|e| out.extend_from_slice(&e.1));
    out.extend_from_slice(next);
    Some(out)
}

/// En TIFF som JPEG. Klarar FFmpeg den inte prövas en rättad kopia; annars gäller det första felet.
pub(crate) fn tiff_to_jpeg(path: &Path) -> Result<Vec<u8>, String> {
    frame_jpeg(path, 0).or_else(|first| match std::fs::read(path).ok().and_then(|b| with_rows_per_strip(&b)) {
        Some(fixed) => bytes_to_jpeg(&fixed, "tif").map_err(|_| first),
        None => Err(first),
    })
}

fn bytes_to_jpeg(bytes: &[u8], ext: &str) -> Result<Vec<u8>, String> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let tmp = std::env::temp_dir().join(format!("urval-{}-{}.{ext}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    let out = command("ffmpeg").and_then(|mut c| {
        c.args(["-v", "error", "-i"]).arg(&tmp).args(["-frames:v", "1", "-q:v", "2", "-f", "mjpeg", "-pix_fmt", "yuvj420p", "pipe:1"]).output().map_err(|e| e.to_string())
    });
    let _ = std::fs::remove_file(&tmp);
    let out = out?;
    if !out.status.success() || out.stdout.is_empty() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(out.stdout)
}
/// Proxyn för ett klipp, adresserad efter innehållet (katalogens kontrollsumma) i förhandsvisningscachen.
/// Skapas om den saknas; annars används den befintliga.
pub fn ensure_proxy(path: &Path, content: &str) -> Result<PathBuf, String> {
    let dir = crate::cache::default_dir().join("proxies");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let out = dir.join(format!("{content}.mp4"));
    if !out.is_file() {
        make_proxy(path, &out)?;
    }
    Ok(out)
}

/// H.264/AAC-proxy (långsida högst 1920, "faststart" så att uppspelning kan börja direkt).
/// libx264 om ffmpeg har den, annars Windows egen kodare (h264_mf) som fungerar även i en LGPL-build.
pub fn make_proxy(path: &Path, out: &Path) -> Result<(), String> {
    let encoders = command("ffmpeg")?.args(["-hide_banner", "-encoders"]).output().map_err(|e| e.to_string())?;
    let list = String::from_utf8_lossy(&encoders.stdout);
    let codec: &[&str] = if list.contains(" libx264 ") { &["-c:v", "libx264", "-preset", "veryfast", "-crf", "23"] } else { &["-c:v", "h264_mf", "-b:v", "8M"] };
    let part = crate::copy::part_path(out);
    std::fs::remove_file(&part).ok();
    let st = command("ffmpeg")?
        .args(["-v", "error", "-y", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-map", "0:a:0?"])
        .args(codec)
        .args(["-vf", "scale='min(1920,iw)':-2", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "160k", "-movflags", "+faststart", "-f", "mp4"])
        .arg(&part)
        .output()
        .map_err(|e| e.to_string())?;
    if !st.status.success() {
        std::fs::remove_file(&part).ok();
        return Err(format!("{}: proxy misslyckades ({})", path.display(), String::from_utf8_lossy(&st.stderr).trim()));
    }
    std::fs::rename(&part, out).map_err(|e| e.to_string()) // cachefil med innehållsnyckel: att skriva över är ofarligt
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_tiff_without_rows_per_strip_gets_it_and_others_are_left_alone() {
        // 2×2 RGB8, en remsa, ingen tagg 278.
        let tags: [(u16, u16, u32, u32); 7] = [(256, 3, 1, 2), (257, 3, 1, 2), (258, 3, 1, 8), (262, 3, 1, 2), (273, 4, 1, 98), (277, 3, 1, 3), (279, 4, 1, 12)];
        let mut file = b"II*\0\x08\0\0\0".to_vec();
        file.extend((tags.len() as u16).to_le_bytes());
        for (tag, kind, count, value) in tags {
            file.extend([tag.to_le_bytes(), kind.to_le_bytes()].concat());
            file.extend([count.to_le_bytes(), value.to_le_bytes()].concat());
        }
        file.extend([0; 4]);
        assert_eq!(file.len(), 98);
        file.extend([200; 12]);
        let fixed = super::with_rows_per_strip(&file).expect("ska rättas");
        let ifd = u32::from_le_bytes(fixed[4..8].try_into().unwrap()) as usize;
        let found: Vec<u16> = (0..8).map(|i| u16::from_le_bytes(fixed[ifd + 2 + 12 * i..][..2].try_into().unwrap())).collect();
        assert_eq!(found, [256, 257, 258, 262, 273, 277, 278, 279]);
        assert_eq!(&fixed[98..110], &[200; 12], "bilddatan ligger kvar");
        assert!(super::with_rows_per_strip(&fixed).is_none(), "har redan uppgiften");
        assert!(super::with_rows_per_strip(b"II*\0\xff\xff\xff\xff").is_none());
        assert!(super::with_rows_per_strip(b"inte en bild").is_none());
    }

    use super::*;
    #[test]
    fn only_old_leftover_jxl_files_are_removed() {
        let dir = std::env::temp_dir().join(format!("urval-test-jxl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let names = ["urval-12-3.jxl", "urval-semester.jxl", "urval-12-3.jpg", "bild.jxl"];
        for n in names {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        let left = || names.iter().filter(|n| dir.join(n).exists()).count();
        remove_stale_jxl(&dir, std::time::Duration::from_secs(3600));
        assert_eq!(left(), 4, "en fil som just skrivits kan vara på väg att avkodas");
        remove_stale_jxl(&dir, std::time::Duration::ZERO);
        assert!(!dir.join("urval-12-3.jxl").exists());
        assert_eq!(left(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn times_are_converted_to_local_wall_clock() {
        let base = meta::civil_ns(2026, 6, 14, 12, 0, 5);
        assert_eq!(parse_time("2026-06-14T12:00:05.000000Z", 7200), Some(base + 7200 * 1_000_000_000));
        assert_eq!(parse_time("2026-06-14T12:00:05+0200", 7200), Some(base));
        assert_eq!(parse_time("2026-06-14T12:00:05+02:00", 3600), Some(base - 3600 * 1_000_000_000));
        assert_eq!(parse_time("2026-06-14 12:00:05", 7200), Some(base));
        assert_eq!(parse_time("2026-06-14T12:00:05.25Z", 0), Some(base + 250_000_000));
        assert_eq!(parse_time("trams", 0), None);
    }
}
