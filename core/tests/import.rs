//! Acceptanskriterier 1–6 i SPEC 8, mot det riktiga `fu`-programmet.
//! Korten är vanliga mappar med små JPEG-filer som har riktig EXIF. Utdragna kort, full disk och krascher
//! simuleras med felinjektion (FU_FAIL_SOURCE, FU_DISK_FULL_AFTER, FU_CRASH), eftersom VHDX-avbilder kräver administratör.
use urval_core::copy::{hash_file, Buf, PART_SUFFIX};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

// ---------- testdata ----------

fn put_ascii(data: &mut Vec<u8>, base: u32, s: &str) -> (u32, [u8; 4]) {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    let n = b.len() as u32;
    if n <= 4 {
        let mut v = [0u8; 4];
        v[..b.len()].copy_from_slice(&b);
        return (n, v);
    }
    let off = base + data.len() as u32;
    data.extend(b);
    if data.len() % 2 == 1 {
        data.push(0);
    }
    (n, off.to_le_bytes())
}

/// Minimal TIFF/EXIF: IFD0 (Make, Model, ExifIFD) och Exif-IFD (DateTimeOriginal, SubSecTimeOriginal, BodySerialNumber).
fn tiff(make: &str, model: &str, time: &str, subsec: &str, serial: &str) -> Vec<u8> {
    const BASE: u32 = 8 + 42 + 42;
    let mut data = vec![];
    let entry = |out: &mut Vec<u8>, tag: u16, s: &str, data: &mut Vec<u8>| {
        let (n, v) = put_ascii(data, BASE, s);
        out.extend(tag.to_le_bytes());
        out.extend(2u16.to_le_bytes());
        out.extend(n.to_le_bytes());
        out.extend(v);
    };
    let mut t = b"II*\0".to_vec();
    t.extend(8u32.to_le_bytes());
    t.extend(3u16.to_le_bytes());
    entry(&mut t, 0x010F, make, &mut data);
    entry(&mut t, 0x0110, model, &mut data);
    t.extend(0x8769u16.to_le_bytes());
    t.extend(4u16.to_le_bytes());
    t.extend(1u32.to_le_bytes());
    t.extend(50u32.to_le_bytes());
    t.extend(0u32.to_le_bytes());
    t.extend(3u16.to_le_bytes());
    entry(&mut t, 0x9003, time, &mut data);
    entry(&mut t, 0x9291, subsec, &mut data);
    entry(&mut t, 0xA431, serial, &mut data);
    t.extend(0u32.to_le_bytes());
    assert_eq!(t.len() as u32, BASE);
    t.extend(data);
    t
}

fn jpeg(exif: Option<Vec<u8>>, payload: &[u8]) -> Vec<u8> {
    let mut j = vec![0xFF, 0xD8];
    if let Some(t) = exif {
        j.extend([0xFF, 0xE1]);
        j.extend(((2 + 6 + t.len()) as u16).to_be_bytes());
        j.extend(b"Exif\0\0");
        j.extend(t);
    }
    j.extend([0xFF, 0xFE]);
    j.extend(((2 + payload.len()) as u16).to_be_bytes());
    j.extend(payload);
    j.extend([0xFF, 0xD9]);
    j
}

struct Cam {
    make: &'static str,
    model: &'static str,
    serial: &'static str,
    prefix: &'static str,
}
const CANON: Cam = Cam { make: "Canon", model: "EOS R5", serial: "A1", prefix: "IMG_" };
const SONY: Cam = Cam { make: "SONY", model: "ILCE-1", serial: "B2", prefix: "DSC0" };

/// Ett "kort" med `n` bilder, tagna kl. 12:00:00 + start + 2·k sekunder.
fn card(root: &Path, cam: &Cam, n: usize, start: u32) -> Vec<String> {
    let dir = root.join("DCIM").join("100CAM");
    fs::create_dir_all(&dir).unwrap();
    (0..n)
        .map(|k| {
            let s = start + 2 * k as u32;
            let time = format!("2026:06:14 12:{:02}:{:02}", s / 60, s % 60);
            let name = format!("{}{:04}.JPG", cam.prefix, k + 1);
            let payload = format!("{} {} bild {k} {}", cam.make, cam.serial, "x".repeat(1000 + k * 37));
            fs::write(dir.join(&name), jpeg(Some(tiff(cam.make, cam.model, &time, "25", cam.serial)), payload.as_bytes())).unwrap();
            name
        })
        .collect()
}

