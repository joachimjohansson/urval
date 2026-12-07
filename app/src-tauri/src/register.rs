//! Bildregistret i programmet: en bakgrundstråd läser mapparna till registret och skriver molnkopian.
//! Vid start läses alla registrerade mappar; därefter den öppna mappen en gång i minuten.
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use urval_core::exiftool::ExifTool;
use urval_core::register::{self, Register};

enum Msg {
    /// En mapp (eller flera) öppnades.
    Open(Vec<PathBuf>),
    /// Läs om alla mappar nu.
    All,
}

#[derive(Default, Clone)]
struct Status {
    running: bool,
    error: Option<String>,
}

#[derive(Default)]
pub struct RegisterState {
    tx: Mutex<Option<Sender<Msg>>>,
    status: Arc<Mutex<Status>>,
    /// Hålls medan registret skrivs, så att en återställning inte byter filen mitt i en läsning.
    busy: Arc<Mutex<()>>,
    /// Hålls av kommandona medan de har registret öppet: en återställning byter ut filen.
    files: Mutex<()>,
    /// Avbryter den pågående läsningen mellan två mappar.
    stop: Arc<AtomicBool>,
}

/// Datumet i kopians filnamn räknas i UTC.
fn now_ns() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as i64)
}

/// Bakgrundsläge i Windows: låg prioritet för processor och disk, så att visningen går före.
fn background() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentThread() -> isize;
            fn SetThreadPriority(thread: isize, priority: i32) -> i32;
        }
        // SAFETY: pseudohandtaget för den egna tråden och en dokumenterad konstant (THREAD_MODE_BACKGROUND_BEGIN).
        unsafe { SetThreadPriority(GetCurrentThread(), 0x0001_0000) };
    }
}

pub fn start(state: &RegisterState) {
    let (tx, rx) = channel();
    *state.tx.lock().unwrap() = Some(tx);
    let (status, busy, stop) = (state.status.clone(), state.busy.clone(), state.stop.clone());
    std::thread::spawn(move || {
        background();
        let mut open: Vec<PathBuf> = vec![];
        // En kopia skrivs när något ändrats, högst var tionde minut; vid start och Uppdatera nu direkt.
        let mut copied: Option<Instant> = None;
        let mut message = Some(Msg::All);
        loop {
            let (all, opened) = match message.take() {
                Some(Msg::All) => {
                    copied = None;
                    (true, false)
                }
                Some(Msg::Open(dirs)) => {
                    open = dirs;
                    (false, true)
                }
                None => (false, false),
            };
            let _guard = busy.lock().unwrap_or_else(|e| e.into_inner());
            status.lock().unwrap().running = true;
            let result = round(&open, all, opened, &stop, &mut copied);
            drop(_guard);
            {
                let mut s = status.lock().unwrap();
                s.running = false;
                s.error = result.unwrap_or_else(Some);
            }
            message = match rx.recv_timeout(Duration::from_secs(60)) {
                Ok(m) => Some(m),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
        }
    });
}

/// En omgång. `Ok(Some(..))` = klar, men något gick inte att läsa.
/// En mapp läggs till bara när den öppnas, så att en borttagen mapp inte kommer tillbaka nästa minut.
fn round(open: &[PathBuf], all: bool, opened: bool, stop: &AtomicBool, copied: &mut Option<Instant>) -> Result<Option<String>, String> {
    let mut r = Register::open(&register::dir())?;
    if opened {
        for dir in open.iter().filter(|d| d.is_dir()) {
            r.add_root(dir, false)?;
        }
    }
    let roots = r.roots()?;
    let registered = |dir: &PathBuf| {
        let (volume, path) = urval_core::volume::identity(dir);
        roots.iter().any(|x| x.volume == volume && (x.path == path || x.recursive && std::path::Path::new(&path).starts_with(&x.path)))
    };
    let work: Vec<(PathBuf, bool)> = if all {
        roots.iter().filter(|x| x.connected).map(|x| (x.dir.clone(), x.recursive)).collect()
    } else {
        open.iter().filter(|d| d.is_dir() && registered(d)).map(|d| (d.clone(), false)).collect()
    };
    let mut problem = None;
    if !work.is_empty() {
        // Startas per omgång: en kvarlämnad process skulle ligga kvar när programmet stängs.
        let mut et = ExifTool::start().map_err(|e| e.to_string())?;
        for (dir, recursive) in work {
            let rep = r.update(&dir, recursive, &mut et, stop)?;
            problem = problem.or(rep.errors.into_iter().next());
        }
    }
    if let Some(to) = r.sync_dir() {
        if copied.is_none_or(|t| t.elapsed() >= Duration::from_secs(600)) && r.needs_copy() {
            let (y, m, d, ..) = urval_core::meta::civil(now_ns());
            let computer = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "dator".into());
            if r.snapshot(&to, &computer, &format!("{y:04}-{m:02}-{d:02}"))? {
                *copied = Some(Instant::now());
            }
        }
    }
    Ok(problem)
}

