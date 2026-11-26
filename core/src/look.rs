//! Kamerans färgtolkning på RAW-avkodade bilder. LibRaw ger en neutral tolkning (ingen kameraprofil, tonkurva eller
//! filmsimulering), medan kamerans inbäddade bild har den look fotografen valt (eller Lightrooms, i en DNG därifrån).
//! Här räknas en 3D-LUT fram ur en nedskalad avkodad bild och den nedskalade inbäddade bilden (samma motiv) och läggs
//! på hela den avkodade bilden, så att 100 % ser ut som förhandsvisningen men har full upplösning.

/// Steg per kanal i LUT:en (17³ celler). Tätt nog för tonkurvor och filmsimuleringar, glest nog för att varje cell
/// får många bildpunkter från en bild på cirka 256 px.
const N: usize = 17;

pub struct Lut(Vec<[f32; 3]>);

fn idx(r: usize, g: usize, b: usize) -> usize {
    (r * N + g) * N + b
}

/// Trilinjära vikter för ett värde 0–255: (lägre cell, andel mot nästa).
fn cell(v: u8) -> (usize, f32) {
    let x = v as f32 * (N - 1) as f32 / 255.0;
    let i = (x.floor() as usize).min(N - 2);
    (i, x - i as f32)
}

/// Största skillnad mot grannen till höger och nedanför i någon kanal: hög vid kanter.
fn edge(img: &[u8], w: usize, h: usize, i: usize) -> u8 {
    let (x, y) = (i % w, i / w);
    let mut m = 0;
    for j in [(x + 1 < w).then_some(i + 1), (y + 1 < h).then_some(i + w)].into_iter().flatten() {
        for c in 0..3 {
            m = m.max(img[i * 3 + c].abs_diff(img[j * 3 + c]));
        }
    }
    m
}

