//! Engångsprov: kan YuNet + SFace gruppera ansiktena i ett jobb tillräckligt bra? Skriver inget i jobbmappen.
//! cargo run --release --example faces_spike -- <jobbmapp> <modellmapp> <utmapp> [trösklar… = 0.30 0.363 0.45]
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tract_onnx::prelude::*;
use urval_core::preview::{self, Level};
use urval_core::sched::Io;

const TEMPLATE: [[f32; 2]; 5] = [[38.2946, 51.6963], [73.5318, 51.5014], [56.0252, 71.7366], [41.5493, 92.3655], [70.7299, 92.2041]];

const SCORE: f32 = 0.8;
const NMS_IOU: f32 = 0.3;
const MIN_FACE: f32 = 40.0;

/// Minsta kvadrat för likformighetsavbildningen `[a, b, tx, ty]`: x' = a·x − b·y + tx, y' = b·x + a·y + ty.
fn similarity(src: &[[f32; 2]; 5], dst: &[[f32; 2]; 5]) -> [f32; 4] {
    let mean = |p: &[[f32; 2]; 5]| [p.iter().map(|q| q[0]).sum::<f32>() / 5.0, p.iter().map(|q| q[1]).sum::<f32>() / 5.0];
    let (s, d) = (mean(src), mean(dst));
    let (mut a, mut b, mut n) = (0.0, 0.0, 0.0);
    for (p, q) in src.iter().zip(dst) {
        let (px, py, qx, qy) = (p[0] - s[0], p[1] - s[1], q[0] - d[0], q[1] - d[1]);
        a += px * qx + py * qy;
        b += px * qy - py * qx;
        n += px * px + py * py;
    }
    let (a, b) = (a / n, b / n);
    [a, b, d[0] - (a * s[0] - b * s[1]), d[1] - (b * s[0] + a * s[1])]
}

fn apply([a, b, tx, ty]: [f32; 4], [x, y]: [f32; 2]) -> [f32; 2] {
    [a * x - b * y + tx, b * x + a * y + ty]
}

/// 112×112-utsnittet med de fem punkterna på mallens platser; utanför bilden blir svart.
fn align(rgb: &[u8], w: u32, h: u32, pts: &[[f32; 2]; 5]) -> Vec<u8> {
    let m = similarity(&TEMPLATE, pts); // från utsnittet till bilden
    let at = |x: i64, y: i64, c: usize| if x < 0 || y < 0 || x >= w as i64 || y >= h as i64 { 0.0 } else { rgb[(y as usize * w as usize + x as usize) * 3 + c] as f32 };
    let mut out = Vec::with_capacity(112 * 112 * 3);
    for v in 0..112 {
        for u in 0..112 {
            let [x, y] = apply(m, [u as f32, v as f32]);
            let (x0, y0) = (x.floor() as i64, y.floor() as i64);
            let (fx, fy) = (x - x0 as f32, y - y0 as f32);
            for c in 0..3 {
                let top = at(x0, y0, c) * (1.0 - fx) + at(x0 + 1, y0, c) * fx;
                let bottom = at(x0, y0 + 1, c) * (1.0 - fx) + at(x0 + 1, y0 + 1, c) * fx;
                out.push((top * (1.0 - fy) + bottom * fy).round() as u8);
            }
        }
    }
    out
}

/// Stillbilderna i jobbet, en per tagning (samma mapp och stam), den färdiga bilden före RAW-filen.
fn images(job: &Path) -> Vec<PathBuf> {
    let mut found = std::collections::BTreeMap::<(PathBuf, String), PathBuf>::new();
    let mut dirs = vec![job.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let (p, name) = (e.path(), e.file_name().to_string_lossy().into_owned());
            if name.starts_with('.') {
            } else if p.is_dir() {
                dirs.push(p);
            } else if urval_core::import::is_media(&p) && !urval_core::video::is_video(&name) && !is_sidecar(&p) {
                let key = (dir.clone(), p.file_stem().unwrap_or_default().to_string_lossy().to_lowercase());
                if found.get(&key).is_none_or(|old| is_raw(old)) {
                    found.insert(key, p);
                }
            }
        }
    }
    found.into_values().collect()
}