pub fn opened(state: &RegisterState, dirs: Vec<PathBuf>) {
    send(state, Msg::Open(dirs));
}

fn send(state: &RegisterState, m: Msg) {
    if let Some(tx) = state.tx.lock().unwrap().as_ref() {
        let _ = tx.send(m);
    }
}

#[derive(Serialize)]
pub struct RootDto {
    volume: String,
    path: String,
    dir: String,
    recursive: bool,
    connected: bool,
}

#[derive(Serialize)]
pub struct StatusDto {
    dir: String,
    sync: Option<String>,
    snapshot: Option<String>,
    images: usize,
    roots: Vec<RootDto>,
    running: bool,
    error: Option<String>,
}

#[tauri::command]
pub async fn register_status(app: tauri::AppHandle) -> Result<StatusDto, String> {
    use tauri::Manager;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<RegisterState>();
        let _files = state.files.lock().unwrap_or_else(|e| e.into_inner());
        let s = state.status.lock().unwrap().clone();
        let r = Register::open(&register::dir())?;
        let sync = r.sync_dir();
        Ok(StatusDto {
            dir: register::dir().to_string_lossy().into_owned(),
            snapshot: sync.as_deref().and_then(|d| register::snapshots(d).into_iter().next()).map(|p| p.to_string_lossy().into_owned()),
            sync: sync.map(|p| p.to_string_lossy().into_owned()),
            images: r.images()?,
            roots: r.roots()?.into_iter().map(|x| RootDto { dir: x.dir.to_string_lossy().into_owned(), volume: x.volume, path: x.path, recursive: x.recursive, connected: x.connected }).collect(),
            running: s.running,
            error: s.error,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Ändrar registrets uppgifter och startar en ny läsning.
async fn change(app: tauri::AppHandle, f: impl FnOnce(&mut Register) -> Result<(), String> + Send + 'static) -> Result<(), String> {
    use tauri::Manager;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<RegisterState>();
        let files = state.files.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut Register::open(&register::dir())?)?;
        drop(files);
        send(&state, Msg::All);
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn register_add_root(dir: String, app: tauri::AppHandle) -> Result<(), String> {
    change(app, move |r| r.add_root(&PathBuf::from(dir), true)).await
}

#[tauri::command]
pub async fn register_remove_root(volume: String, path: String, app: tauri::AppHandle) -> Result<(), String> {
    change(app, move |r| r.remove_root(&volume, &path)).await
}

#[tauri::command]
pub async fn register_set_sync(dir: Option<String>, app: tauri::AppHandle) -> Result<(), String> {
    change(app, move |r| r.set_sync_dir(dir.as_deref().map(std::path::Path::new))).await
}

#[tauri::command]
pub async fn register_run(app: tauri::AppHandle) -> Result<(), String> {
    change(app, |_| Ok(())).await
}

#[derive(Serialize)]
pub struct SnapshotDto {
    path: String,
    images: usize,
}

/// Den senaste kopian i en vald molnmapp, om det finns någon (frågas innan mappen börjar användas).
#[tauri::command]
pub async fn register_snapshot_in(dir: String) -> Result<Option<SnapshotDto>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(p) = register::snapshots(std::path::Path::new(&dir)).into_iter().next() else { return Ok(None) };
        Ok(Some(SnapshotDto { images: register::snapshot_images(&p)?, path: p.to_string_lossy().into_owned() }))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn register_restore(snapshot: String, app: tauri::AppHandle) -> Result<usize, String> {
    use tauri::Manager;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<RegisterState>();
        state.stop.store(true, Ordering::Relaxed);
        let guard = state.busy.lock().unwrap_or_else(|e| e.into_inner());
        state.stop.store(false, Ordering::Relaxed);
        let _files = state.files.lock().unwrap_or_else(|e| e.into_inner());
        let result = register::restore(&register::dir(), &PathBuf::from(snapshot));
        drop(guard);
        // Läs in mapparna igen i det återställda registret.
        send(&state, Msg::All);
        result
    })
    .await
    .map_err(|e| e.to_string())?
}
