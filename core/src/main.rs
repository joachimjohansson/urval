//! `fu` – kommandoradsverktyg för katalog och import (steg 1, utan gränssnitt).
use urval_core::{db, import, query};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "Användning:
  fu import <jobbmapp> <källa>... [--force] [--backup <mapp>]   importera, verifiera och återuppta; --backup gör en verifierad andra kopia
  fu import <jobbmapp> --from <mottagare>[:/<mapp>]   hämta nya bilder från en S3-, WebDAV-, Dropbox-, Box- eller OneDrive-mottagare och importera dem
  fu status <jobbmapp>                       status per källa
  fu dng <jobbmapp> [filnamn]...              konvertera RAW till DNG (Adobe DNG Converter); originalen flyttas till RAW-original/
  fu list <jobbmapp>                         tidslinjen i jobbets ordning
  fu cameras <jobbmapp>                      kamerahus och klockkorrigering
  fu offset <jobbmapp> <kamera-id> <ms>      sätt klockkorrigering för ett kamerahus
  fu verify <jobbmapp>                       läs om alla importerade filer och jämför kontrollsummor
  fu sharpness <jobbmapp> [--on|--off] [--run] [--all]   skärpebedömning: slå på/av, bedöm, lista flaggade och
            utvärdera mot dina val (andel flaggade bland valda och ≥3 stjärnor)
  fu previews <jobbmapp> [--screen <px>]     skapa miniatyrer (P2) och skärmbilder (P4) för hela jobbet
  fu preview <jobbmapp> <filnamn> [thumb|screen|full]   skriv ut sökvägen till en förhandsvisning (P0)
  fu mark <jobbmapp> <filnamn> [rating=0-5] [color=red|…|] [flag=pick|reject|] [<fält>=<värde eller mall>]…
       fält: caption keywords creator rights headline object_name city sublocation state country country_code
             credit source byline_title instructions transmission_ref category supp_categories persons event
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
  fu dest                                    mottagare för uppladdning
  fu dest add <namn> ftp|ftps|sftp|scp|s3|webdav <server eller https-adress> [--bucket <b> --region <r>] [--port <n>] [--user <namn>] [--dir <mall>] [--profile <profil>]
            [--key <privat nyckel>] [--ca <pem>] [--direct] [--active] [--parallel <n>]
  fu dest password <namn>                    läs lösenordet (eller nyckelns lösenord) från stdin till nyckelringen
  fu dest google <namn> <client_secret.json> [--dir <mall>] [--profile <profil>]
            Google Drive: logga in i webbläsaren (klientfilen från Google Cloud Console, typen Desktop app)
  fu dest dropbox <namn> <appnyckel> [--dir <mall>] [--profile <profil>]
  fu dest onedrive <namn> <program-id> [--dir <mall>] [--profile <profil>]
  fu dest box <namn> <klient-id> [--dir <mall>] [--profile <profil>]   klienthemligheten läses från stdin
            Dropbox, Box och OneDrive: logga in i webbläsaren; omdirigeringen http://localhost:53682/callback ska vara registrerad
  fu dest link <namn> <mapp>                 delningslänk (alla med länken kan se) till en mapp i Google Drive, Dropbox, Box eller OneDrive
  fu dest trust <namn> <SHA256:…>            lita på serverns värdnyckel
  fu dest remove <namn>
  fu send <jobbmapp> <mottagare> [urval som för export] [--profile <namn>] [--correct <text>] [--resend]
            förbered och skicka; väntar på nya försök i upp till två minuter
  fu queue <jobbmapp> [--run] [--retry]      kön och historiken; --run skickar det som är dags, --retry köar om fel
  fu live <jobbmapp> [--port <n>] [--user <namn>] [--stamp <fält>=<mall>]... [--forward <mottagare>
            [--min-rating <n>] [--all] [--no-caption] [--profile <namn>]] [--save]
            ta emot bilder från kameran med FTP tills Ctrl+C; lösenordet: fu live --password (läser stdin).
            Utan flaggor används jobbets sparade inställningar; --save sparar de angivna.
  fu video <jobbmapp> <filnamn> [--proxy]   klippets längd, kodek och upplösning; --proxy skapar uppspelningskopia";

