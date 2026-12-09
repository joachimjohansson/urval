use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use urval_core::preview::Item;
use urval_core::rusqlite::Connection;
use urval_core::{db, import, query};

pub struct Folder {
    pub dir: PathBuf,
    pub conn: Connection,
}

/// Visnings-ID:n återanvänds bara för samma katalograd medan den mappen är öppen.
#[derive(Default)]
pub struct IdMap {
    by_row: HashMap<(usize, i64), i64>,
    by_id: HashMap<i64, (usize, i64)>,
}

impl IdMap {
    pub fn register(&mut self, folder: usize, local: i64) -> i64 {
        static NEXT_ID: AtomicI64 = AtomicI64::new(1);
        let row = (folder, local);
        *self.by_row.entry(row).or_insert_with(|| {
            // Ett fördröjt kommando från en stängd vy får aldrig träffa en bild i den nya.
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            self.by_id.insert(id, row);
            id
        })
    }

    pub fn get(&self, id: i64) -> Option<(usize, i64)> {
        self.by_id.get(&id).copied()
    }

    pub fn find(&self, folder: usize, local: i64) -> Option<i64> {
        self.by_row.get(&(folder, local)).copied()
    }

    pub fn groups(&self, ids: &[i64]) -> Result<Vec<(usize, Vec<i64>)>, String> {
        let mut groups: BTreeMap<usize, Vec<i64>> = BTreeMap::new();
        for &id in ids {
            let (folder, local) = self
                .get(id)
                .ok_or_else(|| format!("ID {id} finns inte i den öppna vyn"))?;
            groups.entry(folder).or_default().push(local);
        }
        Ok(groups.into_iter().collect())
    }
}

pub struct FolderView {
    pub root: PathBuf,
    pub folders: Vec<Folder>,
    images: IdMap,
    pub cameras: IdMap,
    pub queue: IdMap,
}

impl FolderView {
    #[cfg(test)]
    pub fn open(root: PathBuf) -> Result<Self, String> {
        Self::open_with(root, &|_, _| {})
    }

    /// `progress(done, total)` räknar mediafiler under öppningen; total är 0 medan mapparna ännu söks igenom.
    pub fn open_with(root: PathBuf, progress: &(dyn Fn(usize, usize) + Sync)) -> Result<Self, String> {
        if !root.is_dir() {
            return Err(format!("{} är ingen mapp", root.display()));
        }

        let existing_root = [db::CATALOG_DIR, ".fotourval"]
            .iter()
            .any(|dir| root.join(dir).join("catalog.db").is_file());
        progress(0, 0);
        let (mut dirs, total) = import::media_scan(&root)?;
        let done = std::sync::atomic::AtomicUsize::new(0);
        let step = |n: usize| { let d = done.fetch_add(n, std::sync::atomic::Ordering::Relaxed) + n; progress(d.min(total), total); };
        progress(0, total);
        if !dirs.contains(&root) && (existing_root || dirs.is_empty()) {
            dirs.insert(0, root.clone());
        }
        let mut folders = Vec::with_capacity(dirs.len());
        for dir in dirs {
            import::adopt_local_with(&dir, &step)?;
            folders.push(open_folder(dir)?);
        }
        Ok(Self {
            root,
            folders,
            images: IdMap::default(),
            cameras: IdMap::default(),
            queue: IdMap::default(),
        })
    }

    pub fn photos(&mut self) -> Result<Vec<query::Photo>, String> {
        let mut photos = Vec::new();
        for (index, folder) in self.folders.iter().enumerate() {
            let relative = folder
                .dir
                .strip_prefix(&self.root)
                .map_err(|e| e.to_string())?;
            let prefix = relative
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            for mut photo in query::photos(&folder.conn).map_err(|e| e.to_string())? {
                photo.id = self.images.register(index, photo.id);
                if !prefix.is_empty() {
                    photo.name = format!("{prefix}/{}", photo.name);
                    for member in &mut photo.pair {
                        *member = format!("{prefix}/{member}");
                    }
                }
                photos.push(photo);
            }
        }
        // Stabila tidslikheter behåller ordningen i respektive katalog.
        photos.sort_by(|a, b| a.time.cmp(&b.time));
        Ok(photos)
    }

