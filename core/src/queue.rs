//! Uppladdningskön (SPEC 6.2). En sändning förbereds som en export (med mottagarprofil) till en utkorg utanför
//! jobbet, och varje fil blir en rad i katalogen: `queued → sending → sent`, eller `failed` med orsak.
//! - Kön överlever krasch och omstart: en rad som stod på `sending` köas om och fortsätter där servern är
//!   (FTP med APPE, SFTP med offset). Med tillfälligt namn (`namn.part`) ser servern aldrig en halv fil under det
//!   riktiga namnet.
//! - Storleken kontrolleras på servern innan filen döps om. En bild skickas inte två gånger till samma mottagare
//!   utom vid uttrycklig omsändning, och en fil på servern skrivs aldrig över utan omsändning.
//! - Nätfel ger nya försök med ökande väntan; fel som kräver dig (lösenord, värdnyckel, certifikat) stoppar
//!   mottagarens kö tills du har rättat och valt "försök igen".
use crate::db;
use crate::dest::{self, Destination};
use crate::export::{self, Delivery, Mode, Plan, Selection};
use crate::fields;
use crate::profile::Profile;
use crate::transfer::{self, Fail, Remote};
use rusqlite::{params, Connection};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAX_ATTEMPTS: i64 = 10;

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Väntan före försök nummer `attempts + 1`: 5 s, 10 s, 20 s … högst 10 min.
pub fn backoff_ms(attempts: i64) -> i64 {
    (5_000i64 << attempts.clamp(0, 10)).min(600_000)
}

/// Utkorgen: `%LOCALAPPDATA%\se.urval.app\outbox` (eller `FU_OUTBOX`). Filerna tas bort när de är skickade.
pub fn outbox() -> PathBuf {
    if let Some(d) = std::env::var_os("FU_OUTBOX") {
        return d.into();
    }
    let base = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("XDG_CACHE_HOME")).map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join(crate::legacy::APP_DIR).join("outbox")
}

pub struct Request<'a> {
    pub dest: &'a Destination,
    pub sel: Selection,
    pub mode: Mode,
    pub profile: Option<&'a Profile>,
    pub correction: &'a str,
    /// Skicka igen det som redan är skickat (t.ex. med rättad bildtext) och ersätt filen på servern.
    pub resend: bool,
}

/// Förhandsgranskning: det som skulle skickas, utan bilder som redan är skickade eller köade till mottagaren.
/// Returnerar planen och namnen på de bilder som hoppas över.
pub fn plan(c: &Connection, job: &Path, r: &Request) -> Result<(Plan, Vec<String>), String> {
    let delivery = r.profile.map(|p| Delivery { profile: p, correction: r.correction });
    let mut p = export::plan_for(c, job, &outbox().join("förhandsgranskning"), &r.sel, r.mode, delivery.as_ref())?;
    let mut skipped = vec![];
    if !r.resend {
        let mut s = c.prepare("SELECT DISTINCT file_id FROM send WHERE dest = ?1 AND state <> 'failed'").map_err(|e| e.to_string())?;
        let done: HashSet<i64> = s.query_map([&r.dest.name], |r| r.get(0)).map_err(|e| e.to_string())?.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())?;
        let (keep, skip): (Vec<_>, Vec<_>) = p.items.into_iter().partition(|it| !done.contains(&it.id));
        skipped = skip.into_iter().map(|it| it.src).collect();
        p.items = keep;
        let names: HashSet<&str> = p.items.iter().map(|it| it.out.as_str()).collect();
        p.issues.retain(|i| names.contains(i.file.as_str()));
        if p.items.is_empty() && !skipped.is_empty() {
            p.problems.retain(|x| x != "urvalet är tomt");
        }
    }
    Ok((p, skipped))
}

#[derive(Debug, Default)]
pub struct Enqueued {
    pub queued: usize,
    pub skipped: Vec<String>,
    pub export: export::Report,
}

