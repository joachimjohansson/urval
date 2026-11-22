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
  fu verify <jobbmapp>                       läs om alla importerade filer och jämför kontrollsummor";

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
