//! Export: urval, storlek, rotation, metadata som IPTC och XMP, originalen orörda och ingen överskrivning.
//! Bilderna är riktiga JPEG skapade med libjpeg. RAW-vägen kontrolleras mot riktiga filer (se SPEC, steg 6).
use fotourval_core::copy::{hash_file, Buf};
use fotourval_core::exiftool::{self, ExifTool};
use fotourval_core::preview;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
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

/// Riktig JPEG w×h, valfritt med EXIF-orientering.
fn photo(w: u32, h: u32, orientation: Option<u16>, seed: u8) -> Vec<u8> {
    let rgb: Vec<u8> = (0..w * h).flat_map(|i| [(i % w * 255 / w) as u8, (i / w * 255 / h) as u8, seed]).collect();
    let jpg = preview::encode_rgb(&rgb, w, h, 90).unwrap();
    let Some(o) = orientation else { return jpg };
    let mut t = b"II*\0".to_vec();
    t.extend(8u32.to_le_bytes());
    t.extend(1u16.to_le_bytes());
    t.extend(0x0112u16.to_le_bytes());
    t.extend(3u16.to_le_bytes());
    t.extend(1u32.to_le_bytes());
    t.extend(o.to_le_bytes());
    t.extend([0u8; 2]);
    t.extend(0u32.to_le_bytes());
    let mut v = vec![0xFF, 0xD8, 0xFF, 0xE1];
    v.extend(((2 + 6 + t.len()) as u16).to_be_bytes());
    v.extend(b"Exif\0\0");
    v.extend(t);
    v.extend(&jpg[2..]);
    v
}

