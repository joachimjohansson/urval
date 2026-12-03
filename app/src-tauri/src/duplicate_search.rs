use crate::{AppState, Job};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager};
use urval_core::{duplicates, query, video};

static ACTIVE: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

struct ScanGuard(Arc<AtomicBool>);

impl ScanGuard {
    fn begin() -> Result<Self, String> {
        let mut active = ACTIVE.lock().unwrap();
        if active.is_some() {
            return Err("En dubblettsökning pågår redan".into());
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        *active = Some(cancelled.clone());
        Ok(Self(cancelled))
    }
}

impl Drop for ScanGuard {
    fn drop(&mut self) {
        ACTIVE.lock().unwrap().take();
    }
}

#[derive(Clone, Serialize)]
struct Progress {
    done: usize,
    total: usize,
}

fn candidates(job: &Job) -> Result<Vec<duplicates::Candidate>, String> {
    let units = job.view.folders.iter().map(|folder| query::units(&folder.conn))
        .collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
    let mut candidates = Vec::new();
    for item in job.items.values() {
        let label = item.path.strip_prefix(&job.view.root).unwrap_or(&item.path).to_string_lossy().replace('\\', "/");
        if !urval_core::import::is_media(&item.path) || video::is_video(&label) {
            continue;
        }
        let (folder, local) = job.view.image(item.id)?;
        let lead = units[folder].get(&local).copied().unwrap_or(local);
        let image_id = job.view.global_image(folder, lead).unwrap_or(item.id);
        candidates.push(duplicates::Candidate { image_id, path: item.path.clone(), label });
    }
    candidates.sort_by(|a, b| (&a.label, a.image_id).cmp(&(&b.label, b.image_id)));
    candidates.dedup_by(|a, b| a.path == b.path);
    Ok(candidates)
}

#[tauri::command]
pub async fn find_duplicates(kind: duplicates::Kind, app: tauri::AppHandle) -> Result<duplicates::Scan, String> {
    let run = ScanGuard::begin()?;
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let (generation, candidates) = {
            let guard = st.job.lock().unwrap();
            let job = guard.as_ref().ok_or("Öppna en bildmapp först")?;
            (st.generation.load(Ordering::SeqCst), candidates(job)?)
        };
        let last = Mutex::new(Instant::now());
        let result = duplicates::scan(&candidates, kind, &run.0, &|done, total| {
            if st.generation.load(Ordering::SeqCst) != generation {
                run.0.store(true, Ordering::Relaxed);
                return;
            }
            let mut last = last.lock().unwrap();
            if done == total || last.elapsed() >= Duration::from_millis(100) {
                *last = Instant::now();
                let _ = app.emit("duplicate-progress", Progress { done, total });
            }
        });
        if st.generation.load(Ordering::SeqCst) != generation {
            return Err("Den öppna mappen har ändrats".into());
        }
        result
    }).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn cancel_duplicates() {
    if let Some(cancelled) = ACTIVE.lock().unwrap().as_ref() {
        cancelled.store(true, Ordering::Relaxed);
    }
}
