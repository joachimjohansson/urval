//! Upphovsrätt, fotograf och AI-förbud på alla bilder, och bildtexten som sätts ihop av fälten.
//! Hoppas över om ExifTool saknas.
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use urval_core::exiftool::{self, ExifTool};
use urval_core::stamp::{self, Settings};
use urval_core::{db, preview, query, xmp};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

fn job(name: &str, n: u8) -> Option<(Tmp, PathBuf)> {
    if exiftool::find().is_none() {
        eprintln!("ExifTool saknas, testet hoppas över");
        return None;
    }
    let t = Tmp(std::env::temp_dir().join(format!("fu-stamp-{name}-{}", std::process::id())));
    let card = t.0.join("kort");
    fs::create_dir_all(&card).unwrap();
    for k in 0..n {
        let rgb: Vec<u8> = (0..64 * 48 * 3).map(|i| (i as u8).wrapping_mul(k + 1)).collect();
        fs::write(card.join(format!("IMG_{k:04}.JPG")), preview::encode_rgb(&rgb, 64, 48, 90).unwrap()).unwrap();
    }
    let j = t.0.join("jobb");
    assert!(Command::new(env!("CARGO_BIN_EXE_fu")).args(["import", j.to_str().unwrap(), card.to_str().unwrap()]).output().unwrap().status.success());
    Some((t, j))
}

fn exif(et: &mut ExifTool, args: &[&str], p: &Path) -> String {
    let mut a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    a.push(p.to_str().unwrap().into());
    et.run(&a).unwrap().stdout
}

fn tags(et: &mut ExifTool, p: &Path) -> Value {
    let out = exif(et, &["-j", "-n", "-XMP-dc:Creator", "-XMP-dc:Rights", "-XMP-dc:Description", "-XMP-plus:DataMining", "-XMP-xmpRights:Marked"], p);
    serde_json::from_str::<Value>(&out).unwrap()[0].clone()
}

fn settings() -> Settings {
    Settings { name: "Test Fotograf".into(), ..Settings::default() }
}

fn ids(c: &urval_core::rusqlite::Connection) -> Vec<i64> {
    c.prepare("SELECT id FROM file WHERE state = 'committed' ORDER BY name").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
}

fn get(c: &urval_core::rusqlite::Connection, id: i64, field: &str) -> String {
    c.query_row(&format!("SELECT {field} FROM file WHERE id = ?1"), [id], |r| r.get(0)).unwrap()
}

#[test]
fn every_image_gets_creator_rights_and_ai_ban_and_the_old_name_is_logged() {
    let Some((_t, j)) = job("rights", 3) else { return };
    let mut et = ExifTool::start().unwrap();
    // Ett inbäddat namn (som Urval inte läser in) och ett i en sidecar från ett annat program.
    exif(&mut et, &["-overwrite_original", "-XMP-dc:Creator=Inbäddad Annan"], &j.join("IMG_0000.JPG"));
    exif(&mut et, &["-XMP-dc:Creator=Sidecar Annan"], &j.join("IMG_0001.JPG.xmp"));
    let mut c = db::open(&j).unwrap();
    // Före första synken är sidecarfilen okänd: den bilden rörs inte än.
    assert_eq!(stamp::apply(&mut c, &j, &settings(), &mut et).unwrap(), 2);
    assert_eq!(get(&c, ids(&c)[1], "creator"), "");
    xmp::sync(&mut c, &j, &mut et).unwrap();
    assert_eq!(stamp::apply(&mut c, &j, &settings(), &mut et).unwrap(), 1);
    let rep = xmp::sync(&mut c, &j, &mut et).unwrap();
    assert_eq!((rep.conflicts, rep.errors.len()), (0, 0), "{:?}", rep.errors);
    let year = urval_core::meta::civil(c.query_row("SELECT capture_ns FROM file LIMIT 1", [], |r| r.get(0)).unwrap()).0;
    for k in 0..3 {
        for p in [j.join(format!("IMG_{k:04}.JPG")), j.join(format!("IMG_{k:04}.JPG.xmp"))] {
            let t = tags(&mut et, &p);
            assert_eq!(t["Creator"], "Test Fotograf", "{}", p.display());
            assert_eq!(t["Rights"], format!("{year}: Test Fotograf. All rights reserved."));
            // I filen står hela IPTC PLUS-adressen; ExifTool läser tillbaka bara koden.
            assert!(String::from_utf8_lossy(&fs::read(&p).unwrap()).contains("http://ns.useplus.org/ldf/vocab/DMI-PROHIBITED-AIMLTRAINING"), "{}", p.display());
            assert_eq!(t["DataMining"], stamp::NO_AI);
            assert!(t["Marked"] == "True" || t["Marked"] == true, "{}", t["Marked"]);
        }
    }
    let log = fs::read_to_string(j.join(db::CATALOG_DIR).join("ersatta-uppgifter.txt")).unwrap();
    assert!(log.contains("IMG_0000.JPG") && log.contains("Inbäddad Annan"), "{log}");
    assert!(log.contains("Sidecar Annan"), "{log}");
    assert_eq!(stamp::apply(&mut c, &j, &settings(), &mut et).unwrap(), 0, "inget kvar att göra");
}

