use std::fs::{self, File, FileTimes};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use urval_core::{db, import, query};

const TEMPLATE: &str = "{jobb}-{datum:YYMMDD}-{löpnr:3}";

fn write(dir: &Path, name: &str, data: &[u8], seconds_after_midnight: u64) {
    let mut file = File::create(dir.join(name)).unwrap();
    file.write_all(data).unwrap();
    let time = UNIX_EPOCH + Duration::from_secs(1_704_067_200 + seconds_after_midnight);
    file.set_times(FileTimes::new().set_modified(time)).unwrap();
}

#[test]
fn plans_capture_order_and_resumes_with_the_same_filenames() {
    let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let parent = std::env::temp_dir().join(format!("urval-named-import-{}-{unique}", std::process::id()));
    let (a, b, away, job) = (parent.join("card-a"), parent.join("card-b"), parent.join("away"), parent.join("job"));
    for dir in [&a, &b, &job] {
        fs::create_dir_all(dir).unwrap();
    }
    write(&job, "Jobb-240101-001.NEF", b"existing", 0);
    write(&a, "DSC_0420.NEF", b"raw first", 9);
    write(&a, "DSC_0420.JPG", b"jpeg first", 11);
    write(&a, "DSC_0420.xmp", b"raw sidecar", 17);
    write(&a, "DSC_0420.JPG.xmp", b"jpeg sidecar", 17);
    write(&b, "DSC_0420.JPG", b"jpeg second", 10);
    let sources = [b.clone(), a.clone()];
    let preview = import::preview_named(&job, &sources, "Jobb", TEMPLATE).unwrap();
    assert_eq!(preview.files, 5);
    assert_eq!(preview.examples, ["Jobb-240101-002.JPG", "Jobb-240101-002.NEF", "Jobb-240101-003.JPG"]);
    assert!(!job.join(db::CATALOG_DIR).exists());

    let interrupted = import::run_named(&job, &sources, "Jobb", TEMPLATE, &|_, _, source, done, _| {
        if source.ends_with("card-a") && done == 1 {
            fs::rename(&a, &away).unwrap();
        }
    }).unwrap();
    assert_eq!((interrupted.imported, interrupted.pending), (2, 3));
    fs::rename(&away, &a).unwrap();

    let resumed = import::run_named(&job, &sources, "Ett annat namn", TEMPLATE, &|_, _, _, _, _| {}).unwrap();
    assert_eq!((resumed.imported, resumed.duplicates, resumed.failed, resumed.pending), (3, 2, 0, 0));
    assert_eq!(fs::read(job.join("Jobb-240101-001.NEF")).unwrap(), b"existing");
    assert_eq!(fs::read(job.join("Jobb-240101-002.NEF")).unwrap(), b"raw first");
    assert_eq!(fs::read(job.join("Jobb-240101-002.JPG")).unwrap(), b"jpeg first");
    assert_eq!(fs::read(job.join("Jobb-240101-002.xmp")).unwrap(), b"raw sidecar");
    assert_eq!(fs::read(job.join("Jobb-240101-002.JPG.xmp")).unwrap(), b"jpeg sidecar");
    assert_eq!(fs::read(job.join("Jobb-240101-003.JPG")).unwrap(), b"jpeg second");
    assert_eq!(fs::read(a.join("DSC_0420.NEF")).unwrap(), b"raw first");

    let c = db::open(&job).unwrap();
    let photos = query::photos(&c).unwrap();
    assert_eq!(photos.len(), 3);
    assert!(photos.iter().any(|photo| photo.name == "Jobb-240101-002.JPG" && photo.pair == ["Jobb-240101-002.NEF"]));
    drop(c);
    assert_eq!(import::preview_named(&job, &sources, "Jobb", TEMPLATE).unwrap().files, 0);
    assert!(import::preview_named(&a.join("nested"), &[a.clone()], "Jobb", TEMPLATE).is_err());
    fs::remove_dir_all(parent).unwrap();
}
