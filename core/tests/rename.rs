//! Acceptanskriterium 7 (SPEC 8): namnbyte med förhandsgranskning, krockkontroll, journal, krasch och ångra.
//! Innehållet i varje fil kontrolleras med kontrollsumma, så att "rätt namn på fel fil" upptäcks.
use urval_core::copy::{hash_file, Buf};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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

/// Minimal TIFF med Make, Model, DateTimeOriginal och BodySerialNumber (som i tests/import.rs).
fn tiff(make: &str, model: &str, time: &str, serial: &str) -> Vec<u8> {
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
    entry(&mut t, 0x9291, "00", &mut data);
    entry(&mut t, 0xA431, serial, &mut data);
    t.extend(0u32.to_le_bytes());
    t.extend(data);
    t
}

fn jpeg(exif: Vec<u8>, payload: &str) -> Vec<u8> {
    let mut j = vec![0xFF, 0xD8, 0xFF, 0xE1];
    j.extend(((2 + 6 + exif.len()) as u16).to_be_bytes());
    j.extend(b"Exif\0\0");
    j.extend(exif);
    j.extend([0xFF, 0xFE]);
    j.extend(((2 + payload.len()) as u16).to_be_bytes());
    j.extend(payload.as_bytes());
    j.extend([0xFF, 0xD9]);
    j
}

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

