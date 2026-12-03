use crate::{look, meta, preview, sched::Io, volume};
use exif::{In, Tag, Value};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use xxhash_rust::xxh3::Xxh3;

pub struct Candidate {
    pub image_id: i64,
    pub path: PathBuf,
    pub label: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Exact,
    Exif,
    Visual,
}

#[derive(Serialize)]
pub struct Member {
    pub id: i64,
    pub name: String,
}

#[derive(Serialize)]
pub struct Group {
    pub members: Vec<Member>,
}

#[derive(Serialize)]
pub struct Scan {
    pub groups: Vec<Group>,
    pub skipped: usize,
}

const CANCELLED: &str = "Dubblettsökningen avbröts";
const BLOCK: usize = 128 * 1024;
type Matches = (Vec<Vec<usize>>, usize);

#[derive(Default)]
struct Members {
    indices: Vec<usize>,
    ids: HashSet<i64>,
}

impl Members {
    fn insert(&mut self, i: usize, candidates: &[Candidate]) {
        if self.ids.insert(candidates[i].image_id) { self.indices.push(i); }
    }
}

fn metadata(path: &Path) -> Option<Metadata> {
    fs::symlink_metadata(path).ok().filter(|m| m.is_file() && !volume::cloud_only(m))
}

fn cancelled(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err(CANCELLED.into());
    }
    Ok(())
}

pub fn scan(
    candidates: &[Candidate],
    kind: Kind,
    cancel: &AtomicBool,
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<Scan, String> {
    let (mut groups, skipped) = match kind {
        Kind::Exact => exact(candidates, cancel, progress)?,
        Kind::Exif => scan_exif(candidates, cancel, progress)?,
        Kind::Visual => visual(candidates, cancel, progress)?,
    };
    groups.sort_by_key(|members| members.iter().min().copied());
    let groups = groups.into_iter().map(|indices| {
        let members = indices.into_iter().map(|i| Member {
            id: candidates[i].image_id,
            name: candidates[i].label.clone(),
        }).collect();
        Group { members }
    }).collect();
    Ok(Scan { groups, skipped })
}

fn hash(path: &Path, size: u64, buf: &mut [u8], cancel: &AtomicBool) -> io::Result<u128> {
    let mut file = File::open(path)?;
    let mut hash = Xxh3::new();
    let mut remaining = size;
    while remaining > 0 {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other(CANCELLED));
        }
        let n = remaining.min(buf.len() as u64) as usize;
        file.read_exact(&mut buf[..n])?;
        hash.update(&buf[..n]);
        remaining -= n as u64;
    }
    if file.read(&mut buf[..1])? != 0 {
        return Err(io::Error::other("Filstorleken ändrades under sökningen"));
    }
    Ok(hash.digest128())
}

fn same_bytes(
    a: &Path, b: &Path, size: u64, left: &mut [u8], right: &mut [u8], cancel: &AtomicBool,
) -> io::Result<bool> {
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    let mut remaining = size;
    while remaining > 0 {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other(CANCELLED));
        }
        let n = remaining.min(left.len() as u64) as usize;
        a.read_exact(&mut left[..n])?;
        b.read_exact(&mut right[..n])?;
        if left[..n] != right[..n] { return Ok(false); }
        remaining -= n as u64;
    }
    Ok(a.read(&mut left[..1])? == 0 && b.read(&mut right[..1])? == 0)
}

