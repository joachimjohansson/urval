#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Fotourval, steg 3: granskning. Gränssnittet ligger i ../ui; allt tungt görs i fotourval-core.
//! Bilder levereras via protokollet `fu://` (på Windows `http://fu.localhost`): /t|s|f/<id>?p=<prioritet>.
use fotourval_core::preview::{Item, Level, Previews};
use fotourval_core::rusqlite::Connection;
use fotourval_core::{cache, db, preview, query, sched};
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{http::Response, Manager, State};

struct Job {
    conn: Connection,
    items: HashMap<i64, Item>,
}

struct AppState {
    job: Mutex<Option<Job>>,
    previews: Previews,
}

#[derive(Serialize)]
struct PhotoDto {
    id: i64,
    name: String,
    time: String,
    estimated: bool,
    camera: String,
    rating: i64,
    color: String,
    flag: String,
}

#[tauri::command]
fn open_job(dir: String, st: State<AppState>) -> Result<Vec<PhotoDto>, String> {
    let dir = PathBuf::from(dir.trim());
    if !dir.join(db::CATALOG_DIR).join("catalog.db").exists() {
        return Err(format!("{} är inget jobb (ingen katalog). Importera först med fu import.", dir.display()));
    }
    let conn = db::open(&dir).map_err(|e| e.to_string())?;
    let items = query::items(&conn, &dir).map_err(|e| e.to_string())?.into_iter().map(|i| (i.id, i)).collect();
    let photos = query::photos(&conn).map_err(|e| e.to_string())?;
    *st.job.lock().unwrap() = Some(Job { conn, items });
    Ok(photos
        .into_iter()
        .map(|p| PhotoDto { id: p.id, name: p.name, time: p.time, estimated: p.estimated, camera: p.camera, rating: p.rating, color: p.color, flag: p.flag })
        .collect())
}

#[tauri::command]
fn set_marks(ids: Vec<i64>, rating: Option<i64>, color: Option<String>, flag: Option<String>, st: State<AppState>) -> Result<usize, String> {
    let mut g = st.job.lock().unwrap();
    let job = g.as_mut().ok_or("inget jobb öppet")?;
    query::set_marks(&mut job.conn, &ids, rating, color.as_deref(), flag.as_deref())
}

/// Användaren tittar på `current`: P0 för den, P1 för grannarna; köade P0/P1 för andra bilder avbryts.
#[tauri::command]
fn focus(current: i64, neighbors: Vec<i64>, st: State<AppState>) {
    let g = st.job.lock().unwrap();
    let Some(job) = g.as_ref() else { return };
    let Some(cur) = job.items.get(&current).cloned() else { return };
    let ns: Vec<Item> = neighbors.iter().filter_map(|i| job.items.get(i).cloned()).collect();
    drop(g);
    st.previews.focus(&cur, &ns, Box::new(|_| {}));
}

#[tauri::command]
fn startup_args() -> Vec<String> {
    std::env::args().skip(1).collect()
}

#[tauri::command]
fn save_report(json: String) -> Result<String, String> {
    let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../reports"));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let path = dir.join(format!("r1-{}-{secs}.json", std::env::consts::OS));
    std::fs::write(&path, json).map_err(|e| e.to_string())?;
    Ok(path.canonicalize().unwrap_or(path).display().to_string())
}

#[tauri::command]
fn quit(app: tauri::AppHandle) {
    app.exit(0)
}

fn text(status: u16, msg: String) -> Response<Vec<u8>> {
    Response::builder().status(status).header("Content-Type", "text/plain; charset=utf-8").header("Access-Control-Allow-Origin", "*").body(msg.into_bytes()).unwrap()
}

fn main() {
    let cache = cache::Cache::new(cache::default_dir(), 20 << 30).expect("kunde inte skapa cachemappen");
    let previews = Previews::new(cache, sched::Scheduler::default_threads(), preview::SCREEN_EDGE);
    tauri::Builder::default()
        .manage(AppState { job: Mutex::new(None), previews })
        .register_asynchronous_uri_scheme_protocol("fu", |ctx, req, responder| {
            let app = ctx.app_handle().clone();
            let st = app.state::<AppState>();
            let mut parts = req.uri().path().trim_start_matches('/').split('/');
            let (lvl, id) = (parts.next().and_then(Level::parse), parts.next().and_then(|s| s.parse::<i64>().ok()));
            let prio = req.uri().query().and_then(|q| q.strip_prefix("p=")).and_then(|p| p.parse().ok());
            let (Some(level), Some(id)) = (lvl, id) else { return responder.respond(text(400, "ogiltig adress".into())) };
            let item = st.job.lock().unwrap().as_ref().and_then(|j| j.items.get(&id).cloned());
            let Some(item) = item else { return responder.respond(text(404, format!("bild {id} finns inte i jobbet"))) };
            let prio = prio.unwrap_or(if level == Level::Thumb { sched::P_THUMBS } else { sched::P_VISIBLE });
            st.previews.request(&item, level, prio, Box::new(move |r| {
                let resp = match r.and_then(|p| std::fs::read(&p).map_err(|e| e.to_string())) {
                    Ok(b) => Response::builder().header("Content-Type", "image/jpeg").header("Access-Control-Allow-Origin", "*").header("Cache-Control", "no-store").body(b).unwrap(),
                    Err(e) => text(503, e),
                };
                responder.respond(resp);
            }));
        })
        .invoke_handler(tauri::generate_handler![open_job, set_marks, focus, startup_args, save_report, quit])
        .run(tauri::generate_context!())
        .expect("kunde inte starta Fotourval");
}