/// is_media räknar även sidofilerna.
fn is_sidecar(p: &Path) -> bool {
    p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xmp") || x.eq_ignore_ascii_case("wav"))
}

fn is_raw(p: &Path) -> bool {
    p.extension().and_then(|x| x.to_str()).is_some_and(|x| preview::RAW_EXT.contains(&x.to_ascii_lowercase().as_str()))
}

type Plan = std::sync::Arc<TypedRunnableModel>;

fn load(file: &Path, side: usize) -> TractResult<Plan> {
    Ok(tract_onnx::onnx().model_for_path(file)?.with_input_fact(0, f32::fact([1, 3, side, side]).into())?.into_optimized()?.into_runnable()?)
}

/// RGB (w×h) i en side×side-ruta uppe till vänster, resten svart; NCHW, 0–255.
fn tensor(rgb: &[u8], w: usize, h: usize, side: usize, bgr: bool) -> TractResult<Tensor> {
    let mut data = vec![0f32; 3 * side * side];
    for y in 0..h.min(side) {
        for x in 0..w.min(side) {
            for c in 0..3 {
                data[c * side * side + y * side + x] = rgb[(y * w + x) * 3 + if bgr { 2 - c } else { c }] as f32;
            }
        }
    }
    Ok(Tensor::from_shape(&[1, 3, side, side], &data)?)
}

#[derive(Clone)]
struct Face {
    rect: [f32; 4],
    pts: [[f32; 2]; 5],
    score: f32,
}

fn iou(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let w = ((a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0])).max(0.0);
    let h = ((a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1])).max(0.0);
    w * h / (a[2] * a[3] + b[2] * b[3] - w * h)
}

/// Ansikten i en bild om högst 640 px på långsidan, i den bildens koordinater.
fn detect(model: &Plan, rgb: &[u8], w: usize, h: usize) -> TractResult<Vec<Face>> {
    let out = model.run(tvec!(tensor(rgb, w, h, 640, true)?.into()))?;
    // Utdata i modellens ordning: cls, obj, bbox, kps, vardera för stegen 8, 16 och 32.
    let o: Vec<Vec<f32>> = out.iter().map(|t| Ok(t.to_plain_array_view::<f32>()?.iter().copied().collect())).collect::<TractResult<_>>()?;
    let mut faces = vec![];
    for (i, stride) in [8usize, 16, 32].into_iter().enumerate() {
        let (cols, s) = (640 / stride, stride as f32);
        for cell in 0..cols * cols {
            let score = (o[i][cell].clamp(0.0, 1.0) * o[3 + i][cell].clamp(0.0, 1.0)).sqrt();
            if score < SCORE {
                continue;
            }
            let (c, r) = ((cell % cols) as f32, (cell / cols) as f32);
            let b = &o[6 + i][cell * 4..cell * 4 + 4];
            let k = &o[9 + i][cell * 10..cell * 10 + 10];
            let (bw, bh) = (b[2].exp() * s, b[3].exp() * s);
            let rect = [(c + b[0]) * s - bw / 2.0, (r + b[1]) * s - bh / 2.0, bw, bh];
            let pts = std::array::from_fn(|n| [(k[2 * n] + c) * s, (k[2 * n + 1] + r) * s]);
            faces.push(Face { rect, pts, score });
        }
    }
    faces.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut keep: Vec<Face> = vec![];
    for f in faces {
        if keep.iter().all(|k| iou(&k.rect, &f.rect) <= NMS_IOU) {
            keep.push(f);
        }
    }
    Ok(keep)
}

fn normalize(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
    v.iter_mut().for_each(|x| *x /= n);
}

