//! Bildregistret (docs/superpowers/specs/2026-12-07-bildregister-design.md): inget inskrivet får gå förlorat.
use std::fs;
use std::path::PathBuf;
use urval_core::register::{Fields, Register, Seen, Source};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}
fn tmp(name: &str) -> Tmp {
    let t = std::env::temp_dir().join(format!("fu-reg-{name}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(&t).unwrap();
    Tmp(t)
}

fn fields(pairs: &[(&str, &str)]) -> Fields {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn seen(volume: &str, path: &str, f: &[(&str, &str)]) -> Seen {
    let name = path.rsplit('\\').next().unwrap().to_string();
    Seen {
        volume: volume.into(),
        path: path.into(),
        original: name.clone(),
        name,
        size: 100,
        mtime_ns: 1,
        sidecar_mtime_ns: 0,
        capture_ns: 5_000_000_000,
        estimated: false,
        make: "Make".into(),
        model: "Model".into(),
        serial: "123".into(),
        video: false,
        unit: None,
        source: Source::Catalog,
        authoritative: true,
        fields: fields(f),
    }
}

fn value(r: &Register, volume: &str, path: &str, key: &str) -> String {
    r.image(volume, path).unwrap().unwrap().1.get(key).cloned().unwrap_or_default()
}

#[test]
fn older_copy_only_fills_gaps() {
    let t = tmp("older");
    let mut r = Register::open(&t.0).unwrap();
    r.apply(&[seen("A", r"\a\img.jpg", &[("caption", "ny"), ("city", "")])]).unwrap();
    r.apply(&[seen("B", r"\b\img.jpg", &[("caption", "gammal"), ("city", "X")])]).unwrap();
    assert_eq!(r.images().unwrap(), 1);
    assert_eq!(value(&r, "B", r"\b\img.jpg", "caption"), "ny");
    assert_eq!(value(&r, "A", r"\a\img.jpg", "city"), "X");
    // Samma gamla kopia en gång till: oförändrad plats ändrar ingenting.
    r.apply(&[seen("B", r"\b\img.jpg", &[("caption", "gammal"), ("city", "X")])]).unwrap();
    assert_eq!(value(&r, "A", r"\a\img.jpg", "caption"), "ny");
}

#[test]
fn edit_at_known_location_wins_and_is_logged() {
    let t = tmp("edit");
    let mut r = Register::open(&t.0).unwrap();
    r.apply(&[seen("A", r"\img.jpg", &[("caption", "a")])]).unwrap();
    r.apply(&[seen("A", r"\img.jpg", &[("caption", "b")])]).unwrap();
    assert_eq!(value(&r, "A", r"\img.jpg", "caption"), "b");
    assert_eq!(r.history().unwrap(), vec![("caption".to_string(), "a".to_string(), "b".to_string())]);
}

#[test]
fn lost_catalog_does_not_clear() {
    let t = tmp("lost");
    let mut r = Register::open(&t.0).unwrap();
    r.apply(&[seen("A", r"\img.jpg", &[("caption", "text")])]).unwrap();
    let mut empty = seen("A", r"\img.jpg", &[("caption", "")]);
    empty.source = Source::Embedded;
    empty.authoritative = false;
    r.apply(&[empty]).unwrap();
    assert_eq!(value(&r, "A", r"\img.jpg", "caption"), "text");
    // En medveten tömning (auktoritativ källa) slår igenom och kan återfinnas i historiken.
    r.apply(&[seen("A", r"\img.jpg", &[("caption", "")])]).unwrap();
    assert_eq!(value(&r, "A", r"\img.jpg", "caption"), "");
    assert_eq!(r.history().unwrap(), vec![("caption".to_string(), "text".to_string(), String::new())]);
}

#[test]
fn sidecar_never_clears_pick() {
    let t = tmp("pick");
    let mut r = Register::open(&t.0).unwrap();
    r.apply(&[seen("A", r"\img.jpg", &[("flag", "pick")])]).unwrap();
    let mut s = seen("A", r"\img.jpg", &[("flag", "")]);
    s.source = Source::Sidecar;
    r.apply(&[s]).unwrap();
    assert_eq!(value(&r, "A", r"\img.jpg", "flag"), "pick");
    r.apply(&[seen("A", r"\img.jpg", &[("flag", "")])]).unwrap();
    assert_eq!(value(&r, "A", r"\img.jpg", "flag"), "", "katalogen kan ta bort Vald");
}

#[test]
fn no_serial_means_no_merge() {
    let t = tmp("noserial");
    let mut r = Register::open(&t.0).unwrap();
    for v in ["A", "B"] {
        let mut s = seen(v, r"\img.jpg", &[]);
        s.serial = String::new();
        r.apply(&[s]).unwrap();
    }
    assert_eq!(r.images().unwrap(), 2);
}

#[test]
fn estimated_time_follows_location() {
    let t = tmp("estimated");
    let mut r = Register::open(&t.0).unwrap();
    let mut s = seen("A", r"\scan.jpg", &[("caption", "x")]);
    s.estimated = true;
    r.apply(&[s.clone()]).unwrap();
    s.size = 120;
    s.mtime_ns = 9;
    s.capture_ns = 9_000_000_000;
    r.apply(&[s.clone()]).unwrap();
    assert_eq!(r.images().unwrap(), 1);
    s.volume = "B".into();
    r.apply(&[s]).unwrap();
    assert_eq!(r.images().unwrap(), 2);
}

#[test]
fn pair_shares_one_image_even_across_two_rounds() {
    let t = tmp("pair");
    let mut r = Register::open(&t.0).unwrap();
    let mut raw = seen("A", r"\DSCF1.RAF", &[]);
    raw.unit = Some("u1".into());
    r.apply(&[raw]).unwrap();
    let mut jpg = seen("A", r"\DSCF1.JPG", &[("caption", "x")]);
    jpg.serial = String::new();
    jpg.capture_ns = 5_400_000_000;
    jpg.unit = Some("u1".into());
    r.apply(&[jpg]).unwrap();
    assert_eq!(r.images().unwrap(), 1);
    assert_eq!(value(&r, "A", r"\DSCF1.RAF", "caption"), "x");
}

#[test]
fn different_names_and_video_stay_apart() {
    let t = tmp("apart");
    let mut r = Register::open(&t.0).unwrap();
    r.apply(&[seen("A", r"\IMG_1.jpg", &[]), seen("A", r"\IMG_2.jpg", &[])]).unwrap();
    let mut clip = seen("A", r"\IMG_1.mov", &[]);
    clip.video = true;
    r.apply(&[clip]).unwrap();
    assert_eq!(r.images().unwrap(), 3);
}

#[test]
fn renamed_in_urval_keeps_identity_by_original_name() {
    let t = tmp("renamed");
    let mut r = Register::open(&t.0).unwrap();
    r.apply(&[seen("A", r"\IMG_1.jpg", &[])]).unwrap();
    let mut s = seen("B", r"\Brollop_001.jpg", &[]);
    s.original = "IMG_1.jpg".into();
    r.apply(&[s]).unwrap();
    assert_eq!(r.images().unwrap(), 1);
}

// ---------- läsning av mappar ----------
use std::collections::HashMap;
use std::path::Path;
use urval_core::exiftool::{self, ExifTool};
use urval_core::register::scan;

fn jpeg(path: &Path, k: u8) {
    let rgb: Vec<u8> = (0..64 * 48 * 3).map(|i| (i as u8).wrapping_mul(k + 1)).collect();
    fs::write(path, urval_core::preview::encode_rgb(&rgb, 64, 48, 90).unwrap()).unwrap();
}

fn et() -> Option<ExifTool> {
    if exiftool::find().is_none() {
        eprintln!("ExifTool saknas, testet hoppas över");
        return None;
    }
    Some(ExifTool::start().unwrap())
}

fn tag(et: &mut ExifTool, args: &[&str], file: &Path) {
    let mut a: Vec<String> = ["-overwrite_original", "-charset", "iptc=UTF8"].iter().map(|s| s.to_string()).collect();
    a.extend(args.iter().map(|s| s.to_string()));
    a.push(file.to_string_lossy().into_owned());
    et.run(&a).unwrap();
}

/// Namn, storlek och tid för allt i mappen, även dolda mappar.
fn snapshot_of(dir: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime)> {
    let mut out = vec![];
    for e in fs::read_dir(dir).unwrap().flatten() {
        let m = e.metadata().unwrap();
        out.push((e.path(), m.len(), m.modified().unwrap()));
    }
    out.sort();
    out
}

fn get<'a>(l: &'a scan::Listing, name: &str) -> &'a Seen {
    l.seen.iter().find(|s| s.name == name).unwrap()
}

#[test]
fn scan_reads_embedded_and_sidecar_and_leaves_folder_untouched() {
    let Some(mut et) = et() else { return };
    let t = tmp("scan");
    jpeg(&t.0.join("a.jpg"), 1);
    jpeg(&t.0.join("b.jpg"), 2);
    tag(&mut et, &["-IPTC:CodedCharacterSet=UTF8", "-IPTC:Keywords=åre"], &t.0.join("a.jpg"));
    tag(&mut et, &["-XMP-dc:Description=från sidofilen", "-XMP-xmp:Rating=-1"], &t.0.join("b.jpg.xmp"));
    let before = snapshot_of(&t.0);
    let l = scan::folder(&t.0, &mut et, &HashMap::new()).unwrap();
    assert_eq!(snapshot_of(&t.0), before);
    assert_eq!(l.seen.len(), 2);
    let a = get(&l, "a.jpg");
    assert_eq!((a.fields["keywords"].as_str(), a.source, a.authoritative), ("åre", Source::Embedded, false));
    let b = get(&l, "b.jpg");
    assert_eq!((b.fields["caption"].as_str(), b.fields["flag"].as_str(), b.source), ("från sidofilen", "reject", Source::Sidecar));
}

#[test]
fn scan_reads_catalog_values_and_pick_and_keeps_embedded() {
    let Some(mut et) = et() else { return };
    let t = tmp("catalog");
    jpeg(&t.0.join("a.jpg"), 1);
    tag(&mut et, &["-IPTC:CodedCharacterSet=UTF8", "-IPTC:City=Visby"], &t.0.join("a.jpg"));
    urval_core::import::adopt_local(&t.0).unwrap();
    let mut c = urval_core::db::open(&t.0).unwrap();
    let id: i64 = c.query_row("SELECT id FROM file", [], |r| r.get(0)).unwrap();
    urval_core::query::set_text(&mut c, &[id], "caption", "i katalogen").unwrap();
    urval_core::query::set_marks(&mut c, &[id], Some(4), None, Some("pick")).unwrap();
    drop(c);
    let l = scan::folder(&t.0, &mut et, &HashMap::new()).unwrap();
    let a = get(&l, "a.jpg");
    assert_eq!(a.source, Source::Catalog);
    assert!(a.authoritative);
    assert_eq!((a.fields["caption"].as_str(), a.fields["flag"].as_str(), a.fields["rating"].as_str(), a.fields["city"].as_str()), ("i katalogen", "pick", "4", "Visby"));
}

#[test]
fn unchanged_files_are_not_reread() {
    let Some(mut et) = et() else { return };
    let t = tmp("unchanged");
    jpeg(&t.0.join("a.jpg"), 1);
    tag(&mut et, &["-XMP-dc:Description=x"], &t.0.join("a.jpg"));
    let first = scan::folder(&t.0, &mut et, &HashMap::new()).unwrap();
    let mut known: HashMap<String, Seen> = first.seen.iter().map(|s| (s.path.clone(), s.clone())).collect();
    // Ett påhittat sparat värde syns bara om filen inte lästs om.
    known.values_mut().next().unwrap().fields.insert("caption".into(), "sparat".into());
    let second = scan::folder(&t.0, &mut et, &known).unwrap();
    assert_eq!(second.seen[0].fields["caption"], "sparat");
}

#[test]
fn scan_lists_subfolders_but_not_hidden_ones() {
    let Some(mut et) = et() else { return };
    let t = tmp("subfolders");
    for d in ["dag2", ".urval"] {
        fs::create_dir_all(t.0.join(d)).unwrap();
    }
    let l = scan::folder(&t.0, &mut et, &HashMap::new()).unwrap();
    assert_eq!(l.subfolders, vec![t.0.join("dag2")]);
}

#[test]
fn clearing_a_field_in_urval_reaches_the_scan() {
    let Some(mut et) = et() else { return };
    let t = tmp("clear");
    jpeg(&t.0.join("a.jpg"), 1);
    urval_core::import::adopt_local(&t.0).unwrap();
    let mut c = urval_core::db::open(&t.0).unwrap();
    let id: i64 = c.query_row("SELECT id FROM file", [], |r| r.get(0)).unwrap();
    urval_core::query::set_text(&mut c, &[id], "caption", "först").unwrap();
    urval_core::xmp::sync(&mut c, &t.0, &mut et).unwrap();
    let first = scan::folder(&t.0, &mut et, &HashMap::new()).unwrap();
    assert_eq!(first.seen[0].fields["caption"], "först");
    urval_core::query::set_text(&mut c, &[id], "caption", "").unwrap();
    urval_core::xmp::sync(&mut c, &t.0, &mut et).unwrap();
    let known: HashMap<String, Seen> = first.seen.iter().map(|s| (s.path.clone(), s.clone())).collect();
    let second = scan::folder(&t.0, &mut et, &known).unwrap();
    assert_eq!((second.seen[0].fields["caption"].as_str(), second.seen[0].authoritative), ("", true));
}

// ---------- rötter och saknade filer ----------
use std::sync::atomic::AtomicBool;
use urval_core::register::{restore, snapshots};

fn update(r: &mut Register, dir: &Path, et: &mut ExifTool) -> urval_core::register::Report {
    r.update(dir, true, et, &AtomicBool::new(false)).unwrap()
}

fn missing(local: &Path) -> i64 {
    let c = urval_core::rusqlite::Connection::open(local.join("register.db")).unwrap();
    c.query_row("SELECT count(*) FROM location WHERE missing = 1", [], |r| r.get(0)).unwrap()
}

#[test]
fn removed_file_is_marked_not_deleted_and_folder_removal_too() {
    let Some(mut et) = et() else { return };
    let t = tmp("removed");
    let (local, photos) = (t.0.join("reg"), t.0.join("bilder"));
    fs::create_dir_all(photos.join("dag2")).unwrap();
    jpeg(&photos.join("a.jpg"), 1);
    jpeg(&photos.join("dag2").join("b.jpg"), 2);
    tag(&mut et, &["-XMP-dc:Description=x"], &photos.join("a.jpg"));
    let mut r = Register::open(&local).unwrap();
    update(&mut r, &photos, &mut et);
    assert_eq!((r.images().unwrap(), missing(&local)), (2, 0));
    fs::remove_file(photos.join("a.jpg")).unwrap();
    fs::remove_dir_all(photos.join("dag2")).unwrap();
    let rep = update(&mut r, &photos, &mut et);
    assert_eq!((rep.missing, r.images().unwrap(), missing(&local)), (2, 2, 2));
}

#[test]
fn unreachable_folder_marks_nothing() {
    let Some(mut et) = et() else { return };
    let t = tmp("unreachable");
    let (local, photos) = (t.0.join("reg"), t.0.join("bilder"));
    fs::create_dir_all(&photos).unwrap();
    jpeg(&photos.join("a.jpg"), 1);
    let mut r = Register::open(&local).unwrap();
    update(&mut r, &photos, &mut et);
    fs::rename(&photos, t.0.join("urkopplad")).unwrap();
    let rep = update(&mut r, &photos, &mut et);
    assert_eq!((rep.errors.len(), rep.missing, missing(&local)), (1, 0, 0));
}

#[test]
fn moved_file_is_relinked() {
    let Some(mut et) = et() else { return };
    let t = tmp("moved");
    let (local, photos) = (t.0.join("reg"), t.0.join("bilder"));
    fs::create_dir_all(photos.join("ny")).unwrap();
    jpeg(&photos.join("a.jpg"), 1);
    tag(&mut et, &["-EXIF:DateTimeOriginal=2020:01:02 03:04:05", "-EXIF:SerialNumber=42"], &photos.join("a.jpg"));
    let mut r = Register::open(&local).unwrap();
    update(&mut r, &photos, &mut et);
    fs::rename(photos.join("a.jpg"), photos.join("ny").join("a.jpg")).unwrap();
    update(&mut r, &photos, &mut et);
    assert_eq!((r.images().unwrap(), missing(&local)), (1, 1));
}

#[test]
fn roots_are_not_added_twice() {
    let t = tmp("roots");
    let (local, photos) = (t.0.join("reg"), t.0.join("bilder"));
    fs::create_dir_all(photos.join("dag2")).unwrap();
    let mut r = Register::open(&local).unwrap();
    r.add_root(&photos, false).unwrap();
    r.add_root(&photos, true).unwrap();
    r.add_root(&photos.join("dag2"), false).unwrap();
    let roots = r.roots().unwrap();
    assert_eq!(roots.len(), 1);
    assert!(roots[0].recursive && roots[0].connected);
    r.remove_root(&roots[0].volume, &roots[0].path).unwrap();
    assert!(r.roots().unwrap().is_empty());
}

// ---------- ögonblicksbild, återställning och inställningar ----------

fn sample(local: &Path) -> Register {
    let mut r = Register::open(local).unwrap();
    r.apply(&[seen("A", r"\img.jpg", &[("caption", "a"), ("persons", "Någon")])]).unwrap();
    r.apply(&[seen("A", r"\img.jpg", &[("caption", "b")])]).unwrap();
    r
}

#[test]
fn restore_gives_back_the_same_rows() {
    let t = tmp("restore");
    let (local, cloud) = (t.0.join("reg"), t.0.join("moln"));
    let r = sample(&local);
    assert!(r.snapshot(&cloud, "DATOR", "2026-01-02").unwrap());
    let (image, history, jsonl) = (r.image("A", r"\img.jpg").unwrap(), r.history().unwrap(), r.jsonl().unwrap());
    drop(r);
    fs::remove_dir_all(&local).unwrap();
    let found = snapshots(&cloud);
    assert_eq!(found.len(), 1);
    assert_eq!(restore(&local, &found[0]).unwrap(), 1);
    let r = Register::open(&local).unwrap();
    assert_eq!((r.image("A", r"\img.jpg").unwrap(), r.history().unwrap(), r.jsonl().unwrap()), (image, history, jsonl.clone()));
    assert_eq!(fs::read_to_string(cloud.join("Urval-register").join("DATOR.jsonl")).unwrap(), jsonl);
    assert_eq!(jsonl.lines().count(), 1);
    assert!(jsonl.contains("Någon"));
}

#[test]
fn restore_sets_the_current_register_aside_and_keeps_its_folders() {
    let t = tmp("aside");
    let (local, cloud, photos) = (t.0.join("reg"), t.0.join("moln"), t.0.join("bilder"));
    fs::create_dir_all(&photos).unwrap();
    sample(&local).snapshot(&cloud, "DATOR", "2026-01-02").unwrap();
    fs::remove_dir_all(&local).unwrap();
    // En ny dator där en mapp hunnit läsas in före återställningen.
    let mut r = Register::open(&local).unwrap();
    r.apply(&[seen("B", r"\annan.jpg", &[("caption", "ny här")])]).unwrap();
    r.add_root(&photos, true).unwrap();
    drop(r);
    restore(&local, &snapshots(&cloud)[0]).unwrap();
    let r = Register::open(&local).unwrap();
    assert!(r.image("A", r"\img.jpg").unwrap().is_some());
    assert_eq!(r.roots().unwrap().len(), 1);
    drop(r);
    restore(&local, &snapshots(&cloud)[0]).unwrap();
    // Varje återställning lägger undan sin egen fil: den första försvinner inte vid nästa.
    let captions: Vec<String> = fs::read_dir(&local)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("register-före-återställning"))
        .map(|e| {
            let c = urval_core::rusqlite::Connection::open(e.path()).unwrap();
            c.query_row("SELECT group_concat(caption) FROM image", [], |r| r.get(0)).unwrap()
        })
        .collect();
    assert_eq!(captions.len(), 2);
    assert!(captions.iter().any(|c| c == "ny här"));
}

