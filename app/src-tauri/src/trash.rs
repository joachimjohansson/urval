use crate::folder_view::Folder;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use urval_core::{copy, query, xmp};
use urval_core::rusqlite::{Transaction, TransactionBehavior};

// Räknaren i dialogen går framåt efter varje paket.
const BATCH_SIZE: usize = 8;

struct Unit {
    name: String,
    files: Vec<(String, PathBuf)>,
}

pub fn rejected(
    folders: &mut [Folder],
    groups: Vec<(usize, Vec<i64>)>,
    progress: impl FnMut(usize, usize),
) -> (usize, Vec<String>) {
    rejected_with(folders, groups, copy::recycle_files, progress)
}

fn rejected_with(
    folders: &mut [Folder],
    groups: Vec<(usize, Vec<i64>)>,
    mut recycle: impl FnMut(&[PathBuf]) -> Result<(), String>,
    mut progress: impl FnMut(usize, usize),
) -> (usize, Vec<String>) {
    let mut pending = Vec::new();
    let mut errors = Vec::new();
    for (index, ids) in groups {
        let folder = &folders[index];
        match prepare(folder, &ids, &mut errors, true) {
            Ok(units) => pending.extend(units.into_iter().map(|unit| (index, unit))),
            Err(error) => errors.push(format!("{}: {error}", folder.dir.display())),
        }
    }

    let total = pending.len();
    let mut moved = 0;
    let mut done = 0;
    progress(done, total);
    for batch in pending.chunks(BATCH_SIZE) {
        moved += recycle_batch(folders, batch, &mut recycle, &mut errors);
        done += batch.len();
        progress(done, total);
    }
    (moved, errors)
}

fn prepare(folder: &Folder, ids: &[i64], errors: &mut Vec<String>, rejected_only: bool) -> Result<Vec<Unit>, String> {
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
    let mut approved = BTreeSet::new();
    for &id in ids {
        let lead = units.get(&id).copied().unwrap_or(id);
        match all.get(&lead) {
            Some((name, flag)) if (!rejected_only || flag == "reject") && !name.to_ascii_lowercase().ends_with(".xmp") => { approved.insert(lead); }
            Some((name, _)) => errors.push(format!("{name}: bilden är inte längre avvisad")),
            None => errors.push(format!("Bild {id} finns inte längre i katalogen")),
        }
    }
    if approved.is_empty() { return Ok(Vec::new()); }

    let root = folder.dir.canonicalize().map_err(|e| e.to_string())?;

    // En sidecar följer med bilden bara om ingen bild som blir kvar använder den (t.ex. Name.xmp för både Name.cr2
    // och Name.jpg i ett program som skriver så).
    let mut retained_sidecars = HashSet::new();
    for (&id, (name, _)) in &all {
        if name.to_ascii_lowercase().ends_with(".xmp") { continue; }
        if !approved.contains(&units.get(&id).copied().unwrap_or(id)) {
            retained_sidecars.extend(sidecars(name).into_iter().map(|s| s.to_lowercase()));
        }
    }
    let mut pending = Vec::new();
    for lead in approved {
        let (name, _) = &all[&lead];
        let mut paths = HashSet::new();
        for id in &members[&lead] {
            let (image, _) = &all[id];
            paths.insert(image.clone());
            for sidecar in sidecars(image) {
                if !retained_sidecars.contains(&sidecar.to_lowercase()) && root.join(&sidecar).is_file() {
                    paths.insert(sidecar);
                }
            }
        }
        let mut paths: Vec<_> = paths.into_iter().collect();
        paths.sort();
        match checked_paths(&folder.dir, &root, paths) {
            Ok(files) => pending.push(Unit { name: name.clone(), files }),
            Err(e) => errors.push(format!("{name}: {e}")),
        }
    }
    Ok(pending)
}

/// Sidecar-filer som kan höra till bilden: Urvals egen (`Name.xmp` för RAW, `Name.jpg.xmp` för övriga) och
/// `Name.xmp` även för andra format, som Lightroom och Photo Mechanic skriver dem.
fn sidecars(image: &str) -> Vec<String> {
    let own = xmp::sidecar_rel(image);
    let stem = format!("{}.xmp", image.rsplit_once('.').map_or(image, |(s, _)| s));
    if stem == own { vec![own] } else { vec![own, stem] }
}