fn embed(model: &Plan, crop: &[u8]) -> TractResult<Vec<f32>> {
    let out = model.run(tvec!(tensor(crop, 112, 112, 112, false)?.into()))?;
    let mut v: Vec<f32> = out[0].to_plain_array_view::<f32>()?.iter().copied().collect();
    normalize(&mut v);
    Ok(v)
}

struct Group {
    sum: Vec<f32>,
    faces: Vec<(PathBuf, String)>, // bild, utsnittets filnamn
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [job, models, out, rest @ ..] = &a[..] else { return Err("användning: faces_spike <jobbmapp> <modellmapp> <utmapp> [trösklar…]".into()) };
    let (job, models, out) = (Path::new(job), Path::new(models), Path::new(out));
    let mut thresholds = rest.iter().map(|t| t.parse()).collect::<Result<Vec<f32>, _>>()?;
    if thresholds.is_empty() {
        thresholds = vec![0.30, 0.363, 0.45];
    }
    // Före skapandet, så att inte ens en tom mapp hamnar i jobbet.
    if std::path::absolute(out)?.starts_with(std::path::absolute(job)?) {
        return Err("utmappen får inte ligga i jobbmappen".into());
    }
    std::fs::create_dir_all(out)?;
    let yunet = load(&models.join("face_detection_yunet_2023mar.onnx"), 640)?;
    let sface = load(&models.join("face_recognition_sface_2021dec.onnx"), 112)?;

    let files = images(job);
    let mut all: Vec<(PathBuf, String, Vec<f32>)> = vec![]; // bild, utsnitt, avtryck
    let (mut decoding, mut analysis) = (Duration::ZERO, Duration::ZERO);
    let (mut found, mut small, mut empty, mut errors) = (0, 0, 0, vec![]);
    let mut tsv = String::new(); // utsnitt, bild, näsans läge mellan ögonen (0,5 = rakt framifrån), avtryck
    for (n, path) in files.iter().enumerate() {
        eprint!("\r{}/{}", n + 1, files.len());
        let start = Instant::now();
        let loaded = preview::render(path, Level::Screen, 2560, &Io::none()).and_then(|jpeg| {
            let (low, _, _) = preview::scale_jpeg(&jpeg, 640, 1)?;
            Ok((preview::decode_rgb(&jpeg)?, preview::decode_rgb(&low)?))
        });
        decoding += start.elapsed();
        let ((rgb, w, h), (low, lw, lh)) = match loaded {
            Ok(v) => v,
            Err(e) => {
                errors.push(format!("{}: {e}", path.display()));
                continue;
            }
        };
        let start = Instant::now();
        let scale = w as f32 / lw as f32;
        let faces = detect(&yunet, &low, lw as usize, lh as usize)?;
        if faces.is_empty() {
            empty += 1;
        }
        for f in faces {
            if f.rect[2] * scale < MIN_FACE {
                small += 1;
                continue;
            }
            let crop = align(&rgb, w, h, &f.pts.map(|[x, y]| [x * scale, y * scale]));
            let v = embed(&sface, &crop)?;
            let name = format!("a{found:05}.jpg");
            std::fs::write(out.join(&name), preview::encode_rgb(&crop, 112, 112, 90)?)?;
            found += 1;
            let [e1, e2, nose, ..] = f.pts;
            let (dx, dy) = (e2[0] - e1[0], e2[1] - e1[1]);
            let yaw = ((nose[0] - e1[0]) * dx + (nose[1] - e1[1]) * dy) / (dx * dx + dy * dy);
            writeln!(tsv, "{name}	{}	{yaw:.3}	{}", path.display(), v.iter().map(|x| format!("{x:.5}")).collect::<Vec<_>>().join(" "))?;
            all.push((path.clone(), name, v));
        }
        analysis += start.elapsed();
    }
    eprintln!();