#[test]
fn captions_follow_the_fields_but_never_replace_hand_written_text() {
    let Some((_t, j)) = job("caption", 2) else { return };
    let mut et = ExifTool::start().unwrap();
    let mut c = db::open(&j).unwrap();
    let id = ids(&c);
    query::set_text(&mut c, &id[1..], "caption", "Min egen text").unwrap();
    for (field, value) in [("persons", "Anna, Bo, Cia"), ("headline", "Swimrun"), ("city", "Käringön"), ("country", "Sverige")] {
        query::set_text(&mut c, &id, field, value).unwrap();
    }
    stamp::apply(&mut c, &j, &settings(), &mut et).unwrap();
    // Tiden är uppskattad (ingen EXIF), så inget årtal hittas på.
    assert_eq!(get(&c, id[0], "caption"), "Anna, Bo och Cia. Swimrun. Käringön, Sverige.");
    assert_eq!(get(&c, id[1], "caption"), "Min egen text");
    query::set_text(&mut c, &id, "city", "Marstrand").unwrap();
    stamp::apply(&mut c, &j, &settings(), &mut et).unwrap();
    assert_eq!(get(&c, id[0], "caption"), "Anna, Bo och Cia. Swimrun. Marstrand, Sverige.");
    assert_eq!(get(&c, id[1], "caption"), "Min egen text");
}

#[test]
fn without_a_name_nothing_is_touched_and_the_sentence_is_built_from_what_exists() {
    let Some((_t, j)) = job("off", 1) else { return };
    let mut et = ExifTool::start().unwrap();
    let mut c = db::open(&j).unwrap();
    let id = ids(&c);
    query::set_text(&mut c, &id, "city", "Oslo").unwrap();
    assert_eq!(stamp::apply(&mut c, &j, &Settings::default(), &mut et).unwrap(), 0);
    assert_eq!(get(&c, ids(&c)[0], "caption"), "");
    assert_eq!(stamp::compose("", "", "", "", Some(2016)), "", "bara ett årtal är ingen bildtext");
    assert_eq!(stamp::compose("Anna", "Går det?", "", "Norge", Some(2016)), "Anna. Går det? Norge, 2016.");
}

#[cfg(windows)]
#[test]
fn files_that_only_exist_in_the_cloud_are_left_alone() {
    let Some((_t, j)) = job("moln", 2) else { return };
    let mut et = ExifTool::start().unwrap();
    // Ett importerat jobb behåller raderna som de är även när OneDrive tömt filen.
    assert!(Command::new("attrib").arg("+O").arg(j.join("IMG_0001.JPG")).status().unwrap().success());
    let mut c = db::open(&j).unwrap();
    assert_eq!(stamp::apply(&mut c, &j, &settings(), &mut et).unwrap(), 1);
    assert_eq!(get(&c, ids(&c)[1], "creator"), "");
}

/// Programmet stängdes (eller bildfilen var låst) efter sidecarfilen men före själva bilden: nästa synk skriver klart.
#[test]
fn an_interrupted_write_is_finished_in_the_image_too() {
    let Some((_t, j)) = job("avbrott", 2) else { return };
    let mut et = ExifTool::start().unwrap();
    let mut c = db::open(&j).unwrap();
    let id = ids(&c);
    xmp::sync(&mut c, &j, &mut et).unwrap(); // IMG_0000 har ett känt tillstånd ...
    c.execute("DELETE FROM xmp_state WHERE file_id = ?1", [id[1]]).unwrap(); // ... IMG_0001 inget alls
    query::set_text(&mut c, &id, "city", "Oslo").unwrap();
    for k in 0..2 {
        exif(&mut et, &["-overwrite_original", "-XMP-photoshop:City=Oslo"], &j.join(format!("IMG_{k:04}.JPG.xmp")));
    }
    xmp::sync(&mut c, &j, &mut et).unwrap();
    for k in 0..2 {
        assert_eq!(exif(&mut et, &["-s3", "-XMP-photoshop:City"], &j.join(format!("IMG_{k:04}.JPG"))).trim(), "Oslo", "IMG_{k:04}");
    }
}

