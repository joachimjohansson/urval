//! Dubblettsökningen med riktiga JPEG-filer: exakt kopia, mindre kopia med samma EXIF, ljusare kopia och en annan bild.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use urval_core::duplicates::{scan, Candidate, Kind};
use urval_core::{exiftool, preview};

fn scene(w: u32, h: u32, seed: u32, lift: u8) -> Vec<u8> {
    (0..w * h).flat_map(|i| {
        let (x, y) = (i % w * 64 / w, i / w * 64 / h);
        let v = ((x * 3 + y * 5 + seed * 17) % 200) as u8;
        [v.saturating_add(lift), (x * 4) as u8, (y * 4) as u8]
    }).collect()
}

fn names(groups: &[urval_core::duplicates::Group]) -> Vec<Vec<String>> {
    let mut v: Vec<Vec<String>> = groups.iter().map(|g| { let mut n: Vec<String> = g.members.iter().map(|m| m.name.clone()).collect(); n.sort(); n }).collect();
    v.sort();
    v
}

#[test]
fn finds_exact_exif_and_visual_duplicates_in_real_files() {
    let Some(et) = exiftool::find() else { eprintln!("ExifTool saknas, testet hoppas över"); return };
    let dir: PathBuf = std::env::temp_dir().join(format!("urval-dups-it-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let write = |name: &str, rgb: &[u8], w, h| std::fs::write(dir.join(name), preview::encode_rgb(rgb, w, h, 92).unwrap()).unwrap();
    write("a.jpg", &scene(1200, 800, 1, 0), 1200, 800);
    let tag = |file: &str, args: &[&str]| {
        let o = Command::new(&et).args(args).arg("-overwrite_original").arg(dir.join(file)).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    tag("a.jpg", &["-Make=Nikon", "-Model=Z 8", "-DateTimeOriginal=2026:11:28 14:03:22", "-SubSecTimeOriginal=41", "-ISO=800", "-FNumber=2.8", "-ExposureTime=1/500", "-FocalLength=85"]);
    std::fs::copy(dir.join("a.jpg"), dir.join("b-kopia.jpg")).unwrap();
    write("c-mindre.jpg", &scene(600, 400, 1, 0), 600, 400);
    let src = dir.join("a.jpg");
    tag("c-mindre.jpg", &["-TagsFromFile", src.to_str().unwrap(), "-exif:all"]);
    write("d-ljusare.jpg", &scene(1200, 800, 1, 12), 1200, 800);
    write("e-annan.jpg", &scene(1200, 800, 7, 0), 1200, 800);

    let files = ["a.jpg", "b-kopia.jpg", "c-mindre.jpg", "d-ljusare.jpg", "e-annan.jpg"];
    let candidates: Vec<Candidate> = files.iter().enumerate().map(|(i, n)| Candidate { image_id: i as i64 + 1, path: dir.join(n), label: n.to_string() }).collect();
    let run = |kind| scan(&candidates, kind, &AtomicBool::new(false), &|_, _| {}).unwrap();

    assert_eq!(names(&run(Kind::Exact).groups), [vec!["a.jpg", "b-kopia.jpg"]]);
    let exif = names(&run(Kind::Exif).groups);
    assert_eq!(exif.len(), 1, "{exif:?}");
    assert!(exif[0].contains(&"c-mindre.jpg".to_string()) && exif[0].len() == 3, "samma EXIF med olika storlek: {exif:?}");
    let visual = names(&run(Kind::Visual).groups);
    assert_eq!(visual, [vec!["a.jpg", "b-kopia.jpg", "c-mindre.jpg", "d-ljusare.jpg"]], "e-annan.jpg ska inte vara med");
    let _ = std::fs::remove_dir_all(Path::new(&dir));
}
