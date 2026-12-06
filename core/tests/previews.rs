//! Förhandsvisningar: storlek per nivå, rotation, cache och CLI. Bilderna är riktiga JPEG skapade med libjpeg.
use urval_core::cache::Cache;
use urval_core::preview::{self, Item, Level, Previews};
use urval_core::sched::{Io, P_VISIBLE};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;

struct Tmp(PathBuf);
impl Tmp {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("fu-prev-{name}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

/// Riktig JPEG w×h med en gradient (vänster mörk, höger ljus) och valfri EXIF-orientering.
fn photo(w: u32, h: u32, orientation: Option<u16>, seed: u8) -> Vec<u8> {
    let mut rgb = vec![0u8; (w * h * 3) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 3) as usize;
            rgb[i] = (x * 255 / w) as u8;
            rgb[i + 1] = (y * 255 / h) as u8;
            rgb[i + 2] = seed;
        }
    }
    let j = preview::encode_rgb(&rgb, w, h, 90).unwrap();
    let Some(o) = orientation else { return j };
    let mut t = b"II*\0".to_vec();
    t.extend(8u32.to_le_bytes());
    t.extend(1u16.to_le_bytes());
    t.extend(0x0112u16.to_le_bytes());
    t.extend(3u16.to_le_bytes());
    t.extend(1u32.to_le_bytes());
    t.extend(o.to_le_bytes());
    t.extend(0u16.to_le_bytes());
    t.extend(0u32.to_le_bytes());
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
    out.extend(((2 + 6 + t.len()) as u16).to_be_bytes());
    out.extend(b"Exif\0\0");
    out.extend(t);
    out.extend(&j[2..]);
    out
}

/// (bredd, höjd) ur första SOF-markören.
fn size(j: &[u8]) -> (u32, u32) {
    let mut i = 2;
    while i + 9 < j.len() {
        let (m, len) = (j[i + 1], u16::from_be_bytes([j[i + 2], j[i + 3]]) as usize);
        if (0xC0..=0xCF).contains(&m) && ![0xC4, 0xC8, 0xCC].contains(&m) {
            return (u16::from_be_bytes([j[i + 7], j[i + 8]]) as u32, u16::from_be_bytes([j[i + 5], j[i + 6]]) as u32);
        }
        i += 2 + len;
    }
    panic!("ingen SOF");
}

#[test]
fn levels_have_the_right_size_and_portrait_is_rotated() {
    let t = Tmp::new("levels");
    let (land, port) = (t.0.join("liggande.jpg"), t.0.join("staende.jpg"));
    fs::write(&land, photo(4000, 3000, None, 1)).unwrap();
    fs::write(&port, photo(4000, 3000, Some(6), 2)).unwrap();
    let io = Io::none();
    let r = |p: &Path, l| size(&preview::render(p, l, preview::SCREEN_EDGE, &io).unwrap());
    assert_eq!(r(&land, Level::Thumb), (320, 240));
    assert_eq!(r(&land, Level::Screen), (2560, 1920));
    assert_eq!(r(&land, Level::Full), (4000, 3000));
    assert_eq!(r(&port, Level::Thumb), (240, 320));
    assert_eq!(r(&port, Level::Screen), (1920, 2560));
    assert_eq!(r(&port, Level::Full), (3000, 4000));
}

#[test]
fn rotation_puts_the_dark_left_edge_on_top_for_orientation_6() {
    // Orientering 6 = kameran hölls 90° medurs; bildens vänsterkant (mörk) ska bli överkant efter rotation.
    let t = Tmp::new("rot");
    let p = t.0.join("r.jpg");
    fs::write(&p, photo(400, 300, Some(6), 0)).unwrap();
    let j = preview::render(&p, Level::Full, 0, &Io::none()).unwrap();
    let (px, w, h) = preview::decode_rgb(&j).unwrap();
    assert_eq!((w, h), (300, 400));
    let at = |x: u32, y: u32, c: usize| px[((y * w + x) * 3) as usize + c];
    // Rött = källans x: mörk vänsterkant → överkant, ljus högerkant → nederkant.
    assert!(at(w / 2, 1, 0) < 30 && at(w / 2, h - 2, 0) > 225, "rött uppe {} nere {}", at(w / 2, 1, 0), at(w / 2, h - 2, 0));
    // Grönt = källans y: källans överkant (mörk) → högerkant vid medurs rotation.
    assert!(at(w - 2, h / 2, 1) < 30 && at(1, h / 2, 1) > 225, "grönt höger {} vänster {}", at(w - 2, h / 2, 1), at(1, h / 2, 1));
}

