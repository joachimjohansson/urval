//! Identitet för en källa som överlever ny enhetsbokstav, och ledigt utrymme.
use std::path::Path;

/// (volym-id, sökväg inom volymen). På Windows är volym-id volymens serienummer.
pub fn identity(path: &Path) -> (String, String) {
    let full = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = full.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s).to_string();
    #[cfg(windows)]
    {
        if let Some(rest) = s.strip_prefix(r"UNC\") {
            let mut parts = rest.splitn(3, '\\');
            let (server, share) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            return (format!("unc:{server}\\{share}").to_lowercase(), parts.next().unwrap_or("").to_string());
        }
        if s.len() >= 2 && s.as_bytes()[1] == b':' {
            let root = format!("{}\\", &s[..2]);
            if let Some(serial) = win::volume_serial(&root) {
                return (format!("{serial:08X}"), s[2..].to_string());
            }
        }
    }
    ("local".into(), s)
}

/// Lediga byte för den aktuella användaren på volymen där `path` ligger.
pub fn free_bytes(path: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        win::free_bytes(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None // shortcut: statvfs på macOS/Linux när kärnan byggs där
    }
}

#[cfg(windows)]
mod win {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetVolumeInformationW(root: *const u16, name: *mut u16, name_len: u32, serial: *mut u32, max_comp: *mut u32, flags: *mut u32, fs: *mut u16, fs_len: u32) -> i32;
        fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    }

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    pub fn volume_serial(root: &str) -> Option<u32> {
        let mut serial = 0u32;
        let ok = unsafe {
            GetVolumeInformationW(wide(root.as_ref()).as_ptr(), std::ptr::null_mut(), 0, &mut serial, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), 0)
        };
        (ok != 0).then_some(serial)
    }

    pub fn free_bytes(path: &Path) -> Option<u64> {
        let mut avail = 0u64;
        let ok = unsafe { GetDiskFreeSpaceExW(wide(path.as_os_str()).as_ptr(), &mut avail, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(avail)
    }
}

/// Filen finns bara i molnet (OneDrive/iCloud "endast online"): att läsa den laddar ner den. Attributen läses ur
/// katalogposten, så själva kontrollen laddar inte ner något.
#[cfg(windows)]
pub fn cloud_only(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // FILE_ATTRIBUTE_OFFLINE, RECALL_ON_OPEN, RECALL_ON_DATA_ACCESS
    m.file_attributes() & (0x1000 | 0x40000 | 0x400000) != 0
}

#[cfg(not(windows))]
pub fn cloud_only(_: &std::fs::Metadata) -> bool {
    false // shortcut: iCloud/OneDrive-platshållare på macOS och Linux känns inte igen än
}
