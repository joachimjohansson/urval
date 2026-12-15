//! Ansiktsförslag i appen: köar analysen, grupperar över jobbets mappar och skriver bekräftade namn.
//! Ingår som standard (`faces` i Cargo.toml). Gränssnittet ligger i ../faces/faces.js.
use crate::AppState;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager, State};
use urval_core::faces::{self, Models, Store};
use urval_core::{db, sched};

#[derive(Default)]
pub struct FaceState {
    models: Mutex<Option<Result<Arc<Models>, String>>>,
    left: AtomicUsize,
    /// Ansikten kvar att räkna om för en ny modell.
    upgrade: AtomicUsize,
    upgrading: AtomicBool,
    /// Hålls när avtryck sparas eller raderas, så att en pågående analys inte kan skriva efter en radering.
    write: Mutex<()>,
}

#[derive(Serialize)]
pub struct Status {
    enabled: bool,
    left: usize,
    upgrade: usize,
    error: Option<String>,
    /// Automatisk analys och minne mellan mappar; None tills användaren svarat.
    auto: Option<bool>,
}

#[derive(Serialize)]
pub struct FaceDto {
    folder: usize,
    id: i64,
    /// Bildens id i rutnätet.
    photo: i64,
    confirmed: bool,
}

#[derive(Serialize)]
pub struct Person {
    person: String,
    /// Ansikten som sorterats ut ("Hör inte hit"). De visas för sig, så att de kan få ett namn.
    loose: bool,
    /// Ansikten som inte kom med i någon grupp. De visas för sig, annars går de aldrig att namnge.
    other: bool,
    faces: Vec<FaceDto>,
    /// Bara för Övriga: namnen som går att sortera efter, den med flest ansikten först.
    names: Vec<String>,
}

/// Modellerna läses in en gång: ur installationen, annars ur URVAL_FACE_MODELS (utvecklingsbygge).
fn models(app: &tauri::AppHandle) -> Result<Arc<Models>, String> {
    let st = app.state::<FaceState>();
    let mut slot = st.models.lock().unwrap();
    slot.get_or_insert_with(|| {
        let bundled = app.path().resource_dir().ok().map(|d| d.join("faces")).filter(|d| d.is_dir());
        let dir = bundled.or_else(|| std::env::var_os("URVAL_FACE_MODELS").map(PathBuf::from)).ok_or("ansiktsmodellerna saknas")?;
        Models::load(&dir).map(Arc::new)
    })
    .clone()
}

/// Köar mappens oanalyserade bilder med lägsta prioritet, om funktionen är på för mappen.
pub fn start(app: &tauri::AppHandle, folder: usize, dir: &Path, gen: u64) -> Result<(), String> {
    let store = Store::open(dir)?;
    if !store.enabled() {
        return Ok(());
    }
    let models = models(app)?;
    upgrade(app, dir, &models);
    let catalog = db::open(dir).map_err(|e| e.to_string())?;
    let todo = store.pending(&catalog, dir)?;
    let device = urval_core::volume::identity(dir).0;
    let st = app.state::<AppState>();
    // Synka köläggningen med mappbytet, efter filsystemanropen.
    let _job = st.job.lock().unwrap();
    if st.generation.load(Ordering::SeqCst) != gen {
        return Ok(());
    }
    for (image, path) in todo {
        let (app2, dir2, models) = (app.clone(), dir.to_path_buf(), models.clone());
        let queued = st.previews.sched.submit(&format!("faces:{gen}:{folder}:{image}"), sched::P_SHARPNESS, Some(&device), move |io| {
            if app2.state::<AppState>().generation.load(Ordering::SeqCst) != gen {
                return;
            }
            // En trasig bild sparas som analyserad utan ansikten, så att den inte prövas om och om igen.
            let found = models.analyze(&path, io).unwrap_or_else(|e| {
                eprintln!("ansikten: {}: {e}", path.display());
                vec![]
            });
            let faces = app2.state::<FaceState>();
            {
                let _write = faces.write.lock().unwrap();
                // Avstängt eller raderat under analysen: spara inget.
                if let Err(e) = Store::open(&dir2).and_then(|s| if s.enabled() { s.put(&image, &found) } else { Ok(()) }) {
                    eprintln!("{e}");
                }
            }
            let _ = faces.left.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| Some(n.saturating_sub(1)));
            let _ = app2.emit("faces-progress", faces.left.load(Ordering::SeqCst));
        });
        if queued {
            app.state::<FaceState>().left.fetch_add(1, Ordering::SeqCst);
        }
    }
    Ok(())
}