fn video_cmd(job: &Path, args: &[String]) -> Result<ExitCode, String> {
    use urval_core::video;
    let c = db::open(job).map_err(|e| e.to_string())?;
    let name = args.get(2).ok_or(USAGE)?;
    let hash: String = c.query_row("SELECT COALESCE(hash, printf('q%d-%d-%d', id, size, mtime_ns)) FROM file WHERE dest_rel = ?1 AND state = 'committed'", [name], |r| r.get(0)).map_err(|_| format!("{name} finns inte bland importerade filer"))?;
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

fn flag(args: &[String], f: &str) -> bool {
    args.iter().any(|a| a == f)
}

fn value(args: &[String], f: &str) -> Option<String> {
    args.iter().position(|a| a == f).and_then(|i| args.get(i + 1)).cloned()
}

fn num(args: &[String], f: &str, d: i64) -> Result<i64, String> {
    value(args, f).map(|v| v.parse::<i64>().map_err(|_| format!("{f} måste vara ett tal"))).transpose().map(|v| v.unwrap_or(d))
}

/// Urval, format, profil och rättelse från flaggorna (gemensamt för export och send). `default_profile` används
/// om `--profile` saknas.
fn delivery_args(args: &[String], default_profile: &str) -> Result<(urval_core::export::Selection, urval_core::export::Mode, Option<urval_core::profile::Profile>, String), String> {
    use urval_core::export::{Mode, Selection};
    let name = value(args, "--profile").unwrap_or_else(|| default_profile.to_string());
    let profile = (!name.is_empty()).then(|| urval_core::profile::load(&name)).transpose()?;
    let mode = if flag(args, "--original") {
        Mode::Original
    } else if let (Some(p), false) = (&profile, flag(args, "--size") || flag(args, "--quality")) {
        p.mode()
    } else {
        Mode::Jpeg { max_edge: num(args, "--size", 0)?.max(0) as u32, quality: num(args, "--quality", 90)?.clamp(1, 100) as i32, watermark: args.iter().any(|a| a == "--watermark") }
    };
    let sel = Selection { ids: None, picks: flag(args, "--picks"), min_rating: num(args, "--min-rating", 0)?, not_rejected: flag(args, "--not-rejected"), color: value(args, "--color") };
    Ok((sel, mode, profile, value(args, "--correct").unwrap_or_default()))
}

fn print_issues(plan: &urval_core::export::Plan) -> usize {
    let errors = plan.issues.iter().filter(|i| i.error).count();
    plan.problems.iter().take(10).for_each(|p| println!("  PROBLEM: {p}"));
    for i in plan.issues.iter().take(20) {
        println!("  {} {}: {}", if i.error { "FEL" } else { "obs" }, i.file, i.message);
    }
    errors
}

fn send_cmd(job: &Path, args: &[String]) -> Result<ExitCode, String> {
    use urval_core::{dest, queue};
    let d = dest::load(args.get(2).filter(|a| !a.starts_with("--")).ok_or(USAGE)?)?;
    let (sel, mode, profile, correction) = delivery_args(args, &d.profile)?;
    let mut c = db::open(job).map_err(|e| e.to_string())?;
    let r = queue::Request { dest: &d, sel, mode, profile: profile.as_ref(), correction: &correction, resend: flag(args, "--resend") };
    let (plan, skipped) = queue::plan(&c, job, &r)?;
    println!("{} filer till {} ({}){}", plan.items.len(), d.name, d.address(), profile.as_ref().map(|p| format!(", profil {}", p.name)).unwrap_or_default());
    if !skipped.is_empty() {
        println!("hoppar över {} som redan är skickade eller köade dit (--resend skickar igen)", skipped.len());
    }
    if !plan.problems.is_empty() || print_issues(&plan) > 0 {
        return Ok(ExitCode::from(2));
    }
    let e = queue::enqueue(&mut c, job, &r, &|_, _| {})?;
    e.export.errors.iter().take(5).for_each(|x| println!("  FEL: {x}"));
    println!("köade {}", e.queued);
    let secrets = |d: &dest::Destination| dest::secret(&d.name);
    loop {
        let rep = queue::run(job, &secrets)?;
        println!("skickade {}, nya försök senare {}, misslyckade {}", rep.sent, rep.retrying, rep.failed);
        rep.errors.iter().take(5).for_each(|x| println!("  {x}"));
        match queue::next_due(&c).map_err(|e| e.to_string())? {
            Some(ms) if ms <= 120_000 => std::thread::sleep(std::time::Duration::from_millis(ms as u64 + 50)),
            Some(ms) => {
                println!("nästa försök om {} s; kör `fu queue {} --run` då", ms / 1000, job.display());
                break;
            }
            None => break,
        }
    }
    show_failed(&c)
}

fn show_failed(c: &urval_core::rusqlite::Connection) -> Result<ExitCode, String> {
    use urval_core::queue;
    let failed: Vec<_> = queue::entries(c).map_err(|e| e.to_string())?.into_iter().filter(|e| e.state == "failed").collect();
    for e in failed.iter().take(10) {
        println!("  FEL {} → {}: {}", e.name, e.dest, e.error.as_deref().unwrap_or(""));
        if let Some(k) = &e.host_key {
            println!("     lita på servern med: fu dest trust \"{}\" {k}", e.dest);
        }
    }
    Ok(if failed.is_empty() { ExitCode::SUCCESS } else { ExitCode::from(2) })
}

fn queue_cmd(job: &Path, args: &[String]) -> Result<ExitCode, String> {
    use urval_core::{dest, queue};
    let c = db::open(job).map_err(|e| e.to_string())?;
    if flag(args, "--retry") {
        println!("köade om {}", queue::retry(&c, None).map_err(|e| e.to_string())?);
    }
    if flag(args, "--run") {
        let rep = queue::run(job, &|d: &dest::Destination| dest::secret(&d.name))?;
        println!("skickade {}, nya försök senare {}, misslyckade {}", rep.sent, rep.retrying, rep.failed);
    }
    for e in queue::entries(&c).map_err(|e| e.to_string())?.iter().take(30) {
        let when = e.sent_at.map(|t| urval_core::meta::format_ns((t / 1000 + urval_core::video::local_offset_s()) * 1_000_000_000)).unwrap_or_default();
        println!("{:<8} {} → {}:{} {}{}", e.state, e.name, e.dest, e.remote, when, e.error.as_ref().map(|x| format!("  ({x})")).unwrap_or_default());
    }
    let (q, f, s) = queue::counts(&c).map_err(|e| e.to_string())?;
    println!("{q} i kö, {f} misslyckade, {s} skickade");
    show_failed(&c)
}

fn dest_cmd(args: &[String]) -> Result<ExitCode, String> {
    use urval_core::dest::{self, Destination};
    let name = || args.get(2).cloned().ok_or(USAGE.to_string());
    match args.get(1).map(String::as_str) {
        None => {
            for d in dest::list()? {
                let pw = if dest::secret(&d.name)?.is_some() { "lösenord sparat" } else { "inget lösenord" };
                println!("{}  {}{}  {}{}", d.name, d.address(), if d.remote_dir.is_empty() { String::new() } else { format!(" {}", d.remote_dir) }, pw, if d.profile.is_empty() { String::new() } else { format!(", profil {}", d.profile) });
            }
            println!("mapp: {}", dest::dir().display());
        }
        Some("add") => {
            let d = Destination {
                name: name()?,
                protocol: args.get(3).cloned().ok_or(USAGE)?,
                host: args.get(4).cloned().ok_or(USAGE)?,
                bucket: value(args, "--bucket").unwrap_or_default(),
                region: value(args, "--region").unwrap_or_default(),
                port: num(args, "--port", 0)? as u16,
                user: value(args, "--user").unwrap_or_default(),
                remote_dir: value(args, "--dir").unwrap_or_default(),
                temp_upload: !flag(args, "--direct"),
                active_mode: flag(args, "--active"),
                key_file: value(args, "--key").unwrap_or_default(),
                ca_cert: value(args, "--ca").unwrap_or_default(),
                profile: value(args, "--profile").unwrap_or_default(),
                parallel: num(args, "--parallel", 2)?.clamp(1, 8) as usize,
            };
            if !d.profile.is_empty() {
                urval_core::profile::load(&d.profile)?;
            }
            dest::save(&d)?;
            println!("sparade {}; sätt lösenordet med `fu dest password \"{}\"`", d.name, d.name);
        }
        Some("password") => {
            let d = dest::load(&name()?)?;
            let mut line = String::new();
            std::io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
            // PowerShell sätter ett BOM först när text skickas via röret; det får inte bli en del av lösenordet.
            let pw = line.trim_start_matches('\u{feff}').trim_end_matches(['\r', '\n']);
            dest::set_secret(&d.name, (!pw.is_empty()).then_some(pw))?;
            println!("{}", if pw.is_empty() { "lösenordet borttaget" } else { "lösenordet sparat i nyckelringen" });
        }
        Some(svc @ ("google" | "dropbox" | "box" | "onedrive")) => {
            use urval_core::{boxcom, dropbox, gdrive, oauth, onedrive};
            let n = name()?;
            let key = args.get(3).ok_or(USAGE)?;
            let protocol = if svc == "google" { "gdrive" } else { svc };
            let mut d = dest::load(&n).unwrap_or(Destination { name: n.clone(), protocol: protocol.into(), ..Default::default() });
            d.protocol = protocol.into();
            if let Some(v) = value(args, "--dir") {
                d.remote_dir = v;
            }
            if let Some(v) = value(args, "--profile") {
                urval_core::profile::load(&v)?;
                d.profile = v;
            }
            // Box klienthemlighet läses från stdin, så att den inte hamnar i skalets historik.
            let box_secret = if svc == "box" {
                println!("klienthemligheten (Client secret) från Box:");
                let mut line = String::new();
                std::io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
                line.trim_start_matches('\u{feff}').trim().to_string()
            } else {
                String::new()
            };
            println!("webbläsaren öppnas för inloggning (väntar i fem minuter)…");
            let open = |u: &str| {
                println!("om inget öppnas, gå till:\n{u}");
                oauth::open_browser(u);
            };
            let secret = match svc {
                "google" => gdrive::login(&gdrive::read_client_file(Path::new(key))?, &open)?,
                "dropbox" => dropbox::login(key, &open)?,
                "onedrive" => onedrive::login(key, &open)?,
                _ => boxcom::login(key, &box_secret, &open)?,
            };
            dest::save(&d)?;
            dest::set_secret(&d.name, Some(&secret))?;
            println!("inloggad; {} sparad, inloggningen ligger i nyckelringen", d.name);
        }
        Some("link") => {
            let d = dest::load(&name()?)?;
            println!("{}", urval_core::transfer::share_link(&d, dest::secret(&d.name)?.as_deref(), args.get(3).ok_or(USAGE)?)?);
        }
        Some("trust") => {
            let d = dest::load(&name()?)?;
            dest::trust_host(&d.host, d.port(), args.get(3).ok_or(USAGE)?)?;
            println!("litar på {}:{}", d.host, d.port());
        }
        Some("remove") => {
            dest::remove(&name()?)?;
            println!("borttagen");
        }
        _ => return Err(USAGE.into()),
    }
    Ok(ExitCode::SUCCESS)
}

fn live_cmd(job: &Path, args: &[String]) -> Result<ExitCode, String> {
    use urval_core::{dest, live, queue};
    let mut cfg = live::load_config(job);
    if let Some(p) = value(args, "--port") {
        cfg.port = p.parse().map_err(|_| "--port måste vara ett tal")?;
    }
    if let Some(u) = value(args, "--user") {
        cfg.user = u;
    }
    for (i, a) in args.iter().enumerate() {
        if a == "--stamp" {
            let (k, v) = args.get(i + 1).and_then(|s| s.split_once('=')).ok_or("--stamp <fält>=<mall>")?;
            cfg.stamp.insert(k.to_string(), v.to_string());
        }
    }
    if let Some(d) = value(args, "--forward") {
        cfg.forward = live::Forward { enabled: true, dest: d, picks: !flag(args, "--all"), require_caption: !flag(args, "--no-caption"), min_rating: num(args, "--min-rating", 0)?, profile: value(args, "--profile").unwrap_or_default(), ..cfg.forward };
    }
    if flag(args, "--save") {
        live::save_config(job, &cfg)?;
    }
    let pw = live::password()?.ok_or("inget lösenord för kameran; sätt det med: fu live <jobbmapp> --password (läser från stdin)")?;
    let l = live::start(job, &cfg, &pw, std::sync::Arc::new(|e| match e {
        live::Event::Received { name, bytes } => println!("tog emot {name} ({:.1} MB)", bytes as f64 / 1e6),
        live::Event::Incomplete { name } => println!("ofullständig: {name} (väntar på att kameran skickar om den)"),
        live::Event::Imported { names, .. } => println!("i jobbet: {}", names.join(", ")),
        live::Event::Forwarded { queued, waiting } => println!("vidaresänd: {queued} köade{}", if waiting > 0 { format!(", {waiting} väntar på uppgifter som profilen kräver") } else { String::new() }),
        live::Event::Error { message } => println!("FEL: {message}"),
    }))?;
    println!("Tar emot på port {} som användare \"{}\". Ange i kameran en av: {}", l.port, cfg.user, live::local_ips().join(", "));
    println!("Passiva portar {}–{}. Windows kan fråga om brandväggen första gången. Ctrl+C avslutar.", live::PASSIVE_PORTS.start(), live::PASSIVE_PORTS.end());
    if cfg.forward.enabled {
        println!("Vidaresänder till {} ({}{}{})", cfg.forward.dest, if cfg.forward.picks { "valda" } else { "alla" }, if cfg.forward.min_rating > 0 { format!(", minst {} stjärnor", cfg.forward.min_rating) } else { String::new() }, if cfg.forward.require_caption { ", med bildtext" } else { "" });
    }
    loop {
        // Kön skickas här, eftersom fu live körs utan appen.
        let rep = queue::run(job, &|d: &dest::Destination| dest::secret(&d.name))?;
        if rep.sent > 0 || !rep.errors.is_empty() {
            println!("skickade {}{}", rep.sent, rep.errors.first().map(|e| format!(", fel: {e}")).unwrap_or_default());
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
}

fn export_cmd(job: &Path, args: &[String]) -> Result<ExitCode, String> {
    use urval_core::export;
    let c = db::open(job).map_err(|e| e.to_string())?;
    let dest = PathBuf::from(args.get(2).filter(|a| !a.starts_with("--")).ok_or(USAGE)?);
    let flag = |f: &str| flag(args, f);
    let (sel, mode, profile, correction) = delivery_args(args, "")?;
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
    print_issues(&plan);
    if !plan.problems.is_empty() || errors > 0 {
        return Ok(ExitCode::from(2));
    }
    if flag("--run") {
        let t0 = std::time::Instant::now();
        let threads = urval_core::sched::Scheduler::default_threads();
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
    use urval_core::rename;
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

fn file_id(c: &urval_core::rusqlite::Connection, name: &str) -> Result<i64, String> {
    c.query_row("SELECT id FROM file WHERE dest_rel = ?1 AND state = 'committed'", [name], |r| r.get(0)).map_err(|_| format!("{name} finns inte bland importerade filer"))
}

fn metadata_cmd(cmd: &str, job: &Path, args: &[String]) -> Result<ExitCode, String> {
    use urval_core::{exiftool::ExifTool, xmp};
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
    use urval_core::{cache, preview, sched};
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
    use urval_core::{cache, preview, sched};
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
    if cmd == "dest" {
        return dest_cmd(args);
    }
    if cmd == "profiles" {
        use urval_core::profile;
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
            if let Some(from) = value(&args, "--from") {
                use urval_core::{dest, fetch};
                // Mottagarens namn får innehålla kolon, så mappen delas av vid sista ":/".
                let (name, dir) = from.rsplit_once(":/").unwrap_or((from.as_str(), ""));
                let d = dest::load(name)?;
                let f = fetch::run(&job, &d, dest::secret(&d.name)?.as_deref(), dir, &|i, n| if n > 0 { eprint!("\rhämtar {i}/{n}") })?;
                eprintln!();
                println!("{} filer i molnet, {} hämtade ({:.1} MB)", f.found, f.downloaded, f.bytes as f64 / 1e6);
                for e in &f.errors {
                    println!("  fel: {e}");
                }
                return Ok(if print_report(&f.reports) && f.errors.is_empty() { ExitCode::SUCCESS } else { ExitCode::from(2) });
            }
            let backup = value(&args, "--backup").map(PathBuf::from);
            let sources: Vec<PathBuf> = args[2..].iter().filter(|a| !a.starts_with("--") && Some(PathBuf::from(a)) != backup).map(PathBuf::from).collect();
            if sources.is_empty() {
                return Err(USAGE.into());
            }
            let r = import::run(&job, &sources, args.iter().any(|a| a == "--force"), &import::Faults::from_env())?;
            let mut ok = print_report(&r);
            if let Some(b) = backup {
                let m = import::mirror(&job, &b)?;
                println!("säkerhetskopia i {}: {} kopierade, {} fanns redan", b.display(), m.copied, m.present);
                for e in &m.errors {
                    println!("  fel: {e}");
                }
                ok &= m.errors.is_empty();
            }
            Ok(if ok { ExitCode::SUCCESS } else { ExitCode::from(2) })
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
        "dng" => {
            let c = open(&job)?;
            let names: Vec<&String> = args[2..].iter().filter(|a| !a.starts_with("--")).collect();
            let ids: Vec<i64> = if names.is_empty() {
                c.prepare("SELECT id FROM file WHERE state = 'committed'").and_then(|mut s| s.query_map([], |r| r.get(0))?.collect()).map_err(|e| e.to_string())?
            } else {
                names.iter().map(|n| c.query_row("SELECT id FROM file WHERE dest_rel = ?1", [n.as_str()], |r| r.get(0)).map_err(|_| format!("{n} finns inte i jobbet"))).collect::<Result<_, _>>()?
            };
            drop(c);
            let r = urval_core::dng::convert(&job, &ids, Default::default(), &std::sync::atomic::AtomicBool::new(false), &|p| if p.total > 0 { eprint!("\rkonverterar {}/{}", p.done, p.total) })?;
            eprintln!();
            println!("konverterade {}, {:.1} MB → {:.1} MB, hoppade över {}, fel {}", r.converted, r.bytes_before as f64 / 1e6, r.bytes_after as f64 / 1e6, r.skipped.len(), r.errors.len());
            for m in r.skipped.iter().chain(&r.errors) {
                println!("  {m}");
            }
            Ok(if r.errors.is_empty() { ExitCode::SUCCESS } else { ExitCode::from(2) })
        }
        "sharpness" => {
            use urval_core::sharp;
            let c = open(&job)?;
            if flag(&args, "--on") || flag(&args, "--off") {
                sharp::set_enabled(&c, flag(&args, "--on")).map_err(|e| e.to_string())?;
            }
            println!("skärpebedömning: {}", if sharp::enabled(&c) { "på" } else { "av" });
            if flag(&args, "--run") {
                let n = sharp::run(&job, &|i, n| if n > 0 { eprint!("\rbedömer {i}/{n}") })?;
                eprintln!();
                println!("bedömde {n} bilder");
            }
            for p in query::photos(&c).map_err(|e| e.to_string())? {
                if let Some(s) = p.sharp.filter(|s| s.flagged || flag(&args, "--all")) {
                    let r = s.region;
                    println!("{}{}  {}  {}  region {:.0}%,{:.0}% {:.0}×{:.0}%", if s.flagged { "FLAGGA " } else { "       " }, p.name, s.confidence, s.note, r[0] * 100.0, r[1] * 100.0, r[2] * 100.0, r[3] * 100.0);
                }
            }
            let e = sharp::evaluate(&c).map_err(|e| e.to_string())?;
            let pct = |a: usize, b: usize| if b == 0 { "–".to_string() } else { format!("{:.0} %", a as f64 * 100.0 / b as f64) };
            println!("flaggade bland valda och ≥3 stjärnor: {} av {} ({}; målet är högst 5 %)", e.kept_flagged, e.kept, pct(e.kept_flagged, e.kept));
            println!("flaggade bland avvisade: {} av {} ({})", e.rejected_flagged, e.rejected, pct(e.rejected_flagged, e.rejected));
            if e.unknown > 0 {
                println!("kunde inte bedömas: {}", e.unknown);
            }
            Ok(ExitCode::SUCCESS)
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
        "send" => send_cmd(&job, args),
        "queue" => queue_cmd(&job, args),
        "live" if flag(args, "--password") => {
            let mut line = String::new();
            std::io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
            let pw = line.trim_start_matches('\u{feff}').trim_end_matches(['\r', '\n']);
            if pw.is_empty() {
                return Err("tomt lösenord".into());
            }
            urval_core::live::set_password(pw)?;
            println!("kamerans lösenord sparat i nyckelringen");
            Ok(ExitCode::SUCCESS)
        }
        "live" => live_cmd(&job, args),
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