struct Tmp(PathBuf);
impl Tmp {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("fu-test-{name}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    fn join(&self, s: &str) -> PathBuf {
        self.0.join(s)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

// ---------- hjälpare ----------

fn fu(args: &[&Path], cmd: &str, env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_fu"));
    c.arg(cmd).args(args);
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().unwrap()
}

fn import(job: &Path, cards: &[&Path], env: &[(&str, &str)]) -> Output {
    let mut a = vec![job];
    a.extend(cards);
    fu(&a, "import", env)
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// Namnen i tidslinjen, i jobbets ordning.
fn timeline(job: &Path) -> Vec<(String, String)> {
    let o = fu(&[job], "list", &[]);
    assert!(o.status.success(), "{}", text(&o));
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            (f[2].to_string(), f[3].to_string())
        })
        .collect()
}

fn dest_files(job: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(job).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n != ".urval").collect();
    v.sort();
    v
}

/// Allt i jobbet är importerat, verifierat och utan dubbletter eller kvarlämnade .part-filer.
fn assert_complete(job: &Path, expected_files: usize) {
    let files = dest_files(job);
    assert!(files.iter().all(|f| !f.ends_with(PART_SUFFIX)), "kvarlämnad .part: {files:?}");
    assert_eq!(files.len(), expected_files, "fel antal filer i jobbet: {files:?}");
    let tl = timeline(job);
    assert!(tl.iter().all(|(_, s)| s == "committed"), "inte allt klart: {tl:?}");
    let v = fu(&[job], "verify", &[]);
    assert!(v.status.success(), "{}", text(&v));
}

fn interleaved(a: &[String], b: &[String]) -> Vec<String> {
    a.iter().zip(b).flat_map(|(x, y)| [x.clone(), y.clone()]).collect()
}

// ---------- kriterier ----------

#[test]
fn two_cards_in_parallel_are_verified_and_in_capture_order() {
    let t = Tmp::new("par");
    let (a, b, job) = (t.join("kortA"), t.join("kortB"), t.join("jobb"));
    let na = card(&a, &CANON, 20, 0);
    let nb = card(&b, &SONY, 20, 1);
    let o = import(&job, &[&a, &b], &[]);
    assert!(o.status.success(), "{}", text(&o));
    assert_complete(&job, 40);
    let names: Vec<String> = timeline(&job).into_iter().map(|(n, _)| n).collect();
    assert_eq!(names, interleaved(&na, &nb));
    let mut buf = Buf::new();
    for n in &na {
        let src = hash_file(&a.join("DCIM/100CAM").join(n), &mut buf, false).unwrap();
        assert_eq!(src, hash_file(&job.join(n), &mut buf, false).unwrap(), "{n}");
    }
}

#[test]
fn crash_at_every_step_then_resume_gives_complete_job_without_duplicates() {
    for step in ["copied", "synced", "verified", "linked", "committed"] {
        for n in [1, 6] {
            let t = Tmp::new("crash");
            let (a, b, job) = (t.join("kortA"), t.join("kortB"), t.join("jobb"));
            card(&a, &CANON, 8, 0);
            card(&b, &SONY, 8, 1);
            let spec = format!("{n}:{step}");
            let o = import(&job, &[&a, &b], &[("FU_CRASH", spec.as_str())]);
            assert!(!o.status.success(), "kraschen {spec} inträffade inte: {}", text(&o));
            let o = import(&job, &[&a, &b], &[]);
            assert!(o.status.success(), "återupptagning efter {spec}: {}", text(&o));
            assert_complete(&job, 16);
        }
    }
}

