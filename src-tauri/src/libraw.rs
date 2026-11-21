//! Tunn FFI mot LibRaw: bara det spiken behöver (inbäddad förhandsvisning + sensorstorlek + kamera).
use std::ffi::CStr;
use std::os::raw::{c_char, c_int, c_uint, c_ushort, c_void};

#[repr(C)]
struct Processed {
    kind: c_int, // 1 = JPEG, 2 = bitmap
    height: c_ushort,
    width: c_ushort,
    colors: c_ushort,
    bits: c_ushort,
    data_size: c_uint,
    data: [u8; 1],
}

extern "C" {
    fn libraw_init(flags: c_uint) -> *mut c_void;
    fn libraw_open_buffer(d: *mut c_void, buf: *const c_void, size: usize) -> c_int;
    fn libraw_unpack_thumb(d: *mut c_void) -> c_int;
    fn libraw_dcraw_make_mem_thumb(d: *mut c_void, errc: *mut c_int) -> *mut Processed;
    fn libraw_dcraw_clear_mem(p: *mut Processed);
    fn libraw_close(d: *mut c_void);
    fn libraw_get_raw_width(d: *mut c_void) -> c_int;
    fn libraw_get_raw_height(d: *mut c_void) -> c_int;
    fn libraw_get_iparams(d: *mut c_void) -> *const c_char;
    fn libraw_strerror(e: c_int) -> *const c_char;
}

pub struct Embedded {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub raw_width: u32,
    pub raw_height: u32,
    pub camera: String,
}

struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { libraw_close(self.0) }
    }
}

fn err(code: c_int) -> String {
    unsafe { CStr::from_ptr(libraw_strerror(code)).to_string_lossy().into_owned() }
}

/// libraw_iparams_t börjar med guard[4], make[64], model[64] (kontrollerat mot libraw_types.h).
unsafe fn camera(p: *const c_char) -> String {
    let make = CStr::from_ptr(p.add(4)).to_string_lossy();
    let model = CStr::from_ptr(p.add(68)).to_string_lossy();
    format!("{} {}", make.trim(), model.trim())
}

/// Bredd och höjd ur första SOFn-markören (C0–CF utom C4, C8, CC).
fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    while i + 9 < b.len() {
        if b[i] != 0xFF {
            return None;
        }
        let m = b[i + 1];
        if m == 0xFF {
            i += 1;
            continue;
        }
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if (0xC0..=0xCF).contains(&m) && ![0xC4, 0xC8, 0xCC].contains(&m) {
            let h = u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32;
            let w = u16::from_be_bytes([b[i + 7], b[i + 8]]) as u32;
            return Some((w, h));
        }
        i += 2 + len;
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn jpeg_size_reads_sof0_after_app_segment() {
        // SOI, APP0 (len 4: 2 byte data), SOF0 (len 11) med höjd 0x0E40=3648, bredd 0x1560=5472
        let b = [
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0, 0, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x0E, 0x40, 0x15, 0x60, 3, 0, 0, 0,
        ];
        assert_eq!(super::jpeg_size(&b), Some((5472, 3648)));
        assert_eq!(super::jpeg_size(&[0xFF, 0xD8, 0x00]), None);
    }
}

pub fn embedded(buf: &[u8]) -> Result<Embedded, String> {
    unsafe {
        let d = libraw_init(0);
        if d.is_null() {
            return Err("libraw_init misslyckades".into());
        }
        let h = Handle(d);
        let r = libraw_open_buffer(h.0, buf.as_ptr().cast(), buf.len());
        if r != 0 {
            return Err(err(r));
        }
        let (raw_width, raw_height) = (libraw_get_raw_width(h.0) as u32, libraw_get_raw_height(h.0) as u32);
        let camera = camera(libraw_get_iparams(h.0));
        let r = libraw_unpack_thumb(h.0);
        if r != 0 {
            return Err(err(r));
        }
        let mut e = 0;
        let p = libraw_dcraw_make_mem_thumb(h.0, &mut e);
        if p.is_null() {
            return Err(err(e));
        }
        let t = &*p;
        // shortcut: bitmap-miniatyrer (vissa äldre format) stöds inte i spiken, behövs i steg 2.
        let res = if t.kind == 1 {
            let jpeg = std::slice::from_raw_parts(t.data.as_ptr(), t.data_size as usize).to_vec();
            // LibRaw fyller inte i width/height för JPEG-miniatyrer, så storleken läses ur JPEG:en.
            let (width, height) = jpeg_size(&jpeg).unwrap_or((0, 0));
            Ok(Embedded {
                jpeg,
                width,
                height,
                raw_width,
                raw_height,
                camera,
            })
        } else {
            Err(format!("inbäddad bild är bitmap ({}x{}), ej JPEG", t.width, t.height))
        };
        libraw_dcraw_clear_mem(p);
        res
    }
}
