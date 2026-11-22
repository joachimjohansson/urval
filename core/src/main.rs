//! `fu` – kommandoradsverktyg för katalog och import (steg 1, utan gränssnitt).
use fotourval_core::{db, import, query};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "Användning:
  fu import <jobbmapp> <källa>... [--force]   importera, verifiera och återuppta
  fu status <jobbmapp>                       status per källa
  fu list <jobbmapp>                         tidslinjen i jobbets ordning
  fu cameras <jobbmapp>                      kamerahus och klockkorrigering
  fu offset <jobbmapp> <kamera-id> <ms>      sätt klockkorrigering för ett kamerahus
  fu verify <jobbmapp>                       läs om alla importerade filer och jämför kontrollsummor
  fu previews <jobbmapp> [--screen <px>]     skapa miniatyrer (P2) och skärmbilder (P4) för hela jobbet
  fu preview <jobbmapp> <filnamn> [thumb|screen|full]   skriv ut sökvägen till en förhandsvisning (P0)
  fu mark <jobbmapp> <filnamn> [rating=0-5] [color=red|…|] [flag=pick|reject|] [<fält>=<värde eller mall>]…
       fält: caption keywords creator rights headline object_name city sublocation state country country_code
             credit source byline_title instructions transmission_ref category supp_categories persons
       mall: {stad} {STAD} {land} {plats} {datum[:MMMM D]} {ap_datum} {bildtext} {fotograf} … (se fields.rs)
  fu xmp <jobbmapp>                          skriv ändringar till XMP-sidecars och hämta in ändringar från andra program
  fu conflicts <jobbmapp>                    olösta XMP-konflikter
  fu resolve <jobbmapp> <filnamn> <fält> ours|theirs   lös en konflikt
  fu meta <jobbmapp> <filnamn>               all metadata i filen (EXIF, IPTC, XMP)
  fu rename <jobbmapp> <mall> [--start <n>] [--run]   förhandsgranska namnbyte; --run genomför det
       mall: text och {datum[:YYYYMMDD]} {tid[:hhmmss]} {jobb} {kamera} {original} {löpnr[:4]}
  fu rename <jobbmapp> --resume | --rollback | --undo   avbrutet namnbyte: slutför / rulla tillbaka; ångra senaste
  fu export <jobbmapp> <leveransmapp> [--original | --size <px>] [--quality <1-100>] [--picks] [--min-rating <n>]
            [--not-rejected] [--color <färg>] [--profile <namn>] [--correct <rättelse>] [--run]
            förhandsgranska export av ett urval, med mottagarprofil kontrolleras varje bild; --run genomför den
  fu profiles                                mottagarprofiler och var de ligger
  fu video <jobbmapp> <filnamn> [--proxy]   klippets längd, kodek och upplösning; --proxy skapar uppspelningskopia";

fn video_cmd(job: &Path, args: &[String]) -> Result<ExitCode, String> {
    use fotourval_core::video;
    let c = db::open(job).map_err(|e| e.to_string())?;
    let name = args.get(2).ok_or(USAGE)?;
    let hash: String = c.query_row("SELECT hash FROM file WHERE dest_rel = ?1 AND state = 'committed'", [name], |r| r.get(0)).map_err(|_| format!("{name} finns inte bland importerade filer"))?;
    let path = job.join(name);
    let i = video::probe(&path)?;
    println!("{} ms, {} {}×{}, container {}, rotation {}°", i.duration_ms, i.codec, i.width, i.height, i.container, i.rotation);
    if args.iter().any(|a| a == "--proxy") {
        let t0 = std::time::Instant::now();
        let p = video::ensure_proxy(&path, &hash)?;
        println!("proxy: {} ({:.1} s)", p.display(), t0.elapsed().as_secs_f64());
    }
    Ok(ExitCode::SUCCESS)
}

