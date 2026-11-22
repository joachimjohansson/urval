//! Mäter full RAW-avkodning (L2) per kamera och format.
//! `decode_bench <mapp> [filer per grupp=3]`
//! Fas 1: latens för en bild i taget (det användaren väntar på vid zoom).
//! Fas 2: genomströmning med kärnor − 1 trådar (förhandsvisningar i bakgrunden).
#[path = "../libraw.rs"]
mod libraw;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

const RAW_EXT: &[&str] = &["cr2", "cr3", "nef", "arw", "raf", "orf", "rw2", "pef", "srw", "dng", "3fr", "iiq"];

fn pct(mut v: Vec<f64>, p: f64) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[((p / 100.0) * v.len() as f64).floor().min(v.len() as f64 - 1.0) as usize]
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = args.get(1).expect("ange en mapp");
    let per_group: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(3);

    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("kan inte läsa mappen")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| RAW_EXT.contains(&e.to_ascii_lowercase().as_str())))
        .collect();
    files.sort();

    // Gruppera på kamera + filändelse via den snabba inbäddade läsningen.
    let mut groups: BTreeMap<String, Vec<(PathBuf, Vec<u8>)>> = BTreeMap::new();
    for p in &files {
        let buf = std::fs::read(p).unwrap();
        let cam = libraw::embedded(&buf).map(|e| e.camera).unwrap_or_else(|e| format!("FEL: {e}"));
        let key = format!("{cam} .{}", p.extension().unwrap().to_string_lossy().to_lowercase());
        let g = groups.entry(key).or_default();
        if g.len() < per_group {
            g.push((p.clone(), buf));
        }
    }

    println!("Fas 1: en bild i taget (filen redan i minnet, läsning från disk ej medräknad)");
    println!("{:<34} {:>11} {:>6} {:>9} {:>9} {:>9} {:>9} {:>8}", "grupp", "storlek", "MP", "öppna ms", "process", "rgb", "totalt", "MP/s");
    for demosaic in [3, 0] {
        println!("-- demosaic {} ({})", demosaic, if demosaic == 3 { "AHD, standard" } else { "linjär, snabbast" });
        for (key, g) in &groups {
            let mut totals = vec![];
            let mut last = None;
            for (p, buf) in g {
                match libraw::decode(buf, demosaic) {
                    Ok(d) => {
                        totals.push(d.open_unpack_ms + d.process_ms + d.to_rgb_ms);
                        last = Some(d);
                    }
                    Err(e) => println!("{:<34} FEL {}: {e}", key, p.file_name().unwrap().to_string_lossy()),
                }
            }
            if let Some(d) = last {
                let mp = (d.width * d.height) as f64 / 1e6;
                let med = pct(totals.clone(), 50.0);
                println!(
                    "{:<34} {:>11} {:>6.1} {:>9.0} {:>9.0} {:>9.0} {:>9.0} {:>8.1}",
                    key, format!("{}x{}", d.width, d.height), mp, d.open_unpack_ms, d.process_ms, d.to_rgb_ms, med, mp / (med / 1e3)
                );
            }
        }
    }

    println!("\nFas 1b: cropbox, centrerat område i 100 % (AHD)");
    println!("{:<34} {:>11} {:>9} {:>9} {:>9} {:>9} {:>9}", "grupp", "ut", "öppna ms", "process", "rgb", "totalt", "vs full");
    for crop in [(1920u32, 1200u32), (960, 600)] {
        println!("-- område {}x{}", crop.0, crop.1);
        for (key, g) in &groups {
            let full: Vec<f64> = g.iter().filter_map(|(_, b)| libraw::decode(b, 3).ok()).map(|d| d.open_unpack_ms + d.process_ms + d.to_rgb_ms).collect();
            let mut totals = vec![];
            let mut last = None;
            for (p, buf) in g {
                match libraw::decode_crop(buf, 3, Some(crop)) {
                    Ok(d) => {
                        totals.push(d.open_unpack_ms + d.process_ms + d.to_rgb_ms);
                        last = Some(d);
                    }
                    Err(e) => println!("{:<34} FEL {}: {e}", key, p.file_name().unwrap().to_string_lossy()),
                }
            }
            if let (Some(d), false) = (last, full.is_empty()) {
                let med = pct(totals, 50.0);
                println!(
                    "{:<34} {:>11} {:>9.0} {:>9.0} {:>9.0} {:>9.0} {:>8.0}%",
                    key, format!("{}x{}", d.width, d.height), d.open_unpack_ms, d.process_ms, d.to_rgb_ms, med, 100.0 * med / pct(full, 50.0)
                );
            }
        }
    }

    println!("\nFas 1c: packa upp en gång, avkoda två olika 1920x1200-områden ur samma handtag (AHD)");
    println!("{:<34} {:>12} {:>11} {:>11}", "grupp", "uppackn. ms", "område 1", "område 2");
    for (key, g) in &groups {
        let r: Vec<_> = g.iter().filter_map(|(_, b)| libraw::crop_after_unpack(b, (1920, 1200)).map_err(|e| println!("{key} FEL: {e}")).ok()).collect();
        if !r.is_empty() {
            let m = |f: fn(&(f64, f64, f64)) -> f64| pct(r.iter().map(f).collect(), 50.0);
            println!("{:<34} {:>12.0} {:>11.0} {:>11.0}", key, m(|t| t.0), m(|t| t.1), m(|t| t.2));
        }
    }

    let jobs: Vec<&Vec<u8>> = groups.values().flatten().map(|(_, b)| b).collect();
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).saturating_sub(1).max(1);
    let next = AtomicUsize::new(0);
    let t0 = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(buf) = jobs.get(i) else { break };
                let _ = libraw::decode(buf, 3);
            });
        }
    });
    let secs = t0.elapsed().as_secs_f64();
    println!("\nFas 2: {} bilder, AHD, {threads} trådar: {secs:.1} s = {:.2} bilder/s", jobs.len(), jobs.len() as f64 / secs);
}