    std::fs::write(out.join("ansikten.tsv"), tsv)?;
    let per = |d: Duration| d.as_secs_f32() / files.len().max(1) as f32;
    let esc = |s: &str| s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
    for threshold in thresholds {
        let mut groups = group(&all, threshold);
        groups.sort_by_key(|g| std::cmp::Reverse(g.faces.len()));
        let summary = format!(
            "{} bilder, {found} ansikten, {small} för små, {empty} utan ansikte, {} fel, {} grupper ({} med minst 5), tröskel {threshold}, avkodning {:.2} s/bild, analys {:.2} s/bild",
            files.len(), errors.len(), groups.len(), groups.iter().filter(|g| g.faces.len() >= 5).count(), per(decoding), per(analysis)
        );
        let mut html = format!("<!doctype html><meta charset=utf-8><title>Ansiktsprov</title><body style=font-family:system-ui><p>{summary}</p>");
        for (i, g) in groups.iter().enumerate() {
            write!(html, "<h3>Grupp {} ({})</h3>", i + 1, g.faces.len())?;
            for (path, crop) in &g.faces {
                write!(html, "<img src={crop} loading=lazy title=\"{}\"> ", esc(&path.file_name().unwrap_or_default().to_string_lossy()))?;
            }
        }
        for e in &errors {
            write!(html, "<p>{}</p>", esc(e))?;
        }
        std::fs::write(out.join(format!("troskel-{threshold}.html")), html)?;
        println!("{summary}");
    }
    Ok(())
}

/// Varje ansikte läggs i den grupp vars medelavtryck det liknar mest, om likheten når tröskeln.
fn group(all: &[(PathBuf, String, Vec<f32>)], threshold: f32) -> Vec<Group> {
    let mut groups: Vec<Group> = vec![];
    for (path, name, v) in all {
        let best = groups
            .iter()
            .enumerate()
            .map(|(i, g)| (i, g.sum.iter().zip(v).map(|(a, b)| a * b).sum::<f32>() / g.sum.iter().map(|x| x * x).sum::<f32>().sqrt()))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        match best {
            Some((i, likeness)) if likeness >= threshold => {
                groups[i].sum.iter_mut().zip(v).for_each(|(a, b)| *a += b);
                groups[i].faces.push((path.clone(), name.clone()));
            }
            _ => groups.push(Group { sum: v.clone(), faces: vec![(path.clone(), name.clone())] }),
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similarity_maps_rotated_scaled_landmarks_back_to_template() {
        let src = TEMPLATE.map(|[x, y]| [3.0 * (0.8 * x - 0.6 * y) + 500.0, 3.0 * (0.6 * x + 0.8 * y) + 200.0]);
        let m = similarity(&src, &TEMPLATE);
        for (p, q) in src.iter().zip(TEMPLATE) {
            let r = apply(m, *p);
            assert!((r[0] - q[0]).abs() < 0.01 && (r[1] - q[1]).abs() < 0.01, "{r:?} {q:?}");
        }
    }

    #[test]
    fn align_outside_image_is_black() {
        let rgb = vec![255u8; 10 * 10 * 3];
        let out = align(&rgb, 10, 10, &TEMPLATE);
        assert_eq!(out.len(), 112 * 112 * 3);
        assert_eq!(&out[out.len() - 3..], &[0, 0, 0]);
        assert_eq!(&out[..3], &[255, 255, 255]);
    }

    #[test]
    fn pairs_are_analyzed_once() {
        let d = std::env::temp_dir().join(format!("faces-spike-{}", std::process::id()));
        std::fs::create_dir_all(d.join(".urval")).unwrap();
        for f in ["A.CR3", "A.JPG", "B.CR3", "C.MP4", "B.xmp", "A.XMP", "D.xmp", "E.WAV", "notes.txt", ".urval/x.JPG"] {
            std::fs::write(d.join(f), b"x").unwrap();
        }
        let names: Vec<_> = images(&d).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        std::fs::remove_dir_all(&d).ok();
        assert_eq!(names, ["A.JPG", "B.CR3"]);
    }
}
