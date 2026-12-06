//! Kräver Adobe DNG Converter och exempelbilder: `cargo test --release --test dng_stale -- --ignored`.
//! Gamla "missing"-rader för DNG-namn får inte stoppa konverteringen, och en DNG som redan ligger i mappen
//! (men som katalogen inte känner till) slutförs utan ny konvertering.
use std::fs;
use urval_core::{db, dng, import, query};

#[test]
#[ignore]
fn stale_missing_rows_and_preplaced_dng() {
    let dir = std::env::temp_dir().join(format!("urval-dng-stale-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for e in fs::read_dir(r"C:\dev\fotourval\testjobb").unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("cr2"))).take(3) {
        fs::copy(e.path(), dir.join(e.file_name())).unwrap();
    }
    import::adopt_local(&dir).unwrap();
    let c = db::open(&dir).unwrap();
    let ids: Vec<i64> = query::photos(&c).unwrap().iter().map(|p| p.id).collect();
    let names: Vec<String> = c.prepare("SELECT dest_rel FROM file ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
    assert_eq!(names.len(), 3);
    let stop = std::sync::atomic::AtomicBool::new(false);

    // Första körningen gör alla tre; sedan återställs den första till läget efter en avbruten körning:
    // originalet tillbaka i mappen, katalograden pekar på originalet, DNG-filen kvar på disken.
    let r = dng::convert(&dir, &ids, dng::Options::default(), &stop, &|_| {}).unwrap();
    assert_eq!((r.converted, r.errors.len()), (3, 0), "{:?}", r.errors);
    let first = &names[0];
    let dng_rel = format!("{}.dng", first.rsplit_once('.').unwrap().0);
    fs::rename(dir.join(dng::ORIGINALS).join(first), dir.join(first)).unwrap();
    c.execute("UPDATE file SET dest_rel = ?1, name = ?1 WHERE dest_rel = ?2", urval_core::rusqlite::params![first, dng_rel]).unwrap();
    // En gammal rad för DNG-namnet från en tidigare konvertering, som reserverar namnet.
    c.execute(
        "INSERT INTO file (source_id, rel_path, name, size, mtime_ns, state, capture_ns, capture_estimated, dest_rel) SELECT source_id, 'old.dng', ?1, 1, 999, 'missing', 0, 0, ?1 FROM file LIMIT 1",
        [&dng_rel],
    )
    .unwrap();
    let ids: Vec<i64> = query::photos(&c).unwrap().iter().map(|p| p.id).collect();
    let r = dng::convert(&dir, &ids, dng::Options::default(), &stop, &|_| {}).unwrap();
    assert_eq!((r.converted, r.errors.len()), (1, 0), "{:?} {:?}", r.errors, r.skipped);
    assert!(dir.join(&dng_rel).is_file() && !dir.join(first).exists() && dir.join(dng::ORIGINALS).join(first).is_file());
    let rows: i64 = c.query_row("SELECT COUNT(*) FROM file WHERE dest_rel = ?1 AND state = 'committed'", [&dng_rel], |r| r.get(0)).unwrap();
    assert_eq!(rows, 1);
    drop(c);
    fs::remove_dir_all(&dir).unwrap();
}
