//! Mätningar av målen i SPEC 7.1 som går att göra i kärnan utan tangentbord och kortläsare.
//! `cargo run --release --example bench -- <arbetsmapp> [raw-fil med inbäddad bild i full storlek] [raw-fil som behöver avkodas]`
//! Skapar ett jobb med 10 000 små JPEG i arbetsmappen (återanvänds om det finns) och skriver p50/p95/max.
use fotourval_core::exiftool::ExifTool;
use fotourval_core::preview::{self, Level};
use fotourval_core::sched::Io;
use fotourval_core::{db, import, query, xmp};
use std::path::{Path, PathBuf};
use std::time::Instant;

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

fn stats(name: &str, mut v: Vec<f64>, goal: &str) {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let q = |p: f64| v[((v.len() as f64 - 1.0) * p).round() as usize];
    println!("{name:<52} n={:<4} p50 {:>8.1} ms  p95 {:>8.1} ms  max {:>8.1} ms   mål: {goal}", v.len(), q(0.5), q(0.95), v[v.len() - 1]);
}

/// 10 000 JPEG 160×120 med kamera-EXIF i en mapp, öppnad utan import (som när man väljer en mapp i appen).
fn job(dir: &Path) -> PathBuf {
    let j = dir.join("jobb-10000");
    if j.join(db::CATALOG_DIR).exists() {
        return j;
    }
    std::fs::create_dir_all(&j).unwrap();
    for k in 0..10_000u32 {
        let rgb: Vec<u8> = (0..160 * 120 * 3).map(|i| ((i as u32 * 7 + k * 13) % 251) as u8).collect();
        std::fs::write(j.join(format!("IMG_{k:05}.JPG")), preview::encode_rgb(&rgb, 160, 120, 80).unwrap()).unwrap();
    }
    let t = Instant::now();
    import::adopt(&j).unwrap();
    println!("skapade jobbet: 10 000 filer registrerade på {:.1} s", t.elapsed().as_secs_f64());
    j
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let work = PathBuf::from(a.get(1).expect("arbetsmapp"));
    let j = job(&work);

    // Appstart med jobb på 10 000 bilder: det appen gör i open_job (öppna mappen, katalog, listor).
    let mut v = vec![];
    for _ in 0..20 {
        let t = Instant::now();
        import::adopt(&j).unwrap();
        let c = db::open(&j).unwrap();
        let p = query::photos(&c).unwrap();
        let i = query::items(&c, &j).unwrap();
        assert_eq!((p.len(), i.len()), (10_000, 10_000));
        v.push(ms(t));
    }
    stats("Öppna jobb med 10 000 bilder (kärnans del, varm)", v, "appstart ≤ 2 s");

    // Massbetyg på 1 000 bilder i katalogen.
    let mut c = db::open(&j).unwrap();
    let ids: Vec<i64> = query::photos(&c).unwrap().iter().take(1000).map(|p| p.id).collect();
    let mut v = vec![];
    for r in 0..20 {
        let t = Instant::now();
        query::set_marks(&mut c, &ids, Some(r % 5 + 1), None, None).unwrap();
        v.push(ms(t));
    }
    stats("Massbetyg på 1 000 bilder (katalogen)", v, "≤ 1 s");

    // XMP-skrivning i bakgrunden: de 1 000 märkta bilderna (sidecar + inbäddat i JPEG). Betyget ska skilja sig från
    // det som redan står i filerna (från en tidigare körning), annars finns inget att skriva.
    let mut et = ExifTool::start().unwrap();
    xmp::sync(&mut c, &j, &mut et).unwrap();
    let now = query::photos(&c).unwrap()[0].rating;
    query::set_marks(&mut c, &ids, Some(now % 5 + 1), None, None).unwrap();
    let t = Instant::now();
    let r = xmp::sync(&mut c, &j, &mut et).unwrap();
    let s = t.elapsed().as_secs_f64();
    let n = r.created + r.written;
    println!("{:<52} {} filer på {:.1} s = {:.0} filer/s{}   mål: ≥ 50 filer/s", "XMP-skrivning (sidecar + inbäddat i JPEG)", n, s, n as f64 / s, if r.errors.is_empty() { String::new() } else { format!(" ({} fel)", r.errors.len()) });

    // Zoom till 100 % (nivån full) för riktiga RAW-filer, utan cache.
    let io = Io::none();
    for (name, arg, goal) in [("100 %, inbäddad bild i full storlek", a.get(2), "≤ 80 ms p95 varm, ≤ 200 ms kall"), ("100 %, RAW-avkodning", a.get(3), "avkodad ≤ 1,5 s (45 MP)")] {
        let Some(f) = arg else { continue };
        let p = Path::new(f);
        let runs = if name.contains("RAW") { 5 } else { 30 };
        let mut v = vec![];
        let mut size = (0, 0);
        for _ in 0..runs {
            let t = Instant::now();
            let jpg = preview::render(p, Level::Full, preview::SCREEN_EDGE, &io).unwrap();
            v.push(ms(t));
            let img = preview::decode_rgb(&jpg).unwrap();
            size = (img.1, img.2);
        }
        stats(&format!("{name} {}×{} ({})", size.0, size.1, p.file_name().unwrap().to_string_lossy()), v, goal);
    }
}
