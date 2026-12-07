//! Läser en bildmapp till registret. Skriver aldrig något i mappen: katalogen öppnas skrivskyddad
//! (`db::open` skulle skapa och migrera den) och ExifTool får bara läsa.
use super::{Fields, Seen, Source};
use crate::exiftool::ExifTool;
use crate::fields::{self, TEXT_FIELDS};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub struct Listing {
    pub seen: Vec<Seen>,
    /// Alla mediafilers platser i mappen, även de som inte kunde läsas: inget av dem är borta.
    pub present: HashSet<String>,
    pub subfolders: Vec<PathBuf>,
    pub errors: Vec<String>,
}

struct Found {
    path: PathBuf,
    name: String,
    key: String,
    size: i64,
    mtime_ns: i64,
    sidecar: Option<PathBuf>,
    sidecar_mtime_ns: i64,
}

fn mtime_ns(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as i64)
}

/// Mappens egna filer (inte undermapparnas). `known` är platserna från förra läsningen: oförändrade filer
/// öppnas inte igen.
pub fn folder(dir: &Path, et: &mut ExifTool, known: &HashMap<String, Seen>) -> Result<Listing, String> {
    let (volume, root) = crate::volume::identity(dir);
    let mut out = Listing { seen: vec![], present: HashSet::new(), subfolders: vec![], errors: vec![] };
    let mut files = vec![];
    for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let e = e.map_err(|e| e.to_string())?;
        let name = e.file_name().to_string_lossy().into_owned();
        let path = e.path();
        let Ok(kind) = e.file_type() else { continue };
        if name.starts_with('.') {
            continue;
        }
        if kind.is_dir() {
            if !name.eq_ignore_ascii_case(crate::dng::ORIGINALS) {
                out.subfolders.push(path);
            }
        } else if kind.is_file() && crate::import::is_media(&path) && !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("xmp")) {
            let key = Path::new(&root).join(&name).to_string_lossy().into_owned();
            out.present.insert(key.clone());
            let Ok(md) = e.metadata() else { continue };
            if crate::volume::cloud_only(&md) {
                continue; // laddas aldrig ner av indexeringen
            }
            let sidecar = dir.join(crate::xmp::sidecar_rel(&name));
            let side = std::fs::metadata(&sidecar).ok().filter(|m| !crate::volume::cloud_only(m));
            files.push(Found {
                path,
                name,
                key,
                size: md.len() as i64,
                mtime_ns: mtime_ns(&md),
                sidecar_mtime_ns: side.as_ref().map_or(0, mtime_ns),
                sidecar: side.map(|_| sidecar),
            });
        }
    }
    out.subfolders.sort();
    files.sort_by(|a, b| a.name.cmp(&b.name));
    let unchanged = |f: &Found| known.get(&f.key).filter(|k| (k.size, k.mtime_ns, k.sidecar_mtime_ns) == (f.size, f.mtime_ns, f.sidecar_mtime_ns));
    let to_read: Vec<PathBuf> = files.iter().filter(|f| unchanged(f).is_none()).flat_map(|f| [Some(f.path.clone()), f.sidecar.clone()]).flatten().collect();
    let mut read = read_files(et, &to_read)?;
    let catalogs = catalogs(dir);
    for f in files {
        let mut s = match unchanged(&f) {
            Some(k) => k.clone(),
            None => {
                let Some(mut values) = read.remove(&norm(&f.path)) else {
                    out.errors.push(format!("{}: kunde inte läsas", f.path.display()));
                    continue;
                };
                // Sidofilens värden går före de inbäddade.
                if let Some(side) = f.sidecar.as_ref().and_then(|p| read.remove(&norm(p))) {
                    values.extend(side.into_iter().filter(|(_, v)| !v.is_empty()));
                }
                let reject = values.get("rating").is_some_and(|r| r == "-1");
                if reject {
                    values.insert("rating".into(), String::new());
                }
                values.insert("flag".into(), if reject { "reject".into() } else { String::new() });
                let m = crate::meta::read(&f.path, f.mtime_ns);
                let before = known.get(&f.key);
                Seen {
                    volume: volume.clone(),
                    path: f.key.clone(),
                    name: f.name.clone(),
                    original: before.map_or_else(|| f.name.clone(), |k| k.original.clone()),
                    size: f.size,
                    mtime_ns: f.mtime_ns,
                    sidecar_mtime_ns: f.sidecar_mtime_ns,
                    capture_ns: m.capture_ns,
                    estimated: m.estimated,
                    make: m.make,
                    model: m.model,
                    serial: m.serial,
                    video: m.video.is_some(),
                    unit: None,
                    source: if f.sidecar.is_some() { Source::Sidecar } else { Source::Embedded },
                    authoritative: f.sidecar.is_some(),
                    fields: values,
                }
            }
        };
        overlay(&mut s, &catalogs, &f);
        // RAW+JPEG: samma mapp, ursprungliga stam, sekund och kamera (som query::units, men utan katalogens
        // löpnummer, som återanvänds om katalogen skapas på nytt).
        s.unit = (!s.video).then(|| {
            format!("{volume}|{root}|{}|{}|{}|{}", super::stem(&s.original), s.capture_ns / 1_000_000_000, s.make.to_lowercase(), s.model.to_lowercase())
        });
        out.seen.push(s);
    }
    Ok(out)
}

