#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod libraw;

use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tauri::{http::Response, Manager, State};

const RAW_EXT: &[&str] = &[
    "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "raf", "orf", "rw2", "pef", "srw",
    "dng", "3fr", "iiq", "x3f", "rwl", "erf", "mef", "mos",
];
// shortcut: enkel FIFO med fast tak, ersätts av LRU med byte-tak i steg 2.
const CACHE_MAX: usize = 40;

#[derive(Clone, Serialize)]
struct Stat {
    name: String,
    camera: String,
    width: u32,
    height: u32,
    raw_width: u32,
    raw_height: u32,
    bytes: usize,
    read_ms: f64,
    extract_ms: f64,
}

#[derive(Default)]
struct Spike {
    files: Mutex<Vec<PathBuf>>,
    cache: Mutex<(HashMap<PathBuf, Arc<Vec<u8>>>, VecDeque<PathBuf>)>,
    stats: Mutex<HashMap<PathBuf, Stat>>,
}

fn is_raw(p: &std::path::Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| RAW_EXT.contains(&e.to_ascii_lowercase().as_str()))
}

/// Läser hela filen (som genomkopieringen i importen gör) och tar ut den inbäddade JPEG:en.
fn extract(path: &PathBuf) -> Result<(Vec<u8>, Stat), String> {
    let t0 = Instant::now();
    let buf = std::fs::read(path).map_err(|e| e.to_string())?;
    let t1 = Instant::now();
    let e = libraw::embedded(&buf)?;
    let t2 = Instant::now();
    let stat = Stat {
        name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        camera: e.camera,
        width: e.width,
        height: e.height,
        raw_width: e.raw_width,
        raw_height: e.raw_height,
        bytes: buf.len(),
        read_ms: (t1 - t0).as_secs_f64() * 1e3,
        extract_ms: (t2 - t1).as_secs_f64() * 1e3,
    };
    Ok((e.jpeg, stat))
}

fn preview(st: &Spike, id: usize) -> Result<Arc<Vec<u8>>, String> {
    let path = st.files.lock().unwrap().get(id).cloned().ok_or("okänt id")?;
    if let Some(b) = st.cache.lock().unwrap().0.get(&path) {
        return Ok(b.clone());
    }
    let (jpeg, stat) = extract(&path)?;
    let jpeg = Arc::new(jpeg);
    st.stats.lock().unwrap().insert(path.clone(), stat);
    let mut c = st.cache.lock().unwrap();
    if c.0.insert(path.clone(), jpeg.clone()).is_none() {
        c.1.push_back(path);
        if c.1.len() > CACHE_MAX {
            let old = c.1.pop_front().unwrap();
            c.0.remove(&old);
        }
    }
    Ok(jpeg)
}

#[tauri::command]
fn open_folder(dir: String, st: State<Spike>) -> Result<Vec<String>, String> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && is_raw(p))
        .collect();
    v.sort();
    let names = v.iter().map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
    *st.files.lock().unwrap() = v;
    *st.cache.lock().unwrap() = Default::default();
    st.stats.lock().unwrap().clear();
    Ok(names)
}

#[tauri::command]
fn stat(id: usize, st: State<Spike>) -> Option<Stat> {
    let path = st.files.lock().unwrap().get(id).cloned()?;
    st.stats.lock().unwrap().get(&path).cloned()
}