    pub fn items(&mut self) -> Result<HashMap<i64, Item>, String> {
        let mut items = HashMap::new();
        for (index, folder) in self.folders.iter().enumerate() {
            for mut item in query::items(&folder.conn, &folder.dir).map_err(|e| e.to_string())? {
                item.id = self.images.register(index, item.id);
                // Filer som öppnas på plats saknar innehållshash och kan dela lokalt ID, storlek och tid.
                if item.content.starts_with('q') {
                    let mut path_hash = DefaultHasher::new();
                    item.path.hash(&mut path_hash);
                    item.content = format!("{}-{:016x}", item.content, path_hash.finish());
                }
                items.insert(item.id, item);
            }
        }
        Ok(items)
    }

    pub fn image(&self, id: i64) -> Result<(usize, i64), String> {
        self.images
            .get(id)
            .ok_or_else(|| format!("Bild {id} finns inte i den öppna vyn"))
    }

    pub fn groups(&self, ids: &[i64]) -> Result<Vec<(usize, Vec<i64>)>, String> {
        self.images.groups(ids)
    }

    pub fn global_image(&self, folder: usize, local: i64) -> Option<i64> {
        self.images.find(folder, local)
    }

    pub fn single_folder(&self) -> Result<&Folder, String> {
        match self.folders.as_slice() {
            [folder] => Ok(folder),
            _ => Err("Öppna en enskild bildmapp för den här åtgärden".into()),
        }
    }

    pub fn single_folder_mut(&mut self) -> Result<&mut Folder, String> {
        match self.folders.as_mut_slice() {
            [folder] => Ok(folder),
            _ => Err("Öppna en enskild bildmapp för den här åtgärden".into()),
        }
    }
}

fn open_folder(dir: PathBuf) -> Result<Folder, String> {
    let conn = db::open(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(Folder { dir, conn })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File, FileTimes};
    use std::time::{Duration, SystemTime};

    struct Temp(PathBuf);

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn siblings_keep_separate_ids_previews_and_marks() {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap();
        let temp = Temp(std::env::temp_dir().join(format!(
            "urval-folder-view-{}-{}",
            std::process::id(),
            stamp.as_nanos()
        )));
        let first = temp.0.join("A").join("B");
        let second = temp.0.join("C");
        let modified = FileTimes::new()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000));
        for (dir, bytes) in [(&first, b"one"), (&second, b"two")] {
            fs::create_dir_all(dir).unwrap();
            let path = dir.join("foto.jpg");
            fs::write(&path, bytes).unwrap();
            File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_times(modified)
                .unwrap();
        }

        let mut view = FolderView::open(temp.0.clone()).unwrap();
        assert!(!temp.0.join(db::CATALOG_DIR).exists());
        assert!(first.join(db::CATALOG_DIR).join("catalog.db").is_file());
        assert!(second.join(db::CATALOG_DIR).join("catalog.db").is_file());
        let photos = view.photos().unwrap();
        assert_eq!(photos.len(), 2);
        assert_eq!(photos[0].name, "A/B/foto.jpg");
        assert_eq!(photos[1].name, "C/foto.jpg");
        let (first_id, second_id) = (photos[0].id, photos[1].id);
        let (first_folder, first_local) = view.image(first_id).unwrap();
        let (second_folder, second_local) = view.image(second_id).unwrap();
        assert_ne!(first_folder, second_folder);
        assert_ne!(first_id, second_id);
        assert_eq!(first_local, second_local);
        let items = view.items().unwrap();
        assert_ne!(items[&first_id].content, items[&second_id].content);
        assert_eq!(items[&first_id].path, first.join("foto.jpg"));

        let [(index, ids)] = view.groups(&[first_id]).unwrap().try_into().unwrap();
        query::set_marks(&mut view.folders[index].conn, &ids, Some(5), None, None).unwrap();
        let updated = view.photos().unwrap();
        assert_eq!((updated[0].id, updated[0].rating), (first_id, 5));
        assert_eq!((updated[1].id, updated[1].rating), (second_id, 0));
        drop(view);

        let photo = FolderView::open(first).unwrap().photos().unwrap().remove(0);
        assert_eq!(photo.rating, 5);
        assert_ne!(photo.id, first_id);
        assert_eq!(
            FolderView::open(second).unwrap().photos().unwrap()[0].rating,
            0
        );
    }
}
