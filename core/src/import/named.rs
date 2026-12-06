use super::*;
use crate::{rename, xmp};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;

#[derive(serde::Serialize)]
pub struct NamedPreview {
    pub files: usize,
    pub bytes: u64,
    pub examples: Vec<String>,
}

#[derive(Default, serde::Serialize)]
pub struct NamedReport {
    pub imported: usize,
    pub duplicates: usize,
    pub failed: usize,
    pub pending: usize,
    pub problems: Vec<String>,
}

struct File {
    rel: String,
    name: String,
    size: i64,
    mt: i64,
    meta: meta::Meta,
    known: Option<Known>,
    dest: String,
    sequence: i64,
}

struct Known {
    id: i64,
    state: String,
    planned: Option<String>,
    sequence: Option<i64>,
    destination: Option<String>,
}

impl File {
    fn finished(&self) -> bool {
        self.known.as_ref().is_some_and(|k| matches!(k.state.as_str(), "committed" | "duplicate" | "missing" | "recycled"))
    }

    fn sidecar(&self) -> bool {
        self.name.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("xmp"))
    }
}

struct Source {
    dir: PathBuf,
    files: Vec<File>,
    problems: Vec<String>,
}

struct Plan {
    sources: Vec<Source>,
    order: Vec<(usize, usize)>,
}

fn normalized(path: &Path) -> PathBuf {
    #[cfg(windows)]
    { PathBuf::from(path.to_string_lossy().to_lowercase()) }
    #[cfg(not(windows))]
    { path.to_owned() }
}

fn inside_catalog(path: &Path) -> bool {
    path.iter().any(|part| part.eq_ignore_ascii_case(db::CATALOG_DIR) || part.eq_ignore_ascii_case(".fotourval"))
}

