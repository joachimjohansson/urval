use std::fs;
use std::path::{Path, PathBuf};
use urval_core::{db, import, query, xmp};

struct Tmp(PathBuf);

impl Tmp {
    fn new() -> Self {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("urval-folder-catalog-{}-{unique}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fixture(root: &Path, rel: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, [0xff, 0xd8, 0xff, 0xd9]).unwrap();
}

#[test]
fn discovers_and_catalogues_images_in_each_physical_folder() {
    let tmp = Tmp::new();
    let root = &tmp.0;
    for rel in ["main.jpg", "one/photo.jpg", "two/deep/photo.jpg", ".hidden/photo.jpg",
        "one/RAW-original/raw.dng", "RAW-original/another/photo.jpg", "sidecar/only.xmp"] {
        fixture(root, rel);
    }
    let expected = [root.clone(), root.join("one"), root.join("two/deep")];
    let folders = import::media_folders(root).unwrap();
    assert_eq!(folders, expected);
    assert!(!root.join(db::CATALOG_DIR).exists());
    for dir in &folders {
        assert_eq!(import::adopt_local(dir).unwrap(), Some(1));
        let items = query::items(&db::open(dir).unwrap(), dir).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].path.parent(), Some(dir.as_path()));
        assert!(dir.join(db::CATALOG_DIR).join("catalog.db").is_file());
    }
    for rel in ["two", ".hidden", "RAW-original", "one/RAW-original", "sidecar"] {
        assert!(!root.join(rel).join(db::CATALOG_DIR).exists());
    }
}

#[test]
fn adopts_old_root_marks_text_and_xmp_state_once() {
    let tmp = Tmp::new();
    let root = &tmp.0;
    fixture(root, "child/photo.jpg");
    let child = root.join("child");
    import::adopt(root).unwrap(); // äldre beteende
    let mut legacy = db::open(root).unwrap();
    let old_id = query::photos(&legacy).unwrap()[0].id;
    query::set_marks(&mut legacy, &[old_id], Some(5), Some("red"), Some("pick")).unwrap();
    query::set_text(&mut legacy, &[old_id], "caption", "Obearbetad text").unwrap();
    query::set_text(&mut legacy, &[old_id], "headline", "Nyhetsrubrik").unwrap();
    legacy.execute(
        "INSERT INTO xmp_state (file_id, sidecar, hash, size, mtime_ns, seen, base) VALUES (?1, 'child/photo.jpg.xmp', 'hash', 1, 2, '{}', '{}')",
        [old_id],
    ).unwrap();
    legacy.execute("INSERT INTO xmp_conflict VALUES (?1, 'caption', 'lokal', 'extern')", [old_id]).unwrap();

    assert_eq!(import::adopt_local(root).unwrap(), Some(0));
    assert!(query::photos(&legacy).unwrap().is_empty());
    assert_eq!(import::adopt_local(&child).unwrap(), Some(1));
    let mut local = db::open(&child).unwrap();
    let picture = query::photos(&local).unwrap().pop().unwrap();
    assert_eq!(picture.name, "photo.jpg");
    assert_eq!((picture.rating, picture.color.as_str(), picture.flag.as_str()), (5, "red", "pick"));
    assert_eq!(picture.caption, "Obearbetad text");
    assert_eq!(picture.news["headline"], "Nyhetsrubrik");
    assert_eq!(picture.conflicts, ["caption"]);
    let dirty: i64 = local.query_row("SELECT xmp_dirty FROM file WHERE id = ?1", [picture.id], |r| r.get(0)).unwrap();
    assert_eq!(dirty, 1);
    let sidecar: String = local.query_row("SELECT sidecar FROM xmp_state WHERE file_id = ?1", [picture.id], |r| r.get(0)).unwrap();
    assert_eq!(sidecar, xmp::sidecar_rel("photo.jpg"));

    query::set_marks(&mut local, &[picture.id], Some(0), None, None).unwrap();
    assert_eq!(import::adopt_local(&child).unwrap(), Some(0));
    assert_eq!(query::photos(&local).unwrap()[0].rating, 0);
}