#[test]
fn empty_register_never_writes_and_thirty_snapshots_are_kept() {
    let t = tmp("keep");
    let (local, cloud) = (t.0.join("reg"), t.0.join("moln"));
    let empty = Register::open(&t.0.join("tomt")).unwrap();
    assert!(!empty.snapshot(&cloud, "DATOR", "2026-01-01").unwrap());
    assert!(snapshots(&cloud).is_empty());
    let r = sample(&local);
    r.snapshot(&cloud, "ANNAN", "2020-01-01").unwrap();
    for day in 1..=31 {
        r.snapshot(&cloud, "DATOR", &format!("2026-01-{day:02}")).unwrap();
    }
    let names: Vec<String> = snapshots(&cloud).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names.len(), 31);
    assert_eq!(names[0], "DATOR-2026-01-31.db");
    assert!(names.contains(&"ANNAN-2020-01-01.db".to_string()) && !names.contains(&"DATOR-2026-01-01.db".to_string()));
}

#[test]
fn restore_refuses_while_the_register_is_open_elsewhere() {
    let t = tmp("inuse");
    let (local, cloud) = (t.0.join("reg"), t.0.join("moln"));
    sample(&local).snapshot(&cloud, "DATOR", "2026-01-02").unwrap();
    assert_eq!(urval_core::register::snapshot_images(&snapshots(&cloud)[0]).unwrap(), 1);
    let mut other = sample(&local);
    other.apply(&[seen("B", r"\annan.jpg", &[("caption", "kvar")])]).unwrap();
    assert!(restore(&local, &snapshots(&cloud)[0]).is_err());
    drop(other);
    assert_eq!(Register::open(&local).unwrap().images().unwrap(), 2);
}