/// Efter ett modellbyte räknas alla sparade avtryck om, en gång per körning. Namnen ligger kvar.
/// Egna nycklar: mappbyte och `stop` avbryter inte, annars saknar minnet de mappar som inte hunnits med.
fn upgrade(app: &tauri::AppHandle, dir: &Path, models: &Arc<Models>) {
    let state = app.state::<FaceState>();
    if state.upgrading.swap(true, Ordering::SeqCst) {
        return;
    }
    let files = faces::outdated(dir);
    state.upgrade.store(files.iter().map(|f| f.1).sum(), Ordering::SeqCst);
    for (file, queued) in files {
        let (app2, models) = (app.clone(), models.clone());
        app.state::<AppState>().previews.sched.submit(&format!("faceup:{}", file.display()), sched::P_SHARPNESS, None, move |_| {
            let less = |by: usize| {
                let _ = app2.state::<FaceState>().upgrade.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| Some(n.saturating_sub(by)));
            };
            let counted = std::cell::Cell::new(0);
            if let Err(e) = faces::upgrade(&file, |crop| models.print_crop(crop), || { counted.set(counted.get() + 1); less(1) }) {
                eprintln!("{}: {e}", file.display());
            }
            // Ansikten som raderats sedan de räknades, eller en fil som inte gick att läsa, får inte hänga kvar i siffran.
            less(queued.saturating_sub(counted.get()));
        });
    }
}

pub fn stop(app: &tauri::AppHandle) {
    app.state::<AppState>().previews.sched.cancel_where(|k, _| k.starts_with("faces:"));
    // Även bilder som just nu analyseras räknas bort; deras nedräkning stannar på noll.
    app.state::<FaceState>().left.store(0, Ordering::SeqCst);
}

fn dirs(st: &AppState) -> Result<Vec<PathBuf>, String> {
    let g = st.job.lock().unwrap();
    Ok(g.as_ref().ok_or("inget jobb öppet")?.view.folders.iter().map(|f| f.dir.clone()).collect())
}

#[tauri::command(async)]
pub fn faces_status(st: State<AppState>, faces: State<FaceState>) -> Result<Status, String> {
    // Utan öppet jobb behövs svaret ändå: kryssrutan i Inställningar visar det automatiska.
    let dirs = dirs(&st).unwrap_or_default();
    let enabled = !dirs.is_empty() && dirs.iter().all(|d| Store::open(d).is_ok_and(|s| s.enabled()));
    let error = faces.models.try_lock().ok().and_then(|m| m.as_ref().and_then(|r| r.as_ref().err().cloned()));
    Ok(Status { enabled, left: faces.left.load(Ordering::SeqCst), upgrade: faces.upgrade.load(Ordering::SeqCst), error, auto: faces::auto() })
}

#[tauri::command(async)]
pub fn faces_set(on: bool, app: tauri::AppHandle) -> Result<(), String> {
    let st = app.state::<AppState>();
    let dirs = dirs(&st)?;
    if on {
        models(&app)?;
    }
    {
        // Avstängningen raderar avtryck: en pågående analys får inte skriva efteråt.
        let state = app.state::<FaceState>();
        let _write = state.write.lock().unwrap();
        for d in &dirs {
            Store::open(d)?.set_enabled(on)?;
        }
    }
    if on {
        let gen = st.generation.load(Ordering::SeqCst);
        for (folder, dir) in dirs.iter().enumerate() {
            start(&app, folder, dir, gen)?;
        }
    } else {
        stop(&app);
    }
    Ok(())
}

/// Slår på eller av automatisk analys och minne mellan mappar.
#[tauri::command(async)]
pub fn faces_auto(on: bool, app: tauri::AppHandle) -> Result<(), String> {
    if on {
        models(&app)?;
    }
    faces::set_auto(on)?;
    stop(&app);
    let st = app.state::<AppState>();
    let gen = st.generation.load(Ordering::SeqCst);
    // Startar bara i mappar där analysen nu är på.
    for (folder, dir) in dirs(&st).unwrap_or_default().iter().enumerate() {
        start(&app, folder, dir, gen)?;
    }
    Ok(())
}

#[tauri::command(async)]
pub fn faces_forget(name: String, app: tauri::AppHandle) -> Result<(), String> {
    let state = app.state::<FaceState>();
    let _write = state.write.lock().unwrap();
    faces::forget(&name)
}