fn tmp(name: &str) -> Tmp {
    let p = std::env::temp_dir().join(format!("fu-ren-{name}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(&p).unwrap();
    Tmp(p)
}

/// Kort med `n` bilder från ett kamerahus, tagna 2026-06-14 12:00:00 + start + 2·k s. `pair_at`: den bilden får även en .DNG.
fn card(root: &Path, make: &str, serial: &str, prefix: &str, n: usize, start: u32, pair_at: Option<usize>) {
    let dir = root.join("DCIM");
    fs::create_dir_all(&dir).unwrap();
    for k in 0..n {
        let s = start + 2 * k as u32;
        let ex = tiff(make, "Modell X", &format!("2026:06:14 12:{:02}:{:02}", s / 60, s % 60), serial);
        fs::write(dir.join(format!("{prefix}{:04}.JPG", k + 1)), jpeg(ex.clone(), &format!("{serial} jpg {k}"))).unwrap();
        if pair_at == Some(k) {
            let mut raw = ex;
            raw.extend(format!("{serial} raw {k}").as_bytes());
            fs::write(dir.join(format!("{prefix}{:04}.DNG", k + 1)), raw).unwrap();
        }
    }
}

fn fu(args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_fu"));
    c.args(args);
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().unwrap()
}

fn out(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn files(job: &Path) -> BTreeSet<String> {
    fs::read_dir(job).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n != ".urval").collect()
}

fn hashes(job: &Path) -> BTreeMap<String, String> {
    let mut b = Buf::new();
    files(job).into_iter().map(|n| (n.clone(), hash_file(&job.join(&n), &mut b, false).unwrap().0)).collect()
}

fn j(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn assert_verified(job: &Path) {
    let o = fu(&["verify", j(job)], &[]);
    assert!(o.status.success(), "katalogen och filerna stämmer inte överens: {}", out(&o));
}

/// Jobb med Canon (4 JPG, bild 3 även DNG) och Sony (4 JPG) omväxlande i tid, plus sidecars för paret.
fn two_cameras(t: &Tmp) -> PathBuf {
    let (a, b, job) = (t.0.join("kortA"), t.0.join("kortB"), t.0.join("Andersson"));
    card(&a, "Canon", "A1", "IMG_", 4, 0, Some(2));
    card(&b, "SONY", "B2", "DSC0", 4, 1, None);
    let o = fu(&["import", j(&job), j(&a), j(&b)], &[]);
    assert!(o.status.success(), "{}", out(&o));
    fs::write(job.join("IMG_0003.xmp"), "<x:xmpmeta raw/>").unwrap();
    fs::write(job.join("IMG_0003.JPG.xmp"), "<x:xmpmeta jpg/>").unwrap();
    job
}

#[test]
fn numbers_follow_the_timeline_pairs_share_a_number_and_sidecars_follow() {
    let t = tmp("plan");
    let job = two_cameras(&t);
    let before = hashes(&job);
    let o = fu(&["rename", j(&job), "{datum}_{jobb}_{löpnr:3}"], &[]);
    assert!(o.status.success() && out(&o).contains("8 bild-enheter, 11 flyttar"), "{}", out(&o));
    assert_eq!(files(&job), before.keys().cloned().collect(), "förhandsgranskningen får inte ändra något");
    let o = fu(&["rename", j(&job), "{datum}_{jobb}_{löpnr:3}", "--run"], &[]);
    assert!(o.status.success(), "{}", out(&o));
    let n = |k: u32, e: &str| format!("20260614_Andersson_{k:03}.{e}");
    let expected: BTreeSet<String> = (1..=8).map(|k| n(k, "JPG")).chain([n(5, "DNG"), "20260614_Andersson_005.xmp".into(), n(5, "JPG.xmp")]).collect();
    assert_eq!(files(&job), expected);
    // Innehållet följer: Canon bild 3 (paret) är nr 5, Sony bild 1 är nr 2.
    let after = hashes(&job);
    assert_eq!(after[&n(5, "DNG")], before["IMG_0003.DNG"]);
    assert_eq!(after[&n(5, "JPG")], before["IMG_0003.JPG"]);
    assert_eq!(after[&n(2, "JPG")], before["DSC00001.JPG"]);
    assert_eq!(after["20260614_Andersson_005.xmp"], before["IMG_0003.xmp"]);
    assert_verified(&job);
    let o = fu(&["rename", j(&job), "{datum}_{jobb}_{löpnr:3}"], &[]);
    assert!(out(&o).contains("0 flyttar, 9 redan rätt namn"), "samma mall igen ska inte flytta något: {}", out(&o));
}

#[test]
fn problems_stop_the_run_and_nothing_changes() {
    let t = tmp("problems");
    let job = two_cameras(&t);
    fs::write(job.join("20260614_003.JPG"), "en annan fil").unwrap();
    let before = hashes(&job);
    for (tpl, why) in [("{datum}_{löpnr:3}", "finns redan"), ("{datum}", "skulle båda heta"), ("CON", "reserverat"), ("a:{löpnr}", "inte tillåtet")] {
        let o = fu(&["rename", j(&job), tpl, "--run"], &[]);
        assert_eq!(o.status.code(), Some(2), "{tpl}: {}", out(&o));
        assert!(out(&o).contains(why), "{tpl}: väntade \"{why}\": {}", out(&o));
        assert_eq!(hashes(&job), before, "{tpl}: något ändrades trots problem");
    }
}

/// Kedja: IMG_0001→IMG_0000, IMG_0002→IMG_0001 … där ett nytt namn är en annan fils gamla.
fn chain(t: &Tmp) -> (PathBuf, BTreeMap<String, String>) {
    let (a, job) = (t.0.join("kort"), t.0.join("jobb"));
    card(&a, "Canon", "A1", "IMG_", 4, 0, None);
    assert!(fu(&["import", j(&job), j(&a)], &[]).status.success());
    let h = hashes(&job);
    (job, h)
}

fn shifted(before: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    before.iter().map(|(n, h)| (format!("IMG_{:04}.JPG", n[4..8].parse::<u32>().unwrap() - 1), h.clone())).collect()
}

#[test]
fn crash_in_any_phase_can_be_resumed_or_rolled_back_with_every_file_under_the_right_name() {
    for point in ["a:2", "a:4", "b:1", "b:3", "catalog"] {
        for forward in [true, false] {
            let t = tmp("crash");
            let (job, before) = chain(&t);
            let o = fu(&["rename", j(&job), "IMG_{löpnr:4}", "--start", "0", "--run"], &[("FU_CRASH_RENAME", point)]);
            assert!(!o.status.success(), "{point}: kraschen inträffade inte: {}", out(&o));
            // Ett nytt namnbyte eller en XMP-synk får inte köras ovanpå det avbrutna.
            let o = fu(&["rename", j(&job), "x_{löpnr}", "--run"], &[]);
            assert!(!o.status.success() && out(&o).contains("avbröts"), "{point}: {}", out(&o));
            let o = fu(&["rename", j(&job), if forward { "--resume" } else { "--rollback" }], &[]);
            assert!(o.status.success(), "{point}: {}", out(&o));
            let want = if forward { shifted(&before) } else { before.clone() };
            assert_eq!(hashes(&job), want, "{point} {}: fel innehåll under något namn", if forward { "återupptaget" } else { "tillbakarullat" });
            assert_verified(&job);
        }
    }
}

#[test]
fn undo_restores_names_and_sidecars_and_can_itself_be_undone() {
    let t = tmp("undo");
    let job = two_cameras(&t);
    let before = hashes(&job);
    assert!(fu(&["rename", j(&job), "{löpnr:3}_{kamera}", "--run"], &[]).status.success());
    let renamed = hashes(&job);
    assert_ne!(renamed, before);
    let o = fu(&["rename", j(&job), "--undo"], &[]);
    assert!(o.status.success(), "{}", out(&o));
    assert_eq!(hashes(&job), before);
    assert_verified(&job);
    assert!(fu(&["rename", j(&job), "--undo"], &[]).status.success(), "ångra ångringen");
    assert_eq!(hashes(&job), renamed);
    assert_verified(&job);
}

#[test]
fn change_of_case_only_works_on_a_case_insensitive_file_system() {
    let t = tmp("case");
    let (job, before) = chain(&t);
    let o = fu(&["rename", j(&job), "img_{löpnr:4}", "--run"], &[]);
    assert!(o.status.success(), "{}", out(&o));
    let want: BTreeMap<String, String> = before.iter().map(|(n, h)| (n.replacen("IMG", "img", 1), h.clone())).collect();
    assert_eq!(hashes(&job), want);
    assert_verified(&job);
}

#[test]
fn refuses_while_an_import_is_unfinished() {
    let t = tmp("import");
    let (a, job) = (t.0.join("kort"), t.0.join("jobb"));
    card(&a, "Canon", "A1", "IMG_", 4, 0, None);
    assert!(!fu(&["import", j(&job), j(&a)], &[("FU_CRASH", "2:linked")]).status.success());
    let o = fu(&["rename", j(&job), "{löpnr}", "--run"], &[]);
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
    assert!(out(&o).contains("importen är inte klar"), "{}", out(&o));
}

/// RAW+JPEG är en bild i rutnätet, märkningen gäller båda filerna och original-exporten tar båda,
/// även när kamerans JPEG saknar serienummer (Fuji) och därför hamnar på ett annat kamerahus än RAW-filen.
#[test]
fn raw_plus_jpeg_is_one_photo_marked_and_exported_together_even_without_serial_in_jpeg() {
    use urval_core::{db, export, query};
    let t = tmp("pair");
    let (card, job) = (t.0.join("kort"), t.0.join("jobb"));
    fs::create_dir_all(&card).unwrap();
    let time = "2026:06:14 12:00:00";
    fs::write(card.join("DSCF0001.JPG"), jpeg(tiff("FUJIFILM", "X100S", time, ""), "jpg")).unwrap();
    let mut raw = tiff("FUJIFILM", "X100S", time, "F1");
    raw.extend(b"raw");
    fs::write(card.join("DSCF0001.DNG"), raw).unwrap();
    fs::write(card.join("DSCF0002.JPG"), jpeg(tiff("FUJIFILM", "X100S", "2026:06:14 12:00:05", ""), "ensam")).unwrap();
    assert!(fu(&["import", j(&job), j(&card)], &[]).status.success());

    let mut c = db::open(&job).unwrap();
    let p = query::photos(&c).unwrap();
    let names: Vec<(&str, Vec<String>)> = p.iter().map(|p| (p.name.as_str(), p.pair.clone())).collect();
    assert_eq!(names, [("DSCF0001.JPG", vec!["DSCF0001.DNG".to_string()]), ("DSCF0002.JPG", vec![])]);

    assert_eq!(query::set_marks(&mut c, &[p[0].id], Some(4), None, Some("pick")).unwrap(), 2, "märkningen ska gälla både JPG och DNG");
    let marked: Vec<(String, i64, String)> =
        c.prepare("SELECT name, rating, flag FROM file ORDER BY name").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(Result::unwrap).collect();
    assert_eq!(marked, [("DSCF0001.DNG".into(), 4, "pick".into()), ("DSCF0001.JPG".into(), 4, "pick".into()), ("DSCF0002.JPG".into(), 0, "".into())]);

    let sel = export::Selection { ids: Some(vec![p[0].id]), ..Default::default() };
    let plan = export::plan(&c, &job, &t.0.join("ut"), &sel, export::Mode::Original).unwrap();
    let mut out: Vec<&str> = plan.items.iter().map(|i| i.out.as_str()).collect();
    out.sort();
    assert_eq!(out, ["DSCF0001.DNG", "DSCF0001.JPG"]);
}

#[test]
fn a_single_image_can_be_renamed_with_its_pair_and_sidecars_and_nothing_else_moves() {
    use urval_core::rename::{execute, plan_with, Options};
    let t = tmp("one");
    let job = two_cameras(&t);
    let before = hashes(&job);
    let mut c = urval_core::db::open(&job).unwrap();
    let id: i64 = c.query_row("SELECT id FROM file WHERE dest_rel = 'IMG_0003.JPG'", [], |r| r.get(0)).unwrap();
    let opts = Options { only: Some(id), ..Default::default() };
    // Ett upptaget namn stoppar, och klamrar tolkas inte som mallfält.
    assert!(!plan_with(&c, &job, "IMG_0001", 0, &opts).unwrap().problems.is_empty());
    let plan = plan_with(&c, &job, "Sommar {2026}", 0, &opts).unwrap();
    execute(&mut c, &job, "Sommar {2026}", &plan).unwrap();
    let renamed = |n: &str| n.replace("IMG_0003", "Sommar {2026}");
    let expected: BTreeMap<String, String> = before.iter().map(|(n, h)| (renamed(n), h.clone())).collect();
    assert_eq!(hashes(&job), expected);
}

#[test]
fn a_single_rename_ignores_catalog_rows_for_files_in_subfolders() {
    use urval_core::rename::{execute, plan_with, Options};
    let t = tmp("one-sub");
    let job = two_cameras(&t);
    let mut c = urval_core::db::open(&job).unwrap();
    // Äldre kataloger kan ha rader för filer i undermappar (från när en mapp lästes in rekursivt).
    c.execute("UPDATE file SET dest_rel = 'under/' || dest_rel WHERE dest_rel = 'IMG_0001.JPG'", []).unwrap();
    let id: i64 = c.query_row("SELECT id FROM file WHERE dest_rel = 'IMG_0003.JPG'", [], |r| r.get(0)).unwrap();
    let opts = Options { only: Some(id), ..Default::default() };
    let plan = plan_with(&c, &job, "Nytt", 0, &opts).expect("andra bilders undermappar ska inte stoppa");
    assert!(plan.problems.is_empty(), "{:?}", plan.problems);
    execute(&mut c, &job, "Nytt", &plan).unwrap();
    assert!(job.join("Nytt.JPG").exists());
}

#[test]
fn a_subset_is_renamed_with_the_template_and_numbered_from_the_start() {
    use urval_core::rename::{execute, plan_with, Options};
    let t = tmp("subset");
    let job = two_cameras(&t);
    let mut c = urval_core::db::open(&job).unwrap();
    let ids: Vec<i64> = ["IMG_0003.JPG", "IMG_0001.JPG"].iter().map(|n| c.query_row("SELECT id FROM file WHERE dest_rel = ?1", [n], |r| r.get(0)).unwrap()).collect();
    let opts = Options { subset: Some(ids), ..Default::default() };
    let plan = plan_with(&c, &job, "Val_{löpnr:2}", 1, &opts).unwrap();
    assert!(plan.problems.is_empty(), "{:?}", plan.problems);
    assert_eq!(plan.assets, 2);
    execute(&mut c, &job, "Val_{löpnr:2}", &plan).unwrap();
    let names: Vec<String> = fs::read_dir(&job).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("Val_")).collect();
    let stems: std::collections::BTreeSet<&str> = names.iter().map(|n| n.split('.').next().unwrap()).collect();
    assert_eq!(stems.len(), 2, "{names:?}");
    assert!(names.iter().any(|n| n.starts_with("Val_01")) && names.iter().any(|n| n.starts_with("Val_02")), "{names:?}");
    assert!(job.join("IMG_0002.JPG").exists(), "omarkerade bilder ska ligga kvar");
}