struct Catalog {
    c: Connection,
    /// Mappens sökväg sedd från katalogens mapp: "" eller "dag1/".
    prefix: String,
}

/// Katalogerna för mappen och dess övermappar, närmaste först. Går en inte att öppna räknas den inte.
fn catalogs(dir: &Path) -> Vec<Catalog> {
    dir.ancestors()
        .filter_map(|a| {
            let db = [crate::db::CATALOG_DIR, ".fotourval"].into_iter().map(|n| a.join(n).join("catalog.db")).find(|p| p.is_file())?;
            let c = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
            c.busy_timeout(std::time::Duration::from_secs(30)).ok()?;
            let mut prefix = dir.strip_prefix(a).ok()?.to_string_lossy().replace('\\', "/");
            if !prefix.is_empty() {
                prefix.push('/');
            }
            Some(Catalog { c, prefix })
        })
        .collect()
}

/// Lägger Urvals katalog ovanpå det som stod i filerna.
fn overlay(s: &mut Seen, catalogs: &[Catalog], f: &Found) {
    for k in catalogs {
        let rel = format!("{}{}", k.prefix, f.name);
        let sql = "SELECT f.*, c.make AS cam_make, c.model AS cam_model, c.serial AS cam_serial
                   FROM file f LEFT JOIN camera c ON c.id = f.camera_id
                   WHERE f.dest_rel = ?1 AND f.state IN ('committed', 'missing', 'recycled')";
        let found = k.c.query_row(sql, [&rel], |r| {
            // Kolumner som en äldre katalog saknar ger fel och räknas som okända.
            let text = |col: &str| r.get::<_, String>(col).ok();
            let id: i64 = r.get("id")?;
            let dirty = r.get::<_, bool>("xmp_dirty").unwrap_or(false);
            let mut values: Fields = TEXT_FIELDS.iter().filter_map(|t| Some((t.key.to_string(), text(t.key)?))).collect();
            if let Some(color) = text("color") {
                values.insert("color".into(), color);
            }
            if let Ok(rating) = r.get::<_, i64>("rating") {
                values.insert("rating".into(), if rating > 0 { rating.to_string() } else { String::new() });
            }
            let camera = (text("cam_make"), text("cam_model"), text("cam_serial"));
            let time = (r.get::<_, i64>("capture_ns")?, r.get::<_, bool>("capture_estimated")?);
            Ok((id, dirty, values, text("flag"), text("name"), camera, time, r.get::<_, i64>("duration_ms").unwrap_or(0) > 0))
        });
        let Ok((id, dirty, values, flag, name, camera, (capture_ns, estimated), video)) = found else { continue };
        let synced = k.c.query_row("SELECT 1 FROM xmp_state WHERE file_id = ?1", [id], |_| Ok(())).optional().ok().flatten().is_some();
        for (key, v) in values {
            // Tomt i katalogen kan betyda att filen har något som Urval aldrig läst in (inbäddat av ett annat
            // program). En medveten tömning skrivs till filerna av XMP-synken och syns då här.
            if !v.is_empty() {
                s.fields.insert(key, v);
            }
        }
        // Vald finns bara i katalogen.
        if let Some(flag) = flag {
            s.fields.insert("flag".into(), flag);
        }
        if let (Some(make), Some(model), Some(serial)) = camera {
            (s.make, s.model, s.serial) = (make, model, serial);
        }
        (s.capture_ns, s.estimated, s.video) = (capture_ns, estimated, video);
        if let Some(name) = name {
            s.original = name;
        }
        s.source = Source::Catalog;
        s.authoritative = dirty || synced || f.sidecar.is_some();
        return;
    }
}

