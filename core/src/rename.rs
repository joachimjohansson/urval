//! Namnbyte med mall (SPEC 4.4).
//! - Löpnummer följer jobbets ordning (korrigerad tid → serienummer → namn), aldrig importordningen.
//! - En bild-enhet (samma kamera, samma tid och samma originalnamn, t.ex. RAW+JPEG) delar nummer; XMP följer med.
//! - Planen kontrolleras innan något flyttas: krockar inom planen och med befintliga filer, förbjudna tecken,
//!   reserverade namn i Windows, för långa sökvägar och oavslutad import.
//! - Körningen journalförs och sker i två faser via tillfälliga namn; varje flytt vägrar skriva över.
//!   Efter en krasch avgörs varje fils läge av vad som faktiskt finns på disken, och namnbytet kan
//!   återupptas eller rullas tillbaka. Det senaste namnbytet kan ångras.
use crate::{db, meta, xmp};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];
const FORBIDDEN: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
const MAX_PATH: usize = 259;

pub fn lock_path(job: &Path) -> PathBuf {
    job.join(db::CATALOG_DIR).join("rename.lock")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Move {
    pub file_id: i64,
    pub sidecar: bool,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Default)]
pub struct Plan {
    pub moves: Vec<Move>,
    pub problems: Vec<String>,
    /// Filer som redan heter det mallen ger.
    pub unchanged: usize,
    pub assets: usize,
}

// ---------- mall ----------

pub(crate) enum Part {
    Lit(String),
    Tok(String, Option<String>),
}

pub(crate) fn parse(template: &str) -> Result<Vec<Part>, String> {
    let mut parts = vec![];
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        if i > 0 {
            parts.push(Part::Lit(rest[..i].to_string()));
        }
        let end = rest[i..].find('}').ok_or("mallen har en { utan }")? + i;
        let inner = &rest[i + 1..end];
        let (name, arg) = match inner.split_once(':') {
            Some((n, a)) => (n, Some(a.to_string())),
            None => (inner, None),
        };
        let name = match name.trim().to_lowercase().as_str() {
            "datum" | "date" => "datum",
            "tid" | "time" => "tid",
            "jobb" | "job" => "jobb",
            "kamera" | "camera" => "kamera",
            "kund" | "klient" | "client" => "kund",
            "projekt" | "project" => "projekt",
            "original" => "original",
            "löpnr" | "lopnr" | "seq" | "nr" => "löpnr",
            other => return Err(format!("okänt fält {{{other}}} (använd datum, tid, jobb, kund, projekt, kamera, original, löpnr)")),
        };
        if name == "löpnr" {
            if let Some(a) = &arg {
                a.parse::<usize>().ok().filter(|w| (1..=9).contains(w)).ok_or("löpnr tar en bredd 1–9, t.ex. {löpnr:4}")?;
            }
        }
        parts.push(Part::Tok(name.to_string(), arg));
        rest = &rest[end + 1..];
    }
    if !rest.is_empty() {
        parts.push(Part::Lit(rest.to_string()));
    }
    if parts.is_empty() {
        return Err("mallen är tom".into());
    }
    Ok(parts)
}

/// Värden från metadata får inte innehålla tecken som är förbjudna i filnamn.
fn clean(s: &str) -> String {
    s.chars().map(|c| if FORBIDDEN.contains(&c) || c.is_control() { '-' } else { c }).collect::<String>().trim().replace(' ', "-")
}

pub(crate) struct Ctx<'a> {
    pub(crate) t_ns: i64,
    pub(crate) job: &'a str,
    pub(crate) camera: &'a str,
    pub(crate) original: &'a str,
    pub(crate) client: &'a str,
    pub(crate) project: &'a str,
    pub(crate) seq: u64,
}

const SV_MONTHS: [&str; 12] = ["januari", "februari", "mars", "april", "maj", "juni", "juli", "augusti", "september", "oktober", "november", "december"];

