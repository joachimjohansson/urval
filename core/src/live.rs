//! Live-flöde under fotografering (SPEC 6.3): en inbyggd FTP-server som tar emot bilder trådlöst från kameran
//! rakt in i jobbet.
//! - Kameran laddar upp till `.urval/live/inkommande`. När servern säger att en fil är klar (STOR eller ett
//!   namnbyte) och en JPEG slutar med EOI flyttas filen till `klar`, och därifrån tas den in med samma verifierade
//!   import som från ett minneskort (kontrollsumma, katalog, tidsordning, dubbletter). En avbruten överföring
//!   blir aldrig en bild i jobbet; kameran skickar om den.
//! - En stationär mall stämplas på tomma fält när bilden tas emot.
//! - Vidaresändning: bilder som tagits emot live och uppfyller regeln (vald, betyg, bildtext) köas till en
//!   mottagare så fort de är klara. Bilder som profilen inte godkänner än väntar tills fälten är ifyllda.
use crate::copy::move_no_replace;
use crate::dest;
use crate::export::{Mode, Selection};
use crate::{db, import, profile, query, queue};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

pub const PASSIVE_PORTS: std::ops::RangeInclusive<u16> = 50100..=50199;
const KEYRING_USER: &str = "live-kamera";

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    pub port: u16,
    pub user: String,
    /// Fält som fylls i på varje mottagen bild om de är tomma; värdet får vara en mall (`{datum:D MMMM}`).
    pub stamp: BTreeMap<String, String>,
    pub forward: Forward,
}