fn norm(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/").to_lowercase()
}

/// Våra fält ur bildfiler eller sidofiler: XMP, annars de äldre IPTC- och EXIF-taggar fältet motsvarar.
fn read_files(et: &mut ExifTool, paths: &[PathBuf]) -> Result<HashMap<String, Fields>, String> {
    let mut args: Vec<String> = ["-j", "-n", "-sep", ", ", "-G0", "-XMP:Rating", "-XMP:Label", "-Composite:GPSLatitude", "-Composite:GPSLongitude"].iter().map(|s| s.to_string()).collect();
    for t in TEXT_FIELDS {
        args.push(format!("-XMP:{}", t.json));
        args.extend(t.iim.iter().map(|tag| format!("-{tag}")));
    }
    let mut out = HashMap::new();
    for chunk in paths.chunks(50) {
        let mut a = args.clone();
        a.extend(chunk.iter().map(|p| p.to_string_lossy().into_owned()));
        let o = et.run(&a).map_err(|e| e.to_string())?;
        if o.stdout.trim().is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(&o.stdout).map_err(|e| format!("ExifTool-JSON: {e}"))?;
        for obj in v.as_array().into_iter().flatten() {
            let get = |key: &str| match obj.get(key) {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(s)) => s.clone(),
                Some(Value::Array(a)) => a.iter().map(|x| x.as_str().map(str::to_string).unwrap_or_else(|| x.to_string())).collect::<Vec<_>>().join(", "),
                Some(x) => x.to_string(),
            };
            let mut f = Fields::new();
            let rating = get("XMP:Rating").trim().to_string();
            f.insert("rating".into(), if rating == "0" { String::new() } else { rating });
            let label = get("XMP:Label");
            let color = crate::xmp::LABELS.iter().find(|(_, l)| l.eq_ignore_ascii_case(label.trim())).map_or("", |(c, _)| *c);
            f.insert("color".into(), color.into());
            for t in TEXT_FIELDS {
                let composite = match t.key {
                    "gps_lat" => Some("Composite:GPSLatitude"),
                    "gps_lon" => Some("Composite:GPSLongitude"),
                    _ => None,
                };
                let value = std::iter::once(format!("XMP:{}", t.json))
                    .chain(t.iim.iter().map(|s| s.to_string()))
                    .chain(composite.map(str::to_string))
                    .map(|key| fields::normalize(t.key, &get(&key)))
                    .find(|v| !v.is_empty())
                    .unwrap_or_default();
                f.insert(t.key.to_string(), value);
            }
            out.insert(norm(Path::new(obj.get("SourceFile").and_then(Value::as_str).unwrap_or_default())), f);
        }
    }
    Ok(out)
}
