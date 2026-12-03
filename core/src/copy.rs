//! Verifierad kopiering av en fil, som mättes i spiken (R4):
//! läs + skriv till `.urval-part` (create_new) + xxh3-128 i samma pass → fsync →
//! läs tillbaka förbi OS-cachen och jämför → hårdlänk till slutnamnet (skriver aldrig över) → ta bort `.part`.
use std::alloc::{alloc, dealloc, Layout};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use xxhash_rust::xxh3::Xxh3;

pub const PART_SUFFIX: &str = ".urval-part";

/// Lämnar filerna till operativsystemets papperskorg.
#[cfg(windows)]
pub fn recycle_files(paths: &[PathBuf]) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    extern "C" {
        fn fu_recycle(paths: *const *const u16, count: usize) -> i32;
    }

    let wide: Vec<Vec<u16>> = paths.iter().map(|path| {
        path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
    }).collect();
    let pointers: Vec<_> = wide.iter().map(|path| path.as_ptr()).collect();
    // The UTF-16 strings and pointer array remain live until the synchronous shell operation returns.
    let result = unsafe { fu_recycle(pointers.as_ptr(), pointers.len()) };
    if result >= 0 {
        Ok(())
    } else {
        Err(format!("Windows kunde inte flytta filerna till Papperskorgen (0x{:08X})", result as u32))
    }
}

#[cfg(not(windows))]
pub fn recycle_files(_paths: &[PathBuf]) -> Result<(), String> {
    Err("Papperskorgen i Windows är inte tillgänglig".into())
}

const CHUNK: usize = 8 << 20;
const ALIGN: usize = 4096;

/// Punkter i flödet där felinjektionen kan döda processen (för krasch-testerna).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    Copied,
    Synced,
    Verified,
    Linked,
}

/// Sektorjusterad buffert; krävs för läsning förbi cachen på Windows.
pub struct Buf(*mut u8);
// Säkert: bufferten ägs av en tråd i taget.
unsafe impl Send for Buf {}
impl Buf {
    pub fn new() -> Self {
        Buf(unsafe { alloc(Layout::from_size_align(CHUNK, ALIGN).unwrap()) })
    }
    fn get(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.0, CHUNK) }
    }
}
impl Default for Buf {
    fn default() -> Self {
        Self::new()
    }
}
impl Drop for Buf {
    fn drop(&mut self) {
        unsafe { dealloc(self.0, Layout::from_size_align(CHUNK, ALIGN).unwrap()) }
    }
}

pub fn part_path(fin: &Path) -> PathBuf {
    let mut s = fin.as_os_str().to_owned();
    s.push(PART_SUFFIX);
    PathBuf::from(s)
}

fn open_uncached(p: &Path) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.custom_flags(0x2000_0000); // FILE_FLAG_NO_BUFFERING
    }
    // shortcut: på macOS/Linux behövs F_NOCACHE resp. posix_fadvise(DONTNEED) för att gå förbi cachen.
    o.open(p)
}

/// xxh3-128 av en hel fil, som hex.
pub fn hash_file(p: &Path, buf: &mut Buf, uncached: bool) -> io::Result<(String, u64)> {
    let mut f = if uncached { open_uncached(p)? } else { File::open(p)? };
    let (mut h, mut n) = (Xxh3::new(), 0u64);
    loop {
        let k = f.read(buf.get())?;
        if k == 0 {
            return Ok((format!("{:032x}", h.digest128()), n));
        }
        h.update(&buf.get()[..k]);
        n += k as u64;
    }
}

/// Kopierar `src` till `fin` med full verifiering. `hook` anropas efter varje steg och kan returnera
/// ett fel (injicerad full disk) eller avsluta processen (injicerad krasch).
/// Vid varje fel tas `.part` bort; `fin` skapas bara om allt stämmer och skrivs aldrig över.
pub fn copy_verified(src: &Path, fin: &Path, buf: &mut Buf, hook: &mut dyn FnMut(Step) -> io::Result<()>) -> io::Result<(String, u64)> {
    copy_verified_inner(src, fin, buf, None, hook)
}

/// Kontrollerar även katalogens hash innan kopian får sitt slutnamn.
pub(crate) fn copy_backup(src: &Path, fin: &Path, buf: &mut Buf, expected_hash: Option<&str>) -> io::Result<()> {
    copy_verified_inner(src, fin, buf, expected_hash, &mut |_| Ok(())).map(|_| ())
}

fn copy_verified_inner(src: &Path, fin: &Path, buf: &mut Buf, expected_hash: Option<&str>, hook: &mut dyn FnMut(Step) -> io::Result<()>) -> io::Result<(String, u64)> {
    let part = part_path(fin);
    let mut out = OpenOptions::new().write(true).create_new(true).open(&part)?;
    let res = (|| {
        let mut inp = File::open(src)?;
        let (mut h, mut n) = (Xxh3::new(), 0u64);
        loop {
            let k = inp.read(buf.get())?;
            if k == 0 {
                break;
            }
            h.update(&buf.get()[..k]);
            out.write_all(&buf.get()[..k])?;
            n += k as u64;
        }
        let want = format!("{:032x}", h.digest128());
        if expected_hash.is_some_and(|expected| expected != want) {
            return Err(io::Error::other("kopian stämmer inte med kontrollsumman från importen"));
        }
        hook(Step::Copied)?;
        out.sync_all()?;
        hook(Step::Synced)?;
        let (got, m) = hash_file(&part, buf, true)?;
        if got != want || m != n {
            return Err(io::Error::other(format!("kontrollsumman stämmer inte för {}", fin.display())));
        }
        hook(Step::Verified)?;
        Ok((want, n))
    })();
    drop(out);
    let (hash, n) = match res {
        Ok(r) => r,
        Err(e) => {
            fs::remove_file(&part).ok();
            return Err(e);
        }
    };
    if let Err(e) = move_no_replace(&part, fin) {
        fs::remove_file(&part).ok();
        return Err(e);
    }
    hook(Step::Linked).map(|_| (hash, n))
}

/// Flyttar/byter namn men skriver aldrig över: misslyckas om `to` redan finns.
/// `fs::rename` skriver över på Windows (MOVEFILE_REPLACE_EXISTING), och hårdlänkar saknas på FAT32/exFAT
/// (vanligt på kort och USB-minnen), så på Windows används MoveFileExW utan ersättningsflagga.
#[cfg(windows)]
pub fn move_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    let w = |p: &Path| p.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    if unsafe { MoveFileExW(w(from).as_ptr(), w(to).as_ptr(), 0x8 /* MOVEFILE_WRITE_THROUGH */) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn move_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    // shortcut: renameat2(RENAME_NOREPLACE) på Linux och renamex_np(RENAME_EXCL) på macOS är atomärare och klarar FAT.
    fs::hard_link(from, to)?;
    fs::remove_file(from)
}