/// Jobb med fyra bilder: 0 vald 5★ med text, 1 vald stående (orientering 6), 2 avvisad, 3 omärkt.
fn job(name: &str) -> Option<(Tmp, PathBuf)> {
    if exiftool::find().is_none() {
        eprintln!("ExifTool saknas, testet hoppas över");
        return None;
    }
    let t = Tmp(std::env::temp_dir().join(format!("fu-exp-{name}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())));
    let card = t.0.join("kort");
    fs::create_dir_all(&card).unwrap();
    for k in 0..4u8 {
        fs::write(card.join(format!("IMG_{k:04}.JPG")), photo(3000, 2000, (k == 1).then_some(6), k)).unwrap();
    }
    let job = t.0.join("jobb");
    assert!(fu(&["import", j(&job), j(&card)]).status.success());
    for args in [
        &["IMG_0000.JPG", "rating=5", "flag=pick", "caption=Brud & brudgum på trappan", "keywords=bröllop, trappa", "creator=Fotograf Åsa", "rights=© 2026 Åsa"][..],
        &["IMG_0001.JPG", "flag=pick", "rating=3"],
        &["IMG_0002.JPG", "flag=reject"],
    ] {
        let mut a = vec!["mark", j(&job)];
        a.extend(args);
        assert!(fu(&a).status.success());
    }
    Some((t, job))
}

fn hashes(dir: &Path) -> BTreeMap<String, String> {
    let mut b = Buf::new();
    fs::read_dir(dir).unwrap().flatten().filter(|e| e.file_type().unwrap().is_file()).map(|e| (e.file_name().to_string_lossy().into_owned(), hash_file(&e.path(), &mut b, false).unwrap().0)).collect()
}

fn tags(p: &Path) -> Value {
    let mut et = ExifTool::start().unwrap();
    let args = ["-j", "-n", "-sep", ", ", "-ImageWidth", "-ImageHeight", "-Orientation", "-IPTC:Caption-Abstract", "-IPTC:Keywords", "-IPTC:By-line", "-IPTC:CopyrightNotice", "-XMP-dc:Description", "-XMP-dc:Subject", "-XMP-dc:Creator", "-XMP-dc:Rights"];
    let mut a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    a.push(j(p).into());
    serde_json::from_str::<Value>(&et.run(&a).unwrap().stdout).unwrap()[0].clone()
}

#[test]
fn picks_as_resized_jpeg_with_iptc_and_xmp_text_and_upright_portrait() {
    let Some((t, job)) = job("jpeg") else { return };
    let before = hashes(&job);
    let dest = t.0.join("leverans");
    let o = fu(&["export", j(&job), j(&dest), "--picks", "--size", "1600", "--run"]);
    assert!(o.status.success(), "{}", out(&o));
    let names: Vec<String> = hashes(&dest).into_keys().collect();
    assert_eq!(names, ["IMG_0000.jpg", "IMG_0001.jpg"]);
    let a = tags(&dest.join("IMG_0000.jpg"));
    assert_eq!((a["ImageWidth"].clone(), a["ImageHeight"].clone()), (Value::from(1600), Value::from(1067)));
    for (k, v) in [
        ("Caption-Abstract", "Brud & brudgum på trappan"),
        ("Description", "Brud & brudgum på trappan"),
        ("Keywords", "bröllop, trappa"),
        ("Subject", "bröllop, trappa"),
        ("By-line", "Fotograf Åsa"),
        ("Creator", "Fotograf Åsa"),
        ("CopyrightNotice", "© 2026 Åsa"),
        ("Rights", "© 2026 Åsa"),
    ] {
        assert_eq!(a[k], v, "{k}");
    }
    let b = tags(&dest.join("IMG_0001.jpg"));
    assert_eq!((b["ImageWidth"].clone(), b["ImageHeight"].clone()), (Value::from(1067), Value::from(1600)), "stående bild ska vara rättvänd");
    assert!(b["Orientation"] == 1 || b["Orientation"].is_null(), "orienteringen ska vara 1 efter rotation: {}", b["Orientation"]);
    assert_eq!(hashes(&job), before, "jobbets filer ändrades av exporten");
}

#[test]
fn originals_are_copied_with_text_embedded_in_the_copy_only() {
    let Some((t, job)) = job("orig") else { return };
    let before = hashes(&job);
    let dest = t.0.join("original");
    let o = fu(&["export", j(&job), j(&dest), "--original", "--not-rejected", "--run"]);
    assert!(o.status.success(), "{}", out(&o));
    assert_eq!(hashes(&dest).len(), 3, "avvisad bild ska inte med");
    let a = tags(&dest.join("IMG_0000.JPG"));
    assert_eq!((a["ImageWidth"].clone(), a["Caption-Abstract"].clone()), (Value::from(3000), Value::from("Brud & brudgum på trappan")));
    assert_eq!(hashes(&job), before, "originalen i jobbet ändrades");
}

#[test]
fn never_overwrites_and_reports_existing_files_before_anything_is_written() {
    let Some((t, job)) = job("exists") else { return };
    let dest = t.0.join("leverans");
    fs::create_dir_all(&dest).unwrap();
    fs::write(dest.join("IMG_0001.jpg"), "kundens egen fil").unwrap();
    let o = fu(&["export", j(&job), j(&dest), "--picks", "--run"]);
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
    assert!(out(&o).contains("finns redan"), "{}", out(&o));
    assert_eq!(fs::read_to_string(dest.join("IMG_0001.jpg")).unwrap(), "kundens egen fil");
    assert_eq!(hashes(&dest).len(), 1, "inget annat får skrivas när planen har problem");
    let o = fu(&["export", j(&job), j(&job), "--run"]);
    assert_eq!(o.status.code(), Some(2), "export till jobbmappen ska stoppas: {}", out(&o));
}

#[test]
fn selection_filters_combine() {
    let Some((t, job)) = job("filter") else { return };
    let o = fu(&["export", j(&job), j(&t.0.join("x")), "--min-rating", "4"]);
    assert!(out(&o).contains("1 bilder, 1 filer"), "{}", out(&o));
    let o = fu(&["export", j(&job), j(&t.0.join("x")), "--not-rejected"]);
    assert!(out(&o).contains("3 bilder"), "{}", out(&o));
    let o = fu(&["export", j(&job), j(&t.0.join("x")), "--color", "red"]);
    assert!(out(&o).contains("urvalet är tomt"), "{}", out(&o));
}
