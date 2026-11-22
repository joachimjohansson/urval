//! Video: import med tid och längd, miniatyr (även stående klipp), proxy för kodekar som inte spelas upp,
//! och export (hoppas över som JPEG, kopieras orörd som original). Klippen skapas med ffmpeg; hoppas över utan ffmpeg.
use fotourval_core::copy::{hash_file, Buf};
use fotourval_core::{meta, video};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

fn ffmpeg(args: &[&str]) {
    let o = Command::new("ffmpeg").args(["-v", "error", "-y"]).args(args).output().expect("ffmpeg");
    assert!(o.status.success(), "ffmpeg {args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

fn fu(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fu")).args(args).output().unwrap()
}

fn out(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn j(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// Kort med tre klipp: H.264 MP4 med UTC-tid, stående H.264 (rotation 90) och MPEG-2 i MTS.
fn setup(name: &str) -> Option<(Tmp, PathBuf, PathBuf)> {
    if !video::available() {
        eprintln!("ffmpeg/ffprobe saknas, testet hoppas över");
        return None;
    }
    let t = Tmp(std::env::temp_dir().join(format!("fu-vid-{name}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())));
    let card = t.0.join("kort");
    fs::create_dir_all(&card).unwrap();
    let src = "testsrc=duration=3:size=640x360:rate=25";
    ffmpeg(&["-f", "lavfi", "-i", src, "-c:v", "libx264", "-pix_fmt", "yuv420p", "-metadata", "creation_time=2026-06-14T10:00:03.000000Z", j(&card.join("C0001.MP4"))]);
    let tmp = t.0.join("liggande.mp4");
    ffmpeg(&["-f", "lavfi", "-i", src, "-c:v", "libx264", "-pix_fmt", "yuv420p", j(&tmp)]);
    ffmpeg(&["-display_rotation:v:0", "-90", "-i", j(&tmp), "-c", "copy", j(&card.join("C0002.MP4"))]);
    ffmpeg(&["-f", "lavfi", "-i", src, "-c:v", "mpeg2video", "-f", "mpegts", j(&card.join("C0003.MTS"))]);
    let job = t.0.join("jobb");
    let o = fu(&["import", j(&job), j(&card)]);
    assert!(o.status.success(), "{}", out(&o));
    Some((t, card, job))
}

/// (bredd, höjd) ur en JPEG.
fn jpeg_size(p: &Path) -> (u32, u32) {
    let b = fs::read(p).unwrap();
    let mut i = 2;
    while i + 9 < b.len() {
        let (m, len) = (b[i + 1], u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize);
        if (0xC0..=0xCF).contains(&m) && ![0xC4, 0xC8, 0xCC].contains(&m) {
            return (u16::from_be_bytes([b[i + 7], b[i + 8]]) as u32, u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32);
        }
        i += 2 + len;
    }
    panic!("ingen SOF i {}", p.display());
}

#[test]
fn import_reads_time_and_length_and_thumbnails_follow_rotation() {
    let Some((t, _card, job)) = setup("import") else { return };
    let o = fu(&["list", j(&job)]);
    let list = String::from_utf8_lossy(&o.stdout).to_string();
    // UTC 10:00:03 visas som datorns lokala väggklocka, som bilderna.
    let local = meta::format_ns(meta::civil_ns(2026, 6, 14, 10, 0, 3) + video::local_offset_s() * 1_000_000_000);
    let line = list.lines().find(|l| l.contains("C0001.MP4")).unwrap();
    assert!(line.starts_with(&local) && !line.contains(" ~"), "väntade {local}: {line}");
    let c = fotourval_core::db::open(&job).unwrap();
    let (ms, codec): (i64, String) = c.query_row("SELECT duration_ms, codec FROM file WHERE dest_rel = 'C0003.MTS'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert!((2900..=3100).contains(&ms) && codec == "mpeg2video", "{ms} {codec}");
    let cache = t.0.join("cache");
    let thumb = |name: &str| {
        let o = Command::new(env!("CARGO_BIN_EXE_fu")).args(["preview", j(&job), name, "thumb"]).env("FU_CACHE_DIR", &cache).output().unwrap();
        assert!(o.status.success(), "{}", out(&o));
        jpeg_size(Path::new(String::from_utf8_lossy(&o.stdout).trim()))
    };
    assert_eq!(thumb("C0001.MP4"), (320, 180));
    assert_eq!(thumb("C0002.MP4"), (180, 320), "stående klipp ska ge stående miniatyr");
    assert_eq!(thumb("C0003.MTS"), (320, 180));
}

#[test]
fn proxy_is_h264_mp4_and_reused() {
    let Some((t, _card, job)) = setup("proxy") else { return };
    let run = || Command::new(env!("CARGO_BIN_EXE_fu")).args(["video", j(&job), "C0003.MTS", "--proxy"]).env("FU_CACHE_DIR", t.0.join("cache")).output().unwrap();
    let o = run();
    assert!(o.status.success(), "{}", out(&o));
    let text = out(&o);
    let proxy = PathBuf::from(text.lines().find_map(|l| l.strip_prefix("proxy: ")).unwrap().rsplit_once(" (").unwrap().0);
    let i = video::probe(&proxy).unwrap();
    assert_eq!((i.codec.as_str(), i.width, i.height), ("h264", 640, 360));
    assert!(i.container.contains("mp4"), "{}", i.container);
    let modified = fs::metadata(&proxy).unwrap().modified().unwrap();
    assert!(run().status.success());
    assert_eq!(fs::metadata(&proxy).unwrap().modified().unwrap(), modified, "proxyn ska återanvändas");
}

#[test]
fn export_skips_video_as_jpeg_and_copies_it_untouched_as_original() {
    let Some((t, card, job)) = setup("export") else { return };
    let o = fu(&["export", j(&job), j(&t.0.join("jpeg")), "--run"]);
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
    assert!(out(&o).contains("bara videoklipp"), "{}", out(&o));
    let dest = t.0.join("original");
    let o = fu(&["export", j(&job), j(&dest), "--original", "--run"]);
    assert!(o.status.success(), "{}", out(&o));
    let mut b = Buf::new();
    for n in ["C0001.MP4", "C0002.MP4", "C0003.MTS"] {
        assert_eq!(hash_file(&dest.join(n), &mut b, false).unwrap(), hash_file(&card.join(n), &mut b, false).unwrap(), "{n}");
    }
}
