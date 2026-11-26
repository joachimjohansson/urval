//! DNG-konvertering mot Adobe DNG Converter och en riktig RAW-fil. Testerna har inga RAW-filer, så det här körs
//! bara med `FU_TEST_RAW=<sökväg till en RAW-fil>` och när konverteraren och ExifTool finns; annars hoppas det över.
use fotourval_core::{db, dng, exiftool, import, query};
use std::fs;
use std::path::PathBuf;

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

#[test]
fn opened_folder_converts_to_dng_keeps_marks_and_moves_the_original_aside() {
    let (Some(raw), Some(_), Some(_)) = (std::env::var_os("FU_TEST_RAW").map(PathBuf::from), dng::find(), exiftool::find()) else {
        eprintln!("FU_TEST_RAW, Adobe DNG Converter eller ExifTool saknas, testet hoppas över");
        return;
    };
    let t = Tmp(std::env::temp_dir().join(format!("fu-dng-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())));
    let dir = t.0.join("mapp");
    fs::create_dir_all(&dir).unwrap();
    let name = raw.file_name().unwrap().to_string_lossy().into_owned();
    fs::copy(&raw, dir.join(&name)).unwrap();
    let original = fs::read(&raw).unwrap();
    assert_eq!(import::adopt(&dir).unwrap(), Some(1));
    let mut c = db::open(&dir).unwrap();
    let id = query::photos(&c).unwrap()[0].id;
    query::set_marks(&mut c, &[id], Some(4), Some("red"), Some("pick")).unwrap();
    drop(c);

    // Stoppad innan den börjat: ingenting konverteras och filen räknas som stoppad.
    let r = dng::convert(&dir, &[id], &std::sync::atomic::AtomicBool::new(true), &|_| {}).unwrap();
    assert_eq!((r.converted, r.stopped), (0, 1));
    assert!(dir.join(&name).is_file());

    let stop = std::sync::atomic::AtomicBool::new(false);
    assert_eq!(dng::plan(&dir, &[id]).unwrap(), (1, original.len() as u64));
    let r = dng::convert(&dir, &[id], &stop, &|_| {}).unwrap();
    assert_eq!((r.converted, r.errors.len()), (1, 0), "{:?}", r.errors);
    let stem = name.rsplit_once('.').unwrap().0;
    let dng_file = dir.join(format!("{stem}.dng"));
    assert!(dng_file.is_file());
    assert_eq!(fs::read(dir.join(dng::ORIGINALS).join(&name)).unwrap(), original, "originalet ska ligga orört i RAW-original");
    assert!(!dir.join(&name).exists());

    // Samma bild i katalogen, med märkningen, och nästa öppning hittar inget nytt (RAW-original räknas inte).
    assert_eq!(import::adopt(&dir).unwrap(), Some(0));
    let c = db::open(&dir).unwrap();
    let p = query::photos(&c).unwrap();
    assert_eq!(p.iter().map(|p| (p.id, p.name.clone(), p.rating, p.flag.clone())).collect::<Vec<_>>(), [(id, format!("{stem}.dng"), 4, "pick".to_string())]);
    let mut et = exiftool::ExifTool::start().unwrap();
    let o = et.run(&["-s3", "-Rating", "-Label", dng_file.to_str().unwrap()].map(String::from)).unwrap();
    assert_eq!(o.stdout.split_whitespace().collect::<Vec<_>>(), ["4", "Red"], "märkningen ska ligga i DNG-filen");

    // En andra körning gör inget.
    let r = dng::convert(&dir, &[id], &stop, &|_| {}).unwrap();
    assert_eq!((r.converted, r.errors.len()), (0, 0));
    assert_eq!(dng::plan(&dir, &[id]).unwrap(), (0, 0), "inget kvar att konvertera");
}