impl Default for Config {
    fn default() -> Self {
        Config { port: 2121, user: "kamera".into(), stamp: BTreeMap::new(), forward: Forward::default() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Forward {
    pub enabled: bool,
    pub dest: String,
    /// Mottagarprofil; tom = mottagarens standardprofil.
    pub profile: String,
    pub picks: bool,
    pub min_rating: i64,
    pub require_caption: bool,
    /// Utan profil: långsida (0 = full storlek) och kvalitet.
    pub max_edge: u32,
    pub quality: i32,
}

impl Default for Forward {
    fn default() -> Self {
        Forward { enabled: false, dest: String::new(), profile: String::new(), picks: true, min_rating: 0, require_caption: true, max_edge: 0, quality: 90 }
    }
}

fn live_dir(job: &Path) -> PathBuf {
    job.join(db::CATALOG_DIR).join("live")
}

pub fn inbox(job: &Path) -> PathBuf {
    live_dir(job).join("inkommande")
}

pub fn ready(job: &Path) -> PathBuf {
    live_dir(job).join("klar")
}

pub fn load_config(job: &Path) -> Config {
    std::fs::read_to_string(live_dir(job).join("live.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save_config(job: &Path, c: &Config) -> Result<(), String> {
    for k in c.stamp.keys() {
        crate::fields::get(k).ok_or_else(|| format!("okänt fält {k}"))?;
    }
    if c.forward.enabled {
        dest::load(&c.forward.dest)?;
        if !c.forward.profile.is_empty() {
            profile::load(&c.forward.profile)?;
        }
    }
    let d = live_dir(job);
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    std::fs::write(d.join("live.json"), serde_json::to_string_pretty(c).unwrap()).map_err(|e| e.to_string())
}

/// Kamerans lösenord ligger i nyckelringen (ett för alla jobb).
pub fn password() -> Result<Option<String>, String> {
    let e = crate::legacy::keyring_entry(KEYRING_USER)?;
    match e.get_password() {
        Ok(p) => Ok(Some(p)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(format!("nyckelringen: {e}")),
    }
}

pub fn set_password(p: &str) -> Result<(), String> {
    let e = crate::legacy::keyring_entry(KEYRING_USER)?;
    e.set_password(p).map_err(|e| format!("nyckelringen: {e}"))
}

/// Datorns adresser i lokala nät, att skriva in i kameran. Skickar inget; `connect` på UDP väljer bara gränssnitt.
pub fn local_ips() -> Vec<String> {
    let mut v = vec![];
    for target in ["192.168.0.1:9", "10.0.0.1:9", "172.16.0.1:9", "8.8.8.8:9"] {
        if let Ok(s) = std::net::UdpSocket::bind("0.0.0.0:0") {
            if s.connect(target).is_ok() {
                if let Ok(a) = s.local_addr() {
                    let ip = a.ip().to_string();
                    if !ip.starts_with("0.") && !v.contains(&ip) {
                        v.push(ip);
                    }
                }
            }
        }
    }
    v
}

#[derive(Serialize, Clone, Debug)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// En hel fil har kommit från kameran.
    Received { name: String, bytes: u64 },
    /// En JPEG utan slutmarkör (överföringen bröts); den tas inte in.
    Incomplete { name: String },
    /// Nya bilder finns i jobbet.
    Imported { ids: Vec<i64>, names: Vec<String> },
    /// Bilder har köats till mottagaren; `waiting` uppfyller regeln men saknar uppgifter som profilen kräver.
    Forwarded { queued: usize, waiting: usize },
    Error { message: String },
}

pub type OnEvent = Arc<dyn Fn(Event) + Send + Sync>;

enum Msg {
    Arrived(String),
    Stop,
}

// ---------- FTP-servern ----------

#[derive(Debug)]
struct Auth {
    user: String,
    password: String,
}

#[async_trait::async_trait]
impl unftp_core::auth::Authenticator for Auth {
    async fn authenticate(&self, username: &str, creds: &unftp_core::auth::Credentials) -> Result<unftp_core::auth::Principal, unftp_core::auth::AuthenticationError> {
        if !username.eq_ignore_ascii_case(&self.user) {
            return Err(unftp_core::auth::AuthenticationError::BadUser);
        }
        if creds.password.as_deref() != Some(self.password.as_str()) {
            return Err(unftp_core::auth::AuthenticationError::BadPassword);
        }
        Ok(unftp_core::auth::Principal { username: username.to_string() })
    }
}

#[derive(Debug)]
struct Listener(std::sync::Mutex<Sender<Msg>>);

#[async_trait::async_trait]
impl libunftp::notification::DataListener for Listener {
    async fn receive_data_event(&self, e: libunftp::notification::DataEvent, _: libunftp::notification::EventMeta) {
        use libunftp::notification::DataEvent;
        let path = match e {
            DataEvent::Put { path, .. } => path,
            DataEvent::Renamed { to, .. } => to,
            _ => return,
        };
        let _ = self.0.lock().unwrap().send(Msg::Arrived(path));
    }
}

/// En pågående mottagning. Stoppas när den släpps.
pub struct Live {
    rt: Option<tokio::runtime::Runtime>,
    tx: Sender<Msg>,
    worker: Option<std::thread::JoinHandle<()>>,
    pub port: u16,
}

impl Drop for Live {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Stop);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }
}

/// Startar FTP-servern på `cfg.port` (alla nätverkskort) och tråden som tar in bilderna.
pub fn start(job: &Path, cfg: &Config, password: &str, on_event: OnEvent) -> Result<Live, String> {
    if password.is_empty() {
        return Err("ange ett lösenord för kameran".into());
    }
    let (inbox, ready) = (inbox(job), ready(job));
    std::fs::create_dir_all(&inbox).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&ready).map_err(|e| e.to_string())?;
    // Ger ett tydligt fel direkt om porten är upptagen, i stället för senare i servertråden.
    drop(std::net::TcpListener::bind(("0.0.0.0", cfg.port)).map_err(|e| format!("port {} kan inte användas: {e}", cfg.port))?);
    let (tx, rx) = channel();
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().map_err(|e| e.to_string())?;
    let root = inbox.clone();
    let server = libunftp::ServerBuilder::with_authenticator(
        Box::new(move || unftp_sbe_fs::Filesystem::new(root.clone()).expect("inkorgen")),
        Arc::new(Auth { user: cfg.user.clone(), password: password.to_string() }),
    )
    .greeting("Urval")
    .passive_ports(PASSIVE_PORTS)
    .idle_session_timeout(600)
    // Tre fel spärrar användaren och adressen i två minuter, så att lösenordet inte kan gissas i snabb följd.
    .failed_logins_policy(libunftp::options::FailedLoginsPolicy::default())
    .notify_data(Listener(std::sync::Mutex::new(tx.clone())))
    .build()
    .map_err(|e| e.to_string())?;
    let port = cfg.port;
    let ev = on_event.clone();
    rt.spawn(async move {
        if let Err(e) = server.listen(format!("0.0.0.0:{port}")).await {
            ev(Event::Error { message: format!("FTP-servern stannade: {e}") });
        }
    });
    let port = cfg.port;
    let (job, cfg) = (job.to_path_buf(), cfg.clone());
    let worker = std::thread::spawn(move || {
        let mut pending = false;
        loop {
            match rx.recv_timeout(Duration::from_secs(2)) {
                Ok(Msg::Arrived(p)) => {
                    pending |= arrive(&inbox, &ready, &p, &on_event);
                    // Ta hand om allt som kommit i samma skur innan importen körs.
                    while let Ok(m) = rx.recv_timeout(Duration::from_millis(300)) {
                        match m {
                            Msg::Arrived(p) => pending |= arrive(&inbox, &ready, &p, &on_event),
                            Msg::Stop => return,
                        }
                    }
                }
                Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if pending || has_files(&ready) {
                match take_in(&job, &ready, &cfg) {
                    Ok((ids, names)) if !ids.is_empty() => on_event(Event::Imported { ids, names }),
                    Ok(_) => {}
                    Err(e) => on_event(Event::Error { message: e }),
                }
                pending = false;
            }
            match forward(&job, &cfg) {
                Ok(Some((queued, waiting))) => on_event(Event::Forwarded { queued, waiting }),
                Ok(None) => {}
                Err(e) => on_event(Event::Error { message: format!("vidaresändning: {e}") }),
            }
        }
    });
    Ok(Live { rt: Some(rt), tx, worker: Some(worker), port })
}

fn has_files(dir: &Path) -> bool {
    walk(dir).next().is_some()
}

fn walk(dir: &Path) -> impl Iterator<Item = PathBuf> {
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() { stack.push(p) } else { out.push(p) }
        }
    }
    out.into_iter()
}

fn is_jpeg(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"))
}

/// En JPEG är hel om den slutar med EOI (FF D9), möjligen följt av nollor.
pub fn jpeg_complete(p: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(p) else { return false };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let n = len.min(4096);
    let mut tail = vec![0u8; n as usize];
    if f.seek(SeekFrom::Start(len - n)).is_err() || f.read_exact(&mut tail).is_err() {
        return false;
    }
    let end = tail.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    end >= 2 && tail[end - 2..end] == [0xFF, 0xD9]
}

/// En fil från kameran är klar: flytta den från inkorgen till `klar`. Returnerar true om något flyttades.
fn arrive(inbox: &Path, ready: &Path, ftp_path: &str, on_event: &OnEvent) -> bool {
    let rel = ftp_path.trim_start_matches(['/', '\\']);
    let src = inbox.join(rel);
    let Some(name) = src.file_name().map(|n| n.to_string_lossy().into_owned()) else { return false };
    if !import::is_media(&src) || !src.is_file() {
        return false; // t.ex. kamerans tillfälliga namn före ett namnbyte
    }
    if is_jpeg(&src) && !jpeg_complete(&src) {
        on_event(Event::Incomplete { name });
        return false;
    }
    let bytes = std::fs::metadata(&src).map(|m| m.len()).unwrap_or(0);
    // Samma namn kan komma igen innan den förra är intagen (t.ex. när kamerans räknare börjar om).
    let mut dst = ready.join(&name);
    let mut n = 1;
    while dst.exists() {
        dst = ready.join(n.to_string()).join(&name);
        n += 1;
    }
    if let Some(p) = dst.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    match move_no_replace(&src, &dst) {
        Ok(()) => {
            on_event(Event::Received { name, bytes });
            true
        }
        Err(e) => {
            on_event(Event::Error { message: format!("{name}: {e}") });
            false
        }
    }
}

fn source_id(c: &Connection, ready: &Path) -> Option<i64> {
    c.query_row("SELECT id FROM source WHERE path = ?1", [ready.to_string_lossy()], |r| r.get(0)).ok()
}

/// Importerar det som ligger i `klar`, tar bort det som kommit in (eller var dubbletter) och stämplar nya bilder.
fn take_in(job: &Path, ready: &Path, cfg: &Config) -> Result<(Vec<i64>, Vec<String>), String> {
    let before: i64 = db::open(job).map_err(|e| e.to_string())?.query_row("SELECT COALESCE(MAX(id), 0) FROM file", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    import::run(job, &[ready.to_path_buf()], false, &import::Faults::default())?;
    let mut c = db::open(job).map_err(|e| e.to_string())?;
    let Some(src) = source_id(&c, ready) else { return Ok((vec![], vec![])) };
    let mut s = c.prepare("SELECT rel_path, size FROM file WHERE source_id = ?1 AND state IN ('committed', 'duplicate')").map_err(|e| e.to_string())?;
    let done: Vec<(String, i64)> = s.query_map([src], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())?;
    drop(s);
    for (rel, size) in done {
        let p = ready.join(&rel);
        if std::fs::metadata(&p).is_ok_and(|m| m.len() as i64 == size) {
            let _ = std::fs::remove_file(&p);
            if let Some(d) = p.parent().filter(|d| *d != ready) {
                let _ = std::fs::remove_dir(d);
            }
        }
    }
    let mut s = c.prepare("SELECT id, dest_rel FROM file WHERE id > ?1 AND source_id = ?2 AND state = 'committed' ORDER BY id").map_err(|e| e.to_string())?;
    let new: Vec<(i64, String)> = s.query_map(params![before, src], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())?;
    drop(s);
    for (id, _) in &new {
        stamp(&mut c, *id, &cfg.stamp)?;
    }
    Ok(new.into_iter().unzip())
}

/// Fyller i tomma fält med mallen. Fält som redan har ett värde (t.ex. från en tidigare stämpel) rörs inte.
pub fn stamp(c: &mut Connection, id: i64, stamp: &BTreeMap<String, String>) -> Result<(), String> {
    for (field, template) in stamp {
        if crate::fields::get(field).is_none() {
            return Err(format!("okänt fält {field} i stämpeln"));
        }
        let cur: String = c.query_row(&format!("SELECT {field} FROM file WHERE id = ?1"), [id], |r| r.get(0)).map_err(|e| e.to_string())?;
        if cur.trim().is_empty() && !template.trim().is_empty() {
            query::set_text(c, &[id], field, template)?;
        }
    }
    Ok(())
}

/// Köar mottagna bilder som uppfyller regeln. Returnerar (köade, väntande) när det finns kandidater.
pub fn forward(job: &Path, cfg: &Config) -> Result<Option<(usize, usize)>, String> {
    let f = &cfg.forward;
    if !f.enabled {
        return Ok(None);
    }
    let mut c = db::open(job).map_err(|e| e.to_string())?;
    let Some(src) = source_id(&c, &ready(job)) else { return Ok(None) };
    let mut s = c
        .prepare(
            "SELECT id FROM file WHERE source_id = ?1 AND state = 'committed' AND flag <> 'reject'
               AND (?2 = 0 OR flag = 'pick') AND rating >= ?3 AND (?4 = 0 OR trim(caption) <> '')
               AND id NOT IN (SELECT file_id FROM send WHERE dest = ?5 COLLATE NOCASE)",
        )
        .map_err(|e| e.to_string())?;
    let ids: Vec<i64> = s.query_map(params![src, f.picks, f.min_rating, f.require_caption, f.dest], |r| r.get(0)).map_err(|e| e.to_string())?.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())?;
    drop(s);
    if ids.is_empty() {
        return Ok(None);
    }
    let d = dest::load(&f.dest)?;
    let pname = if f.profile.is_empty() { d.profile.clone() } else { f.profile.clone() };
    let prof = (!pname.is_empty()).then(|| profile::load(&pname)).transpose()?;
    let mode = prof.as_ref().map(|p| p.mode()).unwrap_or(Mode::Jpeg { max_edge: f.max_edge, quality: if f.quality > 0 { f.quality } else { 90 }, watermark: false });
    let mk = |ids: Vec<i64>| queue::Request { dest: &d, sel: Selection { ids: Some(ids), ..Default::default() }, mode, profile: prof.as_ref(), correction: "", resend: false };
    // Bilder som profilen inte godkänner än (t.ex. saknad rubrik) väntar; resten skickas.
    let (plan, _) = queue::plan(&c, job, &mk(ids))?;
    let bad: HashSet<&str> = plan.issues.iter().filter(|i| i.error).map(|i| i.file.as_str()).collect();
    let good: Vec<i64> = plan.items.iter().filter(|it| !bad.contains(it.out.as_str())).map(|it| it.id).collect();
    let waiting = plan.items.len() - good.len();
    if good.is_empty() {
        return Ok(Some((0, waiting)));
    }
    let e = queue::enqueue(&mut c, job, &mk(good), &|_, _| {})?;
    Ok(Some((e.queued, waiting)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn jpeg_end_marker() {
        let d = std::env::temp_dir().join(format!("fu-live-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (a, b) = (d.join("a.jpg"), d.join("b.jpg"));
        std::fs::write(&a, [0xFF, 0xD8, 1, 2, 0xFF, 0xD9, 0, 0]).unwrap();
        std::fs::write(&b, [0xFF, 0xD8, 1, 2, 3]).unwrap();
        assert!(super::jpeg_complete(&a) && !super::jpeg_complete(&b));
        std::fs::remove_dir_all(&d).ok();
    }
}
