//! Acceptanskriterier 8–10 (SPEC 8): XMP läses av andra verktyg, externa ändringar slås ihop,
//! samma fält ändrat på båda sidor blir konflikt utan överskrivning, och originalen ändras aldrig.
//! "Andra program" simuleras med ExifTool direkt. Hoppas över om ExifTool saknas.
use fotourval_core::copy::{hash_file, Buf};
use fotourval_core::exiftool::{self, ExifTool};
use fotourval_core::preview;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

/// Ett jobb med `n` riktiga JPEG-filer (IMG_0000.JPG …). Returnerar (tmp, jobbmapp).
fn job(name: &str, n: u8) -> Option<(Tmp, PathBuf)> {
    if exiftool::find().is_none() {
        eprintln!("ExifTool saknas, testet hoppas över");
        return None;
    }
    let t = Tmp(std::env::temp_dir().join(format!("fu-xmp-{name}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())));
    let card = t.0.join("kort");
    fs::create_dir_all(&card).unwrap();
    for k in 0..n {
        let rgb: Vec<u8> = (0..64 * 48 * 3).map(|i| (i as u8).wrapping_mul(k + 1)).collect();
        fs::write(card.join(format!("IMG_{k:04}.JPG")), preview::encode_rgb(&rgb, 64, 48, 90).unwrap()).unwrap();
    }
    let j = t.0.join("jobb");
    assert!(fu(&["import", j.to_str().unwrap(), card.to_str().unwrap()]).0);
    Some((t, j))
}

fn fu(args: &[&str]) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_fu")).args(args).output().unwrap();
    (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

fn j(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// Läser taggar ur en sidecar som ett annat program skulle.
fn read(p: &Path) -> Value {
    let mut et = ExifTool::start().unwrap();
    let o = et
        .run(&["-j", "-n", "-sep", ", ", "-XMP-xmp:Rating", "-XMP-xmp:Label", "-XMP-dc:Description", "-XMP-dc:Subject", "-XMP-dc:Creator", "-XMP-photoshop:Credit", p.to_str().unwrap()].map(String::from))
        .unwrap();
    serde_json::from_str::<Value>(&o.stdout).unwrap()[0].clone()
}

/// Ett annat program ändrar sidecarfilen.
fn external(p: &Path, tags: &[&str]) {
    let mut et = ExifTool::start().unwrap();
    let mut args: Vec<String> = vec!["-overwrite_original".into()];
    args.extend(tags.iter().map(|t| t.to_string()));
    args.push(p.to_str().unwrap().into());
    let o = et.run(&args).unwrap();
    assert!(o.errors.is_empty(), "{:?}", o.errors);
    // Säkerställ att mtime skiljer sig även på filsystem med grov tidsupplösning.
    let f = fs::File::options().write(true).open(p).unwrap();
    f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(2)).unwrap();
}

#[test]
fn marks_and_text_are_written_to_a_sidecar_and_into_the_jpeg_without_touching_the_pixels() {
    let Some((_t, job)) = job("write", 2) else { return };
    let mut buf = Buf::new();
    let pixels = |p: &std::path::Path| fotourval_core::preview::decode_rgb(&std::fs::read(p).unwrap()).unwrap();
    let before = pixels(&job.join("IMG_0000.JPG"));
    let untouched = hash_file(&job.join("IMG_0001.JPG"), &mut buf, false).unwrap();
    assert!(fu(&["mark", j(&job), "IMG_0000.JPG", "rating=4", "color=red", "caption=Brud & brudgum på trappan", "keywords=bröllop; trappa, bröllop"]).0);
    let (ok, out) = fu(&["xmp", j(&job)]);
    assert!(ok && out.contains("skapade 1,"), "{out}");
    let side = job.join("IMG_0000.JPG.xmp");
    let v = read(&side);
    assert_eq!(v["Rating"], 4);
    assert_eq!(v["Label"], "Red");
    assert_eq!(v["Description"], "Brud & brudgum på trappan");
    assert_eq!(v["Subject"], "bröllop, trappa");
    assert!(!job.join("IMG_0001.JPG.xmp").exists(), "omärkt bild ska inte få sidecar");
    // Lightroom Classic läser inte sidecars för JPEG, så samma fält bäddas in i filen; bilddatan är densamma.
    let inside = read(&job.join("IMG_0000.JPG"));
    assert_eq!((inside["Rating"].clone(), inside["Label"].clone()), (4.into(), "Red".into()));
    assert_eq!(inside["Description"], "Brud & brudgum på trappan");
    assert!(before == pixels(&job.join("IMG_0000.JPG")), "bilddatan ändrades");
    assert_eq!(untouched, hash_file(&job.join("IMG_0001.JPG"), &mut buf, false).unwrap(), "omärkt bild ska inte röras");
    let (ok, out) = fu(&["verify", j(&job)]);
    assert!(ok, "katalogen ska ha filens nya kontrollsumma: {out}");
    let (ok, out) = fu(&["xmp", j(&job)]);
    assert!(ok && out.starts_with("skapade 0, skrev 0, hämtade in 0, konflikter 0"), "andra synken ska inte göra något: {out}");
}

#[test]
fn reject_is_rating_minus_one_both_ways() {
    let Some((_t, job)) = job("reject", 1) else { return };
    assert!(fu(&["mark", j(&job), "IMG_0000.JPG", "rating=3", "flag=reject"]).0);
    assert!(fu(&["xmp", j(&job)]).0);
    let side = job.join("IMG_0000.JPG.xmp");
    assert_eq!(read(&side)["Rating"], -1);
    external(&side, &["-XMP-xmp:Rating=2"]);
    assert!(fu(&["xmp", j(&job)]).0);
    let (_, list) = fu(&["list", j(&job)]);
    let c = fotourval_core::db::open(&job).unwrap();
    let (r, f): (i64, String) = c.query_row("SELECT rating, flag FROM file", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((r, f.as_str()), (2, ""), "{list}");
}

#[test]
fn external_change_in_another_field_is_merged_and_foreign_tags_survive() {
    let Some((_t, job)) = job("merge", 1) else { return };
    assert!(fu(&["mark", j(&job), "IMG_0000.JPG", "rating=3"]).0);
    assert!(fu(&["xmp", j(&job)]).0);
    let side = job.join("IMG_0000.JPG.xmp");
    external(&side, &["-XMP-dc:Creator=Annan fotograf", "-XMP-photoshop:Credit=Byrån"]);
    assert!(fu(&["mark", j(&job), "IMG_0000.JPG", "rating=5"]).0);
    let (ok, out) = fu(&["xmp", j(&job)]);
    assert!(ok && out.contains("hämtade in 1, konflikter 0"), "{out}");
    let v = read(&side);
    assert_eq!(v["Rating"], 5);
    assert_eq!(v["Creator"], "Annan fotograf");
    assert_eq!(v["Credit"], "Byrån", "främmande fält försvann");
    let c = fotourval_core::db::open(&job).unwrap();
    let creator: String = c.query_row("SELECT creator FROM file", [], |r| r.get(0)).unwrap();
    assert_eq!(creator, "Annan fotograf");
}

#[test]
fn same_field_changed_on_both_sides_is_a_conflict_and_nothing_is_overwritten() {
    let Some((_t, job)) = job("conflict", 1) else { return };
    assert!(fu(&["mark", j(&job), "IMG_0000.JPG", "rating=3"]).0);
    assert!(fu(&["xmp", j(&job)]).0);
    let side = job.join("IMG_0000.JPG.xmp");
    external(&side, &["-XMP-xmp:Rating=2"]);
    assert!(fu(&["mark", j(&job), "IMG_0000.JPG", "rating=5"]).0);
    let (ok, out) = fu(&["xmp", j(&job)]);
    assert!(!ok && out.contains("konflikter 1"), "{out}");
    assert_eq!(read(&side)["Rating"], 2, "filens värde skrevs över trots konflikt");
    let (_, conf) = fu(&["conflicts", j(&job)]);
    assert!(conf.contains("rating") && conf.contains("\"5\"") && conf.contains("\"2\""), "{conf}");
    // En ny synk (t.ex. efter en annan ändring) får inte heller lösa konflikten tyst.
    assert!(fu(&["mark", j(&job), "IMG_0000.JPG", "color=green"]).0);
    let (_, out) = fu(&["xmp", j(&job)]);
    assert!(out.contains("konflikter 1"), "{out}");
    assert_eq!(read(&side)["Rating"], 2);
    assert_eq!(read(&side)["Label"], "Green", "fält utan konflikt ska ändå skrivas");
    // Användaren väljer katalogens värde.
    assert!(fu(&["resolve", j(&job), "IMG_0000.JPG", "rating", "ours"]).0);
    let (ok, out) = fu(&["xmp", j(&job)]);
    assert!(ok, "{out}");
    assert_eq!(read(&side)["Rating"], 5);
}

#[test]
fn resolving_with_theirs_takes_the_file_value() {
    let Some((_t, job)) = job("theirs", 1) else { return };
    assert!(fu(&["mark", j(&job), "IMG_0000.JPG", "caption=Vår text"]).0);
    assert!(fu(&["xmp", j(&job)]).0);
    let side = job.join("IMG_0000.JPG.xmp");
    external(&side, &["-XMP-dc:Description=Deras text"]);
    assert!(fu(&["mark", j(&job), "IMG_0000.JPG", "caption=Vår nya text"]).0);
    assert!(!fu(&["xmp", j(&job)]).0);
    assert!(fu(&["resolve", j(&job), "IMG_0000.JPG", "caption", "theirs"]).0);
    let (ok, out) = fu(&["xmp", j(&job)]);
    assert!(ok, "{out}");
    assert_eq!(read(&side)["Description"], "Deras text");
    let c = fotourval_core::db::open(&job).unwrap();
    let caption: String = c.query_row("SELECT caption FROM file", [], |r| r.get(0)).unwrap();
    assert_eq!(caption, "Deras text");
}

#[test]
fn existing_sidecar_from_another_program_is_adopted_and_unknown_label_kept() {
    let Some((_t, job)) = job("adopt", 2) else { return };
    let (a, b) = (job.join("IMG_0000.JPG.xmp"), job.join("IMG_0001.JPG.xmp"));
    external(&a, &["-XMP-xmp:Rating=3", "-XMP-xmp:Label=Green", "-XMP-dc:Subject=kyrka"]);
    external(&b, &["-XMP-xmp:Label=Select"]);
    let (ok, out) = fu(&["xmp", j(&job)]);
    assert!(ok && out.contains("hämtade in 1"), "{out}");
    let c = fotourval_core::db::open(&job).unwrap();
    let (r, col, kw): (i64, String, String) = c.query_row("SELECT rating, color, keywords FROM file WHERE dest_rel = 'IMG_0000.JPG'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!((r, col.as_str(), kw.as_str()), (3, "green", "kyrka"));
    drop(c);
    // Bildbetyg på bild 2 får inte radera den okända etiketten "Select".
    assert!(fu(&["mark", j(&job), "IMG_0001.JPG", "rating=4"]).0);
    assert!(fu(&["xmp", j(&job)]).0);
    let v = read(&b);
    assert_eq!((v["Rating"].clone(), v["Label"].clone()), (Value::from(4), Value::from("Select")));
}

#[test]
fn touched_but_unchanged_sidecar_is_not_treated_as_a_change() {
    let Some((_t, job)) = job("touch", 1) else { return };
    assert!(fu(&["mark", j(&job), "IMG_0000.JPG", "rating=2"]).0);
    assert!(fu(&["xmp", j(&job)]).0);
    let side = job.join("IMG_0000.JPG.xmp");
    fs::File::options().write(true).open(&side).unwrap().set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5)).unwrap();
    let (ok, out) = fu(&["xmp", j(&job)]);
    assert!(ok && out.starts_with("skapade 0, skrev 0, hämtade in 0, konflikter 0"), "{out}");
}

/// TIFF får också märkningen inbäddad (Lightroom Classic läser inte sidecars för TIFF och DNG); bilddatan är densamma
/// enligt ExifTools ImageDataHash. Filen skapas med ffmpeg; testet hoppas över utan ffmpeg.
#[test]
fn marks_are_embedded_in_tiff_without_touching_the_image_data() {
    if exiftool::find().is_none() || Command::new("ffmpeg").arg("-version").output().is_err() {
        eprintln!("ExifTool eller ffmpeg saknas, testet hoppas över");
        return;
    }
    let t = Tmp(std::env::temp_dir().join(format!("fu-xmp-tiff-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())));
    let card = t.0.join("kort");
    fs::create_dir_all(&card).unwrap();
    let tif = card.join("SCAN_0001.TIF");
    assert!(Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", "testsrc2=s=320x240", "-frames:v", "1"]).arg(&tif).status().unwrap().success());
    let job = t.0.join("jobb");
    assert!(fu(&["import", j(&job), j(&card)]).0);
    let digest = |p: &Path| {
        let o = ExifTool::start().unwrap().run(&["-s3", "-api", "ImageHashType=SHA256", "-ImageDataHash", p.to_str().unwrap()].map(String::from)).unwrap();
        o.stdout.trim().to_string()
    };
    let file = job.join("SCAN_0001.TIF");
    let before = digest(&file);
    assert!(!before.is_empty());
    assert!(fu(&["mark", j(&job), "SCAN_0001.TIF", "rating=3", "color=blue"]).0);
    assert!(fu(&["xmp", j(&job)]).0);
    let inside = read(&file);
    assert_eq!((inside["Rating"].clone(), inside["Label"].clone()), (3.into(), "Blue".into()));
    assert_eq!(before, digest(&file), "bilddatan ändrades");
    assert!(fu(&["verify", j(&job)]).0);
}

/// Många filer (≥ 200) skrivs av flera ExifTool-processer: alla får betyget i sidecar och i JPEG,
/// katalogen räknar dem som skrivna och `verify` stämmer.
#[test]
fn many_files_are_written_in_parallel_and_all_get_the_mark() {
    let Some((_t, job)) = job("many", 250) else { return };
    let mut c = fotourval_core::db::open(&job).unwrap();
    let ids: Vec<i64> = fotourval_core::query::photos(&c).unwrap().iter().map(|p| p.id).collect();
    assert_eq!(ids.len(), 250);
    fotourval_core::query::set_marks(&mut c, &ids, Some(2), Some("green"), None).unwrap();
    drop(c);
    let (ok, out) = fu(&["xmp", j(&job)]);
    assert!(ok && out.starts_with("skapade 250, skrev 0"), "{out}");
    let mut et = ExifTool::start().unwrap();
    let o = et.run(&["-s3", "-XMP-xmp:Rating", "-ext", "xmp", "-ext", "jpg", j(&job)].map(String::from)).unwrap();
    // -s3 skriver bara värdet; övriga rader är ExifTools rubriker per fil och sammanfattningen.
    let vals: Vec<&str> = o.stdout.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("====") && !l.contains("scanned") && !l.contains("files read")).collect();
    assert_eq!(vals.len(), 500, "250 sidecars och 250 JPEG");
    assert!(vals.iter().all(|v| *v == "2"), "{vals:?}");
    assert!(fu(&["verify", j(&job)]).0);
    let dirty: i64 = fotourval_core::db::open(&job).unwrap().query_row("SELECT COUNT(*) FROM file WHERE xmp_dirty = 1", [], |r| r.get(0)).unwrap();
    assert_eq!(dirty, 0);
}