fn checked_paths(dir: &Path, root: &Path, names: Vec<String>) -> Result<Vec<(String, PathBuf)>, String> {
    names.into_iter().map(|name| {
        let relative = Path::new(&name);
        if !relative.components().all(|part| matches!(part, Component::Normal(_))) { return Err(format!("Ogiltig sökväg: {name}")); }
        let source = dir.join(relative);
        let metadata = fs::symlink_metadata(&source).map_err(|e| format!("{name}: {e}"))?;
        if !metadata.is_file() || !source.canonicalize().is_ok_and(|p| p.starts_with(root)) {
            return Err(format!("{name}: filen ligger inte i bildmappen"));
        }
        Ok((name, source))
    }).collect()
}

fn recycle_batch(
    folders: &mut [Folder],
    batch: &[(usize, Unit)],
    recycle: impl FnOnce(&[PathBuf]) -> Result<(), String>,
    errors: &mut Vec<String>,
) -> usize {
    let mut by_folder = BTreeMap::<_, Vec<_>>::new();
    for (index, unit) in batch {
        by_folder.entry(*index).or_default().push(unit);
    }

    // Secure catalogue writes before asking Windows to move anything.
    let mut writes = Vec::new();
    let mut paths = Vec::new();
    for (index, folder) in folders.iter_mut().enumerate() {
        let Some(units) = by_folder.remove(&index) else { continue };
        match folder.conn.transaction_with_behavior(TransactionBehavior::Immediate) {
            Ok(tx) => {
                paths.extend(units.iter().flat_map(|unit| unit.files.iter().map(|(_, path)| path.clone())));
                writes.push((&folder.dir, tx, units));
            }
            Err(error) => errors.push(format!("{}: {error}", folder.dir.display())),
        }
    }
    if paths.is_empty() { return 0; }

    let mut seen = HashSet::new();
    paths.retain(|path| seen.insert(path.clone()));
    let shell_error = recycle(&paths).err();
    let mut moved = 0;
    for (dir, tx, units) in writes {
        match record_moves(tx, units, shell_error.as_deref(), errors) {
            Ok(count) => moved += count,
            Err(error) => errors.push(format!("{}: {error}", dir.display())),
        }
    }
    moved
}

fn record_moves(
    tx: Transaction<'_>,
    units: Vec<&Unit>,
    shell_error: Option<&str>,
    errors: &mut Vec<String>,
) -> urval_core::rusqlite::Result<usize> {
    let mut moved = 0;
    {
        let mut update = tx.prepare_cached("UPDATE file SET state = 'recycled' WHERE dest_rel = ?1 AND state = 'committed'")?;
        for unit in units {
            let mut failed = None;
            for (name, path) in &unit.files {
                match fs::symlink_metadata(path) {
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => { update.execute([name])?; }
                    Ok(_) => { failed.get_or_insert_with(|| format!("{name} finns fortfarande kvar i bildmappen")); }
                    Err(error) => { failed.get_or_insert_with(|| format!("{name}: {error}")); }
                }
            }
            if let Some(error) = failed {
                let detail = match shell_error {
                    Some(shell) => format!("{error} ({shell})"),
                    None => error,
                };
                errors.push(format!("{}: {detail}", unit.name));
            } else {
                moved += 1;
            }
        }
    }
    tx.commit()?;
    Ok(moved)
}


/// Flyttar bilderna med tillhörande RAW/JPEG och sidofiler till `dest`. Skriver aldrig över: finns ett filnamn redan
/// i målmappen lämnas hela bilden kvar. Raden i katalogen blir `missing`; i målmappen indexeras filerna när den öppnas.
pub fn move_to(
    folders: &mut [Folder],
    groups: Vec<(usize, Vec<i64>)>,
    dest: &Path,
    mut progress: impl FnMut(usize, usize),
) -> (usize, Vec<String>) {
    let mut errors = Vec::new();
    let dest = match dest.canonicalize() {
        Ok(d) if d.is_dir() => d,
        _ => return (0, vec![format!("{} är ingen mapp", dest.display())]),
    };
    let mut pending = Vec::new();
    for (index, ids) in groups {
        let folder = &folders[index];
        if folder.dir.canonicalize().is_ok_and(|d| d == dest) {
            errors.push(format!("{}: bilderna ligger redan i målmappen", folder.dir.display()));
            continue;
        }
        match prepare(folder, &ids, &mut errors, false) {
            Ok(units) => pending.extend(units.into_iter().map(|unit| (index, unit))),
            Err(error) => errors.push(format!("{}: {error}", folder.dir.display())),
        }
    }
    let total = pending.len();
    let mut moved = 0;
    progress(0, total);
    for (done, (index, unit)) in pending.into_iter().enumerate() {
        match move_unit(&unit, &dest) {
            Ok(()) => {
                for (name, _) in &unit.files {
                    if let Err(e) = folders[index].conn.execute("UPDATE file SET state = 'missing' WHERE dest_rel = ?1 AND state = 'committed'", [name]) {
                        errors.push(format!("{name}: filen flyttades men katalogen kunde inte uppdateras ({e})"));
                    }
                }
                moved += 1;
            }
            Err(e) => errors.push(format!("{}: {e}", unit.name)),
        }
        progress(done + 1, total);
    }
    (moved, errors)
}