#[test]
fn a_copy_is_due_only_after_changes_to_images_or_settings() {
    let t = tmp("due");
    let (local, cloud, conf) = (t.0.join("reg"), t.0.join("moln"), t.0.join("conf"));
    fs::create_dir_all(&conf).unwrap();
    let set = [(conf.join("koder.txt"), "kodersättningar.txt")];
    let mut r = sample(&local);
    assert!(r.needs_copy_with(&set));
    r.snapshot_with(&cloud, "DATOR", "2026-01-02", &set).unwrap();
    r.apply(&[seen("A", r"\img.jpg", &[("caption", "b")])]).unwrap();
    assert!(!r.needs_copy_with(&set), "oförändrat ska inte tränga ut äldre kopior");
    fs::write(conf.join("koder.txt"), "a\tb").unwrap();
    assert!(r.needs_copy_with(&set), "ändrade inställningar");
    r.snapshot_with(&cloud, "DATOR", "2026-01-02", &set).unwrap();
    r.apply(&[seen("A", r"\img.jpg", &[("caption", "c")])]).unwrap();
    assert!(r.needs_copy_with(&set), "ändrad bild");
}

#[test]
fn settings_survive_restore() {
    let t = tmp("settings");
    let (local, cloud, conf) = (t.0.join("reg"), t.0.join("moln"), t.0.join("conf"));
    fs::create_dir_all(conf.join("profiler")).unwrap();
    fs::write(conf.join("koder.txt"), "a\tb").unwrap();
    fs::write(conf.join("profiler").join("min.json"), "egen").unwrap();
    let set = [(conf.join("koder.txt"), "kodersättningar.txt"), (conf.join("profiler"), "profiles")];
    let r = sample(&local);
    r.snapshot_with(&cloud, "DATOR", "2026-01-02", &set).unwrap();
    drop(r);
    fs::remove_dir_all(&local).unwrap();
    fs::remove_file(conf.join("koder.txt")).unwrap();
    fs::write(conf.join("profiler").join("min.json"), "förval").unwrap();
    urval_core::register::restore_with(&local, &snapshots(&cloud)[0], &set).unwrap();
    assert_eq!(fs::read_to_string(conf.join("koder.txt")).unwrap(), "a\tb");
    assert_eq!(fs::read_to_string(conf.join("profiler").join("min.json")).unwrap(), "egen");
    assert_eq!(fs::read_to_string(conf.join("profiler").join("min.json.före-återställning")).unwrap(), "förval");
}