#[test]
fn second_request_comes_from_cache() {
    let t = Tmp::new("cache");
    let p = t.0.join("a.jpg");
    fs::write(&p, photo(3000, 2000, None, 3)).unwrap();
    let prev = Previews::new(Cache::new(t.0.join("cache"), 1 << 30).unwrap(), 2, preview::SCREEN_EDGE);
    let it = Item { id: 1, path: p.clone(), content: "abc".into(), device: "test".into() };
    assert!(prev.cached(&it, Level::Screen).is_none());
    let (tx, rx) = mpsc::channel();
    prev.request(&it, Level::Screen, P_VISIBLE, Box::new(move |r| tx.send(r).unwrap()));
    let first = rx.recv().unwrap().unwrap();
    assert_eq!(size(&fs::read(&first).unwrap()), (2560, 1707));
    fs::remove_file(&p).unwrap(); // källan borta: nästa svar måste komma från cachen
    let (tx, rx) = mpsc::channel();
    prev.request(&it, Level::Screen, P_VISIBLE, Box::new(move |r| tx.send(r).unwrap()));
    assert_eq!(rx.recv().unwrap().unwrap(), first);
}

#[test]
fn background_warms_only_screen_and_stops_before_the_next_image() {
    let t = Tmp::new("warm-screens");
    let prev = Previews::new(Cache::new(t.0.join("cache"), 1 << 30).unwrap(), 1, preview::SCREEN_EDGE);
    let items: Vec<_> = (0..3).map(|id| {
        let path = t.0.join(format!("{id}.jpg"));
        fs::write(&path, photo(640, 480, None, id as u8)).unwrap();
        Item { id, path, content: format!("warm-{id}"), device: "test".into() }
    }).collect();
    let mut checked = 0;
    prev.warm_screens(&items, || {
        checked += 1;
        checked <= 2
    });
    for (index, item) in items.iter().enumerate() {
        assert_eq!(prev.cached(item, Level::Screen).is_some(), index < 2);
        assert!(prev.cached(item, Level::Full).is_none());
    }
}

#[test]
fn every_request_is_answered_once_even_when_shared_or_cancelled() {
    let t = Tmp::new("waiters");
    let prev = Previews::new(Cache::new(t.0.join("cache"), 1 << 30).unwrap(), 1, preview::SCREEN_EDGE);
    // Håll den enda arbetaren upptagen så att begärandena hinner köas.
    let (release, gate) = mpsc::channel::<()>();
    prev.sched.submit("block", 0, None, move |_| {
        gate.recv().ok();
    });
    let items: Vec<Item> = (0..3)
        .map(|k| {
            let p = t.0.join(format!("{k}.jpg"));
            fs::write(&p, photo(1200, 800, None, k as u8)).unwrap();
            Item { id: k, path: p, content: format!("c{k}"), device: "d".into() }
        })
        .collect();
    let (tx, rx) = mpsc::channel::<(i64, bool)>();
    for (it, prio) in [(&items[0], 4), (&items[0], 0), (&items[1], 1), (&items[2], 1)] {
        let (tx, id) = (tx.clone(), it.id);
        prev.request(it, Level::Screen, prio, Box::new(move |r| tx.send((id, r.is_ok())).unwrap()));
    }
    // Användaren bläddrar vidare: grannen 2 behövs inte längre.
    prev.sched.cancel_where(|k, _| k.starts_with("preview:2:"));
    release.send(()).unwrap();
    prev.sched.wait_idle();
    drop(tx);
    let mut got: Vec<(i64, bool)> = rx.iter().collect();
    got.sort();
    assert_eq!(got, [(0, true), (0, true), (1, true), (2, false)]);
}

#[test]
fn unsupported_format_gives_an_error_not_a_crash() {
    let t = Tmp::new("unsup");
    let p = t.0.join("bild.psd");
    fs::write(&p, b"okant format").unwrap();
    assert!(preview::render(&p, Level::Thumb, 0, &Io::none()).unwrap_err().contains("ingen förhandsvisning"));
    // En trasig fil i ett format som stöds ger ett fel, inte en krasch.
    let p = t.0.join("trasig.heic");
    fs::write(&p, b"inte en riktig heic").unwrap();
    assert!(preview::render(&p, Level::Thumb, 0, &Io::none()).is_err());
}

