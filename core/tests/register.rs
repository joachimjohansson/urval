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
