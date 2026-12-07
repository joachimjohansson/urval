use std::time::Instant;
use urval_core::{db, import, query};
fn main() {
    let root = std::path::PathBuf::from(std::env::args().nth(1).unwrap());
    let t = Instant::now();
    let dirs = import::media_folders(&root).unwrap();
    eprintln!("media_folders {} mappar: {:?}", dirs.len(), t.elapsed());
    let t = Instant::now();
    let mut added = 0;
    for d in &dirs { added += import::adopt_local(d).unwrap().unwrap_or(0); }
    eprintln!("adopt_local: {:?} (nya {added})", t.elapsed());
    let t = Instant::now();
    let mut n = 0;
    for d in &dirs { let c = db::open(d).unwrap(); n += query::photos(&c).unwrap().len(); }
    eprintln!("photos: {:?} ({n})", t.elapsed());
    let t = Instant::now();
    for d in &dirs { let c = db::open(d).unwrap(); query::items(&c, d).unwrap(); }
    eprintln!("items: {:?}", t.elapsed());
}