fn exact(candidates: &[Candidate], cancel: &AtomicBool, progress: &dyn Fn(usize, usize)) -> Result<Matches, String> {
    let mut sizes = Vec::with_capacity(candidates.len());
    let mut counts = HashMap::<u64, usize>::new();
    for candidate in candidates {
        cancelled(cancel)?;
        let size = metadata(&candidate.path).map(|m| m.len());
        if let Some(size) = size { *counts.entry(size).or_default() += 1; }
        sizes.push(size);
    }
    let mut skipped = 0;
    let mut left = vec![0; BLOCK];
    let mut right = vec![0; BLOCK];
    let mut matches = HashMap::<(u64, u128), Vec<Members>>::new();
    for (i, candidate) in candidates.iter().enumerate() {
        cancelled(cancel)?;
        if let Some(size) = sizes[i] {
            if counts[&size] > 1 {
                if let Ok(hash) = hash(&candidate.path, size, &mut left, cancel) {
                    let buckets = matches.entry((size, hash)).or_default();
                    if let Some(members) = buckets.iter_mut().find(|members| {
                        same_bytes(&candidates[members.indices[0]].path, &candidate.path, size, &mut left, &mut right, cancel).unwrap_or(false)
                    }) {
                        members.insert(i, candidates);
                    } else {
                        let mut members = Members::default();
                        members.insert(i, candidates);
                        buckets.push(members);
                    }
                } else { skipped += 1; }
            }
        } else { skipped += 1; }
        progress(i + 1, candidates.len());
    }
    cancelled(cancel)?;
    Ok((matches.into_values().flatten().map(|g| g.indices).filter(|g| g.len() > 1).collect(), skipped))
}

#[derive(PartialEq, Eq, Hash)]
enum ExifKey {
    Unique(String, String, String),
    Capture {
        captured: String,
        make: String,
        model: String,
        serial: Option<String>,
        lens: Option<String>,
        subsecond_ns: Option<u32>,
        iso: i64,
        aperture: i64,
        shutter: i64,
        focal_length: i64,
    },
}

fn exif_key(path: &Path) -> Option<ExifKey> {
    let exif = meta::exif_of(path)?;
    let value = |tag| exif.get_field(tag, In::PRIMARY).map(|f| &f.value);
    let ascii = |tag| match value(tag)? {
        Value::Ascii(v) => {
            let text = std::str::from_utf8(v.first()?).ok()?.trim_matches(|c: char| c.is_whitespace() || c == '\0');
            (!text.is_empty()).then(|| text.to_ascii_lowercase())
        }
        _ => None,
    };
    let make = ascii(Tag::Make)?;
    let model = ascii(Tag::Model)?;
    if let Some(uid) = ascii(Tag::ImageUniqueID).filter(|s| {
        s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()) && s.bytes().any(|b| b != s.as_bytes()[0])
    }) {
        return Some(ExifKey::Unique(make, model, uid));
    }
    let captured = ascii(Tag::DateTimeOriginal)?;
    exif::DateTime::from_ascii(captured.as_bytes()).ok()?;
    let subsecond_ns = ascii(Tag::SubSecTimeOriginal).and_then(|s| {
        let digits = s.as_bytes();
        if !digits.iter().all(u8::is_ascii_digit) { return None; }
        let digits = &digits[..digits.len().min(9)];
        let ns = digits.iter().fold(0u32, |n, &d| n * 10 + u32::from(d - b'0'));
        Some(ns * 10u32.pow(9 - digits.len() as u32))
    });
    let number = |tag| {
        let v = match value(tag)? {
            Value::Rational(r) => r.first()?.to_f64(),
            value => f64::from(value.get_uint(0)?),
        };
        (v.is_finite() && v > 0.0).then(|| (v * 1_000_000_000.0).round() as i64)
    };
    Some(ExifKey::Capture {
        captured,
        make,
        model,
        serial: ascii(Tag::BodySerialNumber),
        lens: ascii(Tag::LensModel),
        subsecond_ns,
        iso: number(Tag::PhotographicSensitivity).or_else(|| number(Tag::ISOSpeed))?,
        aperture: number(Tag::FNumber)?,
        shutter: number(Tag::ExposureTime)?,
        focal_length: number(Tag::FocalLength)?,
    })
}