pub(crate) fn render(parts: &[Part], c: &Ctx) -> String {
    let (y, mo, d, h, mi, s, _) = meta::civil(c.t_ns);
    let date = |fmt: &str| {
        fmt.replace("MMMM", SV_MONTHS[(mo as usize).clamp(1, 12) - 1]).replace("YYYY", &format!("{y:04}")).replace("YY", &format!("{:02}", y % 100)).replace("MM", &format!("{mo:02}")).replace("DD", &format!("{d:02}"))
            .replace("hh", &format!("{h:02}")).replace("mm", &format!("{mi:02}")).replace("ss", &format!("{s:02}"))
    };
    let mut out = String::new();
    let mut last_lit = 0; // längden på den avgränsare som står sist i `out`
    let mut skip_lit = false;
    for p in parts {
        match p {
            Part::Lit(_) if skip_lit => skip_lit = false,
            Part::Lit(l) => {
                out.push_str(l);
                last_lit = l.len();
            }
            Part::Tok(n, a) => {
                let v = match n.as_str() {
                    "datum" => clean(&date(a.as_deref().unwrap_or("YYYYMMDD"))),
                    "tid" => clean(&date(a.as_deref().unwrap_or("hhmmss"))),
                    "jobb" => clean(c.job),
                    "kamera" => clean(c.camera),
                    "original" => clean(c.original),
                    "kund" => clean(c.client),
                    "projekt" => clean(c.project),
                    _ => format!("{:0w$}", c.seq, w = a.as_deref().and_then(|w| w.parse().ok()).unwrap_or(4)),
                };
                // Ett tomt kund- eller projektfält tar sin avgränsare med sig, som i Dateshelf: inget "-" i början eller "--" i mitten.
                if v.is_empty() && matches!(n.as_str(), "kund" | "projekt") {
                    if out.is_empty() {
                        skip_lit = true;
                    } else {
                        out.truncate(out.len() - last_lit);
                    }
                } else {
                    out.push_str(&v);
                }
                last_lit = 0;
            }
        }
    }
    out
}

/// Val från namnbytesdialogen utöver mallen (kund och projekt, kunddetektering, numrering och filändelse).
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    pub client: String,
    pub project: String,
    /// Kända kunder: ett av namnen som ord i originalnamnet ("Privat-070622-002.jpg") ersätter `client`.
    pub known_clients: Vec<String>,
    pub detect_clients: bool,
    /// "lower", "upper" eller tomt/"keep".
    pub ext_case: String,
    /// Numreringen börjar om för varje olika namn före löpnumret (t.ex. varje dag).
    pub restart_numbering: bool,
    /// Bara bildenheten med den här filen byts, och "mallen" är det nya namnet ordagrant (utan filändelse).
    #[serde(skip)]
    pub only: Option<i64>,
    /// Bara bildenheterna med någon av de här filerna byts (mallen gäller som vanligt); resten av mappen rörs inte.
    #[serde(skip)]
    pub subset: Option<Vec<i64>>,
}

/// En känd kund som ord i originalnamnet.
pub fn detect_client<'a>(stem: &str, known: &'a [String]) -> Option<&'a str> {
    stem.split(|c: char| !c.is_alphabetic())
        .filter(|t| !t.is_empty())
        .find_map(|t| known.iter().find(|k| k.to_lowercase() == t.to_lowercase()).map(String::as_str))
}

fn cased(ext: &str, case: &str) -> String {
    match case {
        "lower" => ext.to_lowercase(),
        "upper" => ext.to_uppercase(),
        _ => ext.to_string(),
    }
}
fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

fn ext(name: &str) -> Option<&str> {
    name.rsplit_once('.').map(|(_, e)| e)
}

