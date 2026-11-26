#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Urval: granskning (steg 3) och metadata (steg 4). Gränssnittet ligger i ../ui; allt tungt görs i urval-core.
//! Bilder levereras via protokollet `fu://` (på Windows `http://fu.localhost`): /t|s|f/<id>?p=<prioritet>.
//! XMP synkas i en egen tråd var 2:a sekund: katalogens ändringar skrivs, andra programs ändringar hämtas in.
use urval_core::exiftool::ExifTool;
use urval_core::preview::{Item, Level, Previews};
use urval_core::rusqlite::Connection;
use urval_core::{cache, db, dest, export, fields, live, preview, profile, query, queue, rename, sched, xmp};
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{http::Response, Emitter, Manager, State};

struct Job {
    dir: PathBuf,
    conn: Connection,
    items: HashMap<i64, Item>,
}

#[derive(Serialize, Clone, Default)]
struct XmpStatus {
    pending: i64,
    conflicts: i64,
    /// Ökar varje gång andra programs ändringar har hämtats in, så att gränssnittet vet när det ska läsa om.
    pulled: u64,
    error: Option<String>,
}

struct AppState {
    job: Mutex<Option<Job>>,
    previews: Previews,
    generation: Arc<AtomicU64>,
    xmp: Arc<Mutex<XmpStatus>>,
    /// Egen ExifTool-process för metadatapanelen, så att den inte väntar på synken.
    meta_et: Mutex<Option<ExifTool>>,
    /// Senaste fel från uppladdningskön som inte gäller en enskild fil.
    queue_error: Arc<Mutex<Option<String>>>,
    /// Pågående mottagning från kameran, om någon.
    live: Mutex<Option<live::Live>>,
    live_status: Arc<Mutex<LiveStatus>>,
    /// Skärpebedömningar som väntar i schemaläggaren för det öppna jobbet.
    sharp_left: Arc<std::sync::atomic::AtomicUsize>,
    /// Sätts av Stoppa i DNG-dialogen; konverteringen slutar efter filen som håller på.
    dng_stop: std::sync::atomic::AtomicBool,
}

// ---------- skärpebedömning (steg 12) ----------

#[derive(Serialize)]
struct SharpStatus {
    enabled: bool,
    left: usize,
}

/// Köar bedömning av jobbets obedömda bilder som P6: de körs bara när inget viktigare väntar i schemaläggaren.
/// Varje färdig bild skickas till gränssnittet som `sharp-result`.
fn start_sharp(app: &tauri::AppHandle, dir: &std::path::Path, gen: u64) -> Result<(), String> {
    use urval_core::sharp;
    let st = app.state::<AppState>();
    let conn = db::open(dir).map_err(|e| e.to_string())?;
    if !sharp::enabled(&conn) {
        return Ok(());
    }
    let items: HashMap<i64, Item> = query::items(&conn, dir).map_err(|e| e.to_string())?.into_iter().map(|i| (i.id, i)).collect();
    let todo = sharp::pending(&conn, dir).map_err(|e| e.to_string())?;
    for (id, path) in todo {
        let device = items.get(&id).map(|i| i.device.clone());
        let (app2, dir2) = (app.clone(), dir.to_path_buf());
        let queued = st.previews.sched.submit(&format!("sharp:{id}"), sched::P_SHARPNESS, device.as_deref(), move |io| {
            let st = app2.state::<AppState>();
            st.sharp_left.fetch_sub(1, Ordering::SeqCst);
            if st.generation.load(Ordering::SeqCst) != gen {
                return; // ett annat jobb har öppnats
            }
            let a = sharp::analyze_file(&path, io).unwrap_or_else(|e| sharp::Analysis { score: None, flagged: false, confidence: "", region: [0.0; 4], note: e });
            if db::open(&dir2).and_then(|c| sharp::store(&c, id, &a)).is_ok() {
                let r = a.region.map(f64::from);
                let dto = query::Sharp { flagged: a.flagged, confidence: a.confidence.to_string(), region: r, note: a.note };
                let _ = app2.emit("sharp-result", (id, dto, st.sharp_left.load(Ordering::SeqCst)));
            }
        });
        if queued {
            st.sharp_left.fetch_add(1, Ordering::SeqCst);
        }
    }
    Ok(())
}

fn stop_sharp(st: &AppState) {
    let n = st.previews.sched.cancel_where(|k, _| k.starts_with("sharp:"));
    let _ = st.sharp_left.try_update(Ordering::SeqCst, Ordering::SeqCst, |v| Some(v.saturating_sub(n)));
}

#[tauri::command]
fn sharp_status(st: State<AppState>) -> Result<SharpStatus, String> {
    let g = st.job.lock().unwrap();
    let job = g.as_ref().ok_or("inget jobb öppet")?;
    Ok(SharpStatus { enabled: urval_core::sharp::enabled(&job.conn), left: st.sharp_left.load(Ordering::SeqCst) })
}