fn scan_exif(candidates: &[Candidate], cancel: &AtomicBool, progress: &dyn Fn(usize, usize)) -> Result<Matches, String> {
    let mut buckets = HashMap::<ExifKey, Vec<(usize, u64)>>::new();
    let mut skipped = 0;
    for (i, candidate) in candidates.iter().enumerate() {
        cancelled(cancel)?;
        if let Some((size, key)) = metadata(&candidate.path).and_then(|m| exif_key(&candidate.path).map(|key| (m.len(), key))) {
            buckets.entry(key).or_default().push((i, size));
        } else {
            skipped += 1;
        }
        progress(i + 1, candidates.len());
    }
    let groups = buckets.into_values().filter_map(|entries| exif_group(candidates, &entries)).collect();
    cancelled(cancel)?;
    Ok((groups, skipped))
}

fn exif_group(candidates: &[Candidate], entries: &[(usize, u64)]) -> Option<Vec<usize>> {
    let (first, size) = *entries.first()?;
    let id = candidates[first].image_id;
    // Två filer från samma bildpar kan ha samma EXIF. Matchningen måste
    // innehålla olika katalogbilder med olika storlek på de jämförda filerna.
    let pair = entries.iter().find(|&&(i, n)| candidates[i].image_id != id && n != size)
        .map(|&(i, _)| [first, i])
        .or_else(|| {
            let &(a, _) = entries.iter().find(|&&(i, n)| candidates[i].image_id == id && n != size)?;
            let &(b, _) = entries.iter().find(|&&(i, n)| candidates[i].image_id != id && n == size)?;
            Some([a, b])
        })?;
    let mut seen = HashSet::new();
    Some(pair.into_iter().chain(entries.iter().map(|&(i, _)| i))
        .filter(|&i| seen.insert(candidates[i].image_id)).collect())
}

const VISUAL_LIMIT: u32 = 7;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct VisualKey {
    gradients: u128,
    // Bredd/höjd skiljer på stående och liggande bilder.
    aspect: u32,
    colours: [u8; 48],
}

fn visual_key(path: &Path, cancel: &AtomicBool) -> Option<VisualKey> {
    let jpeg = preview::render(path, preview::Level::Thumb, preview::THUMB_EDGE, &Io::none())
        .or_else(|e| {
            if preview::is_raw(path) && !cancel.load(Ordering::Relaxed) {
                crate::export::decode_raw_jpeg(path, preview::THUMB_EDGE, 85, true)
            } else { Err(e) }
        }).ok()?;
    let (pixels, w, h) = preview::decode_rgb(&jpeg).ok()?;
    if w < 9 || h < 9 { return None; }
    let rgb = look::downscale(&pixels, w, h, 9, 9);
    let mut light = [0u32; 81];
    for (p, value) in rgb.chunks_exact(3).zip(&mut light) {
        *value = u32::from(p[0]) * 77 + u32::from(p[1]) * 150 + u32::from(p[2]) * 29;
    }
    let mut gradients = 0u128;
    for y in 0..8 {
        for x in 0..8 {
            let (i, bit) = (y * 9 + x, y * 8 + x);
            gradients |= u128::from(light[i] > light[i + 1]) << bit;
            gradients |= u128::from(light[i] > light[i + 9]) << (bit + 64);
        }
    }
    let colours = look::downscale(&pixels, w, h, 4, 4).try_into().ok()?;
    Some(VisualKey { gradients, aspect: (w * 1024 + h / 2) / h, colours })
}

fn looks_like(a: &VisualKey, b: &VisualKey) -> bool {
    let aspect_delta = a.aspect.abs_diff(b.aspect);
    aspect_delta * 100 <= a.aspect.min(b.aspect) * 8
        && (a.gradients ^ b.gradients).count_ones() <= VISUAL_LIMIT
        && a.colours.iter().zip(b.colours).map(|(&a, b)| u32::from(a.abs_diff(b))).sum::<u32>() <= 48 * 18
}

struct VisualGroup {
    members: Members,
    features: HashSet<VisualKey>,
}

// Två fingeravtryck med högst sju olika bitar delar minst ett av åtta band.
fn bands(hash: u128) -> impl Iterator<Item = (u8, u16)> {
    (0u8..8).map(move |band| (band, (hash >> (band * 16)) as u16))
}