/// Målkatalogen efter att mottagarens mall har fyllts i för bilden.
pub fn remote_directory(c: &Connection, job: &Path, dest: &Destination, id: i64) -> Result<String, String> {
    let job_name = job.file_name().map(|s| s.to_string_lossy()).unwrap_or_default();
    let ctx = fields::context(c, id, &job_name).map_err(|e| e.to_string())?;
    Ok(fields::render(&dest.remote_dir, &ctx)?.trim().trim_end_matches('/').to_string())
}

pub fn remote_path(directory: &str, name: &str) -> String {
    if directory.is_empty() { name.to_string() } else { format!("{directory}/{name}") }
}

/// Förbereder filerna i utkorgen och lägger dem i kön. Skickar inget; det gör `run`.
pub fn enqueue(c: &mut Connection, job: &Path, r: &Request, progress: &(dyn Fn(usize, usize) + Sync)) -> Result<Enqueued, String> {
    let (plan, skipped) = plan(c, job, r)?;
    let mut out = Enqueued { skipped, ..Default::default() };
    if plan.items.is_empty() {
        return Ok(out);
    }
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let batch = outbox().join(format!("{}-{}-{}", now_ms(), std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
    let threads = crate::sched::Scheduler::default_threads();
    out.export = export::run(job, &batch, &plan, r.mode, threads, progress)?;
    let tx = c.transaction().map_err(|e| e.to_string())?;
    for it in &plan.items {
        let dir = remote_directory(&tx, job, r.dest, it.id)?;
        tx.execute("DELETE FROM send WHERE dest = ?1 AND file_id = ?2 AND state = 'failed'", params![r.dest.name, it.id]).map_err(|e| e.to_string())?;
        for name in std::iter::once(&it.out).chain(it.sidecar.as_ref()) {
            let local = batch.join(name);
            let Ok(m) = std::fs::metadata(&local) else { continue }; // exporten misslyckades för filen; felet står i rapporten
            let remote = remote_path(&dir, name);
            tx.execute(
                "INSERT INTO send (dest, file_id, local, remote, size, state, resend, created) VALUES (?1, ?2, ?3, ?4, ?5, 'queued', ?6, ?7)",
                params![r.dest.name, it.id, local.to_string_lossy(), remote, m.len() as i64, r.resend, now_ms()],
            )
            .map_err(|e| e.to_string())?;
            out.queued += 1;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(out)
}

struct Row {
    id: i64,
    local: String,
    remote: String,
    size: u64,
    attempts: i64,
    resend: bool,
}

fn claim(c: &Connection, dest: &str) -> rusqlite::Result<Option<Row>> {
    let mut s = c.prepare(
        "UPDATE send SET state = 'sending' WHERE id = (SELECT id FROM send WHERE dest = ?1 AND state = 'queued' AND next_try <= ?2 ORDER BY id LIMIT 1)
         RETURNING id, local, remote, size, attempts, resend",
    )?;
    let mut rows = s.query(params![dest, now_ms()])?;
    rows.next()?.map(|r| Ok(Row { id: r.get(0)?, local: r.get(1)?, remote: r.get(2)?, size: r.get::<_, i64>(3)? as u64, attempts: r.get(4)?, resend: r.get(5)? })).transpose()
}

/// Ett misslyckat försök: nytt försök senare, eller `failed` när felet kräver dig eller försöken är slut.
fn release(c: &Connection, row: &Row, f: &Fail) -> rusqlite::Result<()> {
    let attempts = row.attempts + 1;
    if f.retry && attempts < MAX_ATTEMPTS {
        c.execute("UPDATE send SET state = 'queued', attempts = ?1, next_try = ?2, error = ?3 WHERE id = ?4", params![attempts, now_ms() + backoff_ms(row.attempts), f.msg, row.id])?;
    } else {
        c.execute("UPDATE send SET state = 'failed', attempts = ?1, error = ?2, host_key = ?3 WHERE id = ?4", params![attempts, f.msg, f.host_key, row.id])?;
    }
    Ok(())
}

/// Stoppar mottagarens kö: alla köade rader får samma fel (t.ex. fel lösenord) i stället för att prövas i onödan.
fn stop_dest(c: &Connection, dest: &str, f: &Fail) -> rusqlite::Result<()> {
    c.execute("UPDATE send SET state = 'failed', error = ?1, host_key = ?2 WHERE dest = ?3 AND state = 'queued'", params![f.msg, f.host_key, dest]).map(|_| ())
}

fn send_one(r: &mut dyn Remote, d: &Destination, row: &Row) -> Result<(), Fail> {
    let local = Path::new(&row.local);
    if !local.exists() {
        return Err(Fail { msg: format!("filen i utkorgen saknas: {}", row.local), retry: false, host_key: None });
    }
    let dir = row.remote.rsplit_once('/').map_or("", |(d, _)| d);
    r.mkdirs(dir)?;
    let temp = d.uses_temp();
    let target = if temp { format!("{}.part", row.remote) } else { row.remote.clone() };
    match r.size(&row.remote)? {
        // Avbruten direktsändning: fortsätt i samma fil nedan.
        Some(s) if !temp && row.attempts > 0 && s < row.size && r.can_resume() => {}
        // Samma storlek visar inte att innehållet är identiskt. Behåll utkorgen och låt användaren välja omsändning.
        Some(s) if s == row.size && !row.resend => {
            return Err(Fail::stop(format!("{} finns redan på servern med rätt storlek, men innehållet kan inte verifieras; välj omsändning för att ersätta den", row.remote)));
        }
        Some(_) if row.resend => r.remove(&row.remote)?,
        Some(s) => return Err(Fail { msg: format!("{} finns redan på servern ({s} byte); välj omsändning för att ersätta den", row.remote), retry: false, host_key: None }),
        None => {}
    }
    let offset = if r.can_resume() {
        match r.size(&target)? {
            Some(s) if s < row.size => s,
            Some(s) if s == row.size && temp => {
                // En ofullständig fil med rätt längd går inte att lita på utan innehållskontroll.
                r.remove(&target)?;
                0
            }
            Some(s) if s == row.size => {
                return Err(Fail::stop(format!("{} finns redan på servern med rätt storlek, men innehållet kan inte verifieras; välj omsändning för att ersätta den", row.remote)));
            }
            _ => 0,
        }
    } else {
        0
    };
    r.put(local, &target, offset)?;
    match r.size(&target)? {
        Some(s) if s != row.size => {
            if s > row.size {
                r.remove(&target).ok(); // börja om nästa gång
            }
            return Err(Fail { msg: format!("storleken på servern är {s} byte, väntade {}", row.size), retry: true, host_key: None });
        }
        // Utan tillfälligt namn kan servern redan ha tagit hand om filen.
        None if temp && r.can_resume() => return Err(Fail { msg: "filen syns inte på servern efter sändningen".into(), retry: true, host_key: None }),
        _ => {}
    }
    if temp {
        r.rename(&target, &row.remote)?;
    }
    Ok(())
}

fn mark_sent(c: &Connection, row: &Row) -> rusqlite::Result<()> {
    c.execute("UPDATE send SET state = 'sent', sent_at = ?1, attempts = attempts + 1, error = NULL WHERE id = ?2", params![now_ms(), row.id])?;
    let p = Path::new(&row.local);
    std::fs::remove_file(p).ok();
    if let Some(dir) = p.parent() {
        std::fs::remove_dir(dir).ok(); // bara om utkorgsmappen är tom
    }
    Ok(())
}

#[derive(Debug, Default, Clone)]
pub struct RunReport {
    pub sent: usize,
    pub retrying: usize,
    pub failed: usize,
    pub errors: Vec<String>,
}

pub type Secrets<'a> = &'a (dyn Fn(&Destination) -> Result<Option<String>, String> + Sync);

fn worker(job: &Path, d: &Destination, secret: Option<&str>, rep: &Mutex<RunReport>) -> Result<(), String> {
    let c = db::open(job).map_err(|e| e.to_string())?;
    let mut conn: Option<Box<dyn Remote>> = None;
    while let Some(row) = claim(&c, &d.name).map_err(|e| e.to_string())? {
        if conn.is_none() {
            match transfer::connect(d, secret) {
                Ok(x) => conn = Some(x),
                Err(f) => {
                    release(&c, &row, &f).map_err(|e| e.to_string())?;
                    if !f.retry {
                        stop_dest(&c, &d.name, &f).map_err(|e| e.to_string())?;
                    }
                    let mut g = rep.lock().unwrap();
                    g.errors.push(format!("{}: {f}", d.name));
                    if f.retry { g.retrying += 1 } else { g.failed += 1 }
                    return Ok(());
                }
            }
        }
        match send_one(conn.as_deref_mut().unwrap(), d, &row) {
            Ok(()) => {
                mark_sent(&c, &row).map_err(|e| e.to_string())?;
                rep.lock().unwrap().sent += 1;
            }
            Err(f) => {
                release(&c, &row, &f).map_err(|e| e.to_string())?;
                let mut g = rep.lock().unwrap();
                g.errors.push(format!("{}: {f}", row.remote));
                if f.retry && row.attempts + 1 < MAX_ATTEMPTS { g.retrying += 1 } else { g.failed += 1 }
                conn = None; // anslut på nytt; förbindelsen kan vara trasig
            }
        }
    }
    Ok(())
}

/// Skickar allt i kön som är dags att skicka, med `parallel` förbindelser per mottagare. Returnerar när inget
/// mer är dags; rader som väntar på nytt försök ligger kvar med `next_try`.
pub fn run(job: &Path, secret: Secrets) -> Result<RunReport, String> {
    let c = db::open(job).map_err(|e| e.to_string())?;
    // shortcut: förutsätter en kö-körning per jobb åt gången (appen eller fu), inte båda samtidigt.
    c.execute("UPDATE send SET state = 'queued' WHERE state = 'sending'", []).map_err(|e| e.to_string())?;
    let mut s = c.prepare("SELECT DISTINCT dest FROM send WHERE state = 'queued' AND next_try <= ?1").map_err(|e| e.to_string())?;
    let names: Vec<String> = s.query_map([now_ms()], |r| r.get(0)).map_err(|e| e.to_string())?.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())?;
    let rep = Mutex::new(RunReport::default());
    let mut work = vec![];
    for name in names {
        let found = dest::load(&name).and_then(|d| secret(&d).map(|s| (d, s)));
        match found {
            Ok(x) => work.push(x),
            Err(e) => {
                stop_dest(&c, &name, &Fail { msg: e.clone(), retry: false, host_key: None }).map_err(|e| e.to_string())?;
                rep.lock().unwrap().errors.push(e);
            }
        }
    }
    let errs = Mutex::new(vec![]);
    std::thread::scope(|sc| {
        for (d, pw) in &work {
            for _ in 0..d.parallel.clamp(1, 8) {
                sc.spawn(|| {
                    if let Err(e) = worker(job, d, pw.as_deref(), &rep) {
                        errs.lock().unwrap().push(e);
                    }
                });
            }
        }
    });
    let mut rep = rep.into_inner().unwrap();
    rep.errors.extend(errs.into_inner().unwrap());
    Ok(rep)
}

/// Tid i ms tills nästa köade rad är dags, eller `None` om kön är tom.
pub fn next_due(c: &Connection) -> rusqlite::Result<Option<i64>> {
    c.query_row("SELECT MIN(next_try) FROM send WHERE state IN ('queued', 'sending')", [], |r| r.get::<_, Option<i64>>(0)).map(|t| t.map(|t| (t - now_ms()).max(0)))
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Entry {
    pub id: i64,
    pub dest: String,
    pub file_id: i64,
    pub name: String,
    pub remote: String,
    pub state: String,
    pub attempts: i64,
    pub error: Option<String>,
    pub host_key: Option<String>,
    pub created: i64,
    pub sent_at: Option<i64>,
    pub next_try: i64,
    pub resend: bool,
}

/// Kön och historiken, nyast först.
pub fn entries(c: &Connection) -> rusqlite::Result<Vec<Entry>> {
    let mut s = c.prepare(
        "SELECT s.id, s.dest, s.file_id, f.dest_rel, s.remote, s.state, s.attempts, s.error, s.host_key, s.created, s.sent_at, s.next_try, s.resend
         FROM send s JOIN file f ON f.id = s.file_id ORDER BY s.id DESC",
    )?;
    let rows = s.query_map([], |r| {
        Ok(Entry {
            id: r.get(0)?,
            dest: r.get(1)?,
            file_id: r.get(2)?,
            name: r.get(3)?,
            remote: r.get(4)?,
            state: r.get(5)?,
            attempts: r.get(6)?,
            error: r.get(7)?,
            host_key: r.get(8)?,
            created: r.get(9)?,
            sent_at: r.get(10)?,
            next_try: r.get(11)?,
            resend: r.get(12)?,
        })
    })?;
    rows.collect()
}

/// (köade eller pågående, misslyckade, skickade)
pub fn counts(c: &Connection) -> rusqlite::Result<(i64, i64, i64)> {
    c.query_row(
        "SELECT COUNT(*) FILTER (WHERE state IN ('queued', 'sending')), COUNT(*) FILTER (WHERE state = 'failed'), COUNT(*) FILTER (WHERE state = 'sent') FROM send",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
}

/// Köar om misslyckade rader (alla, eller de angivna) för ett nytt försök direkt. Utan `ids` prövas även rader
/// som väntar på nytt försök direkt.
pub fn retry(c: &Connection, ids: Option<&[i64]>) -> rusqlite::Result<usize> {
    match ids {
        None => {
            let waiting = c.execute("UPDATE send SET next_try = 0 WHERE state = 'queued' AND next_try > 0", [])?;
            Ok(waiting + c.execute("UPDATE send SET state = 'queued', attempts = 0, next_try = 0, error = NULL, host_key = NULL WHERE state = 'failed'", [])?)
        }
        Some(ids) => {
            let mut n = 0;
            for id in ids {
                n += c.execute("UPDATE send SET state = 'queued', attempts = 0, next_try = 0, error = NULL, host_key = NULL WHERE state = 'failed' AND id = ?1", [id])?;
            }
            Ok(n)
        }
    }
}

/// Litar på värdnyckeln som en mottagares sändningar stoppades för, och köar om dem.
pub fn trust_and_retry(c: &Connection, dest_name: &str, fingerprint: &str) -> Result<usize, String> {
    let d = dest::load(dest_name)?;
    dest::trust_host(&d.host, d.port(), fingerprint)?;
    c.execute(
        "UPDATE send SET state = 'queued', attempts = 0, next_try = 0, error = NULL, host_key = NULL WHERE dest = ?1 AND state = 'failed' AND host_key = ?2",
        params![d.name, fingerprint],
    )
    .map_err(|e| e.to_string())
}

/// Tar bort köade eller misslyckade rader (inte skickade, de är historik) och deras filer i utkorgen.
pub fn cancel(c: &Connection, ids: &[i64]) -> rusqlite::Result<usize> {
    let mut n = 0;
    for id in ids {
        let local: Option<String> = c.query_row("SELECT local FROM send WHERE id = ?1 AND state IN ('queued', 'failed')", [id], |r| r.get(0)).ok();
        if let Some(l) = local {
            n += c.execute("DELETE FROM send WHERE id = ?1", [id])?;
            std::fs::remove_file(&l).ok();
            if let Some(dir) = Path::new(&l).parent() {
                std::fs::remove_dir(dir).ok();
            }
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    #[test]
    fn backoff_grows_and_is_capped() {
        assert_eq!(super::backoff_ms(0), 5_000);
        assert_eq!(super::backoff_ms(3), 40_000);
        assert_eq!(super::backoff_ms(20), 600_000);
    }
}