/// Exakta namn i jobbmappen (skiftlägeskänsligt, så att namnbyten som bara ändrar versaler går att följa).
fn names_on_disk(job: &Path) -> io::Result<HashSet<String>> {
    Ok(std::fs::read_dir(job)?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
}

pub(crate) fn name_problem(name: &str, job: &Path) -> Option<String> {
    let s = stem(name);
    if s.trim().is_empty() {
        return Some(format!("\"{name}\": tomt namn"));
    }
    if let Some(c) = name.chars().find(|c| FORBIDDEN.contains(c) || c.is_control()) {
        return Some(format!("\"{name}\": tecknet {c:?} är inte tillåtet i filnamn"));
    }
    if name.ends_with('.') || name.ends_with(' ') || name.starts_with(' ') {
        return Some(format!("\"{name}\": får inte börja med mellanslag eller sluta med punkt eller mellanslag"));
    }
    let base = name.split('.').next().unwrap_or("").to_uppercase();
    if RESERVED.contains(&base.as_str()) {
        return Some(format!("\"{name}\": {base} är ett reserverat namn i Windows"));
    }
    let full = job.to_string_lossy().len() + 1 + name.len();
    if full > MAX_PATH {
        return Some(format!("\"{name}\": sökvägen blir {full} tecken (högst {MAX_PATH} i Windows)"));
    }
    None
}

/// Planerar namnbytet utan att ändra något.
pub fn plan(c: &Connection, job: &Path, template: &str, start: u64) -> Result<Plan, String> {
    plan_with(c, job, template, start, &Options::default())
}

/// Som plan, med kund, projekt, kunddetektering, numrering per prefix och filändelse från dialogen.
pub fn plan_with(c: &Connection, job: &Path, template: &str, start: u64, opts: &Options) -> Result<Plan, String> {
    let parts = if opts.only.is_some() { vec![] } else { parse(template)? };
    let job_name = job.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut p = Plan::default();

    let unfinished: i64 = c.query_row("SELECT COUNT(*) FROM file WHERE state IN ('queued', 'copying')", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if unfinished > 0 && opts.only.is_none() && opts.subset.is_none() {
        p.problems.push(format!("importen är inte klar ({unfinished} filer kvar); avsluta den med fu import först"));
    }
    if c.query_row("SELECT 1 FROM rename_op WHERE state = 'running'", [], |_| Ok(())).optional().map_err(|e| e.to_string())?.is_some() {
        p.problems.push("ett tidigare namnbyte avbröts; återuppta eller rulla tillbaka det först".into());
    }

    // Bild-enheter i tidslinjens ordning.
    let mut s = c
        .prepare(
            "SELECT f.id, f.dest_rel, f.name, f.camera_id, f.capture_ns, f.capture_ns + c.clock_offset_ms * 1000000 AS t, c.model
             FROM file f JOIN camera c ON c.id = f.camera_id
             WHERE f.state = 'committed' ORDER BY t, c.serial, f.name, f.id",
        )
        .map_err(|e| e.to_string())?;
    let rows: Vec<(i64, String, String, i64, i64, i64, String)> = s
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| e.to_string())?;
    let units = crate::query::units(c).map_err(|e| e.to_string())?;
    let mut order: Vec<i64> = vec![]; // bild-enheter (query::units) i tidslinjens ordning
    let mut members: HashMap<i64, Vec<usize>> = HashMap::new();
    for (i, r) in rows.iter().enumerate() {
        // Vid namnbyte av en enda bild spelar andra bilders sökvägar ingen roll.
        if (r.1.contains('/') || r.1.contains('\\')) && opts.only.is_none_or(|id| id == r.0) && opts.subset.as_ref().is_none_or(|s| s.contains(&r.0)) {
            return Err(format!("{}: namnbyte stöder bara filer direkt i jobbmappen", r.1));
        }
        let key = units.get(&r.0).copied().unwrap_or(r.0);
        let m = members.entry(key).or_default();
        if m.is_empty() {
            order.push(key);
        }
        m.push(i);
    }
    p.assets = order.len();

    let disk = names_on_disk(job).map_err(|e| e.to_string())?;
    let mut counters: HashMap<String, u64> = HashMap::new();
    let mut rank = 0usize;
    for key in &order {
        if opts.only.is_some_and(|id| !members[key].iter().any(|&i| rows[i].0 == id)) {
            continue;
        }
        if opts.subset.as_ref().is_some_and(|s| !members[key].iter().any(|&i| s.contains(&rows[i].0))) {
            continue;
        }
        let n = rank;
        rank += 1;
        let first = &rows[members[key][0]];
        let original = stem(&first.2);
        let client = if opts.detect_clients { detect_client(original, &opts.known_clients).unwrap_or(&opts.client) } else { &opts.client };
        let ctx = |seq| Ctx { t_ns: first.5, job: &job_name, camera: &first.6, original, client, project: &opts.project, seq };
        let seq = if opts.restart_numbering {
            let count = counters.entry(render(&parts, &ctx(0))).or_insert(0);
            *count += 1;
            start + *count - 1
        } else {
            start + n as u64
        };
        let new_stem = if opts.only.is_some() { template.to_string() } else { render(&parts, &ctx(seq)) };
        for &i in &members[key] {
            let (id, cur) = (rows[i].0, &rows[i].1);
            let to = match ext(cur) {
                Some(e) => format!("{new_stem}.{}", cased(e, &opts.ext_case)),
                None => new_stem.clone(),
            };
            if &to == cur {
                p.unchanged += 1;
                continue;
            }
            p.moves.push(Move { file_id: id, sidecar: false, from: cur.clone(), to: to.clone() });
            let (sc_from, sc_to) = (xmp::sidecar_rel(cur), xmp::sidecar_rel(&to));
            if disk.contains(&sc_from) && sc_from != sc_to {
                p.moves.push(Move { file_id: id, sidecar: true, from: sc_from, to: sc_to });
            }
        }
    }

    if opts.subset.is_some() {
        p.assets = rank;
    }

    // Krockar. Jämförs utan hänsyn till versaler: Windows och macOS skiljer inte på dem.
    let sources: HashSet<String> = p.moves.iter().map(|m| m.from.to_lowercase()).collect();
    let mut seen: HashMap<String, &str> = HashMap::new();
    let mut targets: HashSet<String> = HashSet::new();
    for m in &p.moves {
        let k = m.to.to_lowercase();
        if let Some(other) = seen.insert(k.clone(), &m.from) {
            p.problems.push(format!("\"{}\" och \"{}\" skulle båda heta \"{}\"", other, m.from, m.to));
        }
        targets.insert(k);
        if let Some(e) = name_problem(&m.to, job) {
            p.problems.push(e);
        }
    }
    let unchanged_names: HashSet<String> = rows.iter().map(|r| r.1.to_lowercase()).filter(|n| !sources.contains(n)).collect();
    for n in &disk {
        let k = n.to_lowercase();
        if targets.contains(&k) && !sources.contains(&k) {
            let why = if unchanged_names.contains(&k) { "en annan bild i jobbet heter så redan" } else { "filen finns redan i jobbmappen" };
            p.problems.push(format!("\"{n}\": {why}"));
        }
    }
    p.problems.dedup();
    Ok(p)
}

// ---------- körning med journal ----------

use crate::copy::move_no_replace;

struct Step {
    file_id: i64,
    sidecar: bool,
    from: String,
    tmp: String,
    to: String,
}

fn steps(c: &Connection, op: i64) -> Result<Vec<Step>, String> {
    let mut s = c.prepare("SELECT file_id, sidecar, from_rel, tmp_rel, to_rel FROM rename_step WHERE op_id = ?1 ORDER BY seq").map_err(|e| e.to_string())?;
    let r = s
        .query_map([op], |r| Ok(Step { file_id: r.get(0)?, sidecar: r.get(1)?, from: r.get(2)?, tmp: r.get(3)?, to: r.get(4)? }))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| e.to_string());
    r
}

