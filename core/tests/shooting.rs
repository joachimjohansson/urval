//! Exponeringen för mallarnas variabler, ur en riktig RAW-fil (`FU_TEST_RAW`; annars hoppas testet över).
use std::path::Path;

#[test]
fn exposure_is_read_from_a_raw_file() {
    let Some(raw) = std::env::var_os("FU_TEST_RAW") else {
        eprintln!("FU_TEST_RAW saknas, testet hoppas över");
        return;
    };
    let s = urval_core::meta::shooting(Path::new(&raw));
    assert!(!s.iso.is_empty() && s.aperture.starts_with("f/") && !s.shutter.is_empty() && s.focal.ends_with(" mm"), "{s:?}");
}