/// R2: tar ut inbäddad bild ur varje fil i mappen, en i taget, för rena tider per kameramodell.
#[tauri::command]
async fn scan_all(app: tauri::AppHandle) -> Vec<Result<Stat, String>> {
    let files = app.state::<Spike>().files.lock().unwrap().clone();
    tauri::async_runtime::spawn_blocking(move || {
        files.iter().map(|p| extract(p).map(|(_, s)| s).map_err(|e| format!("{}: {e}", p.display()))).collect()
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
fn save_report(json: String) -> Result<String, String> {
    let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../reports"));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let path = dir.join(format!("spike-{}-{secs}.json", std::env::consts::OS));
    std::fs::write(&path, json).map_err(|e| e.to_string())?;
    Ok(path.canonicalize().unwrap_or(path).display().to_string())
}

/// `spike-viewer [mapp] [--bench] [--mode=full|screen]`, tolkas i ui/main.js.
#[tauri::command]
fn startup_args() -> Vec<String> {
    std::env::args().skip(1).collect()
}

#[derive(Default, Serialize)]
struct ImportStats {
    files: u64,
    bytes: u64,
    errors: u64,
    secs: f64,
    mb_per_s: f64,
}

static IMPORT: Mutex<Option<(Instant, u64, u64, u64)>> = Mutex::new(None);

/// Importlast för R1: `kort` trådar läser var sin halva av mappen, skriver, synkar, läser tillbaka,
/// jämför kontrollsumma och raderar kopian. Upprepas tills appen stängs.
// shortcut: tillbakaläsningen går via OS-cachen (ingen FILE_FLAG_NO_BUFFERING), så den riktiga importen läser mer från disk.
fn start_import_load(dir: PathBuf, cards: usize) {
    use std::hash::{DefaultHasher, Hasher};
    use std::io::Write;
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir).into_iter().flatten().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_file()).collect();
    files.sort();
    let dest = std::env::temp_dir().join(format!("fotourval-importlast-{}", std::process::id()));
    std::fs::create_dir_all(&dest).ok();
    *IMPORT.lock().unwrap() = Some((Instant::now(), 0, 0, 0));
    let hash = |b: &[u8]| {
        let mut h = DefaultHasher::new();
        h.write(b);
        h.finish()
    };
    for k in 0..cards {
        let mine: Vec<PathBuf> = files.iter().skip(k).step_by(cards).cloned().collect();
        let dest = dest.clone();
        std::thread::spawn(move || loop {
            for src in &mine {
                let res = (|| -> std::io::Result<usize> {
                    let buf = std::fs::read(src)?;
                    let want = hash(&buf);
                    let out = dest.join(format!("{k}-{}", src.file_name().unwrap().to_string_lossy()));
                    let mut f = std::fs::File::options().write(true).create_new(true).open(&out)?;
                    f.write_all(&buf)?;
                    f.sync_all()?;
                    drop(f);
                    let ok = hash(&std::fs::read(&out)?) == want;
                    std::fs::remove_file(&out)?;
                    if ok { Ok(buf.len()) } else { Err(std::io::Error::other("kontrollsumman stämmer inte")) }
                })();
                let mut g = IMPORT.lock().unwrap();
                let s = g.as_mut().unwrap();
                match res {
                    Ok(n) => { s.1 += 1; s.2 += n as u64; }
                    Err(_) => s.3 += 1,
                }
            }
        });
    }
}

#[tauri::command]
fn import_stats() -> Option<ImportStats> {
    let (t0, files, bytes, errors) = (*IMPORT.lock().unwrap())?;
    let secs = t0.elapsed().as_secs_f64();
    Some(ImportStats { files, bytes, errors, secs, mb_per_s: bytes as f64 / 1e6 / secs })
}

#[tauri::command]
fn quit(app: tauri::AppHandle) {
    app.exit(0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--import-load") {
        if let Some(d) = args.iter().find(|a| !a.starts_with("--")) {
            start_import_load(PathBuf::from(d), 2);
        }
    }
    tauri::Builder::default()
        .manage(Spike::default())
        .register_asynchronous_uri_scheme_protocol("fotourval", |ctx, req, responder| {
            let app = ctx.app_handle().clone();
            let id = req.uri().path().trim_start_matches("/preview/").parse::<usize>();
            // shortcut: en tråd per begäran; schemaläggare med prioritet och avbrott kommer i steg 2.
            std::thread::spawn(move || {
                let res = id.map_err(|e| e.to_string()).and_then(|id| preview(&app.state::<Spike>(), id));
                let resp = match res {
                    // CORS: skärmläget hämtar med fetch() från appens eget ursprung.
                    Ok(b) => Response::builder()
                        .header("Content-Type", "image/jpeg")
                        .header("Access-Control-Allow-Origin", "*")
                        .body(b.to_vec()),
                    Err(e) => Response::builder().status(500).header("Content-Type", "text/plain").body(e.into_bytes()),
                };
                responder.respond(resp.unwrap());
            });
        })
        .invoke_handler(tauri::generate_handler![open_folder, stat, scan_all, save_report, startup_args, import_stats, quit])
        .run(tauri::generate_context!())
        .expect("kunde inte starta appen");
}