/// Slår på eller av skärpebedömningen för jobbet. Påslagen köas alla obedömda bilder.
#[tauri::command]
fn set_sharp(on: bool, st: State<AppState>, app: tauri::AppHandle) -> Result<SharpStatus, String> {
    let dir = {
        let g = st.job.lock().unwrap();
        let job = g.as_ref().ok_or("inget jobb öppet")?;
        urval_core::sharp::set_enabled(&job.conn, on).map_err(|e| e.to_string())?;
        job.dir.clone()
    };
    if on {
        start_sharp(&app, &dir, st.generation.load(Ordering::SeqCst))?;
    } else {
        stop_sharp(&st);
    }
    sharp_status(st)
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
    caption: String,
    keywords: String,
    creator: String,
    rights: String,
    conflicts: Vec<String>,
    duration_ms: i64,
    codec: String,
    sharp: Option<query::Sharp>,
    pair: Vec<String>,
    #[serde(flatten)]
    news: std::collections::BTreeMap<String, String>,
}

fn dtos(c: &Connection) -> Result<Vec<PhotoDto>, String> {
    Ok(query::photos(c)
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|p| PhotoDto {
            id: p.id,
            name: p.name,
            time: p.time,
            estimated: p.estimated,
            camera: p.camera,
            rating: p.rating,
            color: p.color,
            flag: p.flag,
            caption: p.caption,
            keywords: p.keywords,
            creator: p.creator,
            rights: p.rights,
            conflicts: p.conflicts,
            duration_ms: p.duration_ms,
            codec: p.codec,
            sharp: p.sharp,
            pair: p.pair,
            news: p.news,
        })
        .collect())
}

