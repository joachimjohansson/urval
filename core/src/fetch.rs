//! Import från molnet (SPEC 6.4): filerna hämtas från en S3- eller WebDAV-mottagare till en mellanlagring i jobbet
//! och går sedan genom samma verifierade import som ett minneskort. Det som har importerats tas bort ur
//! mellanlagringen och skrivs i `hamtade.txt`, så att nästa hämtning bara tar nya filer.
use crate::dest::Destination;
use crate::profile::ascii_name;
use crate::{db, import, transfer};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub struct Fetched {
    pub found: usize,
    pub downloaded: usize,
    pub bytes: u64,
    pub errors: Vec<String>,
    pub reports: Vec<import::SourceReport>,
}

pub fn staging(job: &Path, dest: &str) -> PathBuf {
    job.join(crate::db::CATALOG_DIR).join("moln").join(ascii_name(dest))
}

/// Ett namn från servern blir en relativ sökväg i mellanlagringen; `..` och absoluta sökvägar släpps inte igenom.
fn safe_rel(rel: &str) -> Option<PathBuf> {
    let parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() || parts.iter().any(|p| *p == "." || *p == ".." || p.contains(['\\', ':'])) {
        return None;
    }
    Some(parts.iter().collect())
}

/// Hämtar alla nya bilder och videor under `prefix` hos `d` och importerar dem till `job`.
pub fn run(job: &Path, d: &Destination, secret: Option<&str>, prefix: &str, progress: &dyn Fn(usize, usize)) -> Result<Fetched, String> {
    let mut r = transfer::connect(d, secret).map_err(|f| f.msg)?;
    let dir = staging(job, &d.name);
    let files_dir = dir.join("filer");
    std::fs::create_dir_all(&files_dir).map_err(|e| format!("{}: {e}", files_dir.display()))?;
    let log = dir.join("hamtade.txt");
    let done: HashSet<String> = std::fs::read_to_string(&log).unwrap_or_default().lines().map(str::to_string).collect();
    let prefix = prefix.trim_matches('/');
    let listed: Vec<(String, u64)> = r.list(prefix).map_err(|f| f.msg)?.into_iter().filter(|(p, _)| import::is_media(Path::new(p))).collect();
    let todo: Vec<&(String, u64)> = listed.iter().filter(|(p, s)| !done.contains(&format!("{s} {p}"))).collect();

    let mut out = Fetched { found: listed.len(), downloaded: 0, bytes: 0, errors: vec![], reports: vec![] };
    let mut rel_to_key = std::collections::HashMap::new();
    for (i, (p, size)) in todo.iter().enumerate() {
        progress(i, todo.len());
        let rel = p.strip_prefix(prefix).unwrap_or(p);
        let Some(local) = safe_rel(rel).map(|r| files_dir.join(r)) else {
            out.errors.push(format!("{p}: namnet går inte att spara lokalt"));
            continue;
        };
        match r.get(p, &local) {
            Ok(n) if n == *size => {
                out.downloaded += 1;
                out.bytes += n;
                rel_to_key.insert(local.strip_prefix(&files_dir).unwrap().to_string_lossy().replace('\\', "/"), format!("{size} {p}"));
            }
            Ok(n) => {
                let _ = std::fs::remove_file(&local);
                out.errors.push(format!("{p}: fick {n} byte, servern angav {size}"));
            }
            Err(f) => out.errors.push(format!("{p}: {f}")),
        }
    }
    progress(todo.len(), todo.len());
    drop(r);

    out.reports = import::run(job, std::slice::from_ref(&files_dir), false, &import::Faults::from_env())?;

    // Importerade filer (även dubbletter) finns nu verifierade i jobbet; mellanlagringen behövs inte för dem.
    let c = db::open(job).map_err(|e| e.to_string())?;
    let mut s = c
        .prepare("SELECT f.rel_path FROM file f JOIN source s ON s.id = f.source_id WHERE s.path = ?1 AND f.state IN ('committed', 'duplicate')")
        .map_err(|e| e.to_string())?;
    let imported: Vec<String> = s.query_map([files_dir.to_string_lossy()], |r| r.get(0)).map_err(|e| e.to_string())?.collect::<Result<_, _>>().map_err(|e| e.to_string())?;
    let mut lines = vec![];
    for rel in imported {
        if let Some(key) = rel_to_key.get(&rel) {
            lines.push(key.clone());
        }
        let _ = std::fs::remove_file(files_dir.join(&rel));
    }
    if !lines.is_empty() {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&log).map_err(|e| format!("{}: {e}", log.display()))?;
        writeln!(f, "{}", lines.join("\n")).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn server_names_cannot_escape_the_staging_folder() {
        assert!(super::safe_rel("2026/a.jpg").is_some());
        assert!(super::safe_rel("../a.jpg").is_none());
        assert!(super::safe_rel("a/../../b.jpg").is_none());
        assert!(super::safe_rel("C:/x.jpg").is_none());
        assert!(super::safe_rel("a\\..\\b.jpg").is_none());
    }
}