/// Räknar fram LUT:en från bildpunktspar (src = neutral avkodning, dst = kamerans bild), båda w×h, RGB i följd.
/// Bildpunkter vid kanter räknas inte: där gör en liten förskjutning mellan bilderna att ljust och mörkt blandas
/// (syns annars som mörka prickar runt lampor och andra starka kanter).
pub fn fit(src: &[u8], dst: &[u8], width: usize, height: usize) -> Lut {
    let mut sum = vec![[0f32; 3]; N * N * N];
    let mut w = vec![0f32; N * N * N];
    for (i, (s, d)) in src.chunks_exact(3).zip(dst.chunks_exact(3)).enumerate() {
        if edge(src, width, height, i) > 24 || edge(dst, width, height, i) > 24 {
            continue;
        }
        let ((r, fr), (g, fg), (b, fb)) = (cell(s[0]), cell(s[1]), cell(s[2]));
        for (dr, wr) in [(0, 1.0 - fr), (1, fr)] {
            for (dg, wg) in [(0, 1.0 - fg), (1, fg)] {
                for (db, wb) in [(0, 1.0 - fb), (1, fb)] {
                    let k = idx(r + dr, g + dg, b + db);
                    let ww = wr * wg * wb;
                    w[k] += ww;
                    for c in 0..3 {
                        sum[k][c] += ww * d[c] as f32;
                    }
                }
            }
        }
    }
    // Celler med tillräckligt underlag får medelvärdet; övriga fylls från grannarna, och det som ändå saknas
    // (färger som inte finns i bilden) lämnas som de är.
    let mut lut: Vec<Option<[f32; 3]>> = (0..N * N * N).map(|k| (w[k] > 0.5).then(|| sum[k].map(|v| v / w[k]))).collect();
    for _ in 0..N {
        let prev = lut.clone();
        let mut changed = false;
        for r in 0..N {
            for g in 0..N {
                for b in 0..N {
                    if prev[idx(r, g, b)].is_some() {
                        continue;
                    }
                    let (mut acc, mut n) = ([0f32; 3], 0.0);
                    for (dr, dg, db) in [(-1i32, 0, 0), (1, 0, 0), (0, -1, 0), (0, 1, 0), (0, 0, -1), (0, 0, 1)] {
                        let (rr, gg, bb) = (r as i32 + dr, g as i32 + dg, b as i32 + db);
                        if [rr, gg, bb].iter().all(|v| (0..N as i32).contains(v)) {
                            if let Some(v) = prev[idx(rr as usize, gg as usize, bb as usize)] {
                                for c in 0..3 {
                                    acc[c] += v[c];
                                }
                                n += 1.0;
                            }
                        }
                    }
                    if n > 0.0 {
                        lut[idx(r, g, b)] = Some(acc.map(|v| v / n));
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    let step = 255.0 / (N - 1) as f32;
    let filled: Vec<[f32; 3]> = (0..N * N * N).map(|k| lut[k].unwrap_or([(k / (N * N)) as f32 * step, (k / N % N) as f32 * step, (k % N) as f32 * step])).collect();
    // En lätt utjämning (hälften cellen, hälften grannarna) tar bort enstaka avvikande celler utan att ändra looken.
    let mut out = filled.clone();
    for r in 0..N {
        for g in 0..N {
            for b in 0..N {
                let (mut acc, mut n) = ([0f32; 3], 0.0);
                for (dr, dg, db) in [(-1i32, 0, 0), (1, 0, 0), (0, -1, 0), (0, 1, 0), (0, 0, -1), (0, 0, 1)] {
                    let (rr, gg, bb) = (r as i32 + dr, g as i32 + dg, b as i32 + db);
                    if [rr, gg, bb].iter().all(|v| (0..N as i32).contains(v)) {
                        let v = filled[idx(rr as usize, gg as usize, bb as usize)];
                        for c in 0..3 {
                            acc[c] += v[c];
                        }
                        n += 1.0;
                    }
                }
                let k = idx(r, g, b);
                for c in 0..3 {
                    out[k][c] = 0.5 * filled[k][c] + 0.5 * acc[c] / n;
                }
            }
        }
    }
    Lut(out)
}

/// Lägger LUT:en på RGB-bilden (trilinjär interpolation), fördelat på processorns kärnor.
pub fn apply(lut: &Lut, rgb: &mut [u8]) {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let chunk = (rgb.len() / 3).div_ceil(threads).max(1) * 3;
    std::thread::scope(|s| {
        for part in rgb.chunks_mut(chunk) {
            s.spawn(move || apply_part(lut, part));
        }
    });
}

fn apply_part(lut: &Lut, rgb: &mut [u8]) {
    for p in rgb.chunks_exact_mut(3) {
        let ((r, fr), (g, fg), (b, fb)) = (cell(p[0]), cell(p[1]), cell(p[2]));
        let mut out = [0f32; 3];
        for (dr, wr) in [(0, 1.0 - fr), (1, fr)] {
            for (dg, wg) in [(0, 1.0 - fg), (1, fg)] {
                for (db, wb) in [(0, 1.0 - fb), (1, fb)] {
                    let v = lut.0[idx(r + dr, g + dg, b + db)];
                    let ww = wr * wg * wb;
                    for c in 0..3 {
                        out[c] += ww * v[c];
                    }
                }
            }
        }
        for c in 0..3 {
            p[c] = out[c].round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// Medelvärde över rutor: RGB w×h till tw×th.
pub fn downscale(rgb: &[u8], w: u32, h: u32, tw: u32, th: u32) -> Vec<u8> {
    let mut out = vec![0u8; (tw * th * 3) as usize];
    for ty in 0..th {
        let (y0, y1) = (ty * h / th, ((ty + 1) * h / th).max(ty * h / th + 1));
        for tx in 0..tw {
            let (x0, x1) = (tx * w / tw, ((tx + 1) * w / tw).max(tx * w / tw + 1));
            let mut acc = [0u64; 3];
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = ((y * w + x) * 3) as usize;
                    for c in 0..3 {
                        acc[c] += rgb[i + c] as u64;
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u64;
            let o = ((ty * tw + tx) * 3) as usize;
            for c in 0..3 {
                out[o + c] = (acc[c] / n) as u8;
            }
        }
    }
    out
}

/// Ger den avkodade bilden (rgb, w×h, rättvänd) kamerans look från referensen (rättvänd, valfri storlek).
/// Returnerar false utan att ändra något om bilderna inte har samma format (t.ex. annan beskärning).
pub fn match_look(rgb: &mut [u8], w: u32, h: u32, reference: &[u8], rw: u32, rh: u32) -> bool {
    let (a, b) = (w as f64 / h as f64, rw as f64 / rh as f64);
    if (a - b).abs() / a > 0.03 || rw < 32 || rh < 32 {
        return false;
    }
    let small = downscale(rgb, w, h, rw, rh);
    let lut = fit(&small, reference, rw as usize, rh as usize);
    apply(&lut, rgb);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: u32, h: u32) -> Vec<u8> {
        // Ett motiv med jämna övergångar i alla tre kanalerna (som en riktig bild, inte brus).
        (0..w * h).flat_map(|i| {
            let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
            [(x * 255.0) as u8, (y * 255.0) as u8, (((x + y) * 0.5 * 255.0 + 40.0 * (x * 9.0).sin()) as i32).clamp(0, 255) as u8]
        }).collect()
    }

    fn max_err(a: &[u8], b: &[u8]) -> f32 {
        a.iter().zip(b).map(|(x, y)| (*x as f32 - *y as f32).abs()).sum::<f32>() / a.len() as f32
    }

    #[test]
    fn learns_a_tone_curve_and_saturation_and_applies_it_at_full_size() {
        // "Kameran": mer kontrast (S-kurva) och mättnad. LUT:en lärs på 200×150 och används på 1000×750.
        let look = |p: &[u8]| -> Vec<u8> {
            p.chunks(3).flat_map(|c| {
                let l = (c[0] as f32 + c[1] as f32 + c[2] as f32) / 3.0;
                c.iter().map(move |&v| {
                    let s = l + (v as f32 - l) * 1.4;
                    let t = s / 255.0;
                    (255.0 * (t * t * (3.0 - 2.0 * t))).clamp(0.0, 255.0) as u8
                }).collect::<Vec<_>>()
            }).collect()
        };
        let big = image(1000, 750);
        let reference = look(&downscale(&big, 1000, 750, 200, 150));
        let mut out = big.clone();
        assert!(match_look(&mut out, 1000, 750, &reference, 200, 150));
        let want = look(&big);
        assert!(max_err(&big, &want) > 10.0, "provet ska ha en tydlig skillnad att lära sig");
        assert!(max_err(&out, &want) < 3.0, "medelfel {}", max_err(&out, &want));
    }

    #[test]
    fn black_and_white_reference_gives_black_and_white() {
        let big = image(800, 600);
        let grey: Vec<u8> = downscale(&big, 800, 600, 200, 150).chunks(3).flat_map(|c| [((c[0] as u32 * 3 + c[1] as u32 * 6 + c[2] as u32) / 10) as u8; 3]).collect();
        let mut out = big.clone();
        assert!(match_look(&mut out, 800, 600, &grey, 200, 150));
        let chroma = out.chunks(3).map(|c| c.iter().max().unwrap() - c.iter().min().unwrap()).map(|d| d as f32).sum::<f32>() / (out.len() / 3) as f32;
        assert!(chroma < 4.0, "kvarvarande färg i snitt {chroma}");
    }

    #[test]
    fn different_framing_is_left_alone() {
        let mut out = image(300, 200);
        let before = out.clone();
        assert!(!match_look(&mut out, 300, 200, &image(200, 200), 200, 200));
        assert_eq!(out, before);
    }
}
