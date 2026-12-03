//! Windows discovery for mounted camera cards.
//!
//! Only mounted drive letters are considered. Removable volumes need a root-level
//! `DCIM` directory; fixed volumes (some built-in SD readers) additionally need
//! the usual numbered camera folder and at least one recognizable media file.

use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct Card {
    pub path: String,
    pub label: String,
}

/// Return mounted camera cards. On non-Windows platforms there is no local card
/// discovery yet, so this returns an empty list.
pub fn list() -> Vec<Card> {
    #[cfg(windows)]
    {
        return windows::list();
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
mod windows {
    use super::Card;
    use std::{ffi::OsStr, os::windows::{ffi::OsStrExt, fs::MetadataExt}, path::Path};

    const DRIVE_FIXED: u32 = 3;
    const DRIVE_REMOVABLE: u32 = 2;
    const MAX_FIXED_CAMERA_FOLDERS: usize = 64;
    const MAX_FILES_PER_FOLDER: usize = 256;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLogicalDrives() -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn GetVolumeInformationW(
            root: *const u16,
            name: *mut u16,
            name_len: u32,
            serial: *mut u32,
            max_component_len: *mut u32,
            flags: *mut u32,
            fs_name: *mut u16,
            fs_name_len: u32,
        ) -> i32;
    }

    pub fn list() -> Vec<Card> {
        let mask = unsafe { GetLogicalDrives() };
        let mut cards = Vec::new();
        for index in 0..26 {
            if mask & (1 << index) == 0 { continue; }
            let letter = (b'A' + index as u8) as char;
            let root = format!("{letter}:\\");
            let wide_root = wide(OsStr::new(&root));
            let kind = unsafe { GetDriveTypeW(wide_root.as_ptr()) };
            if kind != DRIVE_REMOVABLE && kind != DRIVE_FIXED { continue; }

            let dcim = Path::new(&root).join("DCIM");
            if !is_real_dir(&dcim) { continue; }
            if kind == DRIVE_FIXED && !looks_like_camera_card(&dcim) { continue; }

            cards.push(Card { path: root.clone(), label: volume_label(&wide_root).unwrap_or_else(|| format!("Minneskort ({letter}:)")) });
        }
        cards
    }

    fn wide(s: &OsStr) -> Vec<u16> { s.encode_wide().chain(Some(0)).collect() }

    fn is_real_dir(path: &Path) -> bool {
        std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
    }

    // Fixed disks are never searched recursively. A card reader shown as fixed
    // must have DCIM/100... (or another numbered camera folder) with media files.
    fn looks_like_camera_card(dcim: &Path) -> bool {
        let Ok(entries) = std::fs::read_dir(dcim) else { return false; };
        for entry in entries.flatten().take(MAX_FIXED_CAMERA_FOLDERS) {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let numbered = name.len() >= 3 && name.as_bytes()[..3].iter().all(u8::is_ascii_digit);
            if !numbered || !is_real_dir(&path) { continue; }
            let Ok(files) = std::fs::read_dir(path) else { continue; };
            for file in files.flatten().take(MAX_FILES_PER_FOLDER) {
                if file.file_type().is_ok_and(|t| t.is_file()) && urval_core::import::is_media(&file.path()) { return true; }
            }
        }
        false
    }

    fn volume_label(root: &[u16]) -> Option<String> {
        let mut name = [0u16; 261];
        let ok = unsafe { GetVolumeInformationW(root.as_ptr(), name.as_mut_ptr(), name.len() as u32, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), 0) };
        if ok == 0 { return None; }
        let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        let label = String::from_utf16_lossy(&name[..len]).trim().to_string();
        (!label.is_empty()).then_some(label)
    }
}
