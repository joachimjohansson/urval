//! R4: parallell importkopiering med verifiering, jämförs mot robocopy på samma filer.
//! `import_bench <källmapp> <destination> <none|cached|unbuffered> [kort=2]`
//! Varje "kort" är en tråd med var sin del av källmappen. Per fil:
//! läs + skriv till `.fotourval-part` (create_new) + kontrollsumma i samma pass → fsync →
//! verifiera (läs tillbaka, via OS-cachen eller förbi den) → hårdlänk till slutnamnet (skriver aldrig över) → ta bort .part.
use std::alloc::{alloc, dealloc, Layout};
use std::fs::{self, File, OpenOptions};
use std::hash::{DefaultHasher, Hasher};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

const CHUNK: usize = 8 << 20;
const ALIGN: usize = 4096;
#[cfg(windows)]
const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;

#[derive(Clone, Copy, PartialEq)]
enum Verify {
    None,
    Cached,
    Unbuffered,
}

/// Sektorjusterad buffert; krävs av FILE_FLAG_NO_BUFFERING.
struct Aligned(*mut u8);
impl Aligned {
    fn new() -> Self {
        Aligned(unsafe { alloc(Layout::from_size_align(CHUNK, ALIGN).unwrap()) })
    }
    fn buf(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.0, CHUNK) }
    }
}
impl Drop for Aligned {
    fn drop(&mut self) {
        unsafe { dealloc(self.0, Layout::from_size_align(CHUNK, ALIGN).unwrap()) }
    }
}

fn hash_file(f: &mut File, buf: &mut [u8]) -> io::Result<(u64, u64)> {
    let (mut h, mut n) = (DefaultHasher::new(), 0u64);
    loop {
        let k = f.read(buf)?;
        if k == 0 {
            return Ok((h.finish(), n));
        }
        h.write(&buf[..k]);
        n += k as u64;
    }
}

#[derive(Default)]
struct Times {
    copy: f64,
    sync: f64,
    verify: f64,
    commit: f64,
}

fn import_one(src: &Path, dst: &Path, verify: Verify, buf: &mut Aligned, t: &mut Times) -> io::Result<u64> {
    let name = src.file_name().unwrap().to_string_lossy();
    let fin = dst.join(&*name);
    let part = dst.join(format!("{name}.fotourval-part"));
    let t0 = Instant::now();
    let mut inp = File::open(src)?;
    let mut out = OpenOptions::new().write(true).create_new(true).open(&part)?;
    let (mut h, mut n) = (DefaultHasher::new(), 0u64);
    loop {
        let k = inp.read(buf.buf())?;
        if k == 0 {
            break;
        }
        h.write(&buf.buf()[..k]);
        out.write_all(&buf.buf()[..k])?;
        n += k as u64;
    }
    let want = h.finish();
    let t1 = Instant::now();
    out.sync_all()?;
    drop(out);
    let t2 = Instant::now();
    if verify != Verify::None {
        let mut o = OpenOptions::new();
        o.read(true);
        #[cfg(windows)]
        if verify == Verify::Unbuffered {
            use std::os::windows::fs::OpenOptionsExt;
            o.custom_flags(FILE_FLAG_NO_BUFFERING);
        }
        let (got, m) = hash_file(&mut o.open(&part)?, buf.buf())?;
        if got != want || m != n {
            fs::remove_file(&part).ok();
            return Err(io::Error::other(format!("{name}: kontrollsumman stämmer inte")));
        }
    }
    let t3 = Instant::now();
    // fs::rename skriver över på Windows (MOVEFILE_REPLACE_EXISTING); hårdlänk misslyckas om namnet redan finns.
    if let Err(e) = fs::hard_link(&part, &fin) {
        fs::remove_file(&part).ok();
        return Err(e);
    }
    fs::remove_file(&part)?;
    let t4 = Instant::now();
    let s = |a: Instant, b: Instant| (b - a).as_secs_f64();
    t.copy += s(t0, t1);
    t.sync += s(t1, t2);
    t.verify += s(t2, t3);
    t.commit += s(t3, t4);
    Ok(n)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (src, dst) = (PathBuf::from(&a[1]), PathBuf::from(&a[2]));
    let verify = match a[3].as_str() {
        "none" => Verify::None,
        "cached" => Verify::Cached,
        "unbuffered" => Verify::Unbuffered,
        m => panic!("okänt läge {m}"),
    };
    let cards: usize = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(2);
    let mut files: Vec<PathBuf> = fs::read_dir(&src).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_file()).collect();
    files.sort();
    fs::create_dir_all(&dst).unwrap();

    let total = Mutex::new((0u64, 0usize, Vec::<String>::new(), Times::default()));
    let t0 = Instant::now();
    std::thread::scope(|s| {
        for k in 0..cards {
            let (files, dst, total) = (&files, &dst, &total);
            s.spawn(move || {
                let mut buf = Aligned::new();
                let mut t = Times::default();
                let (mut bytes, mut ok, mut errs) = (0u64, 0usize, vec![]);
                for f in files.iter().skip(k).step_by(cards) {
                    match import_one(f, dst, verify, &mut buf, &mut t) {
                        Ok(n) => {
                            bytes += n;
                            ok += 1;
                        }
                        Err(e) => errs.push(format!("{}: {e}", f.display())),
                    }
                }
                let mut g = total.lock().unwrap();
                g.0 += bytes;
                g.1 += ok;
                g.2.extend(errs);
                g.3.copy += t.copy;
                g.3.sync += t.sync;
                g.3.verify += t.verify;
                g.3.commit += t.commit;
            });
        }
    });
    let secs = t0.elapsed().as_secs_f64();
    let (bytes, ok, errs, t) = total.into_inner().unwrap();
    let sum = t.copy + t.sync + t.verify + t.commit;
    println!(
        "{:<10} kort={cards} filer={ok}/{} {:.2} GB {:.1} s {:.0} MB/s | trådtid: kopiera {:.0} %, fsync {:.0} %, verifiera {:.0} %, slutnamn {:.0} % | fel={}",
        a[3], files.len(), bytes as f64 / 1e9, secs, bytes as f64 / 1e6 / secs,
        100.0 * t.copy / sum, 100.0 * t.sync / sum, 100.0 * t.verify / sum, 100.0 * t.commit / sum, errs.len()
    );
    for e in errs.iter().take(5) {
        println!("  {e}");
    }
}