// Resolve an existing parent so aliases and junctions cannot disguise overlapping sources and targets.
fn resolve_target(path: &Path) -> Result<PathBuf, String> {
    use std::path::Component;
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("Ange en fullständig sökväg för målmappen".into());
    }
    for parent in path.ancestors() {
        match parent.canonicalize() {
            Ok(dir) if dir.is_dir() => {
                let target = dir.join(path.strip_prefix(parent).unwrap());
                return if inside_catalog(&target) { Err("Målmappen får inte ligga i en Urval-katalog".into()) } else { Ok(target) };
            }
            Ok(_) => return Err(format!("{} är inte en mapp", parent.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", parent.display())),
        }
    }
    Err(format!("Målmappen {} är inte tillgänglig", path.display()))
}

fn validate_sources(job: &Path, sources: &[PathBuf]) -> Result<(Vec<PathBuf>, Vec<String>), String> {
    if sources.is_empty() {
        return Err("Välj minst en källa".into());
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut problems = Vec::new();
    let target = normalized(job);
    for source in sources {
        if !source.is_absolute() {
            return Err(format!("Ange en fullständig sökväg för källan {}", source.display()));
        }
        let dir = match source.canonicalize() {
            Ok(p) if p.is_dir() => p,
            _ => {
                problems.push(format!("{}: källan är inte tillgänglig", source.display()));
                continue;
            }
        };
        let path = normalized(&dir);
        if inside_catalog(&dir) || path.starts_with(&target) || target.starts_with(&path) {
            return Err(format!("Källan {} får inte överlappa målmappen eller ligga i en Urval-katalog", source.display()));
        }
        if dirs.iter().any(|p| normalized(p) == path) {
            continue;
        }
        if dirs.iter().any(|p| normalized(p).starts_with(&path) || path.starts_with(normalized(p))) {
            return Err(format!("Källmappen {} överlappar en annan källa", source.display()));
        }
        dirs.push(dir);
    }
    Ok((dirs, problems))
}

fn read_source(dir: PathBuf) -> Source {
    let (mut paths, mut files, mut problems) = (Vec::new(), Vec::new(), Vec::new());
    if let Err(e) = walk(&dir, &mut paths) {
        problems.push(format!("{}: {e}", dir.display()));
    }
    paths.sort();
    let mut cloud = 0;
    for path in paths {
        let md = match std::fs::symlink_metadata(&path) {
            Ok(md) if md.is_file() => md,
            Ok(_) => continue,
            Err(e) => { problems.push(format!("{}: {e}", path.display())); continue; }
        };
        if volume::cloud_only(&md) {
            cloud += 1;
            continue;
        }
        let mt = mtime_ns(&md);
        files.push(File {
            rel: path.strip_prefix(&dir).unwrap().to_string_lossy().replace('\\', "/"),
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            size: md.len() as i64,
            mt,
            meta: meta::read(&path, mt),
            known: None,
            dest: String::new(),
            sequence: 0,
        });
    }
    if cloud > 0 {
        problems.push(format!("{}: {cloud} filer finns bara i molnet och hoppades över", dir.display()));
    }
    Source { dir, files, problems }
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// Treat IMG.JPG.xmp as part of IMG just like an IMG.xmp RAW sidecar.
fn group_stem(name: &str) -> &str {
    let base = stem(name);
    if name.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("xmp")) && is_media(Path::new(base)) {
        stem(base)
    } else {
        base
    }
}

fn output_name(base: &str, file: &File, raw_exists: bool) -> String {
    if file.sidecar() {
        let parent = stem(&file.name);
        if is_media(Path::new(parent)) {
            let ext = parent.rsplit_once('.').unwrap().1;
            return xmp::sidecar_rel(&format!("{base}.{ext}"));
        }
        if raw_exists {
            return format!("{base}.xmp");
        }
    }
    let ext = file.name.rsplit_once('.').unwrap().1;
    format!("{base}.{ext}")
}

type FileIdentity = (String, i64, i64);

fn catalog(
    c: &Connection,
    source: &Path,
    named_cols: bool,
) -> rusqlite::Result<HashMap<FileIdentity, Known>> {
    let (volume, root) = volume::identity(source);
    let extra = if named_cols { "f.import_name, f.import_seq" } else { "NULL, NULL" };
    let mut stmt = c.prepare(&format!(
        "SELECT f.rel_path, f.size, f.mtime_ns, f.id, f.state, {extra}, f.dest_rel
         FROM file f JOIN source s ON s.id = f.source_id WHERE s.volume = ?1 AND s.root = ?2"
    ))?;
    let rows = stmt.query_map(params![volume, root], |row| {
        Ok(((row.get(0)?, row.get(1)?, row.get(2)?), Known {
            id: row.get(3)?, state: row.get(4)?, planned: row.get(5)?, sequence: row.get(6)?, destination: row.get(7)?,
        }))
    })?;
    rows.collect()
}

fn plan(job: &Path, dirs: &[PathBuf], job_name: &str, template: &str, c: Option<&Connection>) -> Result<Plan, String> {
    let parts = rename::parse(template)?;
    let numbered = parts.iter().any(|p| matches!(p, rename::Part::Tok(t, _) if t == "löpnr"));
    let fallback = job.file_name().unwrap_or_default().to_string_lossy();
    let name = if job_name.trim().is_empty() { &fallback } else { job_name.trim() };
    let mut sources: Vec<Source> = std::thread::scope(|scope| {
        let handles: Vec<_> = dirs.iter().cloned().map(|dir| scope.spawn(move || read_source(dir))).collect();
        handles.into_iter().map(|h| h.join().map_err(|_| "Källan kunde inte läsas".to_string())).collect::<Result<_, _>>()
    })?;
    let mut occupied = HashSet::new();
    let mut seq = 0i64;
    let mut planned_names = HashSet::new();
    if let Some(c) = c {
        let named_cols = c.query_row("SELECT COUNT(*) = 2 FROM pragma_table_info('file') WHERE name IN ('import_name','import_seq')", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        let planned_col = if named_cols { "import_name" } else { "NULL" };
        let mut stmt = c.prepare(&format!("SELECT dest_rel, {planned_col} FROM file")).map_err(|e| e.to_string())?;
        for entry in stmt.query_map([], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?))).map_err(|e| e.to_string())? {
            let (dest, planned) = entry.map_err(|e| e.to_string())?;
            if let Some(dest) = dest {
                occupied.insert(group_stem(&dest).to_lowercase());
                planned_names.insert(dest.to_lowercase());
            }
            if let Some(planned) = planned {
                occupied.insert(group_stem(&planned).to_lowercase());
                planned_names.insert(planned.to_lowercase());
            }
        }
        if named_cols {
            seq = c.query_row("SELECT COALESCE(MAX(import_seq), 0) FROM file", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        }
        for source in &mut sources {
            let mut rows = catalog(c, &source.dir, named_cols).map_err(|e| e.to_string())?;
            for file in &mut source.files {
                file.known = rows.remove(&(file.rel.clone(), file.size, file.mt));
            }
        }
    }
    if job.is_dir() {
        for entry in std::fs::read_dir(job).map_err(|e| e.to_string())? {
            let name = entry.map_err(|e| e.to_string())?.file_name().to_string_lossy().into_owned();
            let final_name = name.strip_suffix(copy::PART_SUFFIX).unwrap_or(&name);
            occupied.insert(group_stem(final_name).to_lowercase());
            planned_names.insert(final_name.to_lowercase());
        }
    }
    let mut groups = BTreeMap::<(usize, String), Vec<usize>>::new();
    for (i, source) in sources.iter().enumerate() {
        for (j, file) in source.files.iter().enumerate() {
            groups.entry((i, group_stem(&file.rel).to_lowercase())).or_default().push(j);
        }
    }
    let leader = |file: &File| (file.sidecar(), file.meta.estimated, file.meta.capture_ns, !crate::preview::is_raw(Path::new(&file.name)), file.name.to_lowercase());
    let mut groups: Vec<_> = groups.into_iter().map(|((source, rel), members)| {
        let files = &sources[source].files;
        let lead = *members.iter().min_by_key(|&&id| leader(&files[id])).unwrap();
        (source, rel, members, lead)
    }).collect();
    groups.sort_by(|(ai, ap, _, al), (bi, bp, _, bl)| {
        let (a, b) = (&sources[*ai].files[*al], &sources[*bi].files[*bl]);
        (a.meta.capture_ns, &a.meta.serial, &a.name, &sources[*ai].dir, ap)
            .cmp(&(b.meta.capture_ns, &b.meta.serial, &b.name, &sources[*bi].dir, bp))
    });
    let mut order = Vec::new();
    for (i, _, members, lead) in groups {
        let files = &mut sources[i].files;
        if members.iter().all(|&id| files[id].finished()) {
            continue;
        }
        let f = &files[lead];
        let raw_exists = members.iter().any(|&id| crate::preview::is_raw(Path::new(&files[id].name)));
        let retained = members.iter().find_map(|&id| {
            let file = &files[id];
            let k = file.known.as_ref()?;
            let saved = if file.finished() { k.destination.as_ref().or(k.planned.as_ref()) } else { k.planned.as_ref() }?;
            Some((group_stem(saved).to_string(), k.sequence?))
        });
        let (base, sequence) = match retained {
            Some(p) => p,
            None => loop {
                seq = seq.checked_add(1).ok_or("Löpnumret är för stort")?;
                let camera = if f.meta.serial.is_empty() { &f.meta.model } else { &f.meta.serial };
                let base = rename::render(&parts, &rename::Ctx {
                    t_ns: f.meta.capture_ns, job: name, camera, original: stem(&f.name), client: "", project: "", seq: seq as u64,
                });
                if let Some(problem) = rename::name_problem(&format!("{base}.jpg"), job) {
                    return Err(problem);
                }
                if !occupied.contains(&base.to_lowercase()) {
                    occupied.insert(base.to_lowercase());
                    break (base, seq);
                }
                if !numbered {
                    return Err(format!("Filnamnet {base} finns redan. Ändra mallen eller lägg till {{löpnr:3}}."));
                }
            },
        };
        let single_non_raw = if !raw_exists {
            let mut images = members.iter().filter(|&&id| !files[id].sidecar());
            match (images.next(), images.next()) {
                (Some(&id), None) => Some(files[id].name.rsplit_once('.').unwrap().1.to_string()),
                _ => None,
            }
        } else { None };
        for j in members {
            let file = &mut files[j];
            if file.finished() {
                continue;
            }
            let own = file.known.as_ref().and_then(|k| k.planned.as_ref());
            let dest = own.cloned().unwrap_or_else(|| {
                if file.sidecar() && !is_media(Path::new(stem(&file.name))) {
                    if let Some(ext) = &single_non_raw {
                        return xmp::sidecar_rel(&format!("{base}.{ext}"));
                    }
                }
                output_name(&base, file, raw_exists)
            });
            if let Some(problem) = rename::name_problem(&dest, job) {
                return Err(problem);
            }
            if own.is_none() && !planned_names.insert(dest.to_lowercase()) {
                return Err(format!("Flera filer i importen skulle få namnet {dest}"));
            }
            file.dest = dest;
            file.sequence = sequence;
            order.push((i, j));
        }
    }
    Ok(Plan { sources, order })
}

fn check_space(job: &Path, bytes: u64) -> Result<(), String> {
    if bytes == 0 { return Ok(()); }
    let parent = job.ancestors().find(|p| p.is_dir()).unwrap_or(job);
    if let Some(free) = volume::free_bytes(parent) {
        if bytes.saturating_add(SPACE_MARGIN) > free {
            return Err(format!("För lite ledigt utrymme. Filerna behöver {:.2} GB och {:.2} GB är ledigt.", bytes as f64 / 1e9, free as f64 / 1e9));
        }
    }
    Ok(())
}

pub fn preview_named(job: &Path, sources: &[PathBuf], job_name: &str, template: &str) -> Result<NamedPreview, String> {
    let job = resolve_target(job)?;
    let (dirs, problems) = validate_sources(&job, sources)?;
    if !problems.is_empty() {
        return Err(problems.join("\n"));
    }
    let path = [db::CATALOG_DIR, ".fotourval"].into_iter().map(|d| job.join(d).join("catalog.db")).find(|p| p.is_file());
    let c = path.map(|p| Connection::open_with_flags(p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)).transpose().map_err(|e| e.to_string())?;
    if let Some(c) = &c {
        c.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
    }
    let plan = plan(&job, &dirs, job_name, template, c.as_ref())?;
    let mut p = NamedPreview { files: plan.order.len(), bytes: 0, examples: vec![] };
    for (i, j) in plan.order {
        let file = &plan.sources[i].files[j];
        p.bytes += file.size as u64;
        if p.examples.len() < 5 && !file.sidecar() {
            p.examples.push(file.dest.clone());
        }
    }
    if p.files == 0 {
        let problems: Vec<_> = plan.sources.into_iter().flat_map(|s| s.problems).collect();
        if !problems.is_empty() { return Err(problems.join("\n")); }
    }
    check_space(&job, p.bytes)?;
    Ok(p)
}

pub fn run_named(
    job: &Path, sources: &[PathBuf], job_name: &str, template: &str,
    progress: &(dyn Fn(usize, usize, &Path, usize, usize) + Sync),
) -> Result<NamedReport, String> {
    let job = resolve_target(job)?;
    let (dirs, problems) = validate_sources(&job, sources)?;
    let mut report = NamedReport { problems, ..Default::default() };
    if dirs.is_empty() { return Ok(report); }
    let mut c = db::open(&job).map_err(|e| e.to_string())?;
    let _lock = import_lock(&job)?;
    if crate::rename::lock_path(&job).exists() {
        return Err("Ett namnbyte pågår i målmappen".into());
    }
    adopt_local(&job)?;
    recover(&c, &job, &mut Buf::new())?;
    let mut plan = plan(&job, &dirs, job_name, template, Some(&c))?;
    check_space(&job, plan.order.iter().map(|&(i, j)| plan.sources[i].files[j].size as u64).sum())?;
    let mut selected: Vec<(i64, Vec<i64>)> = Vec::new();
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
    for source in &mut plan.sources {
        report.problems.append(&mut source.problems);
        report.duplicates += source.files.iter().filter(|f| f.finished()).count();
        let id = register(&tx, &source.dir).map_err(|e| e.to_string())?;
        selected.push((id, vec![]));
    }
    for &(i, j) in &plan.order {
        let file = &plan.sources[i].files[j];
        let (source, ids) = &mut selected[i];
        let id = match &file.known {
            Some(k) => k.id,
            None => insert_discovered(&tx, *source, &file.rel, &file.name, file.size, file.mt, &file.meta).map_err(|e| e.to_string())?,
        };
        tx.execute(
            "UPDATE file SET state = 'queued', dest_rel = NULL, import_name = ?1, import_seq = ?2, attempts = 0, error = NULL WHERE id = ?3",
            params![file.dest, file.sequence, id],
        ).map_err(|e| e.to_string())?;
        ids.push(id);
    }
    tx.commit().map_err(|e| e.to_string())?;
    let total = plan.order.len();
    let done = Mutex::new(0);
    for ((_, ids), source) in selected.iter().zip(&plan.sources) {
        progress(0, total, &source.dir, 0, ids.len());
    }
    let (counters, stop, faults) = (Counters::default(), AtomicBool::new(false), Faults::default());
    std::thread::scope(|scope| {
        let handles: Vec<_> = selected.iter().zip(&plan.sources).filter(|((_, ids), _)| !ids.is_empty()).map(|((source, ids), s)| {
            let (job, counters, stop, faults, done) = (&job, &counters, &stop, &faults, &done);
            scope.spawn(move || {
                let source_done = Mutex::new(0);
                let advance = || {
                    let mut done = done.lock().unwrap();
                    let mut source_done = source_done.lock().unwrap();
                    *done += 1;
                    *source_done += 1;
                    progress(*done, total, &s.dir, *source_done, ids.len());
                };
                worker(job, *source, &s.dir, faults, counters, stop, Some(Selected { ids, progress: &advance }))
            })
        }).collect();
        for h in handles {
            match h.join() {
                Ok(Ok(())) => {}
                Ok(Err(e)) => report.problems.push(e),
                Err(_) => report.problems.push("Importen avbröts oväntat".into()),
            }
        }
    });
    for ((source, ids), entry) in selected.iter().zip(&plan.sources) {
        if ids.is_empty() { continue; }
        let last: Option<String> = c.query_row("SELECT last_error FROM source WHERE id = ?1", [source], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if let Some(e) = last { report.problems.push(format!("{}: {e}", entry.dir.display())); }
        let mut stmt = c.prepare_cached("SELECT name, state, error FROM file WHERE id = ?1").map_err(|e| e.to_string())?;
        for id in ids {
            let (name, state, error): (String, String, Option<String>) = stmt.query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(|e| e.to_string())?;
            match state.as_str() {
                "committed" => report.imported += 1,
                "duplicate" => report.duplicates += 1,
                "failed" => {
                    report.failed += 1;
                    if let Some(e) = error { report.problems.push(format!("{name}: {e}")); }
                }
                _ => report.pending += 1,
            }
        }
    }
    Ok(report)
}
