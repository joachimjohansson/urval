//! Vattenmärke vid JPEG-export och sändning: en PNG-bild (gärna med genomskinlighet) läggs i ett hörn eller i mitten,
//! skalad till en andel av bildens bredd. Inställningen är gemensam och ligger i `%APPDATA%\se.urval.app\vattenmärke.json`.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Watermark {
    /// PNG-filen.
    pub image: String,
    /// Vattenmärkets bredd i procent av bildens bredd.
    pub size: u32,
    /// "nere-höger", "nere-vänster", "uppe-höger", "uppe-vänster" eller "mitten".
    pub position: String,
    /// 0–100.
    pub opacity: u32,
}

impl Default for Watermark {
    fn default() -> Self {
        Watermark { image: String::new(), size: 20, position: "nere-höger".into(), opacity: 70 }
    }
}

fn path() -> PathBuf {
    crate::profile::config_dir("FU_WATERMARK", "vattenmärke.json")
}

pub fn load() -> Watermark {
    std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save(w: &Watermark) -> Result<(), String> {
    if !w.image.is_empty() {
        Logo::read(Path::new(&w.image))?; // fel bild upptäcks nu och inte mitt i en export
    }
    let p = path();
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(&p, serde_json::to_string_pretty(w).unwrap()).map_err(|e| e.to_string())
}

/// Vattenmärkets bildpunkter (RGBA, 8 bitar).
pub struct Logo {
    rgba: Vec<u8>,
    w: u32,
    h: u32,
}

impl Logo {
    pub fn read(p: &Path) -> Result<Logo, String> {
        let f = std::fs::File::open(p).map_err(|e| format!("vattenmärket {}: {e}", p.display()))?;
        let mut d = png::Decoder::new(std::io::BufReader::new(f));
        d.set_transformations(png::Transformations::normalize_to_color8());
        let mut r = d.read_info().map_err(|e| format!("vattenmärket måste vara en PNG-fil: {e}"))?;
        let mut buf = vec![0; r.output_buffer_size()];
        let info = r.next_frame(&mut buf).map_err(|e| format!("vattenmärket: {e}"))?;
        let (w, h) = (info.width, info.height);
        let px = (w * h) as usize;
        let rgba = match info.color_type {
            png::ColorType::Rgba => buf[..px * 4].to_vec(),
            png::ColorType::Rgb => buf[..px * 3].chunks(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
            png::ColorType::GrayscaleAlpha => buf[..px * 2].chunks(2).flat_map(|c| [c[0], c[0], c[0], c[1]]).collect(),
            png::ColorType::Grayscale => buf[..px].iter().flat_map(|&g| [g, g, g, 255]).collect(),
            png::ColorType::Indexed => return Err("vattenmärket: palettbilden kunde inte läsas".into()),
        };
        Ok(Logo { rgba, w, h })
    }
}

/// Lägger vattenmärket på en JPEG och kodar om den med `quality`.
pub fn apply(jpeg: &[u8], wm: &Watermark, logo: &Logo, quality: i32) -> Result<Vec<u8>, String> {
    let (mut rgb, w, h) = crate::preview::decode_rgb(jpeg)?;
    stamp(&mut rgb, w, h, wm, logo);
    crate::preview::encode_rgb(&rgb, w, h, quality)
}

/// Blandar in loggan i `rgb` (bildpunkterna läses med bilinjär interpolation, så att den kan skalas åt båda hållen).
pub(crate) fn stamp(rgb: &mut [u8], w: u32, h: u32, wm: &Watermark, logo: &Logo) {
    let tw = (w as u64 * wm.size.clamp(1, 100) as u64 / 100).max(1) as u32;
    let th = ((logo.h as u64 * tw as u64 / logo.w.max(1) as u64) as u32).clamp(1, h);
    let margin = (w.min(h) / 40) as i64;
    let (x0, y0) = match wm.position.as_str() {
        "nere-vänster" => (margin, h as i64 - th as i64 - margin),
        "uppe-höger" => (w as i64 - tw as i64 - margin, margin),
        "uppe-vänster" => (margin, margin),
        "mitten" => ((w as i64 - tw as i64) / 2, (h as i64 - th as i64) / 2),
        _ => (w as i64 - tw as i64 - margin, h as i64 - th as i64 - margin),
    };
    let opacity = wm.opacity.min(100) as f32 / 100.0;
    let sample = |x: f32, y: f32, c: usize| -> f32 {
        let (x, y) = (x.clamp(0.0, (logo.w - 1) as f32), y.clamp(0.0, (logo.h - 1) as f32));
        let (xi, yi) = (x as u32, y as u32);
        let (x1, y1) = ((xi + 1).min(logo.w - 1), (yi + 1).min(logo.h - 1));
        let (fx, fy) = (x - xi as f32, y - yi as f32);
        let p = |x: u32, y: u32| logo.rgba[((y * logo.w + x) * 4) as usize + c] as f32;
        (p(xi, yi) * (1.0 - fx) + p(x1, yi) * fx) * (1.0 - fy) + (p(xi, y1) * (1.0 - fx) + p(x1, y1) * fx) * fy
    };
    let (sx, sy) = (logo.w as f32 / tw as f32, logo.h as f32 / th as f32);
    for ty in 0..th {
        let y = y0 + ty as i64;
        if y < 0 || y >= h as i64 {
            continue;
        }
        for tx in 0..tw {
            let x = x0 + tx as i64;
            if x < 0 || x >= w as i64 {
                continue;
            }
            let (lx, ly) = ((tx as f32 + 0.5) * sx - 0.5, (ty as f32 + 0.5) * sy - 0.5);
            let a = sample(lx, ly, 3) / 255.0 * opacity;
            if a <= 0.0 {
                continue;
            }
            let i = ((y as u32 * w + x as u32) * 3) as usize;
            for c in 0..3 {
                rgb[i + c] = (rgb[i + c] as f32 * (1.0 - a) + sample(lx, ly, c) * a).round() as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_lands_in_the_chosen_corner_with_its_opacity() {
        // Vit logga 2×2, helt täckande; svart bild 100×50; 20 % bredd = 20×20, nere till höger med marginal 1.
        let logo = Logo { rgba: vec![255; 16], w: 2, h: 2 };
        let mut rgb = vec![0u8; 100 * 50 * 3];
        let wm = Watermark { image: String::new(), size: 20, position: "nere-höger".into(), opacity: 50 };
        stamp(&mut rgb, 100, 50, &wm, &logo);
        let px = |x: u32, y: u32| rgb[((y * 100 + x) * 3) as usize];
        assert_eq!(px(90, 40), 128, "halv genomskinlighet över svart");
        assert_eq!(px(10, 10), 0, "resten av bilden är orörd");
        assert_eq!(px(99, 49), 0, "marginalen mot kanten");
    }

    #[test]
    fn png_with_transparency_is_read() {
        let p = std::env::temp_dir().join(format!("fu-wm-{}.png", std::process::id()));
        {
            let mut e = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&p).unwrap()), 2, 1);
            e.set_color(png::ColorType::GrayscaleAlpha);
            e.write_header().unwrap().write_image_data(&[255, 255, 0, 0]).unwrap();
        }
        let l = Logo::read(&p).unwrap();
        std::fs::remove_file(&p).ok();
        assert_eq!((l.w, l.h, l.rgba), (2, 1, vec![255, 255, 255, 255, 0, 0, 0, 0]));
    }
}