/// Sökvägen som `<video>` ska spela: originalet, eller med `proxy` en H.264-kopia (skapas vid behov).
#[tauri::command]
async fn video_src(id: i64, proxy: bool, app: tauri::AppHandle) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let item = st.job.lock().unwrap().as_ref().and_then(|j| j.items.get(&id).cloned()).ok_or("okänt klipp")?;
        let p = if proxy { urval_core::video::ensure_proxy(&item.path, &item.content)? } else { item.path };
        Ok(p.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Kodekmatrisen (bench/video-matrix.ps1): filerna i en mapp, som appen sedan provar att spela upp.
#[tauri::command]
fn matrix_files(dir: String, app: tauri::AppHandle) -> Result<Vec<String>, String> {
    let dir = PathBuf::from(dir);
    app.asset_protocol_scope().allow_directory(&dir, false).map_err(|e| e.to_string())?;
    let mut v: Vec<String> = std::fs::read_dir(&dir).map_err(|e| e.to_string())?.flatten().filter(|e| e.path().is_file()).map(|e| e.path().to_string_lossy().into_owned()).collect();
    v.sort();
    Ok(v)
}

/// Synkar XMP för jobbet tills ett annat jobb öppnas (generationen ändras).
fn start_xmp_sync(dir: PathBuf, gen: u64, current: Arc<AtomicU64>, status: Arc<Mutex<XmpStatus>>) {
    std::thread::spawn(move || {
        let mut et: Option<ExifTool> = None;
        while current.load(Ordering::SeqCst) == gen {
            let r = (|| -> Result<(i64, i64, usize), String> {
                // Varje varv: utan ändringar kostar det bara en stat per sidecar och inget ExifTool-anrop.
                // shortcut: för jobb med tiotusentals bilder bör filbevakning (notify) ersätta avsökningen.
                let mut c = db::open(&dir).map_err(|e| e.to_string())?;
                if et.is_none() {
                    et = Some(ExifTool::start().map_err(|e| e.to_string())?);
                }
                let rep = xmp::sync(&mut c, &dir, et.as_mut().unwrap())?;
                if let Some(e) = rep.errors.first() {
                    return Err(e.clone());
                }
                let (p, k) = xmp::pending(&c).map_err(|e| e.to_string())?;
                Ok((p, k, rep.pulled))
            })();
            {
                let mut s = status.lock().unwrap();
                match r {
                    Ok((p, k, pulled)) => {
                        s.pending = p;
                        s.conflicts = k;
                        s.error = None;
                        if pulled > 0 {
                            s.pulled += 1;
                        }
                    }
                    Err(e) => {
                        s.error = Some(e);
                        et = None; // starta om ExifTool vid nästa varv om processen dog
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    });
}

/// Skickar uppladdningskön för jobbet tills ett annat jobb öppnas. Nätfel väntar enligt köns egen väntetid.
fn start_queue(dir: PathBuf, gen: u64, current: Arc<AtomicU64>, status: Arc<Mutex<Option<String>>>) {
    std::thread::spawn(move || {
        while current.load(Ordering::SeqCst) == gen {
            let due = db::open(&dir).ok().and_then(|c| queue::next_due(&c).ok().flatten());
            if due == Some(0) {
                let r = queue::run(&dir, &|d: &dest::Destination| dest::secret(&d.name));
                *status.lock().unwrap() = r.err();
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    });
}

#[derive(Serialize)]
struct QueueStatus {
    active: i64,
    failed: i64,
    sent: i64,
    error: Option<String>,
}

#[tauri::command]
fn queue_status(st: State<AppState>) -> Result<QueueStatus, String> {
    let g = st.job.lock().unwrap();
    let job = g.as_ref().ok_or("inget jobb öppet")?;
    let (active, failed, sent) = queue::counts(&job.conn).map_err(|e| e.to_string())?;
    Ok(QueueStatus { active, failed, sent, error: st.queue_error.lock().unwrap().clone() })
}

#[tauri::command]
fn queue_entries(st: State<AppState>) -> Result<Vec<queue::Entry>, String> {
    let g = st.job.lock().unwrap();
    let job = g.as_ref().ok_or("inget jobb öppet")?;
    queue::entries(&job.conn).map_err(|e| e.to_string())
}

/// `action`: "retry" (alla misslyckade), "cancel" (angivna köade eller misslyckade), "trust" (värdnyckeln för `dest`).
#[tauri::command]
fn queue_action(action: String, ids: Vec<i64>, dest: String, fingerprint: String, st: State<AppState>) -> Result<usize, String> {
    let g = st.job.lock().unwrap();
    let job = g.as_ref().ok_or("inget jobb öppet")?;
    match action.as_str() {
        "retry" => queue::retry(&job.conn, None).map_err(|e| e.to_string()),
        "cancel" => queue::cancel(&job.conn, &ids).map_err(|e| e.to_string()),
        "trust" => queue::trust_and_retry(&job.conn, &dest, &fingerprint),
        _ => Err(format!("okänd åtgärd {action}")),
    }
}

#[derive(Serialize)]
struct DestDto {
    #[serde(flatten)]
    d: dest::Destination,
    has_password: bool,
}

#[tauri::command]
fn destinations() -> Result<Vec<DestDto>, String> {
    dest::list()?.into_iter().map(|d| Ok(DestDto { has_password: dest::secret(&d.name)?.is_some(), d })).collect()
}

/// Sparar en mottagare. `password`: None = behåll, "" = ta bort, annars spara i nyckelringen.
/// `old_name`: tidigare namn om mottagaren döps om.
#[tauri::command]
fn save_destination(d: dest::Destination, password: Option<String>, old_name: String) -> Result<(), String> {
    dest::save(&d)?;
    if !old_name.is_empty() && !old_name.eq_ignore_ascii_case(&d.name) {
        let old_secret = dest::secret(&old_name)?;
        dest::remove(&old_name)?;
        if password.is_none() {
            dest::set_secret(&d.name, old_secret.as_deref())?;
        }
    }
    match password {
        Some(p) => dest::set_secret(&d.name, (!p.is_empty()).then_some(p.as_str())),
        None => Ok(()),
    }
}

#[tauri::command]
fn remove_destination(name: String) -> Result<(), String> {
    dest::remove(&name)
}

/// Sparar mottagaren och loggar in i webbläsaren; inloggningen hamnar i nyckelringen. `key` är klientfilen
/// (Google), appnyckeln (Dropbox) eller klient-id (Box); `client_secret` behövs bara för Box.
#[tauri::command]
async fn cloud_login(d: dest::Destination, key: String, client_secret: String, old_name: String) -> Result<(), String> {
    use urval_core::{boxcom, dropbox, gdrive, oauth, onedrive};
    tauri::async_runtime::spawn_blocking(move || {
        let key = key.trim().trim_matches('"').to_string();
        if key.is_empty() {
            return Err("fyll i uppgifterna från tjänsten först".to_string());
        }
        let secret = match d.protocol.as_str() {
            "gdrive" => gdrive::login(&gdrive::read_client_file(std::path::Path::new(&key))?, &oauth::open_browser)?,
            "dropbox" => dropbox::login(&key, &oauth::open_browser)?,
            "onedrive" => onedrive::login(&key, &oauth::open_browser)?,
            "box" => {
                // Tomt fält: behåll klienthemligheten från en tidigare inloggning.
                let old = dest::secret(&old_name).ok().flatten().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).and_then(|v| v["client_secret"].as_str().map(str::to_string));
                let cs = if client_secret.trim().is_empty() { old.ok_or("ange klienthemligheten (Client secret)")? } else { client_secret };
                boxcom::login(&key, &cs, &oauth::open_browser)?
            }
            p => return Err(format!("{p} loggar inte in i webbläsaren")),
        };
        save_destination(d, Some(secret), old_name)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Delningslänk (alla med länken kan se) till mappen `dir` i mottagarens Google Drive.
#[tauri::command]
async fn share_link(dest: String, dir: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let d = dest::load(&dest)?;
        urval_core::transfer::share_link(&d, dest::secret(&d.name)?.as_deref(), &dir)
    })
    .await
    .map_err(|e| e.to_string())?
}

// ---------- live-flöde ----------

#[derive(Serialize, Clone, Default)]
struct LiveStatus {
    running: bool,
    port: u16,
    received: usize,
    imported: usize,
    forwarded: usize,
    /// Bilder som uppfyller vidaresändningsregeln men saknar uppgifter som profilen kräver.
    waiting: usize,
    last: String,
    error: Option<String>,
}

#[derive(Serialize)]
struct LiveSettings {
    config: live::Config,
    has_password: bool,
    ips: Vec<String>,
    passive: String,
}

#[tauri::command]
fn live_settings(st: State<AppState>) -> Result<LiveSettings, String> {
    let g = st.job.lock().unwrap();
    let job = g.as_ref().ok_or("inget jobb öppet")?;
    Ok(LiveSettings { config: live::load_config(&job.dir), has_password: live::password()?.is_some(), ips: live::local_ips(), passive: format!("{}–{}", live::PASSIVE_PORTS.start(), live::PASSIVE_PORTS.end()) })
}

/// `password`: None = behåll det sparade.
#[tauri::command]
fn save_live_settings(config: live::Config, password: Option<String>, st: State<AppState>) -> Result<(), String> {
    let g = st.job.lock().unwrap();
    let job = g.as_ref().ok_or("inget jobb öppet")?;
    live::save_config(&job.dir, &config)?;
    match password.filter(|p| !p.is_empty()) {
        Some(p) => live::set_password(&p),
        None => Ok(()),
    }
}

#[tauri::command]
fn live_start(st: State<AppState>, app: tauri::AppHandle) -> Result<LiveStatus, String> {
    use tauri::Emitter;
    let dir = st.job.lock().unwrap().as_ref().ok_or("inget jobb öppet")?.dir.clone();
    let cfg = live::load_config(&dir);
    let pw = live::password()?.ok_or("ange ett lösenord för kameran först")?;
    *st.live.lock().unwrap() = None; // en tidigare mottagning stoppas innan porten tas igen
    let status = st.live_status.clone();
    let handle = app.clone();
    let l = live::start(&dir, &cfg, &pw, Arc::new(move |e| {
        let st = handle.state::<AppState>();
        {
            let mut s = status.lock().unwrap();
            match &e {
                live::Event::Received { name, .. } => {
                    s.received += 1;
                    s.last = name.clone();
                }
                live::Event::Incomplete { name } => s.last = format!("{name} (ofullständig, väntar på ny sändning)"),
                live::Event::Imported { ids, .. } => s.imported += ids.len(),
                live::Event::Forwarded { queued, waiting } => {
                    s.forwarded += queued;
                    s.waiting = *waiting;
                }
                live::Event::Error { message } => s.error = Some(message.clone()),
            }
        }
        if let live::Event::Imported { .. } = e {
            // Förhandsvisningarna hämtas via jobbets lista över filer, så den måste känna till de nya bilderna.
            if let Some(job) = st.job.lock().unwrap().as_mut() {
                if let Ok(items) = query::items(&job.conn, &job.dir) {
                    job.items = items.into_iter().map(|i| (i.id, i)).collect();
                }
            }
            let _ = handle.emit("live-imported", ());
        }
    }))?;
    let mut s = st.live_status.lock().unwrap();
    *s = LiveStatus { running: true, port: l.port, ..Default::default() };
    *st.live.lock().unwrap() = Some(l);
    Ok(s.clone())
}

#[tauri::command]
fn live_stop(st: State<AppState>) {
    *st.live.lock().unwrap() = None;
    st.live_status.lock().unwrap().running = false;
}

#[tauri::command]
fn live_status(st: State<AppState>) -> LiveStatus {
    st.live_status.lock().unwrap().clone()
}

#[tauri::command]
fn open_job(dir: String, st: State<AppState>, app: tauri::AppHandle) -> Result<Vec<PhotoDto>, String> {
    let dir = PathBuf::from(dir.trim());
    if !dir.is_dir() {
        return Err(format!("{} är ingen mapp", dir.display()));
    }
    // En vanlig mapp öppnas där den ligger, utan import; ett importerat jobb lämnas som det är.
    urval_core::import::adopt(&dir)?;
    // Videon spelas via asset-protokollet (stöder Range, så att man kan spola); bara jobbmappen och proxyerna är tillåtna.
    let scope = app.asset_protocol_scope();
    scope.allow_directory(&dir, false).map_err(|e| e.to_string())?;
    let _ = scope.allow_directory(cache::default_dir().join("proxies"), false);
    let conn = db::open(&dir).map_err(|e| e.to_string())?;
    let items = query::items(&conn, &dir).map_err(|e| e.to_string())?.into_iter().map(|i| (i.id, i)).collect();
    let photos = dtos(&conn)?;
    // Ett annat jobb: mottagningen till det förra stoppas.
    *st.live.lock().unwrap() = None;
    *st.live_status.lock().unwrap() = LiveStatus::default();
    let gen = st.generation.fetch_add(1, Ordering::SeqCst) + 1;
    *st.xmp.lock().unwrap() = XmpStatus::default();
    start_xmp_sync(dir.clone(), gen, st.generation.clone(), st.xmp.clone());
    *st.queue_error.lock().unwrap() = None;
    start_queue(dir.clone(), gen, st.generation.clone(), st.queue_error.clone());
    stop_sharp(&st);
    if let Err(e) = start_sharp(&app, &dir, gen) {
        eprintln!("skärpebedömningen startade inte: {e}");
    }
    *st.job.lock().unwrap() = Some(Job { dir, conn, items });
    Ok(photos)
}

/// Antal bildfiler i det öppna jobbet som bara finns i molnet och därför inte visas (de laddas inte ner i tysthet).
#[tauri::command]
fn cloud_only(st: State<AppState>) -> Result<usize, String> {
    let dir = st.job.lock().unwrap().as_ref().ok_or("inget jobb öppet")?.dir.clone();
    Ok(urval_core::import::cloud_only(&dir).len())
}

/// Läser om bilderna (efter klockkorrigering eller när andra program ändrat XMP).
#[tauri::command]
fn photos(st: State<AppState>) -> Result<Vec<PhotoDto>, String> {
    let g = st.job.lock().unwrap();
    dtos(&g.as_ref().ok_or("inget jobb öppet")?.conn)
}

#[tauri::command]
fn set_marks(ids: Vec<i64>, rating: Option<i64>, color: Option<String>, flag: Option<String>, st: State<AppState>) -> Result<usize, String> {
    let mut g = st.job.lock().unwrap();
    let job = g.as_mut().ok_or("inget jobb öppet")?;
    query::set_marks(&mut job.conn, &ids, rating, color.as_deref(), flag.as_deref())
}

/// Sök och ersätt i textfälten. `field` tom = alla textfält.
#[tauri::command]
fn replace_text(ids: Vec<i64>, field: String, find: String, with: String, ignore_case: bool, st: State<AppState>) -> Result<usize, String> {
    let mut g = st.job.lock().unwrap();
    let job = g.as_mut().ok_or("inget jobb öppet")?;
    query::replace_text(&mut job.conn, &ids, (!field.is_empty()).then_some(field.as_str()), &find, &with, ignore_case)
}

/// GPS från spårloggar (GPX) för bilderna. Returnerar (fick position, utanför spåret).
#[tauri::command]
fn gps_tag(ids: Vec<i64>, files: Vec<String>, tz_offset_s: i64, max_gap_s: i64, st: State<AppState>) -> Result<(usize, usize), String> {
    let mut pts = vec![];
    for f in &files {
        let text = std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"))?;
        pts.extend(urval_core::geo::parse_gpx(&text).map_err(|e| format!("{f}: {e}"))?);
    }
    pts.sort_by_key(|p| p.0);
    let mut g = st.job.lock().unwrap();
    let job = g.as_mut().ok_or("inget jobb öppet")?;
    urval_core::geo::geotag(&mut job.conn, &ids, &pts, tz_offset_s, max_gap_s)
}

/// Ortnamn från OpenStreetMap för bilderna med GPS (egen anslutning: uppslagen tar en sekund var).
#[tauri::command]
async fn gps_places(ids: Vec<i64>, lang: String, app: tauri::AppHandle) -> Result<(usize, Vec<String>), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = app.state::<AppState>().job.lock().unwrap().as_ref().ok_or("inget jobb öppet")?.dir.clone();
        let mut c = db::open(&dir).map_err(|e| e.to_string())?;
        urval_core::geo::place_names(&mut c, &ids, &mut urval_core::geo::openstreetmap(&lang))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Kodersättningarna som text (Photo Mechanics format).
#[tauri::command]
fn codes_get() -> String {
    urval_core::codes::load_text()
}

#[tauri::command]
fn codes_save(text: String) -> Result<usize, String> {
    urval_core::codes::save_text(&text)?;
    Ok(urval_core::codes::parse(&text).len())
}

/// Läser en kodfil (t.ex. från Photo Mechanic) och returnerar texten, utan att spara.
#[tauri::command]
fn codes_import(path: String) -> Result<String, String> {
    urval_core::codes::read_file(std::path::Path::new(&path))
}

#[tauri::command]
fn watermark_get() -> urval_core::watermark::Watermark {
    urval_core::watermark::load()
}

#[tauri::command]
fn watermark_save(wm: urval_core::watermark::Watermark) -> Result<(), String> {
    urval_core::watermark::save(&wm)
}

#[tauri::command]
fn set_text(ids: Vec<i64>, field: String, value: String, st: State<AppState>) -> Result<usize, String> {
    let mut g = st.job.lock().unwrap();
    let job = g.as_mut().ok_or("inget jobb öppet")?;
    query::set_text(&mut job.conn, &ids, &field, &value)
}

#[tauri::command]
fn xmp_status(st: State<AppState>) -> XmpStatus {
    st.xmp.lock().unwrap().clone()
}

#[derive(Serialize)]
struct ConflictDto {
    id: i64,
    field: String,
    ours: String,
    theirs: String,
}

#[tauri::command]
fn conflicts(st: State<AppState>) -> Result<Vec<ConflictDto>, String> {
    let g = st.job.lock().unwrap();
    let c = &g.as_ref().ok_or("inget jobb öppet")?.conn;
    Ok(xmp::conflicts(c).map_err(|e| e.to_string())?.into_iter().map(|k| ConflictDto { id: k.file_id, field: k.field, ours: k.ours, theirs: k.theirs }).collect())
}

#[tauri::command]
fn resolve(id: i64, field: String, keep_theirs: bool, st: State<AppState>) -> Result<(), String> {
    let g = st.job.lock().unwrap();
    xmp::resolve(&g.as_ref().ok_or("inget jobb öppet")?.conn, id, &field, keep_theirs)
}

/// All metadata i originalfilen, för metadatapanelen.
#[tauri::command]
async fn metadata(id: i64, app: tauri::AppHandle) -> Result<Vec<(String, String)>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let path = st.job.lock().unwrap().as_ref().and_then(|j| j.items.get(&id).map(|i| i.path.clone())).ok_or("okänd bild")?;
        let mut et = st.meta_et.lock().unwrap();
        if et.is_none() {
            *et = Some(ExifTool::start().map_err(|e| e.to_string())?);
        }
        let r = xmp::all_tags(et.as_mut().unwrap(), &path);
        if r.is_err() {
            *et = None;
        }
        r
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
struct CameraDto {
    id: i64,
    name: String,
    offset_ms: i64,
    files: i64,
}

#[tauri::command]
fn cameras(st: State<AppState>) -> Result<Vec<CameraDto>, String> {
    let g = st.job.lock().unwrap();
    let c = &g.as_ref().ok_or("inget jobb öppet")?.conn;
    Ok(query::cameras(c).map_err(|e| e.to_string())?.into_iter().map(|(id, name, offset_ms, files)| CameraDto { id, name, offset_ms, files }).collect())
}

/// Klockkorrigering för ett kamerahus. Ändrar bara katalogens ordning, aldrig filerna.
#[tauri::command]
fn set_offset(camera: i64, ms: i64, st: State<AppState>) -> Result<Vec<PhotoDto>, String> {
    let mut g = st.job.lock().unwrap();
    let job = g.as_mut().ok_or("inget jobb öppet")?;
    query::set_offset(&job.conn, camera, ms).map_err(|e| e.to_string())?;
    dtos(&job.conn) // förhandsvisningarna beror inte på tiden, bara listans ordning ändras
}

#[derive(Serialize)]
struct RenamePreview {
    /// (nuvarande namn, nytt namn, är sidecar), högst 500 rader
    moves: Vec<(String, String, bool)>,
    total: usize,
    unchanged: usize,
    assets: usize,
    problems: Vec<String>,
    /// Ett tidigare namnbyte avbröts och måste slutföras eller rullas tillbaka först.
    interrupted: bool,
    can_undo: bool,
}

fn rename_flags(c: &Connection) -> (bool, bool) {
    let one = |sql: &str| c.query_row(sql, [], |_| Ok(())).is_ok();
    (one("SELECT 1 FROM rename_op WHERE state = 'running'"), one("SELECT 1 FROM rename_op WHERE state = 'done'"))
}

#[tauri::command]
fn rename_preview(template: String, start: u64, st: State<AppState>) -> Result<RenamePreview, String> {
    let g = st.job.lock().unwrap();
    let job = g.as_ref().ok_or("inget jobb öppet")?;
    let (interrupted, can_undo) = rename_flags(&job.conn);
    let p = match rename::plan(&job.conn, &job.dir, &template, start) {
        Ok(p) => p,
        Err(e) => rename::Plan { problems: vec![e], ..Default::default() }, // t.ex. okänt fält i mallen
    };
    Ok(RenamePreview {
        moves: p.moves.iter().take(500).map(|m| (m.from.clone(), m.to.clone(), m.sidecar)).collect(),
        total: p.moves.len(),
        unchanged: p.unchanged,
        assets: p.assets,
        problems: p.problems,
        interrupted,
        can_undo,
    })
}

/// Läser om förhandsvisningsobjekten (sökvägarna) och bilderna efter ett namnbyte.
fn reload(job: &mut Job) -> Result<Vec<PhotoDto>, String> {
    job.items = query::items(&job.conn, &job.dir).map_err(|e| e.to_string())?.into_iter().map(|i| (i.id, i)).collect();
    dtos(&job.conn)
}

/// `action`: "run" (med mall), "undo", "resume" eller "rollback". Körs utanför huvudtråden.
#[tauri::command]
async fn rename_apply(action: String, template: String, start: u64, app: tauri::AppHandle) -> Result<Vec<PhotoDto>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let mut g = st.job.lock().unwrap();
        let job = g.as_mut().ok_or("inget jobb öppet")?;
        let dir = job.dir.clone();
        match action.as_str() {
            "run" => {
                let plan = rename::plan(&job.conn, &dir, &template, start)?;
                rename::execute(&mut job.conn, &dir, &template, &plan)?;
            }
            "undo" => {
                rename::undo(&mut job.conn, &dir)?;
            }
            "resume" | "rollback" => {
                rename::recover(&mut job.conn, &dir, action == "resume")?;
            }
            _ => return Err(format!("okänd åtgärd {action}")),
        }
        reload(job)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
struct ExportPreview {
    photos: usize,
    files: usize,
    problems: Vec<String>,
    issues: Vec<profile::Issue>,
}

#[derive(Serialize)]
struct FieldDto {
    key: &'static str,
    label: &'static str,
    var: &'static str,
    list: bool,
    news: bool,
    /// Fasta val (kod, text), t.ex. för AI-träning.
    choices: &'static [(&'static str, &'static str)],
}

/// Textfälten i katalogen, för metadatapanelen.
#[tauri::command]
fn text_fields() -> Vec<FieldDto> {
    fields::TEXT_FIELDS.iter().enumerate().map(|(i, f)| FieldDto { key: f.key, label: f.label, var: f.var, list: f.list, news: i >= 4, choices: if f.key == "data_mining" { fields::DATA_MINING } else { &[] } }).collect()
}

/// Mottagarprofilerna (skapar förinställningarna första gången).
#[tauri::command]
fn profiles() -> Result<Vec<profile::Profile>, String> {
    profile::list()
}

/// Planerar med eller utan profil (`profile` tom = ingen).
fn plan_export(job: &Job, dest: &std::path::Path, ids: Vec<i64>, mode: export::Mode, profile: &str, correction: &str) -> Result<export::Plan, String> {
    let sel = export::Selection { ids: Some(ids), ..Default::default() };
    let prof = (!profile.is_empty()).then(|| profile::load(profile)).transpose()?;
    let delivery = prof.as_ref().map(|p| export::Delivery { profile: p, correction });
    export::plan_for(&job.conn, &job.dir, dest, &sel, mode, delivery.as_ref())
}

fn export_mode(original: bool, size: u32, quality: i32, watermark: bool) -> export::Mode {
    if original {
        export::Mode::Original
    } else {
        export::Mode::Jpeg { max_edge: size, quality: quality.clamp(1, 100), watermark }
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn export_preview(ids: Vec<i64>, dest: String, original: bool, size: u32, quality: i32, watermark: bool, profile: String, correction: String, st: State<AppState>) -> Result<ExportPreview, String> {
    let g = st.job.lock().unwrap();
    let job = g.as_ref().ok_or("inget jobb öppet")?;
    let dest = PathBuf::from(dest.trim());
    if dest.as_os_str().is_empty() {
        return Ok(ExportPreview { photos: 0, files: 0, problems: vec!["ange en leveransmapp".into()], issues: vec![] });
    }
    let p = plan_export(job, &dest, ids, export_mode(original, size, quality, watermark), &profile, &correction)?;
    Ok(ExportPreview { photos: p.photos, files: p.items.len(), problems: p.problems, issues: p.issues })
}

#[derive(Serialize)]
struct ExportResult {
    exported: usize,
    decoded_raw: usize,
    warnings: Vec<String>,
    errors: Vec<String>,
}

#[derive(Serialize)]
struct SendPreview {
    #[serde(flatten)]
    plan: ExportPreview,
    /// Bilder som redan är skickade eller köade till mottagaren.
    skipped: usize,
}

#[allow(clippy::too_many_arguments)]
fn send_request<'a>(d: &'a dest::Destination, prof: Option<&'a profile::Profile>, ids: Vec<i64>, original: bool, size: u32, quality: i32, watermark: bool, correction: &'a str, resend: bool) -> queue::Request<'a> {
    queue::Request { dest: d, sel: export::Selection { ids: Some(ids), ..Default::default() }, mode: export_mode(original, size, quality, watermark), profile: prof, correction, resend }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn send_preview(ids: Vec<i64>, destination: String, original: bool, size: u32, quality: i32, watermark: bool, profile: String, correction: String, resend: bool, st: State<AppState>) -> Result<SendPreview, String> {
    let g = st.job.lock().unwrap();
    let job = g.as_ref().ok_or("inget jobb öppet")?;
    let d = dest::load(&destination)?;
    let prof = (!profile.is_empty()).then(|| profile::load(&profile)).transpose()?;
    let (p, skipped) = queue::plan(&job.conn, &job.dir, &send_request(&d, prof.as_ref(), ids, original, size, quality, watermark, &correction, resend))?;
    Ok(SendPreview { plan: ExportPreview { photos: p.photos, files: p.items.len(), problems: p.problems, issues: p.issues }, skipped: skipped.len() })
}

/// Förbereder filerna och lägger dem i kön; kötråden skickar dem. Händelsen "export-progress" visar förberedelsen.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn send_run(ids: Vec<i64>, destination: String, original: bool, size: u32, quality: i32, watermark: bool, profile: String, correction: String, resend: bool, app: tauri::AppHandle) -> Result<(usize, Vec<String>), String> {
    use tauri::Emitter;
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let d = dest::load(&destination)?;
        let prof = (!profile.is_empty()).then(|| profile::load(&profile)).transpose()?;
        // Egen katalogkoppling, så att gränssnittet inte väntar medan filerna förbereds.
        let dir = st.job.lock().unwrap().as_ref().ok_or("inget jobb öppet")?.dir.clone();
        let mut c = db::open(&dir).map_err(|e| e.to_string())?;
        let e = queue::enqueue(&mut c, &dir, &send_request(&d, prof.as_ref(), ids, original, size, quality, watermark, &correction, resend), &|done, total| {
            let _ = app.emit("export-progress", (done, total));
        })?;
        // De filer som gick att förbereda är köade även om andra misslyckades; felen visas i dialogen.
        Ok((e.queued, e.export.errors))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Exporterar utanför huvudtråden och skickar händelsen "export-progress" med (klara, totalt).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn export_run(ids: Vec<i64>, dest: String, original: bool, size: u32, quality: i32, watermark: bool, profile: String, correction: String, app: tauri::AppHandle) -> Result<ExportResult, String> {
    use tauri::Emitter;
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let (dir, plan, mode) = {
            let g = st.job.lock().unwrap();
            let job = g.as_ref().ok_or("inget jobb öppet")?;
            let mode = export_mode(original, size, quality, watermark);
            (job.dir.clone(), plan_export(job, &PathBuf::from(dest.trim()), ids, mode, &profile, &correction)?, mode)
        };
        let threads = sched::Scheduler::default_threads();
        let r = export::run(&dir, &PathBuf::from(dest.trim()), &plan, mode, threads, &|done, total| {
            let _ = app.emit("export-progress", (done, total));
        })?;
        Ok(ExportResult { exported: r.exported, decoded_raw: r.decoded_raw, warnings: r.warnings, errors: r.errors })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Kryssrutan "Kamerans färger i 100 %": RAW-avkodad 100 % med den inbäddade bildens färger eller neutral.
#[tauri::command]
fn set_camera_look(on: bool) {
    urval_core::preview::set_camera_look(on);
}

/// Huvudfönstret är dolt medan startbilden visas; gränssnittet anropar detta när det har laddat (och öppnat mappen).
#[tauri::command]
fn app_ready(app: tauri::AppHandle) {
    show_main(&app);
}

fn show_main(app: &tauri::AppHandle) {
    if let Some(m) = app.get_webview_window("main") {
        if !m.is_visible().unwrap_or(true) {
            let _ = m.show();
            let _ = m.set_focus();
        }
    }
    if let Some(s) = app.get_webview_window("splash") {
        let _ = s.close();
    }
}

/// Hur många RAW-filer de valda bilderna har och hur stora de är, för frågan i DNG-dialogen.
#[tauri::command]
fn dng_plan(ids: Vec<i64>, st: State<AppState>) -> Result<(usize, u64), String> {
    let dir = st.job.lock().unwrap().as_ref().ok_or("inget jobb öppet")?.dir.clone();
    urval_core::dng::plan(&dir, &ids)
}

#[derive(Serialize)]
struct DngResult {
    converted: usize,
    bytes_before: u64,
    bytes_after: u64,
    stopped: usize,
    problems: Vec<String>,
}

/// Konverterar de valda bildernas RAW-filer till DNG (core::dng). Förlopp skickas som `dng-progress`.
/// `dng_stop` avbryter efter filen som håller på. Gränssnittet öppnar jobbet på nytt efteråt.
#[tauri::command]
async fn dng_convert(ids: Vec<i64>, preview_full: Option<bool>, lossy: Option<bool>, app: tauri::AppHandle) -> Result<DngResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let dir = st.job.lock().unwrap().as_ref().ok_or("inget jobb öppet")?.dir.clone();
        st.dng_stop.store(false, Ordering::SeqCst);
        let r = urval_core::dng::convert(&dir, &ids, urval_core::dng::Options { preview_full: preview_full.unwrap_or(true), lossy: lossy.unwrap_or(false) }, &st.dng_stop, &|p| {
            let _ = app.emit("dng-progress", p);
        })?;
        Ok(DngResult { converted: r.converted, bytes_before: r.bytes_before, bytes_after: r.bytes_after, stopped: r.stopped, problems: r.skipped.into_iter().chain(r.errors).collect() })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn dng_stop(st: State<AppState>) {
    st.dng_stop.store(true, Ordering::SeqCst);
}

/// Långsidan för 100 % när bilden RAW-avkodas (annars `None`): gränssnittet visar förhandsvisningen i den storleken
/// medan avkodningen pågår.
#[tauri::command]
async fn zoom_hint(id: i64, app: tauri::AppHandle) -> Option<u32> {
    let path = app.state::<AppState>().job.lock().unwrap().as_ref()?.items.get(&id)?.path.clone();
    tauri::async_runtime::spawn_blocking(move || urval_core::preview::decoded_long_edge(&path)).await.ok().flatten()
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
    // Före webbvyn: dess data ligger i mappen som flyttas från det gamla namnet Fotourval.
    urval_core::legacy::migrate_app_dirs();
    let cache = cache::Cache::new(cache::default_dir(), 20 << 30).expect("kunde inte skapa cachemappen");
    let previews = Previews::new(cache, sched::Scheduler::default_threads(), preview::SCREEN_EDGE);
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // Windows standardläge tar inte hänsyn till ett aktivitetsfält till höger eller överst; lägg fönstret
            // mitt i arbetsytan (skärmen utan aktivitetsfält) och krymp det om det inte får plats.
            if let Some(w) = app.get_webview_window("main") {
                if let (Ok(Some(m)), Ok(size), Ok(inner)) = (w.current_monitor(), w.outer_size(), w.inner_size()) {
                    let a = m.work_area();
                    let (wd, ht) = (size.width.min(a.size.width), size.height.min(a.size.height));
                    // set_size gäller innerytan; ramen och titelraden ligger utanför.
                    let _ = w.set_size(tauri::PhysicalSize::new(wd - (size.width - inner.width), ht - (size.height - inner.height)));
                    let _ = w.set_position(tauri::PhysicalPosition::new(a.position.x + (a.size.width - wd) as i32 / 2, a.position.y + (a.size.height - ht) as i32 / 2));
                }
            }
            // Om gränssnittet aldrig säger att det är klart (t.ex. ett fel i JS) visas huvudfönstret ändå.
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(15));
                show_main(&handle);
            });
            // I installationen följer ExifTool med som resurs; utvecklingsbyggen använder den installerade.
            if std::env::var_os("FU_EXIFTOOL").is_none() {
                if let Ok(dir) = app.path().resource_dir() {
                    let et = dir.join("exiftool").join("ExifTool.exe");
                    if et.is_file() {
                        std::env::set_var("FU_EXIFTOOL", et);
                    }
                }
            }
            Ok(())
        })
        .manage(AppState { job: Mutex::new(None), previews, generation: Arc::default(), xmp: Arc::default(), meta_et: Mutex::new(None), queue_error: Arc::default(), live: Mutex::new(None), live_status: Arc::default(), sharp_left: Arc::default(), dng_stop: Default::default() })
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
        .invoke_handler(tauri::generate_handler![
            open_job, app_ready, cloud_only, photos, set_marks, set_text, replace_text, gps_tag, gps_places, codes_get, codes_save, codes_import, watermark_get, watermark_save, xmp_status, conflicts, resolve, metadata, cameras, set_offset, rename_preview, rename_apply, export_preview, export_run, zoom_hint, set_camera_look, dng_plan, dng_convert, dng_stop, text_fields, profiles, send_preview, send_run, queue_status, queue_entries, queue_action, destinations,
            save_destination, remove_destination, cloud_login, share_link, sharp_status, set_sharp, live_settings, save_live_settings, live_start, live_stop, live_status, video_src, matrix_files, focus,
            startup_args, save_report, quit
        ])
        .run(tauri::generate_context!())
        .expect("kunde inte starta Urval");
}