fn move_unit(unit: &Unit, dest: &Path) -> Result<(), String> {
    let targets: Vec<PathBuf> = unit.files.iter()
        .map(|(name, _)| Path::new(name).file_name().map(|f| dest.join(f)).ok_or_else(|| format!("Ogiltigt filnamn: {name}")))
        .collect::<Result<_, _>>()?;
    for target in &targets {
        if fs::symlink_metadata(target).is_ok() {
            return Err(format!("{} finns redan i målmappen", target.file_name().unwrap_or_default().to_string_lossy()));
        }
    }
    let mut done: Vec<(&Path, &Path)> = Vec::new();
    for ((_, source), target) in unit.files.iter().zip(&targets) {
        if let Err(e) = move_file(source, target) {
            for (from, to) in done.iter().rev() { let _ = move_file(to, from); }
            return Err(e);
        }
        done.push((source, target));
    }
    Ok(())
}

/// Byter namn; mellan två diskar kopieras filen, kontrolleras och tas först därefter bort från källan.
fn move_file(source: &Path, target: &Path) -> Result<(), String> {
    if fs::rename(source, target).is_ok() { return Ok(()); }
    let copied = fs::copy(source, target).and_then(|n| {
        if n == fs::metadata(source)?.len() { Ok(()) } else { Err(std::io::Error::other("kopian fick fel storlek")) }
    });
    if let Err(e) = copied {
        let _ = fs::remove_file(target);
        return Err(format!("{}: {e}", source.display()));
    }
    fs::remove_file(source).map_err(|e| {
        let _ = fs::remove_file(target); // behåll bara originalet om källan inte gick att ta bort
        format!("{}: {e}", source.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use urval_core::db;

    #[test]
    fn one_batch_covers_multiple_folders_and_records_partial_success() {
        let root = std::env::temp_dir().join(format!("urval-trash-batch-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let mut folders = Vec::new();
        let mut groups = Vec::new();
        for (index, name) in ["moved.jpg", "blocked.jpg"].into_iter().enumerate() {
            let dir = root.join(index.to_string());
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(name), [0xff, 0xd8, 0xff, 0xd9]).unwrap();
            urval_core::import::adopt_local(&dir).unwrap();
            let mut conn = db::open(&dir).unwrap();
            let id: i64 = conn.query_row("SELECT id FROM file WHERE dest_rel = ?1", [name], |r| r.get(0)).unwrap();
            query::set_marks(&mut conn, &[id], None, None, Some("reject")).unwrap();
            folders.push(Folder { dir, conn });
            groups.push((index, vec![id]));
        }

        let destination = root.join("recycled.jpg");
        let mut calls = 0;
        let mut progress = Vec::new();
        let (moved, errors) = rejected_with(&mut folders, groups, |paths| {
            calls += 1;
            assert_eq!(paths.len(), 2);
            fs::rename(&paths[0], &destination).unwrap();
            Err("Windows kunde inte flytta en fil".into())
        }, |done, total| progress.push((done, total)));
        assert_eq!((calls, moved, errors.len()), (1, 1, 1));
        assert!(errors[0].contains("blocked.jpg"));
        assert_eq!(progress, [(0, 2), (2, 2)]);
        assert!(destination.is_file());
        assert!(folders[1].dir.join("blocked.jpg").is_file());
        assert!(query::photos(&folders[0].conn).unwrap().is_empty());
        assert_eq!(query::photos(&folders[1].conn).unwrap().len(), 1);
        drop(folders);
        let _ = fs::remove_dir_all(root);
    }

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
        let (moved, errors) = rejected_with(std::slice::from_mut(&mut folder), vec![(0, vec![keep, reject])], |paths| {
            for path in paths {
                fs::rename(path, batch.join(path.file_name().unwrap())).map_err(|e| e.to_string())?;
            }
            Ok(())
        }, |_, _| {});
        assert_eq!((moved, errors.len()), (1, 1));
        assert!(root.join("keep.jpg").is_file());
        assert!(!root.join("reject.jpg").exists());
        assert!(batch.join("reject.jpg").is_file());
        assert!(batch.join("reject.jpg.xmp").is_file());
        assert_eq!(query::photos(&folder.conn).unwrap().len(), 1);
        drop(folder);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn name_xmp_sidecars_follow_raw_jpeg_and_pairs_to_the_trash() {
        let root = std::env::temp_dir().join(format!("urval-trash-stem-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(&root).unwrap();
        for name in ["raw.cr2", "raw.xmp", "photo.jpg", "photo.xmp", "keep.jpg", "keep.xmp", "shared.jpg", "shared.heic", "shared.xmp"] {
            fs::write(root.join(name), [0xff, 0xd8, 0xff, 0xd9]).unwrap();
        }
        urval_core::import::adopt_local(&root).unwrap();
        let mut folder = Folder { dir: root.clone(), conn: db::open(&root).unwrap() };
        let id = |name| folder.conn.query_row::<i64, _, _>("SELECT id FROM file WHERE dest_rel = ?1", [name], |r| r.get(0)).unwrap();
        let (raw, photo, shared_jpg) = (id("raw.cr2"), id("photo.jpg"), id("shared.jpg"));
        // shared.jpg och shared.heic är en bild-enhet (samma namn) med en gemensam Name.xmp.
        for target in [raw, photo, shared_jpg] {
            query::set_marks(&mut folder.conn, &[target], None, None, Some("reject")).unwrap();
        }
        let batch = root.join("test-recycle");
        fs::create_dir(&batch).unwrap();
        let (moved, errors) = rejected_with(std::slice::from_mut(&mut folder), vec![(0, vec![raw, photo, shared_jpg])], |paths| {
            for path in paths {
                fs::rename(path, batch.join(path.file_name().unwrap())).map_err(|e| e.to_string())?;
            }
            Ok(())
        }, |_, _| {});
        assert_eq!((moved, errors.len()), (3, 0), "{errors:?}");
        for moved in ["raw.cr2", "raw.xmp", "photo.jpg", "photo.xmp", "shared.jpg", "shared.heic", "shared.xmp"] {
            assert!(batch.join(moved).is_file() && !root.join(moved).exists(), "{moved} ska ha flyttats");
        }
        for kept in ["keep.jpg", "keep.xmp"] {
            assert!(root.join(kept).is_file(), "{kept} ska ligga kvar");
        }
        drop(folder);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn move_takes_pair_and_sidecar_and_never_overwrites() {
        let root = std::env::temp_dir().join(format!("urval-move-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let (src, dest) = (root.join("src"), root.join("dest"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dest).unwrap();
        for name in ["a.cr2", "a.jpg", "a.xmp", "b.jpg", "c.jpg"] {
            fs::write(src.join(name), [0xff, 0xd8, 0xff, 0xd9]).unwrap();
        }
        fs::write(dest.join("c.jpg"), b"annan bild").unwrap(); // samma namn i målmappen
        urval_core::import::adopt_local(&src).unwrap();
        let mut folder = Folder { dir: src.clone(), conn: db::open(&src).unwrap() };
        let id = |name| folder.conn.query_row::<i64, _, _>("SELECT id FROM file WHERE dest_rel = ?1", [name], |r| r.get(0)).unwrap();
        let (a, b, c) = (id("a.cr2"), id("b.jpg"), id("c.jpg"));
        let (moved, errors) = move_to(std::slice::from_mut(&mut folder), vec![(0, vec![a, b, c])], &dest, |_, _| {});
        assert_eq!((moved, errors.len()), (2, 1));
        assert!(errors[0].contains("finns redan"));
        for name in ["a.cr2", "a.jpg", "a.xmp", "b.jpg"] {
            assert!(dest.join(name).is_file(), "{name} saknas i målmappen");
            assert!(!src.join(name).exists(), "{name} ligger kvar");
        }
        assert!(src.join("c.jpg").is_file());
        assert_eq!(fs::read(dest.join("c.jpg")).unwrap(), b"annan bild");
        assert_eq!(query::photos(&folder.conn).unwrap().len(), 1);
        let (again, errors) = move_to(std::slice::from_mut(&mut folder), vec![(0, vec![c])], &src, |_, _| {});
        assert_eq!((again, errors.len()), (0, 1)); // redan i målmappen
        drop(folder);
        let _ = fs::remove_dir_all(root);
    }
}
