//! YuNet hittar ansikten, AuraFace ger varje ansikte ett avtryck som kan jämföras.
use crate::preview::{self, Level};
use crate::sched::Io;
use std::path::Path;
use std::sync::Arc;
use tract_onnx::prelude::*;

/// Var AuraFace vill ha ögonen, näsan och mungiporna i sitt 112×112-utsnitt.
const TEMPLATE: [[f32; 2]; 5] = [[38.2946, 51.6963], [73.5318, 51.5014], [56.0252, 71.7366], [41.5493, 92.3655], [70.7299, 92.2041]];
// Lågt nog för ansikten i profil eller nedåtvända (poäng kring 0,4 i YuNet); fler felträffar hamnar bland Övriga.
const SCORE: f32 = 0.35;
const NMS_IOU: f32 = 0.3;
const MIN_FACE: f32 = 40.0;

pub struct Found {
    /// x, y, bredd, höjd som andelar av bilden.
    pub rect: [f32; 4],
    /// Avtryckets längd före normalisering: lågt för suddiga och bortvända ansikten.
    pub quality: f32,
    /// Näsans läge mellan ögonen, 0,5 = rakt framifrån.
    pub yaw: f32,
    pub embedding: Vec<f32>,
    /// JPEG 112 px.
    pub crop: Vec<u8>,
}

type Plan = Arc<TypedRunnableModel>;

pub struct Models {
    detector: Plan,
    embedder: Plan,
}

impl Models {
    pub fn load(dir: &Path) -> Result<Models, String> {
        let load = |name: &str, side: usize| -> Result<Plan, String> {
            let file = dir.join(name);
            let plan = || -> TractResult<Plan> {
                Ok(tract_onnx::onnx().model_for_path(&file)?.with_input_fact(0, f32::fact([1, 3, side, side]).into())?.into_optimized()?.into_runnable()?)
            };
            plan().map_err(|e| {
                eprintln!("{}: {e}", file.display());
                format!("modellen {name} går inte att läsa. Installera ansiktsversionen av Urval igen.")
            })
        };
        Ok(Models { detector: load("face_detection_yunet_2023mar.onnx", 640)?, embedder: load("glintr100.onnx", 112)? })
    }

    /// Avtrycket för ett sparat utsnitt (JPEG 112 px), när det måste räknas om för en ny modell.
    pub fn print_crop(&self, jpeg: &[u8]) -> Result<(f32, Vec<f32>), String> {
        match preview::decode_rgb(jpeg)? {
            (rgb, 112, 112) => self.print(&rgb),
            _ => Err("utsnittet har fel storlek".into()),
        }
    }

    /// (avtryckets längd, avtrycket normaliserat). Längden säger hur säkert ansiktet är.
    fn print(&self, crop: &[u8]) -> Result<(f32, Vec<f32>), String> {
        let mut v = embed(&self.embedder, crop).map_err(|e| e.to_string())?;
        let length = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter_mut().for_each(|x| *x /= length.max(1e-9));
        Ok((length, v))
    }

    /// Ansiktena i en bild, mätta på förhandsvisningen. Ansikten smalare än 40 px hoppas över.
    pub fn analyze(&self, path: &Path, io: &Io) -> Result<Vec<Found>, String> {
        let jpeg = preview::render(path, Level::Screen, 2560, io)?;
        let (low, _, _) = preview::scale_jpeg(&jpeg, 640, 1)?;
        let ((rgb, w, h), (low, lw, lh)) = (preview::decode_rgb(&jpeg)?, preview::decode_rgb(&low)?);
        let scale = w as f32 / lw as f32;
        let mut out = vec![];
        for hit in detect(&self.detector, &low, lw as usize, lh as usize).map_err(|e| e.to_string())? {
            if hit.rect[2] * scale < MIN_FACE {
                continue;
            }
            let crop = align(&rgb, w, h, &hit.pts.map(|[x, y]| [x * scale, y * scale]));
            let (quality, embedding) = self.print(&crop)?;
            let [e1, e2, nose, ..] = hit.pts;
            let (dx, dy) = (e2[0] - e1[0], e2[1] - e1[1]);
            let yaw = ((nose[0] - e1[0]) * dx + (nose[1] - e1[1]) * dy) / (dx * dx + dy * dy);
            let [x, y, fw, fh] = hit.rect;
            let rect = [x / lw as f32, y / lh as f32, fw / lw as f32, fh / lh as f32].map(|v| v.clamp(0.0, 1.0));
            out.push(Found { rect, quality, yaw, embedding, crop: preview::encode_rgb(&crop, 112, 112, 90)? });
        }
        Ok(out)
    }
}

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

struct Hit {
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
fn detect(model: &Plan, rgb: &[u8], w: usize, h: usize) -> TractResult<Vec<Hit>> {
    let out = model.run(tvec!(tensor(rgb, w, h, 640, true)?.into()))?;
    // Utdata i modellens ordning: cls, obj, bbox, kps, vardera för stegen 8, 16 och 32.
    let o: Vec<Vec<f32>> = out.iter().map(|t| Ok(t.to_plain_array_view::<f32>()?.iter().copied().collect())).collect::<TractResult<_>>()?;
    let mut hits = vec![];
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
            hits.push(Hit { rect, pts, score });
        }
    }
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut keep: Vec<Hit> = vec![];
    for hit in hits {
        if keep.iter().all(|k| iou(&k.rect, &hit.rect) <= NMS_IOU) {
            keep.push(hit);
        }
    }
    Ok(keep)
}

/// AuraFace-avtrycket, inte normaliserat. Modellen vill ha värdena mellan −1 och 1 (YuNet vill ha 0–255).
fn embed(model: &Plan, crop: &[u8]) -> TractResult<Vec<f32>> {
    let raw = tensor(crop, 112, 112, 112, false)?;
    let data: Vec<f32> = raw.to_plain_array_view::<f32>()?.iter().map(|x| (x - 127.5) / 127.5).collect();
    let out = model.run(tvec!(Tensor::from_shape(&[1, 3, 112, 112], &data)?.into()))?;
    Ok(out[0].to_plain_array_view::<f32>()?.iter().copied().collect())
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

    /// Kräver modellerna (URVAL_FACE_MODELS); hoppas annars över.
    #[test]
    fn real_models_find_nothing_in_a_flat_image_and_report_broken_files() {
        let Ok(dir) = std::env::var("URVAL_FACE_MODELS") else { return };
        let models = Models::load(Path::new(&dir)).unwrap();
        let p = std::env::temp_dir().join(format!("urval-faces-flat-{}.jpg", std::process::id()));
        std::fs::write(&p, preview::encode_rgb(&vec![128u8; 800 * 600 * 3], 800, 600, 90).unwrap()).unwrap();
        assert!(models.analyze(&p, &Io::none()).unwrap().is_empty());
        let (length, v) = models.print_crop(&preview::encode_rgb(&vec![128u8; 112 * 112 * 3], 112, 112, 90).unwrap()).unwrap();
        assert!(length > 0.0 && v.len() == super::super::DIM && (v.iter().map(|x| x * x).sum::<f32>() - 1.0).abs() < 0.01);
        std::fs::write(&p, b"inte en bild").unwrap();
        assert!(models.analyze(&p, &Io::none()).is_err());
        std::fs::remove_file(&p).ok();
        assert!(Models::load(Path::new("finns-inte")).is_err());
    }
}