#[test]
fn same_names_get_suffix_and_existing_file_is_never_overwritten() {
    let t = Tmp::new("names");
    let (a, b, job) = (t.join("kortA"), t.join("kortB"), t.join("jobb"));
    card(&a, &CANON, 5, 0);
    let other = Cam { prefix: "IMG_", ..SONY };
    card(&b, &other, 5, 1);
    fs::create_dir_all(&job).unwrap();
    let foreign = "en annan fil som redan låg i jobbmappen".as_bytes();
    fs::write(job.join("IMG_0003.JPG"), foreign).unwrap();
    let o = import(&job, &[&a, &b], &[]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(fs::read(job.join("IMG_0003.JPG")).unwrap(), foreign, "befintlig fil skrevs över");
    let files = dest_files(&job);
    assert_eq!(files.len(), 11, "{files:?}");
    assert!(files.contains(&"IMG_0001-1.JPG".to_string()), "{files:?}");
    let v = fu(&[&job], "verify", &[]);
    assert!(v.status.success(), "{}", text(&v));
}

#[test]
fn reimport_and_identical_file_already_present_copy_nothing_again() {
    let t = Tmp::new("again");
    let (a, job) = (t.join("kortA"), t.join("jobb"));
    let na = card(&a, &CANON, 6, 0);
    fs::create_dir_all(&job).unwrap();
    fs::copy(a.join("DCIM/100CAM").join(&na[2]), job.join(&na[2])).unwrap();
    for _ in 0..2 {
        let o = import(&job, &[&a], &[]);
        assert!(o.status.success(), "{}", text(&o));
        assert_complete(&job, 6);
    }
}

#[test]
fn order_is_the_same_whatever_order_the_cards_are_imported_in() {
    let t = Tmp::new("order");
    let (a, b) = (t.join("kortA"), t.join("kortB"));
    card(&a, &CANON, 10, 0);
    card(&b, &SONY, 10, 1);
    let (j1, j2, j3) = (t.join("j1"), t.join("j2"), t.join("j3"));
    assert!(import(&j1, &[&a, &b], &[]).status.success());
    assert!(import(&j2, &[&b], &[]).status.success());
    assert!(import(&j2, &[&a], &[]).status.success());
    assert!(!import(&j3, &[&a, &b], &[("FU_CRASH", "7:linked")]).status.success());
    assert!(import(&j3, &[&b, &a], &[]).status.success());
    let (l1, l2, l3) = (timeline(&j1), timeline(&j2), timeline(&j3));
    assert_eq!(l1, l2);
    assert_eq!(l1, l3);
}

#[test]
fn card_removed_midway_stops_only_that_card_and_resumes_later() {
    let t = Tmp::new("removed");
    let (a, b, job) = (t.join("kortA"), t.join("kortB"), t.join("jobb"));
    card(&a, &CANON, 12, 0);
    card(&b, &SONY, 12, 1);
    let o = import(&job, &[&a, &b], &[("FU_FAIL_SOURCE", "kortA:5")]);
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    let out = text(&o);
    let line_a = out.lines().find(|l| l.contains("kortA")).unwrap();
    let line_b = out.lines().find(|l| l.contains("kortB")).unwrap();
    assert!(line_a.starts_with("disconnected") && line_a.contains("klara     5"), "{out}");
    assert!(line_b.starts_with("done") && line_b.contains("klara    12"), "{out}");
    let o = import(&job, &[&a, &b], &[]);
    assert!(o.status.success(), "{}", text(&o));
    assert_complete(&job, 24);
}

#[test]
fn full_disk_pauses_without_half_files_and_resumes() {
    let t = Tmp::new("full");
    let (a, b, job) = (t.join("kortA"), t.join("kortB"), t.join("jobb"));
    card(&a, &CANON, 10, 0);
    card(&b, &SONY, 10, 1);
    let o = import(&job, &[&a, &b], &[("FU_DISK_FULL_AFTER", "7")]);
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(text(&o).lines().all(|l| l.starts_with("paused")), "{}", text(&o));
    let files = dest_files(&job);
    assert!(files.len() <= 8 && files.iter().all(|f| !f.ends_with(PART_SUFFIX)), "{files:?}");
    let v = fu(&[&job], "verify", &[]);
    assert!(v.status.success(), "det som hann bli klart ska vara verifierat: {}", text(&v));
    let o = import(&job, &[&a, &b], &[]);
    assert!(o.status.success(), "{}", text(&o));
    assert_complete(&job, 20);
}

#[test]
fn clock_offset_reorders_timeline_without_touching_files() {
    let t = Tmp::new("offset");
    let (a, b, job) = (t.join("kortA"), t.join("kortB"), t.join("jobb"));
    let na = card(&a, &CANON, 4, 0);
    let nb = card(&b, &SONY, 4, 1);
    assert!(import(&job, &[&a, &b], &[]).status.success());
    let before: Vec<_> = dest_files(&job).iter().map(|f| (f.clone(), fs::read(job.join(f)).unwrap(), fs::metadata(job.join(f)).unwrap().modified().unwrap())).collect();
    let cams = String::from_utf8_lossy(&fu(&[&job], "cameras", &[]).stdout).to_string();
    let canon = cams.lines().find(|l| l.ends_with("Canon EOS R5 A1")).unwrap().split('\t').next().unwrap().to_string();
    // Canon +1,5 s: A_k (2k s) hamnar mellan B_k (2k+1 s) och B_k+1 (2k+3 s).
    let o = Command::new(env!("CARGO_BIN_EXE_fu")).args(["offset", job.to_str().unwrap(), &canon, "1500"]).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    let names: Vec<String> = timeline(&job).into_iter().map(|(n, _)| n).collect();
    assert_eq!(names, interleaved(&nb, &na));
    let after: Vec<_> = dest_files(&job).iter().map(|f| (f.clone(), fs::read(job.join(f)).unwrap(), fs::metadata(job.join(f)).unwrap().modified().unwrap())).collect();
    assert!(before == after, "filer ändrades av klockkorrigeringen");
}

#[test]
fn same_body_with_different_make_case_is_one_camera() {
    let t = Tmp::new("case");
    let (a, b, job) = (t.join("kortA"), t.join("kortB"), t.join("jobb"));
    card(&a, &Cam { make: "FUJIFILM", model: "X100S", serial: "F9", prefix: "DSCF" }, 2, 0);
    card(&b, &Cam { make: "Fujifilm", model: "X100S", serial: "F9", prefix: "DSCG" }, 2, 1);
    assert!(import(&job, &[&a, &b], &[]).status.success());
    let cams = String::from_utf8_lossy(&fu(&[&job], "cameras", &[]).stdout).to_string();
    assert_eq!(cams.lines().count(), 1, "{cams}");
    assert!(cams.contains("4 filer"), "{cams}");
}

#[test]
fn marks_are_saved_in_catalog_and_validated() {
    use urval_core::{db, query};
    let t = Tmp::new("marks");
    let (a, job) = (t.join("kortA"), t.join("jobb"));
    card(&a, &CANON, 4, 0);
    assert!(import(&job, &[&a], &[]).status.success());
    let mut c = db::open(&job).unwrap();
    let ids: Vec<i64> = query::photos(&c).unwrap().iter().map(|p| p.id).collect();
    assert_eq!(query::set_marks(&mut c, &ids[..3], Some(4), None, Some("pick")).unwrap(), 3);
    assert_eq!(query::set_marks(&mut c, &ids[1..2], None, Some("red"), None).unwrap(), 1);
    assert!(query::set_marks(&mut c, &ids, Some(9), None, None).is_err());
    assert!(query::set_marks(&mut c, &ids, None, Some("rosa"), None).is_err());
    drop(c);
    let p = query::photos(&db::open(&job).unwrap()).unwrap();
    let marks: Vec<(i64, &str, &str)> = p.iter().map(|p| (p.rating, p.color.as_str(), p.flag.as_str())).collect();
    assert_eq!(marks, [(4, "", "pick"), (4, "red", "pick"), (4, "", "pick"), (0, "", "")]);
}

#[test]
fn file_without_exif_time_is_marked_estimated() {
    let t = Tmp::new("noexif");
    let (a, job) = (t.join("kortA"), t.join("jobb"));
    fs::create_dir_all(&a).unwrap();
    fs::write(a.join("utan.jpg"), jpeg(None, b"ingen exif")).unwrap();
    assert!(import(&job, &[&a], &[]).status.success());
    let o = fu(&[&job], "list", &[]);
    assert!(String::from_utf8_lossy(&o.stdout).lines().next().unwrap().contains(" ~\t"), "{}", text(&o));
}

#[test]
fn plain_folder_opens_in_place_without_copying_and_follows_changes() {
    use urval_core::{db, import, query};
    let t = Tmp::new("adopt");
    let dir = t.join("mapp");
    let names = card(&dir, &CANON, 3, 0);
    let sub = dir.join("DCIM").join("100CAM");
    assert_eq!(import::adopt(&dir).unwrap(), Some(3));
    let c = db::open(&dir).unwrap();
    let items = query::items(&c, &dir).unwrap();
    assert_eq!(items.iter().map(|i| i.path.clone()).collect::<Vec<_>>(), names.iter().map(|n| sub.join(n)).collect::<Vec<_>>(), "filerna ska användas där de ligger");
    assert!(items.iter().all(|i| !i.content.is_empty()));
    let mut c = c;
    query::set_marks(&mut c, &[items[0].id], Some(5), None, Some("pick")).unwrap();
    drop(c);

    // Ny fil, ändrad fil och borttagen fil; märkningen på den ändrade ska finnas kvar.
    fs::write(sub.join("NY.JPG"), jpeg(None, b"ny")).unwrap();
    fs::write(sub.join("IMG_0002.xmp"), b"<x:xmpmeta/>").unwrap(); // sidecar, ingen egen bild
    fs::write(sub.join(&names[0]), jpeg(None, b"redigerad")).unwrap();
    fs::remove_file(sub.join(&names[2])).unwrap();
    assert_eq!(import::adopt(&dir).unwrap(), Some(1));
    let c = db::open(&dir).unwrap();
    let after = query::items(&c, &dir).unwrap();
    assert_eq!(after.len(), 3);
    assert!(!after.iter().any(|i| i.path.ends_with(&names[2])));
    let first = after.iter().find(|i| i.id == items[0].id).unwrap();
    assert_ne!(first.content, items[0].content, "ändrad fil ska få ny cachenyckel");
    let p = query::photos(&c).unwrap();
    assert_eq!(p.iter().find(|p| p.id == items[0].id).map(|p| (p.rating, p.flag.as_str())), Some((5, "pick")));
    drop(c);
    fs::write(sub.join(&names[2]), b"tillbaka").unwrap();
    assert_eq!(import::adopt(&dir).unwrap(), Some(0));
    assert_eq!(query::items(&db::open(&dir).unwrap(), &dir).unwrap().len(), 4);
    let v = fu(&[&dir], "verify", &[]);
    assert!(v.status.success(), "{}", text(&v));
}

#[test]
fn imported_job_is_not_adopted_again() {
    use urval_core::import;
    let t = Tmp::new("noadopt");
    let (a, job) = (t.join("kortA"), t.join("jobb"));
    card(&a, &CANON, 3, 0);
    assert!(import(&job, &[&a], &[]).status.success());
    assert_eq!(import::adopt(&job).unwrap(), None);
    assert_complete(&job, 3);
}

/// Filer som bara finns i molnet (OneDrive "endast online") laddas aldrig ner i tysthet: öppningen av en mapp och
/// importen hoppar över dem och säger det. Simuleras med attributet Offline (attrib +O); hoppas över om det inte går.
#[test]
fn cloud_only_files_are_skipped_and_reported_not_downloaded() {
    use urval_core::import;
    let t = Tmp::new("cloud");
    let dir = t.join("mapp");
    let names = card(&dir, &CANON, 3, 0);
    let sub = dir.join("DCIM").join("100CAM");
    let online = sub.join(&names[1]);
    if !std::process::Command::new("attrib").arg("+O").arg(&online).status().is_ok_and(|s| s.success()) {
        eprintln!("attrib +O gick inte, testet hoppas över");
        return;
    }
    assert_eq!(import::cloud_only(&dir), [online.clone()]);
    assert_eq!(import::adopt(&dir).unwrap(), Some(2), "molnfilen ska inte registreras");
    let job = t.join("jobb");
    let o = import(&job, &[&dir], &[]);
    assert!(text(&o).contains("1 filer finns bara i molnet"), "{}", text(&o));
    assert_eq!(dest_files(&job).len(), 2);
    std::process::Command::new("attrib").arg("-O").arg(&online).status().unwrap();
}

#[test]
fn folder_opened_before_the_rename_keeps_its_catalog() {
    use urval_core::{db, import, query};
    let t = Tmp::new("gammalt-namn");
    let dir = t.join("mapp");
    card(&dir, &CANON, 2, 0);
    assert_eq!(import::adopt(&dir).unwrap(), Some(2));
    let mut c = db::open(&dir).unwrap();
    let id = query::photos(&c).unwrap()[0].id;
    query::set_marks(&mut c, &[id], Some(4), None, Some("pick")).unwrap();
    drop(c);
    // Som ett jobb från tiden då katalogmappen hette .fotourval.
    fs::rename(dir.join(db::CATALOG_DIR), dir.join(".fotourval")).unwrap();

    assert_eq!(import::adopt(&dir).unwrap(), Some(0), "inget ska räknas som nytt");
    let c = db::open(&dir).unwrap();
    let p = query::photos(&c).unwrap();
    assert_eq!((p.len(), p[0].rating, p[0].flag.as_str()), (2, 4, "pick"), "märkningen ska följa med");
    assert!(!dir.join(".fotourval").exists() && dir.join(db::CATALOG_DIR).join("catalog.db").is_file());
}

#[test]
fn backup_gets_a_verified_second_copy_and_can_run_again() {
    let t = Tmp::new("backup");
    let (kort, job, bak) = (t.join("kort"), t.join("jobb"), t.join("backup"));
    card(&kort, &CANON, 3, 0);
    let o = import(&job, &[&kort, Path::new("--backup"), &bak], &[]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("3 kopierade"), "{}", text(&o));
    let files = |root: &Path| -> Vec<(String, Vec<u8>)> {
        let mut v = vec![];
        for e in walk(root) {
            if !e.to_string_lossy().contains(".urval") {
                v.push((e.strip_prefix(root).unwrap().to_string_lossy().into_owned(), fs::read(&e).unwrap()));
            }
        }
        v.sort();
        v
    };
    assert_eq!(files(&bak), files(&job), "säkerhetskopian ska ha samma filer med samma innehåll");
    let m = urval_core::import::mirror(&job, &bak).unwrap();
    assert_eq!((m.copied, m.present, m.errors.len()), (0, 3, 0), "en andra körning kopierar inget");
}

#[test]
fn backup_with_wrong_contents_and_same_size_is_not_counted_as_present() {
    let t = Tmp::new("backup-corrupt");
    let (kort, job, bak) = (t.join("kort"), t.join("jobb"), t.join("backup"));
    let files = card(&kort, &CANON, 1, 0);
    let o = import(&job, &[&kort, Path::new("--backup"), &bak], &[]);
    assert!(o.status.success(), "{}", text(&o));

    let backup = bak.join(&files[0]);
    let mut contents = fs::read(&backup).unwrap();
    let last = contents.len() - 1;
    contents[last] ^= 1;
    fs::write(&backup, &contents).unwrap();

    let m = urval_core::import::mirror(&job, &bak).unwrap();
    assert_eq!((m.copied, m.present, m.errors.len()), (0, 0, 1));
    assert_eq!(fs::read(backup).unwrap(), contents, "en befintlig backupfil skrivs inte över");
}

#[test]
fn mismatching_source_never_gets_a_final_backup_name() {
    let t = Tmp::new("backup-wrong-source");
    let (kort, job, bak) = (t.join("kort"), t.join("jobb"), t.join("backup"));
    let files = card(&kort, &CANON, 1, 0);
    let o = import(&job, &[&kort], &[]);
    assert!(o.status.success(), "{}", text(&o));

    let source = job.join(&files[0]);
    let mut contents = fs::read(&source).unwrap();
    contents[0] ^= 1;
    fs::write(source, &contents).unwrap();

    let m = urval_core::import::mirror(&job, &bak).unwrap();
    assert_eq!((m.copied, m.present, m.errors.len()), (0, 0, 1));
    assert_eq!(fs::read_dir(bak).unwrap().count(), 0);
}

#[test]
fn recovery_keeps_unrelated_files_with_import_temporary_suffix() {
    let t = Tmp::new("unrelated-part");
    let (kort, job) = (t.join("kort"), t.join("jobb"));
    let files = card(&kort, &CANON, 1, 0);
    let unrelated = job.join("anteckning.urval-part");
    let occupied = job.join(format!("{}{PART_SUFFIX}", files[0]));
    fs::create_dir_all(&job).unwrap();
    fs::write(&unrelated, b"anvandarens fil").unwrap();
    fs::write(&occupied, b"anvandarens andra fil").unwrap();

    let o = import(&job, &[&kort], &[]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(fs::read(unrelated).unwrap(), b"anvandarens fil");
    assert_eq!(fs::read(occupied).unwrap(), b"anvandarens andra fil");
    assert!(job.join(files[0].replace(".JPG", "-1.JPG")).is_file());
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    for e in fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() { out.extend(walk(&p)) } else { out.push(p) }
    }
    out
}

#[test]
fn track_log_places_photos_and_fills_only_empty_place_names() {
    use urval_core::{db, geo, import, query};
    let t = Tmp::new("gps");
    let dir = t.join("mapp");
    card(&dir, &CANON, 2, 0);
    assert_eq!(import::adopt(&dir).unwrap(), Some(2));
    let mut c = db::open(&dir).unwrap();
    let ids: Vec<i64> = query::photos(&c).unwrap().iter().map(|p| p.id).collect();
    let t0: i64 = c.query_row("SELECT MIN(capture_ns) FROM file", [], |r| r.get(0)).unwrap();
    // Kameran gick i UTC+1: spårets tider (UTC) ligger en timme före bildernas.
    let utc0 = t0 - 3_600_000_000_000;
    let pts = vec![(utc0 - 10_000_000_000, 57.70, 11.96), (utc0 + 600_000_000_000, 57.80, 12.00)];
    assert_eq!(geo::geotag(&mut c, &ids, &pts, 3600, 900).unwrap(), (2, 0));
    let lat: String = c.query_row("SELECT gps_lat FROM file WHERE id = ?1", [ids[0]], |r| r.get(0)).unwrap();
    assert!(lat.starts_with("57.70"), "{lat}");
    assert_eq!(geo::geotag(&mut c, &ids, &pts, 0, 900).unwrap(), (0, 2), "fel tidszon: utanför spåret");

    query::set_text(&mut c, &[ids[1]], "city", "Kungälv").unwrap();
    let mut calls = 0;
    let mut lookup = |_: f64, _: f64| {
        calls += 1;
        Ok(("Göteborg".to_string(), "Västra Götaland".to_string(), "Sverige".to_string(), "SE".to_string()))
    };
    assert_eq!(geo::place_names(&mut c, &ids, &mut lookup).unwrap(), (2, vec![]));
    assert_eq!(calls, 1, "närliggande bilder delar ett uppslag");
    let place = |id: i64| c.query_row("SELECT city, country, country_code, xmp_dirty FROM file WHERE id = ?1", [id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?))).unwrap();
    assert_eq!(place(ids[0]), ("Göteborg".into(), "Sverige".into(), "SE".into(), 1));
    assert_eq!(place(ids[1]).0, "Kungälv", "ifyllda fält skrivs inte över");
}
