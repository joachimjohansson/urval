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

mod duplicate_search;
#[cfg(feature = "faces")]
mod faces;
mod folder_view;
mod register;
mod import_cards;
mod import_commands;
mod trash;
use folder_view::{Folder, FolderView};

struct Job {
    view: FolderView,
    items: HashMap<i64, Item>,
}

struct PreparedJob {
    job: Job,
    dirs: Vec<PathBuf>,
    warm_items: Vec<Item>,
}

#[derive(Default)]
struct FolderOpen {
    latest: u64,
    prepared: Option<PreparedJob>,
}

#[tauri::command]
async fn external_open(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("external") {
        return window.set_focus().map_err(|e| e.to_string());
    }
    let main = app.get_webview_window("main").ok_or("Huvudfönstret saknas")?;
    let current = main.current_monitor().map_err(|e| e.to_string())?;
    let other = main.available_monitors().map_err(|e| e.to_string())?.into_iter()
        .find(|monitor| current.as_ref().is_some_and(|c| c.position() != monitor.position()));
    let window = tauri::WebviewWindowBuilder::new(&app, "external", tauri::WebviewUrl::App("external.html".into()))
        .title("Urval").inner_size(900.0, 650.0).min_inner_size(320.0, 240.0)
        .build().map_err(|e| e.to_string())?;
    if let Some(monitor) = other {
        let area = monitor.work_area();
        let size = window.outer_size().map_err(|e| e.to_string())?;
        let x = area.position.x + area.size.width.saturating_sub(size.width) as i32 / 2;
        let y = area.position.y + area.size.height.saturating_sub(size.height) as i32 / 2;
        window.set_position(tauri::PhysicalPosition::new(x, y)).map_err(|e| e.to_string())?;
        window.set_fullscreen(true).map_err(|e| e.to_string())?;
    } else {
        window.center().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn external_update(app: tauri::AppHandle, photo: serde_json::Value) {
    let _ = app.emit_to("external", "external-photo", photo);
}

#[tauri::command]
fn external_close(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("external") {
        window.close().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn external_fullscreen(app: tauri::AppHandle) -> Result<(), String> {
    let window = app.get_webview_window("external").ok_or("Bildfönstret är stängt")?;
    let fullscreen = window.is_fullscreen().map_err(|e| e.to_string())?;
    window.set_fullscreen(!fullscreen).map_err(|e| e.to_string())
}


impl Job {
    fn image_dirs(&self, ids: &[i64]) -> Result<Vec<(PathBuf, Vec<i64>)>, String> {
        Ok(self.view.groups(ids)?.into_iter().map(|(folder, ids)| (self.view.folders[folder].dir.clone(), ids)).collect())
    }

    fn each_selection<T>(&mut self, ids: &[i64], mut op: impl FnMut(&mut Folder, &[i64]) -> Result<T, String>) -> Result<Vec<T>, String> {
        self.view.groups(ids)?.into_iter().map(|(folder, ids)| op(&mut self.view.folders[folder], &ids)).collect()
    }
}

#[derive(Serialize, Clone, Default)]
struct XmpStatus {
    pending: i64,
    conflicts: i64,
    /// Ökar varje gång andra programs ändringar har hämtats in, så att gränssnittet vet när det ska läsa om.
    pulled: u64,
    /// Antal avslutade synkvarv, så att gränssnittet vet när det sparade är skrivet.
    round: u64,
    error: Option<String>,
}

struct AppState {
    job: Mutex<Option<Job>>,
    folder_open: Mutex<FolderOpen>,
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
fn start_sharp(app: &tauri::AppHandle, folder: usize, dir: &std::path::Path, gen: u64) -> Result<(), String> {
    use urval_core::sharp;
    let st = app.state::<AppState>();
    let conn = db::open(dir).map_err(|e| e.to_string())?;
    if !sharp::enabled(&conn) {
        return Ok(());
    }
    let items: HashMap<i64, Item> = query::items(&conn, dir).map_err(|e| e.to_string())?.into_iter().map(|i| (i.id, i)).collect();
    let todo = sharp::pending(&conn, dir).map_err(|e| e.to_string())?;
    // Synka köläggningen med mappbytet, efter filsystemanropen.
    let _job = st.job.lock().unwrap();
    if st.generation.load(Ordering::SeqCst) != gen { return Ok(()); }
    for (id, path) in todo {
        let device = items.get(&id).map(|i| i.device.clone());
        let (app2, dir2) = (app.clone(), dir.to_path_buf());
        let queued = st.previews.sched.submit(&format!("sharp:{gen}:{folder}:{id}"), sched::P_SHARPNESS, device.as_deref(), move |io| {
            let st = app2.state::<AppState>();
            if st.generation.load(Ordering::SeqCst) != gen {
                return; // ett annat jobb har öppnats
            }
            let _ = st.sharp_left.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| Some(n.saturating_sub(1)));
            let a = sharp::analyze_file(&path, io).unwrap_or_else(|e| sharp::Analysis { score: None, flagged: false, confidence: "", region: [0.0; 4], note: e });
            if db::open(&dir2).and_then(|c| sharp::store(&c, id, &a)).is_ok() {
                let r = a.region.map(f64::from);
                let dto = query::Sharp { flagged: a.flagged, confidence: a.confidence.to_string(), region: r, note: a.note };
                let global = st.job.lock().unwrap().as_ref().filter(|_| st.generation.load(Ordering::SeqCst) == gen)
                    .and_then(|job| job.view.global_image(folder, id));
                if let Some(id) = global {
                    let _ = app2.emit("sharp-result", (id, dto, st.sharp_left.load(Ordering::SeqCst)));
                }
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
    Ok(SharpStatus { enabled: !job.view.folders.is_empty() && job.view.folders.iter().all(|folder| urval_core::sharp::enabled(&folder.conn)), left: st.sharp_left.load(Ordering::SeqCst) })
}

/// Slår på eller av skärpebedömningen för jobbet. Påslagen köas alla obedömda bilder.
#[tauri::command]
fn set_sharp(on: bool, st: State<AppState>, app: tauri::AppHandle) -> Result<SharpStatus, String> {
    let dirs = {
        let g = st.job.lock().unwrap();
        let job = g.as_ref().ok_or("inget jobb öppet")?;
        job.view.folders.iter().map(|folder| {
            urval_core::sharp::set_enabled(&folder.conn, on).map_err(|e| e.to_string())?;
            Ok(folder.dir.clone())
        }).collect::<Result<Vec<_>, String>>()?
    };
    if on {
        let gen = st.generation.load(Ordering::SeqCst);
        for (folder, dir) in dirs.iter().enumerate() {
            start_sharp(&app, folder, dir, gen)?;
        }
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
    size: i64,
    width: i64,
    height: i64,
    #[serde(flatten)]
    news: std::collections::BTreeMap<String, String>,
}

fn dtos(view: &mut FolderView) -> Result<Vec<PhotoDto>, String> {
    Ok(view.photos()?.into_iter()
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
            size: p.size,
            width: p.width,
            height: p.height,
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
fn start_xmp_sync(dirs: Vec<PathBuf>, gen: u64, current: Arc<AtomicU64>, status: Arc<Mutex<XmpStatus>>) {
    std::thread::spawn(move || {
        let mut et: Option<ExifTool> = None;
        let mut connections = HashMap::<PathBuf, Connection>::new();
        // Kvar att skriva per mapp, så att räknaren gäller alla och kan räkna ner medan en mapp skrivs.
        let mut left = vec![0; dirs.len()];
        let report = |left: &[i64]| {
            let mut s = status.lock().unwrap();
            if current.load(Ordering::SeqCst) == gen { s.pending = left.iter().sum(); }
        };
        while current.load(Ordering::SeqCst) == gen {
            let (mut conflicts, mut pulled, mut error) = (0, 0, None);
            // Först fotograf och bildtext i alla mappar (så att varje fil skrivs en gång), sedan synken.
            for write in [false, true] {
                for (i, dir) in dirs.iter().enumerate() {
                    if current.load(Ordering::SeqCst) != gen { return; }
                    if !dir.is_dir() { connections.remove(dir); left[i] = 0; continue; }
                    let r = (|| -> Result<(), String> {
                        let c = match connections.entry(dir.clone()) {
                            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                            std::collections::hash_map::Entry::Vacant(entry) => entry.insert(db::open(dir).map_err(|e| e.to_string())?),
                        };
                        if et.is_none() {
                            et = Some(ExifTool::start().map_err(|e| e.to_string())?);
                        }
                        let et = et.as_mut().unwrap();
                        if write {
                            let rep = xmp::sync_with(c, dir, et, &mut |n| {
                                left[i] = (left[i] - n as i64).max(0);
                                report(&left);
                            })?;
                            pulled += rep.pulled;
                            if let Some(e) = rep.errors.first() { error = Some(e.clone()); }
                        } else {
                            // En sidecar som synken inte läst än väntar till nästa varv.
                            pulled += urval_core::stamp::apply(c, dir, &urval_core::stamp::load(), et)?;
                        }
                        let (p, k) = xmp::pending(c).map_err(|e| e.to_string())?;
                        left[i] = p;
                        if write { conflicts += k; }
                        Ok(())
                    })();
                    if let Err(e) = r { error = Some(format!("{}: {e}", dir.display())); et = None; }
                    report(&left);
                }
            }
            {
                let mut s = status.lock().unwrap();
                if current.load(Ordering::SeqCst) != gen { return; }
                s.conflicts = conflicts;
                s.error = error;
                if pulled > 0 { s.pulled += 1; }
                s.round += 1;
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    });
}

/// Skickar uppladdningskön för bildmapparna tills ett annat jobb öppnas.
fn start_queue(dirs: Vec<PathBuf>, gen: u64, current: Arc<AtomicU64>, status: Arc<Mutex<Option<String>>>) {
    // Samma lokala katalog kan finnas i både den gamla och den nya vyn under ett mappbyte.
    static RUNNING: Mutex<()> = Mutex::new(());
    std::thread::spawn(move || {
        while current.load(Ordering::SeqCst) == gen {
            for dir in &dirs {
                if current.load(Ordering::SeqCst) != gen { return; }
                if !dir.is_dir() { continue; }
                let _run = RUNNING.lock().unwrap();
                if current.load(Ordering::SeqCst) != gen { return; }
                let due = db::open(dir).ok().and_then(|c| queue::next_due(&c).ok().flatten());
                if due == Some(0) {
                    let r = queue::run(dir, &|d: &dest::Destination| dest::secret(&d.name));
                    if current.load(Ordering::SeqCst) != gen { return; }
                    *status.lock().unwrap() = r.err();
                }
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
    let (mut active, mut failed, mut sent) = (0, 0, 0);
    for folder in &job.view.folders {
        let (a, f, s) = queue::counts(&folder.conn).map_err(|e| e.to_string())?;
        active += a; failed += f; sent += s;
    }
    Ok(QueueStatus { active, failed, sent, error: st.queue_error.lock().unwrap().clone() })
}

#[tauri::command]
fn queue_entries(st: State<AppState>) -> Result<Vec<queue::Entry>, String> {
    let mut g = st.job.lock().unwrap();
    let job = g.as_mut().ok_or("inget jobb öppet")?;
    let mut entries = Vec::new();
    for (index, folder) in job.view.folders.iter().enumerate() {
        for mut entry in queue::entries(&folder.conn).map_err(|e| e.to_string())? {
            entry.id = job.view.queue.register(index, entry.id);
            entries.push(entry);
        }
    }
    entries.sort_by_key(|entry| std::cmp::Reverse((entry.created, entry.id)));
    Ok(entries)
}

/// `action`: retry, cancel eller trust.
#[tauri::command]
fn queue_action(action: String, ids: Vec<i64>, dest: String, fingerprint: String, st: State<AppState>) -> Result<usize, String> {
    let g = st.job.lock().unwrap();
    let job = g.as_ref().ok_or("inget jobb öppet")?;
    let mut n = 0;
    for (index, folder) in job.view.folders.iter().enumerate() {
        n += match action.as_str() {
            "retry" => queue::retry(&folder.conn, None).map_err(|e| e.to_string()),
            "cancel" => {
                let local: Vec<_> = ids.iter().filter_map(|&id| job.view.queue.get(id))
                    .filter_map(|(i, id)| (i == index).then_some(id)).collect();
                queue::cancel(&folder.conn, &local).map_err(|e| e.to_string())
            }
            "trust" => queue::trust_and_retry(&folder.conn, &dest, &fingerprint),
            _ => Err(format!("okänd åtgärd {action}")),
        }?;
    }
    Ok(n)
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
    Ok(LiveSettings { config: live::load_config(&job.view.single_folder()?.dir), has_password: live::password()?.is_some(), ips: live::local_ips(), passive: format!("{}–{}", live::PASSIVE_PORTS.start(), live::PASSIVE_PORTS.end()) })
}

/// `password`: None = behåll det sparade.
#[tauri::command]
fn save_live_settings(config: live::Config, password: Option<String>, st: State<AppState>) -> Result<(), String> {
    let g = st.job.lock().unwrap();
    let job = g.as_ref().ok_or("inget jobb öppet")?;
    live::save_config(&job.view.single_folder()?.dir, &config)?;
    match password.filter(|p| !p.is_empty()) {
        Some(p) => live::set_password(&p),
        None => Ok(()),
    }
}

#[tauri::command]
fn live_start(st: State<AppState>, app: tauri::AppHandle) -> Result<LiveStatus, String> {
    use tauri::Emitter;
    let dir = st.job.lock().unwrap().as_ref().ok_or("inget jobb öppet")?.view.single_folder()?.dir.clone();
    let gen = st.generation.load(Ordering::SeqCst);
    let cfg = live::load_config(&dir);
    let pw = live::password()?.ok_or("ange ett lösenord för kameran först")?;
    *st.live.lock().unwrap() = None; // en tidigare mottagning stoppas innan porten tas igen
    let status = st.live_status.clone();
    let handle = app.clone();
    let l = live::start(&dir, &cfg, &pw, Arc::new(move |e| {
        let st = handle.state::<AppState>();
        if st.generation.load(Ordering::SeqCst) != gen { return; }
        {
            let mut s = status.lock().unwrap();
            if st.generation.load(Ordering::SeqCst) != gen { return; }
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
            let mut current = st.job.lock().unwrap();
            if st.generation.load(Ordering::SeqCst) != gen { return; }
            if let Some(job) = current.as_mut() {
                if let Ok(items) = job.view.items() {
                    job.items = items;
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
async fn open_job(dir: String, request_id: u64, app: tauri::AppHandle) -> Result<Vec<PhotoDto>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        discard_folder_open(request_id, &st)?;
        let dir = PathBuf::from(dir.trim());
        // Förloppet skickas högst ett hundratal gånger, och alltid vid första och sista filen.
        let last = std::sync::atomic::AtomicUsize::new(usize::MAX);
        let report = |done: usize, total: usize| {
            let bucket = if total == 0 { 101 } else { done * 100 / total };
            if done == total || last.swap(bucket, Ordering::Relaxed) != bucket {
                let _ = app.emit("folder-progress", serde_json::json!({ "requestId": request_id, "done": done, "total": total }));
            }
        };
        let mut view = FolderView::open_with(dir, &report)?;
        let items = view.items()?;
        let photos = dtos(&mut view)?;
        let dirs: Vec<_> = view.folders.iter().map(|folder| folder.dir.clone()).collect();
        let scope = app.asset_protocol_scope();
        for dir in &dirs {
            scope.allow_directory(dir, false).map_err(|e| e.to_string())?;
        }
        let _ = scope.allow_directory(cache::default_dir().join("proxies"), false);
        let warm_items = photos.iter().filter(|photo| !urval_core::video::is_video(&photo.name))
            .filter_map(|photo| items.get(&photo.id).cloned()).collect();
        let mut opening = st.folder_open.lock().unwrap();
        if opening.latest != request_id { return Err("Mappöppningen avbröts".into()); }
        opening.prepared = Some(PreparedJob { job: Job { view, items }, dirs, warm_items });
        Ok(photos)
    }).await.map_err(|e| e.to_string())?
}

fn discard_folder_open(request_id: u64, st: &AppState) -> Result<(), String> {
    let previous = {
        let mut opening = st.folder_open.lock().unwrap();
        if request_id <= opening.latest { return Err("Mappöppningen avbröts".into()); }
        opening.latest = request_id;
        opening.prepared.take()
    };
    if let Some(previous) = previous {
        tauri::async_runtime::spawn_blocking(move || drop(previous));
    }
    Ok(())
}

#[tauri::command]
async fn cancel_open_job(request_id: u64, st: State<'_, AppState>) -> Result<(), String> {
    discard_folder_open(request_id, &st)
}

#[tauri::command]
async fn activate_job(request_id: u64, app: tauri::AppHandle) -> Result<(), String> {
    let st = app.state::<AppState>();
    let (previous, previous_live, dirs, warm_items, gen) = {
        let mut opening = st.folder_open.lock().unwrap();
        if opening.latest != request_id { return Err("Mappöppningen avbröts".into()); }
        let PreparedJob { job, dirs, warm_items } = opening.prepared.take().ok_or("Mappen är inte färdigläst")?;
        let mut current = st.job.lock().unwrap();
        let previous_live = st.live.lock().unwrap().take();
        let gen = st.generation.fetch_add(1, Ordering::SeqCst) + 1;
        *st.live_status.lock().unwrap() = LiveStatus::default();
        stop_sharp(&st);
        #[cfg(feature = "faces")]
        faces::stop(&app);
        st.previews.sched.cancel_where(|_, priority| priority == sched::P_BACKGROUND);
        *st.xmp.lock().unwrap() = XmpStatus::default();
        *st.queue_error.lock().unwrap() = None;
        (current.replace(job), previous_live, dirs, warm_items, gen)
    };
    if previous.is_some() || previous_live.is_some() {
        tauri::async_runtime::spawn_blocking(move || drop((previous_live, previous)));
    }
    let app_warm = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let st = app_warm.state::<AppState>();
        let cache_dir = cache::default_dir();
        let mut checked_space = 0usize;
        st.previews.warm_screens(&warm_items, || {
            if st.generation.load(Ordering::SeqCst) != gen {
                return false;
            }
            checked_space += 1;
            checked_space % 32 != 1 || urval_core::volume::free_bytes(&cache_dir).is_none_or(|n| n >= 2 << 30)
        });
    });
    start_xmp_sync(dirs.clone(), gen, st.generation.clone(), st.xmp.clone());
    start_queue(dirs.clone(), gen, st.generation.clone(), st.queue_error.clone());
    register::opened(&app.state::<register::RegisterState>(), dirs.clone());
    tauri::async_runtime::spawn_blocking(move || {
        for (folder, dir) in dirs.iter().enumerate() {
            if app.state::<AppState>().generation.load(Ordering::SeqCst) != gen { break; }
            if let Err(e) = start_sharp(&app, folder, dir, gen) {
                eprintln!("skärpebedömningen startade inte: {e}");
            }
            #[cfg(feature = "faces")]
            if let Err(e) = faces::start(&app, folder, dir, gen) {
                eprintln!("ansiktsanalysen startade inte: {e}");
            }
        }
    });
    Ok(())
}

/// Antal bildfiler i det öppna jobbet som bara finns i molnet och därför inte visas (de laddas inte ner i tysthet).
#[tauri::command]
async fn cloud_only(app: tauri::AppHandle) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let dir = st.job.lock().unwrap().as_ref().ok_or("inget jobb öppet")?.view.root.clone();
        Ok(urval_core::import::cloud_only(&dir).len())
    }).await.map_err(|e| e.to_string())?
}

#[derive(Serialize)]
struct DirEntryDto {
    name: String,
    path: String,
}

/// Mappträdet: utan sökväg diskarna, annars undermapparna (utan dolda, systemmappar och Urvals egna kataloger).
#[tauri::command]
async fn list_dirs(path: Option<String>) -> Result<Vec<DirEntryDto>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(path) = path.filter(|p| !p.is_empty()) else {
            return Ok(('A'..='Z')
                .map(|letter| (format!("{letter}:"), format!("{letter}:\\")))
                .filter(|(_, root)| std::path::Path::new(root).is_dir())
                .map(|(name, path)| DirEntryDto { name, path })
                .collect());
        };
        let mut out: Vec<DirEntryDto> = Vec::new();
        for entry in std::fs::read_dir(&path).map_err(|e| format!("{path}: {e}"))?.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            let name = entry.file_name().to_string_lossy().into_owned();
            if !meta.is_dir() || name.starts_with(['.', '$']) || name.eq_ignore_ascii_case("System Volume Information") || name == urval_core::dng::ORIGINALS {
                continue;
            }
            #[cfg(windows)]
            if std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x6 != 0 {
                continue; // dold eller system
            }
            out.push(DirEntryDto { name, path: entry.path().to_string_lossy().into_owned() });
        }
        out.sort_by_cached_key(|d| d.name.to_lowercase());
        Ok(out)
    }).await.map_err(|e| e.to_string())?
}

/// Meddelanden om diskar Urval skriver till (förhandsvisningscachen, bildmappen) med under 2 GB ledigt.
/// Under gränsen slutar bakgrundsbyggandet av förhandsvisningar, vilket annars bara ser ut som att appen är långsam.
#[tauri::command]
async fn low_disk(app: tauri::AppHandle) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let root = st.job.lock().unwrap().as_ref().map(|j| j.view.root.clone());
        let places = [("förhandsvisningarna", Some(cache::default_dir())), ("bildmappen", root)];
        let mut out: Vec<String> = Vec::new();
        for (what, path) in places {
            let Some(path) = path else { continue };
            let Some(free) = urval_core::volume::free_bytes(&path).filter(|n| *n < 2 << 30) else { continue };
            out.push(format!("Disken för {what} ({}) har bara {:.1} GB ledigt. Förhandsvisningar och ändringar kan utebli eller bli långsamma tills du frigör utrymme.", path.display(), free as f64 / (1u64 << 30) as f64));
        }
        Ok(out)
    }).await.map_err(|e| e.to_string())?
}

/// Läser om bilderna (efter klockkorrigering eller när andra program ändrat XMP).
#[tauri::command]
fn photos(st: State<AppState>) -> Result<Vec<PhotoDto>, String> {
    let mut g = st.job.lock().unwrap();
    dtos(&mut g.as_mut().ok_or("inget jobb öppet")?.view)
}

#[tauri::command]
fn set_marks(ids: Vec<i64>, rating: Option<i64>, color: Option<String>, flag: Option<String>, st: State<AppState>) -> Result<usize, String> {
    let mut g = st.job.lock().unwrap();
    let job = g.as_mut().ok_or("inget jobb öppet")?;
    Ok(job.each_selection(&ids, |folder, ids| query::set_marks(&mut folder.conn, ids, rating, color.as_deref(), flag.as_deref()))?.into_iter().sum())
}

#[derive(Serialize)]
struct TrashResult {
    photos: Vec<PhotoDto>,
    moved: usize,
    errors: Vec<String>,
}

#[tauri::command]
async fn trash_rejected(ids: Vec<i64>, app: tauri::AppHandle) -> Result<TrashResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let mut guard = st.job.lock().unwrap();
        let job = guard.as_mut().ok_or("inget jobb öppet")?;
        let groups = job.view.groups(&ids)?;
        let _sync = xmp::exclusive();
        let mut total = 0;
        let (moved, errors) = trash::rejected(&mut job.view.folders, groups, |done, count| {
            total = count;
            let _ = app.emit("trash-progress", serde_json::json!({ "done": done, "total": count, "phase": "moving" }));
        });
        let _ = app.emit("trash-progress", serde_json::json!({ "done": total, "total": total, "phase": "reconciling" }));
        let photos = reload(job)?;
        Ok(TrashResult { photos, moved, errors })
    }).await.map_err(|e| e.to_string())?
}

#[derive(Serialize)]
struct MoveResult {
    photos: Vec<PhotoDto>,
    moved: usize,
    errors: Vec<String>,
}

/// Flyttar de angivna bilderna (med RAW/JPEG-par och sidofiler) till en annan mapp. Skriver aldrig över.
#[tauri::command]
async fn move_images(ids: Vec<i64>, dest: String, app: tauri::AppHandle) -> Result<MoveResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let mut guard = st.job.lock().unwrap();
        let job = guard.as_mut().ok_or("inget jobb öppet")?;
        let groups = job.view.groups(&ids)?;
        let _sync = xmp::exclusive();
        let (moved, errors) = trash::move_to(&mut job.view.folders, groups, std::path::Path::new(&dest), |done, count| {
            let _ = app.emit("trash-progress", serde_json::json!({ "done": done, "total": count, "phase": "moving" }));
        });
        let photos = reload(job)?;
        Ok(MoveResult { photos, moved, errors })
    }).await.map_err(|e| e.to_string())?
}

/// Sök och ersätt i textfälten. `field` tom = alla textfält.
#[tauri::command]
fn replace_text(ids: Vec<i64>, field: String, find: String, with: String, ignore_case: bool, st: State<AppState>) -> Result<usize, String> {
    let mut g = st.job.lock().unwrap();
    let job = g.as_mut().ok_or("inget jobb öppet")?;
    Ok(job.each_selection(&ids, |folder, ids| query::replace_text(&mut folder.conn, ids, (!field.is_empty()).then_some(field.as_str()), &find, &with, ignore_case))?.into_iter().sum())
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
    let results = job.each_selection(&ids, |folder, ids| urval_core::geo::geotag(&mut folder.conn, ids, &pts, tz_offset_s, max_gap_s))?;
    Ok(results.into_iter().fold((0, 0), |(a, b), (x, y)| (a + x, b + y)))
}

/// Ortnamn från OpenStreetMap för bilderna med GPS (egen anslutning: uppslagen tar en sekund var).
#[tauri::command]
async fn gps_places(ids: Vec<i64>, lang: String, app: tauri::AppHandle) -> Result<(usize, Vec<String>), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let groups = app.state::<AppState>().job.lock().unwrap().as_ref().ok_or("inget jobb öppet")?.image_dirs(&ids)?;
        let mut lookup = urval_core::geo::openstreetmap(&lang);
        let (mut n, mut errors) = (0, Vec::new());
        for (dir, ids) in groups {
            let mut c = db::open(&dir).map_err(|e| e.to_string())?;
            let (found, mut problems) = urval_core::geo::place_names(&mut c, &ids, &mut lookup)?;
            n += found;
            errors.append(&mut problems);
        }
        Ok((n, errors))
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

/// Förslag på region och land för en ort: (stad, region, land, landskod).
#[tauri::command]
fn stamp_get() -> urval_core::stamp::Settings {
    urval_core::stamp::load()
}

#[tauri::command]
fn stamp_save(settings: urval_core::stamp::Settings) -> Result<(), String> {
    urval_core::stamp::save(&settings)
}

#[tauri::command]
async fn place_search(name: String, lang: String) -> Result<Vec<urval_core::geo::Place>, String> {
    tauri::async_runtime::spawn_blocking(move || urval_core::geo::search(&name, &lang)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn set_text(ids: Vec<i64>, field: String, value: String, st: State<AppState>) -> Result<usize, String> {
    let mut g = st.job.lock().unwrap();
    let job = g.as_mut().ok_or("inget jobb öppet")?;
    Ok(job.each_selection(&ids, |folder, ids| query::set_text(&mut folder.conn, ids, &field, &value))?.into_iter().sum())
}

/// Lägger till och tar bort enskilda personer, så att bilder med olika namn behåller sina egna.
#[tauri::command]
fn edit_persons(ids: Vec<i64>, add: Vec<String>, remove: Vec<String>, st: State<AppState>) -> Result<(), String> {
    let mut g = st.job.lock().unwrap();
    let job = g.as_mut().ok_or("inget jobb öppet")?;
    job.each_selection(&ids, |folder, ids| {
        for name in &remove {
            query::edit_persons(&mut folder.conn, ids, None, Some(name))?;
        }
        for name in &add {
            query::edit_persons(&mut folder.conn, ids, Some(name), None)?;
        }
        Ok(())
    })?;
    Ok(())
}

/// Tidigare värden att föreslå: ur det öppna jobbet och ur registret, som har varje mapp som öppnats.
#[tauri::command(async)]
fn field_values(st: State<AppState>, key: String) -> Result<Vec<String>, String> {
    let field = urval_core::fields::get(&key).ok_or_else(|| format!("okänt fält: {key}"))?;
    let mut values = urval_core::register::values(&urval_core::register::dir(), field.key).unwrap_or_default();
    if let Some(job) = st.job.lock().unwrap().as_ref() {
        for folder in &job.view.folders {
            let read = folder.conn.prepare(&format!("SELECT {0} FROM file WHERE {0} != ''", field.key)).and_then(|mut s| s.query_map([], |r| r.get(0))?.collect::<Result<Vec<String>, _>>());
            values.extend(read.unwrap_or_default());
        }
    }
    Ok(query::suggestions(values, field.list))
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
fn xmp_writing(st: State<AppState>) -> Result<Vec<i64>, String> {
    let g = st.job.lock().unwrap();
    let job = g.as_ref().ok_or("inget jobb öppet")?;
    let mut out = Vec::new();
    for (index, folder) in job.view.folders.iter().enumerate() {
        let ids = xmp::dirty(&folder.conn).map_err(|e| e.to_string())?;
        out.extend(ids.into_iter().filter_map(|id| job.view.global_image(index, id)));
    }
    Ok(out)
}

#[tauri::command]
fn conflicts(st: State<AppState>) -> Result<Vec<ConflictDto>, String> {
    let g = st.job.lock().unwrap();
    let job = g.as_ref().ok_or("inget jobb öppet")?;
    let mut out = Vec::new();
    for (index, folder) in job.view.folders.iter().enumerate() {
        for k in xmp::conflicts(&folder.conn).map_err(|e| e.to_string())? {
            if let Some(id) = job.view.global_image(index, k.file_id) {
                out.push(ConflictDto { id, field: k.field, ours: k.ours, theirs: k.theirs });
            }
        }
    }
    Ok(out)
}

#[tauri::command]
fn resolve(id: i64, field: String, keep_theirs: bool, st: State<AppState>) -> Result<(), String> {
    let g = st.job.lock().unwrap();
    let job = g.as_ref().ok_or("inget jobb öppet")?;
    let (folder, local) = job.view.image(id)?;
    xmp::resolve(&job.view.folders[folder].conn, local, &field, keep_theirs)
}

/// Läser bildmått som saknas i katalogen (för miniatyrernas detaljrad). Ger antalet nya.
#[tauri::command]
async fn fill_dimensions(app: tauri::AppHandle) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        // Jobblåset hålls bara för att läsa mapparna: ExifTool-körningen tar minuter i stora mappar och får inte stoppa övriga kommandon.
        let dirs: Vec<PathBuf> = match st.job.lock().unwrap().as_ref() {
            Some(job) => job.view.folders.iter().map(|f| f.dir.clone()).collect(),
            None => return Ok(0),
        };
        let gen = st.generation.load(Ordering::SeqCst);
        let mut et = ExifTool::start().map_err(|e| e.to_string())?;
        let mut n = 0;
        for dir in dirs {
            if st.generation.load(Ordering::SeqCst) != gen { break; }
            let c = db::open(&dir).map_err(|e| e.to_string())?;
            n += urval_core::dims::fill(&c, &dir, &mut et)?;
        }
        Ok(n)
    })
    .await
    .map_err(|e| e.to_string())?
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
    let mut g = st.job.lock().unwrap();
    let job = g.as_mut().ok_or("inget jobb öppet")?;
    let mut out = Vec::new();
    for (index, folder) in job.view.folders.iter().enumerate() {
        for (local, mut name, offset_ms, files) in query::cameras(&folder.conn).map_err(|e| e.to_string())? {
            if job.view.folders.len() > 1 {
                let path = folder.dir.strip_prefix(&job.view.root).unwrap_or(&folder.dir);
                let label = if path.as_os_str().is_empty() { ".".into() } else { path.display().to_string() };
                name.push_str(&format!(" ({label})"));
            }
            let id = job.view.cameras.register(index, local);
            out.push(CameraDto { id, name, offset_ms, files });
        }
    }
    Ok(out)
}

/// Klockkorrigering för ett kamerahus. Ändrar bara katalogens ordning, aldrig filerna.
#[tauri::command]
fn set_offset(camera: i64, ms: i64, st: State<AppState>) -> Result<Vec<PhotoDto>, String> {
    let mut g = st.job.lock().unwrap();
    let job = g.as_mut().ok_or("inget jobb öppet")?;
    let (folder, local) = job.view.cameras.get(camera).ok_or("okänd kamera")?;
    query::set_offset(&job.view.folders[folder].conn, local, ms).map_err(|e| e.to_string())?;
    dtos(&mut job.view)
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
fn rename_preview(template: String, start: u64, opts: Option<rename::Options>, ids: Option<Vec<i64>>, st: State<AppState>) -> Result<RenamePreview, String> {
    let g = st.job.lock().unwrap();
    let job = g.as_ref().ok_or("inget jobb öppet")?;
    if let Some(ids) = ids.filter(|ids| !ids.is_empty()) {
        // Markerade bilder: en plan per mapp, med mappens sökväg framför namnen när vyn har flera mappar.
        let groups = job.view.groups(&ids)?;
        let mut out = RenamePreview { moves: vec![], total: 0, unchanged: 0, assets: 0, problems: vec![], interrupted: false, can_undo: false };
        for (index, locals) in &groups {
            let folder = &job.view.folders[*index];
            let prefix = folder.dir.strip_prefix(&job.view.root).map(|r| r.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/")).unwrap_or_default();
            let join = |n: &str| if prefix.is_empty() { n.to_string() } else { format!("{prefix}/{n}") };
            let (interrupted, can_undo) = rename_flags(&folder.conn);
            let o = rename::Options { subset: Some(locals.clone()), ..opts.clone().unwrap_or_default() };
            let p = match rename::plan_with(&folder.conn, &folder.dir, &template, start, &o) {
                Ok(p) => p,
                Err(e) => rename::Plan { problems: vec![e], ..Default::default() },
            };
            out.interrupted |= interrupted;
            out.can_undo = can_undo && groups.len() == 1;
            out.total += p.moves.len();
            out.unchanged += p.unchanged;
            out.assets += p.assets;
            out.moves.extend(p.moves.iter().map(|m| (join(&m.from), join(&m.to), m.sidecar)));
            out.problems.extend(p.problems.into_iter().map(|e| if prefix.is_empty() { e } else { format!("{prefix}: {e}") }));
        }
        out.moves.truncate(500);
        return Ok(out);
    }
    let folder = job.view.single_folder()?;
    let (interrupted, can_undo) = rename_flags(&folder.conn);
    let p = match rename::plan_with(&folder.conn, &folder.dir, &template, start, &opts.unwrap_or_default()) {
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
    job.items = job.view.items()?;
    dtos(&mut job.view)
}

/// Byter namn på en bild (med parets filer och sidofiler). `name` är utan filändelse. Fungerar även när vyn har flera mappar.
#[tauri::command]
async fn rename_file(id: i64, name: String, app: tauri::AppHandle) -> Result<Vec<PhotoDto>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let mut g = st.job.lock().unwrap();
        let job = g.as_mut().ok_or("inget jobb öppet")?;
        let (index, local) = job.view.image(id)?;
        let folder = &mut job.view.folders[index];
        let dir = folder.dir.clone();
        let opts = rename::Options { only: Some(local), ..Default::default() };
        let plan = rename::plan_with(&folder.conn, &dir, &name, 0, &opts)?;
        rename::execute(&mut folder.conn, &dir, &name, &plan)?;
        reload(job)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// `action`: "run" (med mall), "undo", "resume" eller "rollback". Körs utanför huvudtråden.
#[tauri::command]
async fn rename_apply(action: String, template: String, start: u64, opts: Option<rename::Options>, ids: Option<Vec<i64>>, app: tauri::AppHandle) -> Result<Vec<PhotoDto>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let mut g = st.job.lock().unwrap();
        let job = g.as_mut().ok_or("inget jobb öppet")?;
        if let (Some(ids), "run") = (ids.filter(|ids| !ids.is_empty()), action.as_str()) {
            for (index, locals) in job.view.groups(&ids)? {
                let folder = &mut job.view.folders[index];
                let dir = folder.dir.clone();
                let o = rename::Options { subset: Some(locals), ..opts.clone().unwrap_or_default() };
                let plan = rename::plan_with(&folder.conn, &dir, &template, start, &o)?;
                rename::execute(&mut folder.conn, &dir, &template, &plan)?;
            }
            return reload(job);
        }
        let folder = job.view.single_folder_mut()?;
        let dir = folder.dir.clone();
        match action.as_str() {
            "run" => {
                let plan = rename::plan_with(&folder.conn, &dir, &template, start, &opts.unwrap_or_default())?;
                rename::execute(&mut folder.conn, &dir, &template, &plan)?;
            }
            "undo" => {
                rename::undo(&mut folder.conn, &dir)?;
            }
            "resume" | "rollback" => {
                rename::recover(&mut folder.conn, &dir, action == "resume")?;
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

#[tauri::command]
fn social_presets() -> &'static [urval_core::social::Preset] {
    urval_core::social::PRESETS
}

struct FolderExport {
    dir: PathBuf,
    destination: PathBuf,
    plan: export::Plan,
}

impl ExportPreview {
    fn empty() -> Self {
        Self { photos: 0, files: 0, problems: Vec::new(), issues: Vec::new() }
    }

    fn include(&mut self, plan: &export::Plan) {
        self.photos += plan.photos;
        self.files += plan.items.len();
        self.problems.extend(plan.problems.iter().filter(|p| !p.starts_with("urvalet har bara videoklipp")).cloned());
        self.issues.extend(plan.issues.iter().cloned());
    }

    fn check(&self) -> Result<(), String> {
        if let Some(problem) = self.problems.first() { return Err(problem.clone()); }
        if let Some(issue) = self.issues.iter().find(|issue| issue.error) { return Err(format!("{}: {}", issue.file, issue.message)); }
        Ok(())
    }
}

/// Export från flera mappar behåller deras relativa mappar i leveransen.
fn plan_export(job: &Job, dest: &std::path::Path, ids: &[i64], mode: export::Mode, profile: &str, correction: &str) -> Result<(ExportPreview, Vec<FolderExport>), String> {
    let groups = job.view.groups(ids)?;
    let prof = (!profile.is_empty()).then(|| profile::load(profile)).transpose()?;
    let delivery = prof.as_ref().map(|p| export::Delivery { profile: p, correction });
    let mut preview = ExportPreview::empty();
    let mut plans = Vec::new();
    let multi = groups.len() > 1;
    if let Ok(root) = job.view.root.canonicalize() {
        if dest.ancestors().find_map(|p| p.canonicalize().ok()).is_some_and(|p| p.starts_with(root)) {
            preview.problems.push("leveransmappen får inte ligga i jobbmappen".into());
        }
    }
    for (index, ids) in groups {
        let folder = &job.view.folders[index];
        let destination = if multi {
            dest.join(folder.dir.strip_prefix(&job.view.root).map_err(|e| e.to_string())?)
        } else {
            dest.to_path_buf()
        };
        let sel = export::Selection { ids: Some(ids), ..Default::default() };
        let plan = export::plan_for(&folder.conn, &folder.dir, &destination, &sel, mode, delivery.as_ref())?;
        preview.include(&plan);
        if !plan.items.is_empty() {
            plans.push(FolderExport { dir: folder.dir.clone(), destination, plan });
        }
    }
    if preview.files == 0 && preview.problems.is_empty() {
        preview.problems.push("urvalet innehåller inga filer för valt exportformat (välj Originalfiler för video)".into());
    }
    Ok((preview, plans))
}

#[cfg(test)]
mod folder_export_tests {
    use super::*;

    #[test]
    fn sibling_filenames_export_to_separate_folders_and_conflict_at_same_remote_path() {
        let fixture = std::env::temp_dir().join(format!("urval-folder-export-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let root = fixture.join("source");
        for sub in ["a", "b/deep"] {
            let dir = root.join(sub);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("photo.jpg"), [0xff, 0xd8, 0xff, 0xd9]).unwrap();
        }
        let mut view = FolderView::open(root).unwrap();
        let ids: Vec<_> = view.photos().unwrap().iter().map(|photo| photo.id).collect();
        assert_eq!(ids.len(), 2);
        let job = Job { view, items: HashMap::new() };
        let dest = fixture.join("output");
        let (preview, batches) = plan_export(&job, &dest, &ids, export::Mode::Original, "", "").unwrap();
        assert_eq!(preview.files, 2);
        assert!(preview.problems.is_empty());
        assert_eq!(batches.iter().map(|b| b.destination.clone()).collect::<Vec<_>>(),
            [dest.join("a"), dest.join("b/deep")]);
        let recipient = dest::Destination::default();
        let req = queue::Request { dest: &recipient, sel: Default::default(), mode: export::Mode::Original, profile: None, correction: "", resend: false };
        let (preview, _) = send_plans(&job, &req, &ids).unwrap();
        assert!(preview.plan.problems.iter().any(|p| p.contains("photo.jpg")));
        drop(job);
        let _ = std::fs::remove_dir_all(&fixture);
    }
}

fn export_mode(original: bool, size: u32, quality: i32, watermark: bool) -> export::Mode {
    if original {
        export::Mode::Original
    } else {
        export::Mode::Jpeg { max_edge: size, quality: quality.clamp(1, 100), watermark }
    }
}

fn local_export_mode(original: bool, size: u32, quality: i32, watermark: bool, social_preset: Option<&str>, profile: &str) -> Result<export::Mode, String> {
    let Some(id) = social_preset.filter(|id| !id.is_empty()) else {
        return Ok(export_mode(original, size, quality, watermark));
    };
    if !profile.is_empty() {
        return Err("Välj antingen ett socialt snabbval eller en mottagarprofil".into());
    }
    let preset = urval_core::social::PRESETS.iter().find(|p| p.id == id).ok_or("okänt socialt snabbval")?;
    Ok(export::Mode::Social { preset, watermark })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn export_preview(ids: Vec<i64>, dest: String, original: bool, size: u32, quality: i32, watermark: bool, profile: String, correction: String, social_preset: Option<String>, st: State<AppState>) -> Result<ExportPreview, String> {
    let g = st.job.lock().unwrap();
    let job = g.as_ref().ok_or("inget jobb öppet")?;
    let dest = PathBuf::from(dest.trim());
    if dest.as_os_str().is_empty() {
        return Ok(ExportPreview { photos: 0, files: 0, problems: vec!["ange en leveransmapp".into()], issues: vec![] });
    }
    let mode = local_export_mode(original, size, quality, watermark, social_preset.as_deref(), &profile)?;
    let (preview, _) = plan_export(job, &dest, &ids, mode, &profile, &correction)?;
    Ok(preview)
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

/// Planerar i bildens egen katalog och kontrollerar namn som krockar hos samma mottagare.
fn send_plans(job: &Job, request: &queue::Request<'_>, ids: &[i64]) -> Result<(SendPreview, Vec<(PathBuf, Vec<i64>)>), String> {
    let mut preview = SendPreview { plan: ExportPreview::empty(), skipped: 0 };
    let mut paths = std::collections::HashSet::new();
    let mut groups = Vec::new();
    for (index, ids) in job.view.groups(ids)? {
        let folder = &job.view.folders[index];
        let sel = export::Selection { ids: Some(ids.clone()), ..Default::default() };
        let req = queue::Request { sel, ..*request };
        let (p, skipped) = queue::plan(&folder.conn, &folder.dir, &req)?;
        preview.plan.include(&p);
        preview.skipped += skipped.len();
        for item in &p.items {
            let dir = queue::remote_directory(&folder.conn, &folder.dir, request.dest, item.id)?;
            for name in std::iter::once(&item.out).chain(item.sidecar.as_ref()) {
                let path = queue::remote_path(&dir, name);
                if !paths.insert(path.to_lowercase()) {
                    preview.plan.problems.push(format!("flera filer skulle skickas som {path}"));
                }
            }
        }
        if !p.items.is_empty() { groups.push((folder.dir.clone(), ids)); }
    }
    if preview.plan.files == 0 && preview.skipped == 0 && preview.plan.problems.is_empty() {
        preview.plan.problems.push("urvalet innehåller inga filer för valt exportformat (välj Originalfiler för video)".into());
    }
    Ok((preview, groups))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn send_preview(ids: Vec<i64>, destination: String, original: bool, size: u32, quality: i32, watermark: bool, profile: String, correction: String, resend: bool, st: State<AppState>) -> Result<SendPreview, String> {
    let g = st.job.lock().unwrap();
    let job = g.as_ref().ok_or("inget jobb öppet")?;
    let d = dest::load(&destination)?;
    let prof = (!profile.is_empty()).then(|| profile::load(&profile)).transpose()?;
    let req = queue::Request { dest: &d, sel: Default::default(), mode: export_mode(original, size, quality, watermark), profile: prof.as_ref(), correction: &correction, resend };
    Ok(send_plans(job, &req, &ids)?.0)
}

/// Förbereder filerna och lägger dem i bildmapparnas köer.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn send_run(ids: Vec<i64>, destination: String, original: bool, size: u32, quality: i32, watermark: bool, profile: String, correction: String, resend: bool, app: tauri::AppHandle) -> Result<(usize, Vec<String>), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let d = dest::load(&destination)?;
        let prof = (!profile.is_empty()).then(|| profile::load(&profile)).transpose()?;
        let req = queue::Request { dest: &d, sel: Default::default(), mode: export_mode(original, size, quality, watermark), profile: prof.as_ref(), correction: &correction, resend };
        let (preview, groups) = {
            let g = st.job.lock().unwrap();
            send_plans(g.as_ref().ok_or("inget jobb öppet")?, &req, &ids)?
        };
        preview.plan.check()?;
        let mut queued = 0;
        let mut finished = 0;
        let mut errors = Vec::new();
        for (dir, ids) in groups {
            let mut c = db::open(&dir).map_err(|e| e.to_string())?;
            let req = queue::Request { sel: export::Selection { ids: Some(ids), ..Default::default() }, ..req };
            let e = queue::enqueue(&mut c, &dir, &req, &|done, _| {
                let _ = app.emit("export-progress", (finished + done, preview.plan.files));
            })?;
            finished += e.export.exported + e.export.errors.len();
            queued += e.queued;
            errors.extend(e.export.errors);
        }
        Ok((queued, errors))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Exporterar utanför huvudtråden och skickar händelsen "export-progress" med (klara, totalt).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn export_run(ids: Vec<i64>, dest: String, original: bool, size: u32, quality: i32, watermark: bool, profile: String, correction: String, social_preset: Option<String>, app: tauri::AppHandle) -> Result<ExportResult, String> {
    use tauri::Emitter;
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let mode = local_export_mode(original, size, quality, watermark, social_preset.as_deref(), &profile)?;
        let dest = PathBuf::from(dest.trim());
        if dest.as_os_str().is_empty() { return Err("ange en leveransmapp".into()); }
        let (preview, plans) = {
            let g = st.job.lock().unwrap();
            let job = g.as_ref().ok_or("inget jobb öppet")?;
            plan_export(job, &dest, &ids, mode, &profile, &correction)?
        };
        preview.check()?;
        let threads = sched::Scheduler::default_threads();
        let mut out = ExportResult { exported: 0, decoded_raw: 0, warnings: Vec::new(), errors: Vec::new() };
        let mut finished = 0;
        for batch in plans {
            let r = export::run(&batch.dir, &batch.destination, &batch.plan, mode, threads, &|done, _| {
                let _ = app.emit("export-progress", (finished + done, preview.files));
            })?;
            finished += batch.plan.items.len();
            out.exported += r.exported;
            out.decoded_raw += r.decoded_raw;
            out.warnings.extend(r.warnings);
            out.errors.extend(r.errors);
        }
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Kryssrutan "Kamerans färger i 100 %": RAW-avkodad 100 % med den inbäddade bildens färger eller neutral.
#[tauri::command]
fn set_camera_look(on: bool) {
    urval_core::preview::set_camera_look(on);
}

/// Huvudfönstret är dolt medan startbilden visas; gränssnittet anropar detta före mappöppningen.
/// Asynkront: ett synkront kommando körs på huvudtråden, och där stängdes startbilden inte förrän reserven efter 15 s.
#[tauri::command]
async fn app_ready(app: tauri::AppHandle) {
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
    let groups = st.job.lock().unwrap().as_ref().ok_or("inget jobb öppet")?.image_dirs(&ids)?;
    groups.iter().try_fold((0, 0), |(a, b), (dir, ids)| {
        let (n, bytes) = urval_core::dng::plan(dir, ids)?;
        Ok((a + n, b + bytes))
    })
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
        let groups = st.job.lock().unwrap().as_ref().ok_or("inget jobb öppet")?.image_dirs(&ids)?;
        let mut batches = Vec::new();
        for (dir, ids) in groups {
            let (count, _) = urval_core::dng::plan(&dir, &ids)?;
            if count > 0 { batches.push((dir, ids, count)); }
        }
        let total = batches.iter().map(|batch| batch.2).sum();
        st.dng_stop.store(false, Ordering::SeqCst);
        let options = urval_core::dng::Options { preview_full: preview_full.unwrap_or(true), lossy: lossy.unwrap_or(false) };
        let mut out = DngResult { converted: 0, bytes_before: 0, bytes_after: 0, stopped: 0, problems: Vec::new() };
        let mut finished = 0;
        for (dir, ids, count) in batches {
            if st.dng_stop.load(Ordering::SeqCst) { out.stopped += count; continue; }
            let r = urval_core::dng::convert(&dir, &ids, options, &st.dng_stop, &|p| {
                let _ = app.emit("dng-progress", urval_core::dng::Progress {
                    done: finished + p.done, total, current: p.current.clone(),
                    bytes_before: out.bytes_before + p.bytes_before, bytes_after: out.bytes_after + p.bytes_after,
                });
            })?;
            finished += count - r.stopped;
            out.converted += r.converted;
            out.bytes_before += r.bytes_before;
            out.bytes_after += r.bytes_after;
            out.stopped += r.stopped;
            out.problems.extend(r.skipped.into_iter().chain(r.errors));
        }
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Lightroom Classic på de vanliga platserna; None om det inte hittas.
fn find_lightroom() -> Option<PathBuf> {
    ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"].iter()
        .filter_map(|v| std::env::var_os(v))
        .map(|base| PathBuf::from(base).join("Adobe").join("Adobe Lightroom Classic").join("Lightroom.exe"))
        .find(|p| p.is_file())
}

/// Öppnar bilderna i Lightroom Classic (som läser märkning och betyg ur XMP-filerna vid importen).
/// Felet "NO_LIGHTROOM" betyder att programmet inte hittades och att användaren ska peka ut det.
#[tauri::command]
fn open_in_lightroom(ids: Vec<i64>, exe: Option<String>, st: State<AppState>) -> Result<usize, String> {
    let exe = exe.filter(|e| !e.trim().is_empty()).map(PathBuf::from).or_else(find_lightroom).filter(|p| p.is_file()).ok_or("NO_LIGHTROOM")?;
    let paths: Vec<PathBuf> = {
        let guard = st.job.lock().unwrap();
        let job = guard.as_ref().ok_or("ingen mapp är öppen")?;
        ids.iter().filter_map(|id| job.items.get(id).map(|i| i.path.clone())).filter(|p| p.exists()).collect()
    };
    if paths.is_empty() {
        return Err("det finns inga bilder att öppna".into());
    }
    // Windows tillåter ungefär 32 000 tecken på kommandoraden.
    if paths.iter().map(|p| p.as_os_str().len() + 3).sum::<usize>() > 30_000 {
        return Err("för många bilder för en gång; markera färre".into());
    }
    std::process::Command::new(&exe).args(&paths).spawn().map_err(|e| format!("Lightroom kunde inte startas: {e}"))?;
    Ok(paths.len())
}

/// Visar bildens originalfil i Utforskaren, markerad.
#[tauri::command]
fn reveal_original(id: i64, st: State<AppState>) -> Result<(), String> {
    let path = st.job.lock().unwrap().as_ref().and_then(|j| j.items.get(&id).map(|i| i.path.clone())).ok_or("okänd bild")?;
    if !path.exists() {
        return Err(format!("{} finns inte längre", path.display()));
    }
    reveal(&path)
}

/// Letar efter en nyare installationsfil i mappen och markerar den i Utforskaren om `show`.
#[tauri::command]
fn newer_installer(dir: String, show: bool, app: tauri::AppHandle) -> Result<Option<String>, String> {
    let found = urval_core::installer::newer(std::path::Path::new(&dir), &app.package_info().version.to_string())?;
    if let (true, Some((_, path))) = (show, &found) {
        reveal(path)?;
    }
    Ok(found.map(|f| f.0))
}

fn reveal(path: &std::path::Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Utforskaren vill ha hela argumentet som /select,"sökväg"; vanlig citering ger fel för sökvägar med kommatecken.
        std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", path.display())).spawn().map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(not(windows))]
    Err("Visa original finns bara i Windows".into())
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

/// Krasch-rapport: en panik skriver stacktrace till en fil; nästa start erbjuder att skicka den som GitHub-ärende.
fn crash_file() -> PathBuf {
    let dir = cache::default_dir();
    dir.parent().unwrap_or(&dir).join("crash-report.txt")
}

/// Tar bort användarnamnet ur sökvägar, eftersom rapporten kan bli ett publikt ärende.
fn anonymize(text: &str) -> String {
    match std::env::var("USERPROFILE") {
        Ok(home) if !home.is_empty() => text.replace(&home, "%USERPROFILE%").replace(&home.replace('\\', "/"), "%USERPROFILE%"),
        _ => text.to_string(),
    }
}

fn install_crash_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let report = format!(
            "Tråd: {}\n{}\n\n{}",
            thread.name().unwrap_or("namnlös"),
            info,
            std::backtrace::Backtrace::force_capture()
        );
        let _ = std::fs::write(crash_file(), anonymize(&report));
        default(info);
    }));
}

#[tauri::command]
fn crash_report() -> Option<String> {
    std::fs::read_to_string(crash_file()).ok().filter(|r| !r.trim().is_empty())
}

#[tauri::command]
fn crash_clear() {
    let _ = std::fs::remove_file(crash_file());
}

/// Öppnar bara sidan för nytt ärende i appens eget repo, i standardwebbläsaren.
#[tauri::command]
fn open_issue_url(url: String) -> Result<(), String> {
    if !url.starts_with("https://github.com/joachimjohansson/urval/issues/new?") || url.len() > 8000 {
        return Err("Ogiltig adress".into());
    }
    std::process::Command::new("explorer.exe").arg(url).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Utseendeläget i det egna bygget: sparar ändringarna som en fil att föra in i programmet.
#[cfg(feature = "editor")]
#[tauri::command(async)]
fn style_save(text: String, app: tauri::AppHandle) -> Result<String, String> {
    use tauri::Manager;
    let path = match std::env::var_os("FU_STYLE") {
        Some(p) => std::path::PathBuf::from(p),
        None => app.path().document_dir().map_err(|e| e.to_string())?.join("urval-stil.css"),
    };
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path.display().to_string())
}

fn main() {
    install_crash_hook();
    // Före webbvyn: dess data ligger i mappen som flyttas från det gamla namnet Fotourval.
    urval_core::legacy::migrate_app_dirs();
    std::thread::spawn(|| urval_core::video::remove_stale_jxl(&std::env::temp_dir(), std::time::Duration::from_secs(600)));
    let cache = cache::Cache::new(cache::default_dir(), 20 << 30).expect("kunde inte skapa cachemappen");
    let previews = Previews::new(cache, sched::Scheduler::default_threads(), preview::SCREEN_EDGE);
    let builder = tauri::Builder::default().plugin(tauri_plugin_dialog::init());
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    #[cfg(feature = "faces")]
    let builder = builder.on_page_load(|w, p| {
        if w.label() == "main" && matches!(p.event(), tauri::webview::PageLoadEvent::Finished) {
            let _ = w.eval(include_str!("../../faces/faces.js"));
            #[cfg(feature = "editor")]
            let _ = w.eval(include_str!("../../editor/editor.js"));
        }
    });
    #[cfg(feature = "faces")]
    let builder = builder.manage(faces::FaceState::default());
    builder
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                if window.label() == "main" {
                    if let Some(external) = window.app_handle().get_webview_window("external") {
                        let _ = external.close();
                    }
                } else if window.label() == "external" {
                    let _ = window.app_handle().emit_to("main", "external-closed", ());
                }
            }
        })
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
            // Efter ExifTool: bakgrundsläsningen använder det.
            register::start(&app.state::<register::RegisterState>());
            Ok(())
        })
        .manage(AppState { job: Mutex::new(None), folder_open: Mutex::default(), previews, generation: Arc::default(), xmp: Arc::default(), meta_et: Mutex::new(None), queue_error: Arc::default(), live: Mutex::new(None), live_status: Arc::default(), sharp_left: Arc::default(), dng_stop: Default::default() })
        .manage(register::RegisterState::default())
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
        .invoke_handler(tauri::generate_handler![external_open, external_update, external_close, external_fullscreen, fill_dimensions, low_disk, list_dirs, move_images, open_in_lightroom,
            open_job, activate_job, cancel_open_job, app_ready, cloud_only, photos, set_marks, trash_rejected, place_search, stamp_get, stamp_save, set_text, replace_text, gps_tag, gps_places, codes_get, codes_save, codes_import, watermark_get, watermark_save, xmp_status, xmp_writing, conflicts, resolve, metadata, cameras, set_offset, rename_preview, rename_apply, rename_file, export_preview, export_run, zoom_hint, set_camera_look, dng_plan, dng_convert, dng_stop, crash_report, crash_clear, open_issue_url, reveal_original, newer_installer, text_fields, profiles, social_presets, send_preview, send_run, queue_status, queue_entries, queue_action, destinations,
            save_destination, remove_destination, cloud_login, share_link, sharp_status, set_sharp, live_settings, save_live_settings, live_start, live_stop, live_status, video_src, matrix_files, focus,
            startup_args, save_report, quit, import_commands::import_cards, import_commands::import_preview, import_commands::import_run,
            edit_persons, field_values, duplicate_search::find_duplicates, duplicate_search::cancel_duplicates,
            register::register_status, register::register_add_root, register::register_remove_root, register::register_set_sync, register::register_run,
            register::register_snapshot_in, register::register_restore,
            #[cfg(feature = "faces")] faces::faces_status, #[cfg(feature = "faces")] faces::faces_set, #[cfg(feature = "faces")] faces::faces_people,
            #[cfg(feature = "faces")] faces::faces_crops, #[cfg(feature = "faces")] faces::faces_name, #[cfg(feature = "faces")] faces::faces_exclude,
            #[cfg(feature = "faces")] faces::faces_delete_all, #[cfg(feature = "faces")] faces::faces_auto, #[cfg(feature = "faces")] faces::faces_forget,
            #[cfg(feature = "editor")] style_save
        ])
        .run(tauri::generate_context!())
        .expect("kunde inte starta Urval");
}