#[test]
fn cli_creates_thumbs_and_screens_once_then_serves_from_cache() {
    let t = Tmp::new("cli");
    let (card, job, cache) = (t.0.join("kort").join("DCIM"), t.0.join("jobb"), t.0.join("cache"));
    fs::create_dir_all(&card).unwrap();
    for k in 0..6u8 {
        fs::write(card.join(format!("IMG_{k:04}.JPG")), photo(3000, 2000, if k % 2 == 0 { None } else { Some(6) }, k)).unwrap();
    }
    let fu = |args: &[&str]| Command::new(env!("CARGO_BIN_EXE_fu")).args(args).env("FU_CACHE_DIR", &cache).output().unwrap();
    let o = fu(&["import", job.to_str().unwrap(), card.parent().unwrap().to_str().unwrap()]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
    let o = fu(&["previews", job.to_str().unwrap()]);
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(o.status.success() && out.contains("12 skapade, 0 redan i cachen, 0 fel"), "{out}");
    let o = fu(&["previews", job.to_str().unwrap()]);
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(o.status.success() && out.contains("0 skapade, 12 redan i cachen"), "{out}");
    let o = fu(&["preview", job.to_str().unwrap(), "IMG_0001.JPG", "thumb"]);
    let path = String::from_utf8_lossy(&o.stdout).trim().to_string();
    assert_eq!(size(&fs::read(path).unwrap()), (213, 320), "stående bild ska vara roterad");
}

/// HEIC/TIFF/PNG/WebP avkodas med FFmpeg. Filerna skapas med ffmpeg (hoppas över utan ffmpeg);
/// TIFF-filen får orientering 6 med exiftool, om den finns, och ska då komma ut stående.
#[test]
fn other_still_formats_get_previews_and_tiff_orientation_is_applied() {
    if Command::new("ffmpeg").arg("-version").output().is_err() {
        eprintln!("ffmpeg saknas, testet hoppas över");
        return;
    }
    let t = Tmp::new("formats");
    let ff = |args: &[&str]| assert!(Command::new("ffmpeg").args(["-v", "error", "-y"]).args(args).status().unwrap().success(), "{args:?}");
    let png = t.0.join("a.png");
    ff(&["-f", "lavfi", "-i", "testsrc2=s=1200x800", "-frames:v", "1", png.to_str().unwrap()]);
    for (name, extra) in [("a16.tif", vec!["-pix_fmt", "rgb48le"]), ("a.webp", vec![]), ("rot.tif", vec![])] {
        let mut a = vec!["-i", png.to_str().unwrap()];
        a.extend(extra);
        let out = t.0.join(name);
        a.push(out.to_str().unwrap());
        ff(&a);
    }
    let rotated = Command::new("exiftool").args(["-q", "-overwrite_original", "-Orientation#=6"]).arg(t.0.join("rot.tif")).status().is_ok_and(|s| s.success());
    let io = Io::none();
    for name in ["a.png", "a16.tif", "a.webp", "rot.tif"] {
        let p = t.0.join(name);
        let want = if name == "rot.tif" && rotated { (800, 1200) } else { (1200, 800) };
        assert_eq!(size(&preview::render(&p, Level::Full, 2560, &io).unwrap()), want, "{name} full");
        let (w, h) = size(&preview::render(&p, Level::Thumb, 2560, &io).unwrap());
        assert_eq!(w.max(h), 320, "{name} miniatyr");
    }
}

/// RAW i storbild: full upplösning görs i förväg, så att 100 % redan ligger i cachen när man zoomar.
/// Kräver en riktig RAW-fil i `FU_TEST_RAW`; hoppas annars över.
#[test]
fn focus_on_raw_prepares_full_resolution_in_the_background() {
    let Some(raw) = std::env::var_os("FU_TEST_RAW").map(PathBuf::from) else {
        eprintln!("FU_TEST_RAW saknas, testet hoppas över");
        return;
    };
    let t = Tmp::new("prefull");
    let prev = Previews::new(Cache::new(t.0.join("cache"), 1 << 30).unwrap(), 2, preview::SCREEN_EDGE);
    let item = Item { id: 1, path: raw, content: "raw-prov".into(), device: "d".into() };
    let (tx, rx) = mpsc::channel();
    prev.focus(&item, &[], Box::new(move |r| tx.send(r.is_ok()).unwrap()));
    assert!(rx.recv().unwrap(), "skärmbilden ska komma");
    let t0 = std::time::Instant::now();
    while prev.cached(&item, Level::Full).is_none() {
        assert!(t0.elapsed().as_secs() < 30, "full upplösning skapades inte i förväg");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}