#[tauri::command(async)]
pub fn faces_people(like: Option<String>, st: State<AppState>) -> Result<Vec<Person>, String> {
    // Minnet läses innan jobbet låses.
    let known = if faces::auto() == Some(true) { faces::known(&dirs(&st)?) } else { vec![] };
    let mut g = st.job.lock().unwrap();
    let job = g.as_mut().ok_or("inget jobb öppet")?;
    // Bildens plats i rutnätets tidslinje, för att visa ansiktena i den ordning bilderna togs.
    let order: HashMap<i64, usize> = job.view.photos()?.iter().enumerate().map(|(i, p)| (p.id, i)).collect();
    // Ansiktenas id är egna per mapp; i grupperingen får de löpnummer.
    let (mut all, mut refs) = (vec![], vec![]);
    for (folder, f) in job.view.folders.iter().enumerate() {
        let photos = faces::photos(&f.conn, &f.dir)?;
        for mut face in Store::open(&f.dir)?.faces()? {
            // Bilder som tagits bort ur jobbet visas inte.
            let Some(photo) = photos.get(&face.image).and_then(|&id| job.view.global_image(folder, id)) else { continue };
            refs.push(FaceDto { folder, id: face.id, photo, confirmed: !face.person.is_empty() });
            face.id = all.len() as i64;
            all.push(face);
        }
    }
    let mut refs: Vec<Option<FaceDto>> = refs.into_iter().map(Some).collect();
    // Ihågkomna ansikten ligger sist och saknar ref: de drar till sig förslag men visas aldrig själva.
    for mut face in known {
        face.id = all.len() as i64;
        all.push(face);
    }
    let mut out: Vec<Person> = faces::group(&all)
        .into_iter()
        .map(|g| Person { person: g.person, loose: false, other: false, names: vec![], faces: g.ids.iter().filter_map(|&i| refs.get_mut(i as usize)?.take()).collect() })
        .filter(|p: &Person| !p.faces.is_empty())
        .collect();
    out.sort_by_key(|p| std::cmp::Reverse(p.faces.len()));
    let loose: Vec<FaceDto> = all.iter().filter(|f| f.excluded).filter_map(|f| refs[f.id as usize].take()).collect();
    // Det som nu finns kvar syns inte i någon grupp.
    let like = like.filter(|n| !n.is_empty());
    let mut rest: Vec<(usize, FaceDto)> = refs.iter_mut().enumerate().filter_map(|(i, r)| r.take().map(|f| (i, f))).collect();
    if let Some(name) = &like {
        let score = faces::likeness(&all, name);
        rest.sort_by(|a, b| score[b.0].total_cmp(&score[a.0]));
    }
    let other: Vec<FaceDto> = rest.into_iter().map(|(_, f)| f).collect();
    let mut count = HashMap::<&str, usize>::new();
    for f in all.iter().filter(|f| !f.excluded && !f.person.is_empty()) {
        *count.entry(&f.person).or_default() += 1;
    }
    let mut names: Vec<(&str, usize)> = count.into_iter().collect();
    names.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let names: Vec<String> = names.into_iter().map(|n| n.0.to_string()).collect();
    for (other, loose, faces) in [(true, false, other), (false, true, loose)] {
        if !faces.is_empty() {
            out.push(Person { person: String::new(), loose, other, faces, names: if other { names.clone() } else { vec![] } });
        }
    }
    // Äldst först i varje grupp, utom när Övriga sorteras efter likhet.
    for p in out.iter_mut().filter(|p| !(p.other && like.is_some())) {
        p.faces.sort_by_key(|f| (order.get(&f.photo).copied(), f.folder, f.id));
    }
    Ok(out)
}

#[tauri::command(async)]
pub fn faces_crops(faces: Vec<(usize, i64)>, st: State<AppState>) -> Result<Vec<Vec<u8>>, String> {
    let dirs = dirs(&st)?;
    let mut stores = HashMap::new();
    faces
        .into_iter()
        .map(|(folder, id)| {
            if !stores.contains_key(&folder) {
                stores.insert(folder, Store::open(dirs.get(folder).ok_or("okänd mapp")?)?);
            }
            stores[&folder].crop(id)
        })
        .collect()
}

fn rename(st: &AppState, faces: Vec<(usize, i64)>, name: &str, exclude: bool) -> Result<(), String> {
    let mut by_folder = HashMap::<usize, Vec<i64>>::new();
    for (folder, id) in faces {
        by_folder.entry(folder).or_default().push(id);
    }
    let mut g = st.job.lock().unwrap();
    let job = g.as_mut().ok_or("inget jobb öppet")?;
    for (folder, ids) in by_folder {
        let f = job.view.folders.get_mut(folder).ok_or("okänd mapp")?;
        Store::open(&f.dir)?.rename(&mut f.conn, &f.dir, &ids, name, exclude)?;
    }
    Ok(())
}

/// Tomt namn tar bort namnet.
#[tauri::command(async)]
pub fn faces_name(faces: Vec<(usize, i64)>, name: String, st: State<AppState>) -> Result<(), String> {
    rename(&st, faces, &name, false)
}

#[tauri::command(async)]
pub fn faces_exclude(faces: Vec<(usize, i64)>, st: State<AppState>) -> Result<(), String> {
    rename(&st, faces, "", true)
}

/// Raderar alla avtryck för alla jobb. Namn som redan står i bildernas metadata rörs inte.
#[tauri::command(async)]
pub fn faces_delete_all(app: tauri::AppHandle) -> Result<(), String> {
    stop(&app);
    let state = app.state::<FaceState>();
    let _write = state.write.lock().unwrap();
    faces::delete_all()
}
