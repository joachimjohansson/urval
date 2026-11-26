//! Diskcache för förhandsvisningar, utanför jobbet och aldrig i en molnsynkad mapp (SPEC 4.5).
//! Nyckeln bygger på filens innehåll (kontrollsumman), så samma bild delar cache mellan jobb.
//! Rensning: äldst använda först (mtime uppdateras vid varje träff) tills cachen är under taket.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;
use xxhash_rust::xxh3::xxh3_128;

pub struct Cache {
    dir: PathBuf,
    cap: u64,
    writes: AtomicU64,
}

/// Standardplats: `%LOCALAPPDATA%\se.urval.app\cache`, eller `FU_CACHE_DIR` (för tester).
pub fn default_dir() -> PathBuf {
    if let Ok(d) = std::env::var("FU_CACHE_DIR") {
        return PathBuf::from(d);
    }
    let base = std::env::var("LOCALAPPDATA").or_else(|_| std::env::var("XDG_CACHE_HOME")).unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
    Path::new(&base).join(crate::legacy::APP_DIR).join("cache")
}

impl Cache {
    pub fn new(dir: PathBuf, cap: u64) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        Ok(Cache { dir, cap, writes: AtomicU64::new(0) })
    }

    pub fn path(&self, key: &str) -> PathBuf {
        let h = format!("{:032x}", xxh3_128(key.as_bytes()));
        self.dir.join(&h[..2]).join(format!("{h}.jpg"))
    }

    /// Sökväg vid träff. Uppdaterar mtime så att rensningen ser att filen används.
    pub fn get(&self, key: &str) -> Option<PathBuf> {
        let p = self.path(key);
        let f = fs::File::options().write(true).open(&p).ok()?;
        f.set_modified(SystemTime::now()).ok();
        Some(p)
    }

    /// Skriver via en temporär fil och byter namn. Att skriva över är ofarligt här: samma nyckel ger samma innehåll.
    pub fn put(&self, key: &str, bytes: &[u8]) -> io::Result<PathBuf> {
        let p = self.path(key);
        fs::create_dir_all(p.parent().unwrap())?;
        let n = self.writes.fetch_add(1, Ordering::Relaxed);
        let tmp = p.with_extension(format!("tmp{}-{n}", std::process::id()));
        fs::write(&tmp, bytes)?;
        fs::rename(&tmp, &p).inspect_err(|_| {
            fs::remove_file(&tmp).ok();
        })?;
        if n % 256 == 255 {
            self.prune().ok();
        }
        Ok(p)
    }

    /// Tar bort de äldst använda filerna tills cachen ryms inom 90 % av taket. Returnerar (kvar, borttaget) i byte.
    pub fn prune(&self) -> io::Result<(u64, u64)> {
        let mut files = vec![];
        for sub in fs::read_dir(&self.dir)?.flatten() {
            if sub.file_type()?.is_dir() {
                for f in fs::read_dir(sub.path())?.flatten() {
                    let m = f.metadata()?;
                    files.push((m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len(), f.path()));
                }
            }
        }
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        if total <= self.cap {
            return Ok((total, 0));
        }
        files.sort_by_key(|f| f.0);
        let (target, mut removed) = (self.cap / 10 * 9, 0);
        for (_, len, p) in files {
            if total <= target {
                break;
            }
            if fs::remove_file(&p).is_ok() {
                total -= len;
                removed += len;
            }
        }
        Ok((total, removed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn put_get_and_prune_oldest_first() {
        let dir = std::env::temp_dir().join(format!("fu-cache-test-{}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
        let c = Cache::new(dir.clone(), 2500).unwrap();
        assert!(c.get("a").is_none());
        for k in ["a", "b", "c"] {
            c.put(k, &[0u8; 1000]).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        c.get("a").unwrap(); // a används igen och ska därför överleva
        let (left, removed) = c.prune().unwrap();
        assert_eq!((left, removed), (2000, 1000));
        assert!(c.get("a").is_some() && c.get("b").is_none() && c.get("c").is_some());
        fs::remove_dir_all(&dir).ok();
    }
}