#[test]
fn progress_is_saved_and_reported_while_the_files_are_written() {
    let Some((_t, j)) = job("framsteg", 60) else { return };
    let mut et = ExifTool::start().unwrap();
    let mut c = db::open(&j).unwrap();
    xmp::sync(&mut c, &j, &mut et).unwrap();
    let id = ids(&c);
    query::set_text(&mut c, &id, "city", "Oslo").unwrap();
    let (mut done, mut left) = (0, vec![]);
    xmp::sync_with(&mut c, &j, &mut et, &mut |n| {
        done += n;
        // En egen anslutning ser det som redan är sparat, som programmet gör efter ett avbrott.
        left.push(xmp::pending(&db::open(&j).unwrap()).unwrap().0);
    })
    .unwrap();
    assert_eq!(done, 60);
    assert_eq!(left, [35, 10, 0]);
}

#[test]
fn the_name_is_also_the_photographer_in_the_tags_other_programs_read() {
    let Some((_t, j)) = job("fotograf", 1) else { return };
    let mut et = ExifTool::start().unwrap();
    let mut c = db::open(&j).unwrap();
    xmp::sync(&mut c, &j, &mut et).unwrap();
    let s = Settings { name: "Åke Fotograf".into(), ..Settings::default() };
    stamp::apply(&mut c, &j, &s, &mut et).unwrap();
    let rep = xmp::sync(&mut c, &j, &mut et).unwrap();
    assert!(rep.errors.is_empty(), "{:?}", rep.errors);
    let image = j.join("IMG_0000.JPG");
    for tag in ["-IFD0:Artist", "-IPTC:By-line", "-ExifIFD:Photographer", "-XMP-exifEX:Photographer"] {
        assert_eq!(exif(&mut et, &["-s3", tag], &image).trim(), "Åke Fotograf", "{tag}");
    }
    assert_eq!(exif(&mut et, &["-s3", "-XMP-exifEX:Photographer"], &j.join("IMG_0000.JPG.xmp")).trim(), "Åke Fotograf");
    for tag in ["-IFD0:Copyright", "-IPTC:CopyrightNotice"] {
        assert!(exif(&mut et, &["-s3", tag], &image).contains("Åke Fotograf"), "{tag}");
    }
}

/// En ändring som sparas medan filerna skrivs får inte räknas som skriven.
#[test]
fn an_edit_made_during_the_write_still_reaches_the_file() {
    let Some((_t, j)) = job("under", 60) else { return };
    let mut et = ExifTool::start().unwrap();
    let mut c = db::open(&j).unwrap();
    xmp::sync(&mut c, &j, &mut et).unwrap();
    let id = ids(&c);
    query::set_text(&mut c, &id, "city", "Oslo").unwrap();
    let mut first = true;
    xmp::sync_with(&mut c, &j, &mut et, &mut |_| {
        if std::mem::take(&mut first) {
            query::set_text(&mut db::open(&j).unwrap(), &[id[59]], "city", "Bergen").unwrap();
        }
    })
    .unwrap();
    xmp::sync(&mut c, &j, &mut et).unwrap();
    for p in ["IMG_0059.JPG", "IMG_0059.JPG.xmp"] {
        assert_eq!(exif(&mut et, &["-s3", "-XMP-photoshop:City"], &j.join(p)).trim(), "Bergen", "{p}");
    }
}

#[test]
fn a_long_name_with_swedish_letters_is_written_without_errors() {
    let Some((_t, j)) = job("langt", 1) else { return };
    let mut et = ExifTool::start().unwrap();
    let mut c = db::open(&j).unwrap();
    xmp::sync(&mut c, &j, &mut et).unwrap();
    let name = "Åsa-Märta Öhrström von Längdenström-Åkesson";
    stamp::apply(&mut c, &j, &Settings { name: name.into(), ..Settings::default() }, &mut et).unwrap();
    let rep = xmp::sync(&mut c, &j, &mut et).unwrap();
    assert!(rep.errors.is_empty(), "{:?}", rep.errors);
    assert_eq!(xmp::pending(&c).unwrap().0, 0);
    assert_eq!(exif(&mut et, &["-s3", "-XMP-dc:Creator"], &j.join("IMG_0000.JPG")).trim(), name);
}

#[test]
fn the_images_waiting_to_be_written_are_named() {
    let Some((_t, j)) = job("waiting", 2) else { return };
    let mut c = db::open(&j).unwrap();
    let mut et = ExifTool::start().unwrap();
    xmp::sync(&mut c, &j, &mut et).unwrap();
    assert_eq!(xmp::dirty(&c).unwrap(), Vec::<i64>::new());
    let id = ids(&c)[1];
    query::set_marks(&mut c, &[id], Some(3), None, None).unwrap();
    assert_eq!(xmp::dirty(&c).unwrap(), vec![id]);
    xmp::sync(&mut c, &j, &mut et).unwrap();
    assert_eq!(xmp::dirty(&c).unwrap(), Vec::<i64>::new());
}