#[derive(PartialEq, Clone, Copy)]
enum Loc {
    From,
    Tmp,
    To,
}

/// Var filen faktiskt ligger. Fasen avgör tolkningen: i fas 1 ligger varje fil under sitt gamla eller tillfälliga
/// namn, i fas 2 under sitt tillfälliga eller nya. Utan fasen vore t.ex. IMG_0001 tvetydigt när en fil byter
/// till IMG_0001 samtidigt som en annan byter från IMG_0001. Det tillfälliga namnet är alltid unikt.
fn locate(disk: &HashSet<String>, s: &Step, phase: i64) -> Result<Loc, String> {
    let (other, name) = if phase == 1 { (Loc::From, &s.from) } else { (Loc::To, &s.to) };
    if disk.contains(&s.tmp) {
        Ok(Loc::Tmp)
    } else if disk.contains(name) {
        Ok(other)
    } else {
        Err(format!("\"{}\" finns varken under sitt gamla, tillfälliga eller nya namn", s.from))
    }
}

fn set_phase(c: &Connection, op: i64, phase: i64) -> Result<(), String> {
    c.execute("UPDATE rename_op SET phase = ?1 WHERE id = ?2", params![phase, op]).map(|_| ()).map_err(|e| e.to_string())
}

/// Felinjektion för testerna: `FU_CRASH_RENAME=a:<n>` (efter n:te flytten till tillfälligt namn),
/// `b:<n>` (efter n:te flytten till nytt namn) eller `catalog` (alla filer flyttade, katalogen inte uppdaterad).
fn crash_point(phase: &str, n: usize) {
    if let Ok(v) = std::env::var("FU_CRASH_RENAME") {
        let hit = match v.split_once(':') {
            Some((p, k)) => p == phase && k.parse::<usize>().ok() == Some(n),
            None => v == phase,
        };
        if hit {
            eprintln!("FU_CRASH_RENAME: avbryter vid {v}");
            std::process::abort();
        }
    }
}

