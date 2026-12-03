use crate::folder_view::Folder;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use urval_core::{copy, query, xmp};

pub fn rejected(folder: &mut Folder, ids: &[i64]) -> Result<(usize, Vec<String>), String> {
    rejected_with(folder, ids, copy::recycle_files)
}

fn rejected_with(folder: &mut Folder, ids: &[i64], mut recycle: impl FnMut(&[PathBuf]) -> Result<(), String>) -> Result<(usize, Vec<String>), String> {
    let all = {
        let mut s = folder.conn.prepare("SELECT id, dest_rel, flag FROM file WHERE state = 'committed' AND dest_rel IS NOT NULL").map_err(|e| e.to_string())?;
        let rows = s.query_map([], |r| Ok((r.get::<_, i64>(0)?, (r.get::<_, String>(1)?, r.get::<_, String>(2)?)))).map_err(|e| e.to_string())?;
        rows.collect::<Result<HashMap<_, _>, _>>().map_err(|e| e.to_string())?
    };
    let units = query::units(&folder.conn).map_err(|e| e.to_string())?;
    let mut members: HashMap<i64, Vec<i64>> = HashMap::new();
    for &id in all.keys() {
        members.entry(units.get(&id).copied().unwrap_or(id)).or_default().push(id);
    }
    let mut approved = HashSet::new();
    let mut errors = Vec::new();
    for &id in ids {
        let lead = units.get(&id).copied().unwrap_or(id);
        match all.get(&lead) {
            Some((name, flag)) if flag == "reject" && !name.to_ascii_lowercase().ends_with(".xmp") => { approved.insert(lead); }
            Some((name, _)) => errors.push(format!("{name}: bilden är inte längre avvisad")),
            None => errors.push(format!("Bild {id} finns inte längre i katalogen")),
        }
    }
    if approved.is_empty() { return Ok((0, errors)); }

    let root = folder.dir.canonicalize().map_err(|e| e.to_string())?;

    let mut sidecar_owners = HashMap::new();
    let mut retained_sidecars = HashSet::new();
    for (&id, (name, _)) in &all {
        if name.to_ascii_lowercase().ends_with(".xmp") { continue; }
        let owner = units.get(&id).copied().unwrap_or(id);
        let sidecar = xmp::sidecar_rel(name).to_lowercase();
        if !approved.contains(&owner) || sidecar_owners.insert(sidecar.clone(), owner).is_some_and(|old| old != owner) {
            retained_sidecars.insert(sidecar);
        }
    }
    let mut moved = 0;
    for lead in approved {
        let (name, _) = &all[&lead];
        let mut paths = HashSet::new();
        for id in &members[&lead] {
            let (image, _) = &all[id];
            paths.insert(image.clone());
            let sidecar = xmp::sidecar_rel(image);
            if !retained_sidecars.contains(&sidecar.to_lowercase()) && root.join(&sidecar).is_file() {
                paths.insert(sidecar);
            }
        }
        let mut paths: Vec<_> = paths.into_iter().collect();
        paths.sort();
        match recycle_unit(&mut folder.conn, &folder.dir, &root, &paths, &mut recycle) {
            Ok(()) => moved += 1,
            Err(e) => errors.push(format!("{name}: {e}")),
        }
    }
    Ok((moved, errors))
}

fn recycle_unit(conn: &mut urval_core::rusqlite::Connection, dir: &Path, root: &Path, names: &[String], recycle: impl FnOnce(&[PathBuf]) -> Result<(), String>) -> Result<(), String> {
    let paths = names.iter().map(|name| {
        let relative = Path::new(name);
        if !relative.components().all(|part| matches!(part, Component::Normal(_))) { return Err(format!("Ogiltig sökväg: {name}")); }
        let source = dir.join(relative);
        let metadata = fs::symlink_metadata(&source).map_err(|e| format!("{name}: {e}"))?;
        if !metadata.is_file() || !source.canonicalize().is_ok_and(|p| p.starts_with(root)) {
            return Err(format!("{name}: filen ligger inte i bildmappen"));
        }
        Ok(source)
    }).collect::<Result<Vec<_>, String>>()?;

    let tx = conn.transaction_with_behavior(urval_core::rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
    let mut result = recycle(&paths);
    for (name, path) in names.iter().zip(&paths) {
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tx.execute("UPDATE file SET state = 'recycled' WHERE dest_rel = ?1", [name]).map_err(|e| e.to_string())?;
            }
            Ok(_) if result.is_ok() => result = Err(format!("{name} finns fortfarande kvar i bildmappen")),
            Err(e) if result.is_ok() => result = Err(format!("{name}: {e}")),
            _ => {}
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use urval_core::db;

    #[test]
    fn only_rejected_photo_and_its_sidecar_move_to_trash() {
        let root = std::env::temp_dir().join(format!("urval-trash-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(&root).unwrap();
        for name in ["keep.jpg", "reject.jpg"] {
            fs::write(root.join(name), [0xff, 0xd8, 0xff, 0xd9]).unwrap();
        }
        fs::write(root.join("reject.jpg.xmp"), b"xmp").unwrap();
        urval_core::import::adopt_local(&root).unwrap();
        let mut folder = Folder { dir: root.clone(), conn: db::open(&root).unwrap() };
        let id = |name| folder.conn.query_row::<i64, _, _>("SELECT id FROM file WHERE dest_rel = ?1", [name], |r| r.get(0)).unwrap();
        let (keep, reject) = (id("keep.jpg"), id("reject.jpg"));
        query::set_marks(&mut folder.conn, &[reject], None, None, Some("reject")).unwrap();
        let batch = root.join("test-recycle");
        fs::create_dir(&batch).unwrap();
        let (moved, errors) = rejected_with(&mut folder, &[keep, reject], |paths| {
            for path in paths {
                fs::rename(path, batch.join(path.file_name().unwrap())).map_err(|e| e.to_string())?;
            }
            Ok(())
        }).unwrap();
        assert_eq!((moved, errors.len()), (1, 1));
        assert!(root.join("keep.jpg").is_file());
        assert!(!root.join("reject.jpg").exists());
        assert!(batch.join("reject.jpg").is_file());
        assert!(batch.join("reject.jpg.xmp").is_file());
        assert_eq!(query::photos(&folder.conn).unwrap().len(), 1);
        drop(folder);
        let _ = fs::remove_dir_all(root);
    }
}
