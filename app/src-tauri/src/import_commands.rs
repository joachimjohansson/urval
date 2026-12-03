use crate::import_cards::{self, Card};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::Emitter;
use urval_core::import::{self, NamedPreview, NamedReport};

static IMPORT: Mutex<()> = Mutex::new(());

#[derive(Clone, Serialize)]
struct Progress {
    done: usize,
    total: usize,
    sources: Vec<SourceProgress>,
}

#[derive(Clone, Serialize)]
struct SourceProgress {
    label: String,
    done: usize,
    total: usize,
}

#[tauri::command]
pub async fn import_cards() -> Result<Vec<Card>, String> {
    tauri::async_runtime::spawn_blocking(import_cards::list).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn import_preview(
    sources: Vec<PathBuf>, destination: PathBuf, job_name: String, template: String,
) -> Result<NamedPreview, String> {
    tauri::async_runtime::spawn_blocking(move || {
        import::preview_named(&destination, &sources, &job_name, &template)
    }).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn import_run(
    sources: Vec<PathBuf>, destination: PathBuf, job_name: String, template: String, app: tauri::AppHandle,
) -> Result<NamedReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = IMPORT.try_lock().map_err(|_| "En import pågår redan")?;
        let progress = Mutex::new((0, BTreeMap::<PathBuf, SourceProgress>::new()));
        import::run_named(&destination, &sources, &job_name, &template, &|done, total, source, source_done, source_total| {
            let mut progress = progress.lock().unwrap();
            progress.0 = progress.0.max(done);
            let entry = progress.1.entry(source.to_path_buf()).or_insert_with(|| {
                let name = source.file_name().unwrap_or(source.as_os_str()).to_string_lossy();
                let label = name.strip_prefix(r"\\?\").unwrap_or(&name).to_string();
                SourceProgress { label, done: 0, total: source_total }
            });
            entry.done = entry.done.max(source_done);
            let _ = app.emit("import-progress", Progress {
                done: progress.0,
                total,
                sources: progress.1.values().cloned().collect(),
            });
        })
    }).await.map_err(|e| e.to_string())?
}