fn update_catalog(c: &mut Connection, op: i64, st: &[Step], forward: bool, state: &str) -> Result<(), String> {
    let tx = c.transaction().map_err(|e| e.to_string())?;
    for s in st {
        let name = if forward { &s.to } else { &s.from };
        let sql = if s.sidecar { "UPDATE xmp_state SET sidecar = ?1 WHERE file_id = ?2" } else { "UPDATE file SET dest_rel = ?1 WHERE id = ?2" };
        tx.execute(sql, params![name, s.file_id]).map_err(|e| e.to_string())?;
    }
    tx.execute("UPDATE rename_op SET state = ?1 WHERE id = ?2", params![state, op]).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

/// Slutför (`forward`) eller rullar tillbaka ett namnbyte, utifrån var filerna faktiskt ligger.
fn finish(c: &mut Connection, job: &Path, op: i64, forward: bool) -> Result<usize, String> {
    let st = steps(c, op)?;
    let phase: i64 = c.query_row("SELECT phase FROM rename_op WHERE id = ?1", [op], |r| r.get(0)).map_err(|e| e.to_string())?;
    let disk = names_on_disk(job).map_err(|e| e.to_string())?;
    let mut locs: Vec<Loc> = st.iter().map(|s| locate(&disk, s, phase)).collect::<Result<_, _>>()?;
    let mv = |a: &str, b: &str| move_no_replace(&job.join(a), &job.join(b)).map_err(|e| format!("{a} → {b}: {e}"));
    // Först flyttas allt som ligger "på fel sida" till sitt tillfälliga namn ...
    let wrong_side = if forward { Loc::From } else { Loc::To };
    for (s, l) in st.iter().zip(locs.iter_mut()) {
        if *l == wrong_side {
            mv(if forward { &s.from } else { &s.to }, &s.tmp)?;
            *l = Loc::Tmp;
        }
    }
    set_phase(c, op, if forward { 2 } else { 1 })?;
    // ... och sedan från tillfälligt namn till målet.
    for (s, l) in st.iter().zip(locs.iter_mut()) {
        if *l == Loc::Tmp {
            mv(&s.tmp, if forward { &s.to } else { &s.from })?;
            *l = if forward { Loc::To } else { Loc::From };
        }
    }
    update_catalog(c, op, &st, forward, if forward { "done" } else { "rolled_back" })?;
    Ok(st.len())
}

fn take_lock(c: &Connection, job: &Path) -> Result<(), String> {
    let lock = lock_path(job);
    if lock.exists() {
        let running = c.query_row("SELECT 1 FROM rename_op WHERE state = 'running'", [], |_| Ok(())).optional().map_err(|e| e.to_string())?.is_some();
        if running {
            return Err("ett namnbyte avbröts; återuppta eller rulla tillbaka det först (fu rename <jobb> --resume/--rollback)".into());
        }
        std::fs::remove_file(&lock).map_err(|e| e.to_string())?; // kvar efter en krasch precis efter katalogen uppdaterats
    }
    std::fs::OpenOptions::new().write(true).create_new(true).open(&lock).map_err(|_| "ett annat namnbyte pågår".to_string())?;
    Ok(())
}

fn run_moves(c: &mut Connection, job: &Path, label: &str, moves: &[Move], undo_of: Option<i64>) -> Result<usize, String> {
    if moves.is_empty() {
        return Ok(0);
    }
    take_lock(c, job)?;
    let op = (|| -> rusqlite::Result<i64> {
        let tx = c.transaction()?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        tx.execute("INSERT INTO rename_op (template, state, created, undo_of) VALUES (?1, 'running', ?2, ?3)", params![label, now, undo_of])?;
        let op = tx.last_insert_rowid();
        for (seq, m) in moves.iter().enumerate() {
            tx.execute(
                "INSERT INTO rename_step (op_id, seq, file_id, sidecar, from_rel, tmp_rel, to_rel) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![op, seq as i64, m.file_id, m.sidecar, m.from, format!(".urval-ren-{op}-{seq}"), m.to],
            )?;
        }
        tx.commit()?;
        Ok(op)
    })()
    .map_err(|e| e.to_string());
    let op = match op {
        Ok(op) => op,
        Err(e) => {
            std::fs::remove_file(lock_path(job)).ok();
            return Err(e);
        }
    };
    let st = steps(c, op)?;
    let result = (|| -> Result<(), String> {
        for (i, s) in st.iter().enumerate() {
            move_no_replace(&job.join(&s.from), &job.join(&s.tmp)).map_err(|e| format!("{} → tillfälligt namn: {e}", s.from))?;
            crash_point("a", i + 1);
        }
        set_phase(c, op, 2)?;
        for (i, s) in st.iter().enumerate() {
            move_no_replace(&job.join(&s.tmp), &job.join(&s.to)).map_err(|e| format!("→ {}: {e}", s.to))?;
            crash_point("b", i + 1);
        }
        crash_point("catalog", 0);
        update_catalog(c, op, &st, true, "done")
    })();
    let out = match result {
        Ok(()) => Ok(st.len()),
        Err(e) => match finish(c, job, op, false) {
            Ok(_) => Err(format!("{e}; namnbytet rullades tillbaka")),
            Err(e2) => Err(format!("{e}; tillbakarullningen misslyckades också: {e2} (kör fu rename <jobb> --rollback)")),
        },
    };
    std::fs::remove_file(lock_path(job)).ok();
    out
}

/// Kör en plan. Vägrar om planen har problem.
pub fn execute(c: &mut Connection, job: &Path, template: &str, plan: &Plan) -> Result<usize, String> {
    if let Some(p) = plan.problems.first() {
        return Err(format!("namnbytet kördes inte: {p}"));
    }
    run_moves(c, job, template, &plan.moves, None)
}

/// Återupptar (`forward`) eller rullar tillbaka ett avbrutet namnbyte. Returnerar antal steg, eller 0 om inget var avbrutet.
pub fn recover(c: &mut Connection, job: &Path, forward: bool) -> Result<usize, String> {
    let op: Option<i64> = c.query_row("SELECT id FROM rename_op WHERE state = 'running' ORDER BY id DESC", [], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
    let n = match op {
        Some(op) => finish(c, job, op, forward)?,
        None => 0,
    };
    std::fs::remove_file(lock_path(job)).ok();
    Ok(n)
}

/// Ångrar det senaste genomförda namnbytet (ett ångrat namnbyte kan i sin tur ångras).
pub fn undo(c: &mut Connection, job: &Path) -> Result<usize, String> {
    let (op, label): (i64, String) = c
        .query_row("SELECT id, template FROM rename_op WHERE state = 'done' ORDER BY id DESC", [], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(|e| e.to_string())?
        .ok_or("det finns inget namnbyte att ångra")?;
    let disk = names_on_disk(job).map_err(|e| e.to_string())?;
    let st = steps(c, op)?;
    if let Some(s) = st.iter().find(|s| !disk.contains(&s.to)) {
        return Err(format!("\"{}\" finns inte längre; namnbytet kan inte ångras säkert", s.to));
    }
    let back: Vec<Move> = st.iter().map(|s| Move { file_id: s.file_id, sidecar: s.sidecar, from: s.to.clone(), to: s.from.clone() }).collect();
    let n = run_moves(c, job, &format!("ångra: {label}"), &back, Some(op))?;
    c.execute("UPDATE rename_op SET state = 'undone' WHERE id = ?1", [op]).map_err(|e| e.to_string())?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn template_renders_tokens_and_rejects_unknown() {
        let p = parse("{datum}_{jobb}_{löpnr:3}").unwrap();
        let ns = meta::civil_ns(2026, 6, 14, 15, 4, 59);
        let c = Ctx { t_ns: ns, job: "Andersson bröllop", camera: "EOS R5", original: "IMG_0001", client: "", project: "", seq: 7 };
        assert_eq!(render(&p, &c), "20260614_Andersson-bröllop_007");
        let p = parse("{datum:YYYY-MM-DD}_{tid}_{kamera}_{original}").unwrap();
        assert_eq!(render(&p, &c), "2026-06-14_150459_EOS-R5_IMG_0001");
        assert!(parse("{foo}").is_err());
        assert!(parse("{datum").is_err());
        assert!(parse("{löpnr:0}").is_err());
    }

    #[test]
    fn name_problems_cover_windows_rules() {
        let job = Path::new("C:\\j");
        assert!(name_problem("a:b.jpg", job).is_some());
        assert!(name_problem("CON.jpg", job).is_some());
        assert!(name_problem("nul", job).is_some());
        assert!(name_problem("bild..jpg", job).is_none());
        assert!(name_problem("slut.", job).is_some());
        assert!(name_problem(&"x".repeat(300), job).is_some());
        assert!(name_problem("20260614_001.CR2", job).is_none());
    }
}

#[cfg(test)]
mod block_tests {
    use super::*;

    fn ctx<'a>(client: &'a str, project: &'a str, seq: u64) -> Ctx<'a> {
        Ctx { t_ns: 0, job: "jobb", camera: "cam", original: "IMG_1", client, project, seq }
    }

    #[test]
    fn client_and_project_blocks_drop_their_separator_when_empty() {
        let parts = parse("{kund}-{projekt}-{datum:YYMMDD}-{löpnr:3}").unwrap();
        assert_eq!(render(&parts, &ctx("GHP", "Bröllop", 1)), "GHP-Bröllop-700101-001");
        assert_eq!(render(&parts, &ctx("GHP", "", 2)), "GHP-700101-002");
        assert_eq!(render(&parts, &ctx("", "Bröllop", 3)), "Bröllop-700101-003");
        assert_eq!(render(&parts, &ctx("", "", 4)), "700101-004");
    }

    #[test]
    fn month_names_and_known_clients() {
        let parts = parse("{datum:DD MMMM YYYY}").unwrap();
        assert_eq!(render(&parts, &ctx("", "", 1)), "01-januari-1970");
        let known = vec!["Privat".to_string(), "GHP".to_string()];
        assert_eq!(detect_client("Privat-070622-002", &known), Some("Privat"));
        assert_eq!(detect_client("ghp_0001", &known), Some("GHP"));
        assert_eq!(detect_client("IMG_4128", &known), None);
        assert_eq!(detect_client("Privatliv", &known), None);
        assert_eq!(cased("CR2", "lower"), "cr2");
        assert_eq!(cased("cr2", "upper"), "CR2");
        assert_eq!(cased("Cr2", ""), "Cr2");
    }
}