fn visual(candidates: &[Candidate], cancel: &AtomicBool, progress: &dyn Fn(usize, usize)) -> Result<Matches, String> {
    let mut index = HashMap::<(u8, u16), Vec<usize>>::new();
    let mut groups = Vec::<VisualGroup>::new();
    let mut skipped = 0;
    for (i, candidate) in candidates.iter().enumerate() {
        cancelled(cancel)?;
        if let Some(key) = metadata(&candidate.path).and_then(|_| visual_key(&candidate.path, cancel)) {
            let mut possible: Vec<_> = bands(key.gradients).filter_map(|band| index.get(&band))
                .flatten().copied().collect();
            possible.sort_unstable();
            possible.dedup();
            let mut found = None;
            for k in possible {
                cancelled(cancel)?;
                let keys = &groups[k].features;
                // Alla skilda fingeravtryck ska passa. En kedja av delvis lika bilder räcker inte.
                if keys.contains(&key) || keys.iter().all(|member| looks_like(member, &key)) {
                    found = Some(k);
                    break;
                }
            }
            if let Some(k) = found {
                let group = &mut groups[k];
                group.members.insert(i, candidates);
                group.features.insert(key);
            } else {
                for band in bands(key.gradients) { index.entry(band).or_default().push(groups.len()); }
                let mut members = Members::default();
                members.insert(i, candidates);
                groups.push(VisualGroup { members, features: HashSet::from([key]) });
            }
        } else { skipped += 1; }
        progress(i + 1, candidates.len());
    }
    cancelled(cancel)?;
    Ok((groups.into_iter().map(|g| g.members.indices).filter(|g| g.len() > 1).collect(), skipped))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(id: i64, path: PathBuf) -> Candidate {
        Candidate { image_id: id, label: path.to_string_lossy().into_owned(), path }
    }

    #[test]
    fn exact_checks_content_and_returns_distinct_images() {
        let path = std::env::temp_dir().join(format!("urval-dups-{}-{:?}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&path).unwrap();
        let same_a = path.join("a.jpg");
        let same_b = path.join("b.jpg");
        let different = path.join("c.jpg");
        fs::write(&same_a, b"abcd").unwrap();
        fs::write(&same_b, b"abcd").unwrap();
        fs::write(&different, b"abce").unwrap();
        let candidates = [candidate(1, same_a.clone()), candidate(1, same_b), candidate(2, different), candidate(3, same_a),
            candidate(4, path.join("missing.jpg"))];
        let scan = scan(&candidates, Kind::Exact, &AtomicBool::new(false), &|_, _| {}).unwrap();
        assert_eq!(scan.skipped, 1);
        assert_eq!(scan.groups.len(), 1);
        assert_eq!(scan.groups[0].members.iter().map(|m| m.id).collect::<Vec<_>>(), [1, 3]);
        assert!(super::scan(&candidates, Kind::Exact, &AtomicBool::new(true), &|_, _| {}).is_err());
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn exif_needs_different_lengths_from_different_images() {
        let candidates = [candidate(1, "a.jpg".into()), candidate(1, "a.nef".into()), candidate(2, "b.jpg".into())];
        assert_eq!(exif_group(&candidates, &[(0, 100), (1, 200), (2, 100)]), Some(vec![1, 2]));
        assert_eq!(exif_group(&candidates, &[(0, 100), (1, 200)]), None);
        assert_eq!(exif_group(&candidates, &[(0, 100), (2, 100)]), None);
    }

    #[test]
    fn visual_rejects_different_tone_or_shape_despite_matching_gradients() {
        let a = VisualKey { gradients: 0x4321, aspect: 1024, colours: [100; 48] };
        let brighter = VisualKey { colours: [118; 48], ..a };
        let too_bright = VisualKey { colours: [130; 48], ..a };
        let wide = VisualKey { aspect: 1250, ..a };
        assert!(looks_like(&a, &brighter));
        assert!(looks_like(&brighter, &too_bright));
        assert!(!looks_like(&a, &too_bright));
        assert!(!looks_like(&a, &wide));
    }
}
