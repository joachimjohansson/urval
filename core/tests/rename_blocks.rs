//! Namnbyte med kund, projekt, kunddetektering, numrering per dag och filändelse (plan_with).
use std::fs::{self, File, FileTimes};
use std::time::{Duration, SystemTime};
use urval_core::{db, import, rename};

fn touch(dir: &std::path::Path, name: &str, day: u64) {
    let path = dir.join(name);
    fs::write(&path, name).unwrap();
    let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + day * 86_400);
    File::options().write(true).open(&path).unwrap().set_times(FileTimes::new().set_modified(t)).unwrap();
}

#[test]
fn client_project_restart_and_extension_case() {
    let dir = std::env::temp_dir().join(format!("urval-rename-blocks-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    touch(&dir, "Privat-070622-001.JPG", 0);
    touch(&dir, "IMG_2.JPG", 0);
    touch(&dir, "IMG_3.JPG", 1);
    import::adopt_local(&dir).unwrap();
    let c = db::open(&dir).unwrap();

    let opts = rename::Options {
        client: "GHP".into(),
        project: "Bröllop".into(),
        known_clients: vec!["Privat".into()],
        detect_clients: true,
        ext_case: "lower".into(),
        restart_numbering: true,
        only: None,
        subset: None,
    };
    let plan = rename::plan_with(&c, &dir, "{kund}-{projekt}-{datum:YYMMDD}-{löpnr:3}", 1, &opts).unwrap();
    assert!(plan.problems.is_empty(), "{:?}", plan.problems);
    let to: Vec<&str> = plan.moves.iter().map(|m| m.to.as_str()).collect();
    // Dag 1: kunden Privat hittas i originalnamnet, de andra får GHP; varje kund-och-dag börjar om på 001.
    assert_eq!(to.len(), 3, "{to:?}");
    assert!(to.iter().any(|n| n.starts_with("Privat-Bröllop-") && n.ends_with("-001.jpg")), "{to:?}");
    assert_eq!(to.iter().filter(|n| n.starts_with("GHP-Bröllop-") && n.ends_with("-001.jpg")).count(), 2, "{to:?}");

    // Utan omstart och utan kunder löper numren genom hela jobbet, och ändelsen behålls.
    let plain = rename::Options { client: "GHP".into(), ..Default::default() };
    let plan = rename::plan_with(&c, &dir, "{kund}-{löpnr:3}", 1, &plain).unwrap();
    let mut to: Vec<String> = plan.moves.iter().map(|m| m.to.clone()).collect();
    to.sort();
    assert_eq!(to, ["GHP-001.JPG", "GHP-002.JPG", "GHP-003.JPG"]);

    drop(c);
    fs::remove_dir_all(&dir).unwrap();
}