fn export_cmd(job: &Path, args: &[String]) -> Result<ExitCode, String> {
    use fotourval_core::export::{self, Mode, Selection};
    let c = db::open(job).map_err(|e| e.to_string())?;
    let dest = PathBuf::from(args.get(2).filter(|a| !a.starts_with("--")).ok_or(USAGE)?);
    let flag = |f: &str| args.iter().any(|a| a == f);
    let value = |f: &str| args.iter().position(|a| a == f).and_then(|i| args.get(i + 1)).cloned();
    let num = |f: &str, d: i64| value(f).map(|v| v.parse::<i64>().map_err(|_| format!("{f} måste vara ett tal"))).transpose().map(|v| v.unwrap_or(d));
    let profile = value("--profile").map(|n| fotourval_core::profile::load(&n)).transpose()?;
    let correction = value("--correct").unwrap_or_default();
    let mode = if flag("--original") {
        Mode::Original
    } else if let (Some(p), false) = (&profile, flag("--size") || flag("--quality")) {
        p.mode()
    } else {
        Mode::Jpeg { max_edge: num("--size", 0)?.max(0) as u32, quality: num("--quality", 90)?.clamp(1, 100) as i32 }
    };
    let sel = Selection { ids: None, picks: flag("--picks"), min_rating: num("--min-rating", 0)?, not_rejected: flag("--not-rejected"), color: value("--color") };
    let delivery = profile.as_ref().map(|p| export::Delivery { profile: p, correction: &correction });
    let plan = export::plan_for(&c, job, &dest, &sel, mode, delivery.as_ref())?;
    for it in plan.items.iter().take(10) {
        println!("{} → {}{}", it.src, it.out, it.sidecar.as_ref().map(|s| format!(" + {s}")).unwrap_or_default());
    }
    let errors = plan.issues.iter().filter(|i| i.error).count();
    println!("{} bilder, {} filer, {} problem, {} fel och {} varningar mot profilen", plan.photos, plan.items.len(), plan.problems.len(), errors, plan.issues.len() - errors);
    if !plan.skipped.is_empty() {
        println!("hoppar över {} videoklipp (kan inte exporteras som JPEG)", plan.skipped.len());
    }
    plan.problems.iter().take(10).for_each(|p| println!("  PROBLEM: {p}"));
    for i in plan.issues.iter().take(20) {
        println!("  {} {}: {}", if i.error { "FEL" } else { "obs" }, i.file, i.message);
    }
    if !plan.problems.is_empty() || errors > 0 {
        return Ok(ExitCode::from(2));
    }
    if flag("--run") {
        let t0 = std::time::Instant::now();
        let threads = fotourval_core::sched::Scheduler::default_threads();
        let r = export::run(job, &dest, &plan, mode, threads, &|_, _| {})?;
        println!("exporterade {}, varav {} RAW-avkodade, fel {} ({:.1} s)", r.exported, r.decoded_raw, r.errors.len(), t0.elapsed().as_secs_f64());
        r.warnings.iter().take(5).for_each(|w| println!("  obs: {w}"));
        r.errors.iter().take(5).for_each(|e| println!("  FEL: {e}"));
        if !r.errors.is_empty() {
            return Ok(ExitCode::from(2));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn rename_cmd(job: &Path, args: &[String]) -> Result<ExitCode, String> {
    use fotourval_core::rename;
    let mut c = db::open(job).map_err(|e| e.to_string())?;
    let flag = |f: &str| args.iter().any(|a| a == f);
    for (f, what) in [("--resume", "slutförde"), ("--rollback", "rullade tillbaka")] {
        if flag(f) {
            let n = rename::recover(&mut c, job, f == "--resume")?;
            println!("{}", if n == 0 { "inget avbrutet namnbyte".to_string() } else { format!("{what} {n} flyttar") });
            return Ok(ExitCode::SUCCESS);
        }
    }
    if flag("--undo") {
        println!("ångrade {} flyttar", rename::undo(&mut c, job)?);
        return Ok(ExitCode::SUCCESS);
    }
    let template = args.get(2).filter(|a| !a.starts_with("--")).ok_or(USAGE)?;
    let start = args.iter().position(|a| a == "--start").and_then(|i| args.get(i + 1)).map(|s| s.parse::<u64>().map_err(|_| "--start måste vara ett tal")).transpose()?.unwrap_or(1);
    let plan = rename::plan(&c, job, template, start)?;
    for m in plan.moves.iter().take(20) {
        println!("{}{} → {}", if m.sidecar { "  " } else { "" }, m.from, m.to);
    }
    if plan.moves.len() > 20 {
        println!("… och {} flyttar till", plan.moves.len() - 20);
    }
    println!("{} bild-enheter, {} flyttar, {} redan rätt namn, {} problem", plan.assets, plan.moves.len(), plan.unchanged, plan.problems.len());
    plan.problems.iter().take(10).for_each(|p| println!("  PROBLEM: {p}"));
    if !plan.problems.is_empty() {
        return Ok(ExitCode::from(2));
    }
    if flag("--run") {
        println!("bytte namn på {} filer", rename::execute(&mut c, job, template, &plan)?);
    }
    Ok(ExitCode::SUCCESS)
}

fn file_id(c: &fotourval_core::rusqlite::Connection, name: &str) -> Result<i64, String> {
    c.query_row("SELECT id FROM file WHERE dest_rel = ?1 AND state = 'committed'", [name], |r| r.get(0)).map_err(|_| format!("{name} finns inte bland importerade filer"))
}

fn metadata_cmd(cmd: &str, job: &Path, args: &[String]) -> Result<ExitCode, String> {
    use fotourval_core::{exiftool::ExifTool, xmp};
    let mut c = db::open(job).map_err(|e| e.to_string())?;
    match cmd {
        "mark" => {
            let id = file_id(&c, args.get(2).ok_or(USAGE)?)?;
            for kv in &args[3..] {
                let (k, v) = kv.split_once('=').ok_or(USAGE)?;
                match k {
                    "rating" => query::set_marks(&mut c, &[id], Some(v.parse().map_err(|_| "betyget måste vara ett tal")?), None, None),
                    "color" => query::set_marks(&mut c, &[id], None, Some(v), None),
                    "flag" => query::set_marks(&mut c, &[id], None, None, Some(v)),
                    _ => query::set_text(&mut c, &[id], k, v),
                }?;
            }
            Ok(ExitCode::SUCCESS)
        }
        "xmp" => {
            let mut et = ExifTool::start().map_err(|e| e.to_string())?;
            let t0 = std::time::Instant::now();
            let r = xmp::sync(&mut c, job, &mut et)?;
            println!(
                "skapade {}, skrev {}, hämtade in {}, konflikter {}, fel {} ({:.1} s)",
                r.created, r.written, r.pulled, r.conflicts, r.errors.len(), t0.elapsed().as_secs_f64()
            );
            r.errors.iter().take(5).for_each(|e| println!("  {e}"));
            Ok(if r.errors.is_empty() && r.conflicts == 0 { ExitCode::SUCCESS } else { ExitCode::from(2) })
        }
        "conflicts" => {
            for k in xmp::conflicts(&c).map_err(|e| e.to_string())? {
                println!("{}\t{}\tkatalogen: {:?}\tfilen: {:?}", k.name, k.field, k.ours, k.theirs);
            }
            Ok(ExitCode::SUCCESS)
        }
        "resolve" => {
            let id = file_id(&c, args.get(2).ok_or(USAGE)?)?;
            let field = args.get(3).ok_or(USAGE)?;
            let keep_theirs = match args.get(4).map(String::as_str) {
                Some("theirs") => true,
                Some("ours") => false,
                _ => return Err(USAGE.into()),
            };
            xmp::resolve(&c, id, field, keep_theirs)?;
            Ok(ExitCode::SUCCESS)
        }
        "meta" => {
            let name = args.get(2).ok_or(USAGE)?;
            file_id(&c, name)?;
            let mut et = ExifTool::start().map_err(|e| e.to_string())?;
            for (k, v) in xmp::all_tags(&mut et, &job.join(name))? {
                println!("{k}\t{v}");
            }
            Ok(ExitCode::SUCCESS)
        }
        _ => Err(USAGE.into()),
    }
}

fn previews(job: &Path, args: &[String]) -> Result<ExitCode, String> {
    use fotourval_core::{cache, preview, sched};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    let edge = args.iter().position(|a| a == "--screen").and_then(|i| args.get(i + 1)).and_then(|s| s.parse().ok()).unwrap_or(preview::SCREEN_EDGE);
    let items = query::items(&db::open(job).map_err(|e| e.to_string())?, job).map_err(|e| e.to_string())?;
    let c = cache::Cache::new(cache::default_dir(), 20 << 30).map_err(|e| e.to_string())?;
    let threads = sched::Scheduler::default_threads();
    let p = preview::Previews::new(c, threads, edge);
    let (made, hits, errs) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Arc::new(Mutex::new(Vec::<String>::new())));
    let t0 = std::time::Instant::now();
    for (level, prio) in [(preview::Level::Thumb, sched::P_THUMBS), (preview::Level::Screen, sched::P_BACKGROUND)] {
        for it in &items {
            if p.cached(it, level).is_some() {
                hits.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            let (m, e) = (made.clone(), errs.clone());
            p.request(it, level, prio, Box::new(move |r| match r {
                Ok(_) => {
                    m.fetch_add(1, Ordering::Relaxed);
                }
                Err(x) => e.lock().unwrap().push(x),
            }));
        }
    }
    p.sched.wait_idle();
    let secs = t0.elapsed().as_secs_f64();
    let errs = errs.lock().unwrap();
    println!(
        "{} bilder, {threads} trådar: {} skapade, {} redan i cachen, {} fel, {secs:.1} s ({:.1} bilder/s med T+S)",
        items.len(), made.load(Ordering::Relaxed), hits.load(Ordering::Relaxed), errs.len(), items.len() as f64 / secs
    );
    println!("cache: {}", cache::default_dir().display());
    errs.iter().take(5).for_each(|e| println!("  {e}"));
    Ok(if errs.is_empty() { ExitCode::SUCCESS } else { ExitCode::from(2) })
}

fn preview_one(job: &Path, args: &[String]) -> Result<ExitCode, String> {
    use fotourval_core::{cache, preview, sched};
    let name = args.get(2).ok_or(USAGE)?;
    let level = args.get(3).map_or(Some(preview::Level::Screen), |s| preview::Level::parse(s)).ok_or(USAGE)?;
    let items = query::items(&db::open(job).map_err(|e| e.to_string())?, job).map_err(|e| e.to_string())?;
    let it = items.iter().find(|i| i.path.file_name().is_some_and(|f| f.to_string_lossy() == name.as_str())).ok_or(format!("{name} finns inte bland importerade filer"))?;
    let p = preview::Previews::new(cache::Cache::new(cache::default_dir(), 20 << 30).map_err(|e| e.to_string())?, 1, preview::SCREEN_EDGE);
    let (tx, rx) = std::sync::mpsc::channel();
    let t0 = std::time::Instant::now();
    p.request(it, level, sched::P_VISIBLE, Box::new(move |r| tx.send(r).unwrap()));
    let path = rx.recv().map_err(|e| e.to_string())??;
    eprintln!("{:.0} ms", t0.elapsed().as_secs_f64() * 1e3);
    println!("{}", path.display());
    Ok(ExitCode::SUCCESS)
}

fn print_report(r: &[import::SourceReport]) -> bool {
    let mut all_done = true;
    for s in r {
        all_done &= s.status == "done" && s.failed == 0 && s.remaining == 0;
        println!(
            "{:<13} klara {:>5}  dubbletter {:>3}  fel {:>3}  kvar {:>5}  {}{}",
            s.status, s.committed, s.duplicate, s.failed, s.remaining, s.path,
            s.last_error.as_deref().map(|e| format!("  ({e})")).unwrap_or_default()
        );
    }
    all_done
}

fn run(args: &[String]) -> Result<ExitCode, String> {
    let cmd = args.first().map(String::as_str).ok_or(USAGE)?;
    if cmd == "profiles" {
        use fotourval_core::profile;
        for p in profile::list()? {
            println!("{}  ({}, minst {} px, kräver: {})", p.name, if p.format.is_empty() { "jpeg" } else { &p.format }, p.min_edge, p.required.join(", "));
        }
        println!("mapp: {}", profile::dir().display());
        return Ok(ExitCode::SUCCESS);
    }
    let job = PathBuf::from(args.get(1).ok_or(USAGE)?);
    let open = |job: &Path| db::open(job).map_err(|e| e.to_string());
    match cmd {
        "import" => {
            let sources: Vec<PathBuf> = args[2..].iter().filter(|a| !a.starts_with("--")).map(PathBuf::from).collect();
            if sources.is_empty() {
                return Err(USAGE.into());
            }
            let r = import::run(&job, &sources, args.iter().any(|a| a == "--force"), &import::Faults::from_env())?;
            Ok(if print_report(&r) { ExitCode::SUCCESS } else { ExitCode::from(2) })
        }
        "status" => {
            let c = open(&job)?;
            let ids: Vec<i64> = c.prepare("SELECT id FROM source ORDER BY id").and_then(|mut s| s.query_map([], |r| r.get(0))?.collect()).map_err(|e| e.to_string())?;
            print_report(&import::report(&c, &ids)?);
            Ok(ExitCode::SUCCESS)
        }
        "list" => {
            for r in query::timeline(&open(&job)?).map_err(|e| e.to_string())? {
                println!("{}{}\t{}\t{}\t{}\t{}", r.time, if r.estimated { " ~" } else { "" }, r.camera, r.name, r.state, r.dest.unwrap_or_default());
            }
            Ok(ExitCode::SUCCESS)
        }
        "cameras" => {
            for (id, name, off, n) in query::cameras(&open(&job)?).map_err(|e| e.to_string())? {
                println!("{id}\t{off:+} ms\t{n} filer\t{name}");
            }
            Ok(ExitCode::SUCCESS)
        }
        "offset" => {
            let cam: i64 = args.get(2).and_then(|s| s.parse().ok()).ok_or(USAGE)?;
            let ms: i64 = args.get(3).and_then(|s| s.parse().ok()).ok_or(USAGE)?;
            match query::set_offset(&open(&job)?, cam, ms).map_err(|e| e.to_string())? {
                0 => Err(format!("kamera {cam} finns inte")),
                _ => Ok(ExitCode::SUCCESS),
            }
        }
        "verify" => {
            let (n, bad) = query::verify(&open(&job)?, &job).map_err(|e| e.to_string())?;
            println!("kontrollerade {n} filer, avvikelser {}", bad.len());
            bad.iter().for_each(|b| println!("  {b}"));
            Ok(if bad.is_empty() { ExitCode::SUCCESS } else { ExitCode::from(3) })
        }
        "previews" => previews(&job, args),
        "preview" => preview_one(&job, args),
        "mark" | "xmp" | "conflicts" | "resolve" | "meta" => metadata_cmd(cmd, &job, args),
        "rename" => rename_cmd(&job, args),
        "export" => export_cmd(&job, args),
        "video" => video_cmd(&job, args),
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    run(&args).unwrap_or_else(|e| {
        eprintln!("{e}");
        ExitCode::from(1)
    })
}
