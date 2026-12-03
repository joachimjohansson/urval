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

/// En mapp med katalog som flyttats (t.ex. från en extern disk till D:) ska läsas på sin nya plats: märkningen följer
/// med och nya filer kommer med. Även en tom katalog från den gamla platsen ska fungera.
#[test]
fn a_moved_folder_keeps_its_marks_and_finds_new_files() {
    let tmp = Tmp::new();
    let (old, new) = (tmp.0.join("E-disk").join("2018-10-03"), tmp.0.join("D-disk").join("2018-10-03"));
    fixture(&old, "a.jpg");
    fixture(&old, "b.jpg");
    assert_eq!(import::adopt_local(&old).unwrap(), Some(2));
    let mut c = db::open(&old).unwrap();
    let a = query::photos(&c).unwrap().into_iter().find(|p| p.name == "a.jpg").unwrap().id;
    query::set_marks(&mut c, &[a], Some(4), None, None).unwrap();
    drop(c);
    fs::create_dir_all(new.parent().unwrap()).unwrap();
    fs::rename(&old, &new).unwrap();
    fixture(&new, "c.jpg");
    assert_eq!(import::adopt_local(&new).unwrap(), Some(1), "den nya filen ska komma med");
    let photos = query::photos(&db::open(&new).unwrap()).unwrap();
    let names: Vec<_> = photos.iter().map(|p| (p.name.as_str(), p.rating)).collect();
    assert_eq!(names.len(), 3, "{names:?}");
    assert!(names.contains(&("a.jpg", 4)), "betyget ska följa med: {names:?}");

    // Tom katalog vars källa är en annan plats (mappen öppnades men lästes aldrig klart där).
    let empty = tmp.0.join("D-disk").join("2018-10-04");
    fixture(&empty, "x.jpg");
    let c = db::open(&empty).unwrap();
    c.execute("INSERT INTO source (volume, root, path) VALUES ('GAMMAL', '\\2018-10-04', 'E:\\2018-10-04')", []).unwrap();
    drop(c);
    assert_eq!(import::adopt_local(&empty).unwrap(), Some(1));
    assert_eq!(query::photos(&db::open(&empty).unwrap()).unwrap().len(), 1);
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
