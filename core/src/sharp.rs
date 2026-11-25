//! Skärpebedömning (SPEC 9). Körs bara när du har slagit på den, som P6 i schemaläggaren.
//!
//! Bilden (kamerans inbäddade JPEG, roterad som den visas) delas i rutor. För varje ruta jämförs finskalig detalj
//! (Laplace-varians på halv upplösning) med grov kontrast (gradientenergi på kvarts upplösning). Kvoten beror inte på
//! motivets kontrast utan på hur breda kanterna är, alltså på oskärpan. Rutor utan kontrast (himmel, vägg) räknas
//! inte. Bedömningen gäller den **skarpaste rutan**: kort skärpedjup och avsiktlig rörelseoskärpa i en del av bilden
//! ger ingen flagga så länge någon region är skarp. Resultatet är en flagga att granska med säkerhet och region;
//! den ändrar aldrig betyg, val eller avvisning.
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

/// Höjs när analysen ändras, så att gamla resultat räknas om.
pub const VERSION: i64 = 2; // 2: RAW-avkodad bild (L2) när den inbäddade är för liten
/// Rutor längs bildens långsida.
const TILES: usize = 16;
/// Minsta gradientenergi (på 0–255) för att en ruta ska räknas: annars är den för slät för att bedömas.
const MIN_CONTRAST: f32 = 60.0;
/// En riktning i en ruta räknas om dess gradientenergi över brusnivån är minst detta.
const MIN_DIR_CONTRAST: f32 = 2.0;
/// Så mycket oskarpare måste en riktning vara i de flesta rutor för att bilden ska räknas som riktat oskarp.
const DIRECTIONAL: f32 = 1.5;
/// Under den här kvoten i den skarpaste rutan flaggas bilden. Kalibrerad på syntetiska bilder vid arbetsstorleken
/// (`calibrate` i testerna, tre motiv och tre brusnivåer): skarpa 1,05–1,42, oskärpa σ=1 px 0,60–0,76, σ=1,5 px
/// 0,46–0,57, σ=2 px 0,36–0,44. Tröskeln ligger mellan σ=1 (aldrig flaggad) och σ=2 (alltid flaggad).
pub const THRESHOLD: f32 = 0.55;
/// Bilden skalas ner till ungefär den här långsidan före analysen, så att tröskeln betyder samma sak för alla kameror.
const WORK_EDGE: usize = 3000;
/// Bildens långsida under detta: för liten för att bedöma skärpa vid 100 % (t.ex. små inbäddade JPEG).
const MIN_EDGE: u32 = 2000;

#[derive(Debug, Clone, PartialEq)]
pub struct Analysis {
    /// Kvoten i den skarpaste rutan; högre är skarpare. `None` när bilden inte kan bedömas.
    pub score: Option<f32>,
    pub flagged: bool,
    /// "hög", "medel", "låg", eller tom när bilden inte kan bedömas.
    pub confidence: &'static str,
    /// Den skarpaste rutan som (x, y, bredd, höjd) i andelar av bilden.
    pub region: [f32; 4],
    /// Förklaring för gränssnittet.
    pub note: String,
}

fn luma(rgb: &[u8]) -> Vec<f32> {
    rgb.chunks_exact(3).map(|p| 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32).collect()
}

/// Medelvärde över k×k pixlar.
fn shrink(y: &[f32], w: usize, h: usize, k: usize) -> (Vec<f32>, usize, usize) {
    if k <= 1 {
        return (y.to_vec(), w, h);
    }
    let (w2, h2) = (w / k, h / k);
    let mut o = vec![0f32; w2 * h2];
    let n = (k * k) as f32;
    for j in 0..h2 {
        for i in 0..w2 {
            let mut s = 0f32;
            for b in 0..k {
                let row = (j * k + b) * w + i * k;
                s += y[row..row + k].iter().sum::<f32>();
            }
            o[j * w2 + i] = s / n;
        }
    }
    (o, w2, h2)
}

fn half(y: &[f32], w: usize, h: usize) -> (Vec<f32>, usize, usize) {
    let (w2, h2) = (w / 2, h / 2);
    let mut o = vec![0f32; w2 * h2];
    for j in 0..h2 {
        for i in 0..w2 {
            let (a, b) = ((2 * j) * w + 2 * i, (2 * j + 1) * w + 2 * i);
            o[j * w2 + i] = (y[a] + y[a + 1] + y[b] + y[b + 1]) * 0.25;
        }
    }
    (o, w2, h2)
}

/// En ruta i rutnätet på kvartsupplösningen, varje riktning för sig så att rörelseoskärpa åt ett håll syns.
struct Tile {
    /// Varians av andraderivatan i x- och y-led på halv upplösning (fin detalj).
    var: [f32; 2],
    /// Gradientenergi per pixel i x- och y-led på kvarts upplösning (grov kontrast).
    grad: [f32; 2],
    /// x, y, bredd, höjd i Y4.
    rect: [usize; 4],
}

/// Medel av dx² och dy² i rutan [x0, x1) × [y0, y1).
fn energy(y: &[f32], w: usize, x0: usize, y0: usize, x1: usize, y1: usize) -> [f32; 2] {
    let (mut g, mut n) = ([0f64; 2], 0f64);
    for j in y0..y1 {
        for i in x0..x1 {
            let c = y[j * w + i];
            let (dx, dy) = (y[j * w + i + 1] - c, y[(j + 1) * w + i] - c);
            g[0] += (dx * dx) as f64;
            g[1] += (dy * dy) as f64;
            n += 1.0;
        }
    }
    let n = n.max(1.0);
    [(g[0] / n) as f32, (g[1] / n) as f32]
}

fn tiles(y2: &[f32], w2: usize, h2: usize, y4: &[f32], w4: usize, h4: usize) -> Vec<Tile> {
    let t = (w4.max(h4) / TILES).max(8);
    let mut out = vec![];
    for ty in (0..h4.saturating_sub(2)).step_by(t) {
        for tx in (0..w4.saturating_sub(2)).step_by(t) {
            let (x1, y1) = ((tx + t).min(w4 - 1), (ty + t).min(h4 - 1));
            // Halva rutor vid kanten ger för få pixlar för ett säkert värde.
            if (x1 - tx) * 2 < t || (y1 - ty) * 2 < t {
                continue;
            }
            let grad = energy(y4, w4, tx, ty, x1, y1);
            let (a0, b0, a1, b1) = ((2 * tx).max(1), (2 * ty).max(1), (2 * x1).min(w2 - 1), (2 * y1).min(h2 - 1));
            let (mut s, mut s2, mut m) = ([0f64; 2], [0f64; 2], 0f64);
            for j in b0..b1 {
                for i in a0..a1 {
                    let k = j * w2 + i;
                    let l = [(y2[k - 1] + y2[k + 1] - 2.0 * y2[k]) as f64, (y2[k - w2] + y2[k + w2] - 2.0 * y2[k]) as f64];
                    for d in 0..2 {
                        s[d] += l[d];
                        s2[d] += l[d] * l[d];
                    }
                    m += 1.0;
                }
            }
            let var = |d: usize| if m > 1.0 { ((s2[d] / m - (s[d] / m).powi(2)) as f32).max(0.0) } else { 0.0 };
            out.push(Tile { var: [var(0), var(1)], grad, rect: [tx, ty, x1 - tx, y1 - ty] });
        }
    }
    out
}
/// Analyserar en bild i RGB8. `exposure_s` är slutartiden enligt EXIF, om den är känd.
pub fn analyze_rgb(rgb: &[u8], w: u32, h: u32, exposure_s: Option<f64>) -> Analysis {
    let (w, h) = (w as usize, h as usize);
    if w.max(h) < MIN_EDGE as usize {
        return Analysis { score: None, flagged: false, confidence: "", region: [0.0; 4], note: "bilden är för liten för att bedöma skärpan".into() };
    }
    let (y, w, h) = shrink(&luma(rgb), w, h, ((w.max(h) as f32 / WORK_EDGE as f32).round() as usize).max(1));
    let (y2, w2, h2) = half(&y, w, h);
    drop(y);
    let (y4, w4, h4) = half(&y2, w2, h2);
    let ts = tiles(&y2, w2, h2, &y4, w4, h4);
    // Brusnivån: Laplace-variansen i de slätaste rutorna är nästan bara brus, som dras av överallt. Annars ser en
    // brusig men oskarp bild skarp ut.
    // Brusnivån per riktning: detaljen i de slätaste rutorna är nästan bara brus, som dras av överallt. Annars ser
    // en brusig men oskarp bild skarp ut.
    let noise = [0, 1].map(|d| {
        let mut v: Vec<f32> = ts.iter().map(|t| t.var[d]).collect();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v.get(v.len() / 10).copied().unwrap_or(0.0)
    });
    let gnoise = [0, 1].map(|d| {
        let mut v: Vec<f32> = ts.iter().map(|t| t.grad[d]).collect();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v.get(v.len() / 10).copied().unwrap_or(0.0)
    });
    // Varje riktning bedöms för sig: kvoten finns bara där riktningen har struktur över brusnivån (rena vågräta
    // linjer har ingen i x-led).
    let ratios: Vec<([Option<f32>; 2], [usize; 4])> = ts
        .iter()
        .filter(|t| t.grad[0] + t.grad[1] >= MIN_CONTRAST)
        .map(|t| ([0, 1].map(|d| (t.grad[d] - gnoise[d] >= MIN_DIR_CONTRAST).then(|| (t.var[d] - noise[d]).max(0.0).sqrt() / (t.grad[d] - gnoise[d]).sqrt())), t.rect))
        .collect();
    // Riktad oskärpa över hela bilden (skakning, panorering): i rutorna med struktur åt båda hållen är den ena
    // riktningen genomgående oskarpare. Då räknas inte rutor som saknar den riktningen, eftersom kanter parallellt
    // med rörelsen förblir skarpa och annars skulle få en skakad bild att se skarp ut.
    let mut logs: Vec<f32> = ratios.iter().filter_map(|(r, _)| Some((r[0]? / r[1]?).max(1e-3).ln())).collect();
    logs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let blurred_dir = logs.get(logs.len() / 2).and_then(|&m| if m < -DIRECTIONAL.ln() { Some(0) } else if m > DIRECTIONAL.ln() { Some(1) } else { None });
    // Rutan räknas efter sin sämsta riktning.
    let valid: Vec<(f32, [usize; 4])> = ratios
        .iter()
        .filter(|(r, _)| blurred_dir.is_none_or(|d| r[d].is_some()))
        .filter_map(|(r, rect)| r.iter().flatten().copied().reduce(f32::min).map(|s| (s, *rect)))
        .collect();    let unknown = |note: &str| Analysis { score: None, flagged: false, confidence: "", region: [0.0; 4], note: note.into() };
    if valid.len() < 3 {
        return unknown("för lite kontrast i bilden för att bedöma skärpan");
    }
    let best = valid.iter().max_by(|a, b| a.0.partial_cmp(&b.0).unwrap()).unwrap();
    let score = best.0;
    let r = best.1;
    let region = [r[0] as f32 / w4 as f32, r[1] as f32 / h4 as f32, r[2] as f32 / w4 as f32, r[3] as f32 / h4 as f32];
    let flagged = score < THRESHOLD;
    let margin = (THRESHOLD - score).abs() / THRESHOLD;
    let mut level: usize = if margin > 0.3 { 2 } else if margin > 0.12 { 1 } else { 0 };
    let long = exposure_s.is_some_and(|e| e >= 1.0 / 15.0);
    // En lång slutartid kan betyda avsiktlig oskärpa: flaggan blir mindre säker.
    if flagged && long {
        level = level.saturating_sub(1);
    }
    let confidence = ["låg", "medel", "hög"][level];
    let note = match (flagged, long) {
        (false, _) => "skarp region finns".to_string(),
        (true, true) => "ingen skarp region; lång slutartid, kan vara avsiktligt".to_string(),
        (true, false) => "ingen skarp region".to_string(),
    };
    Analysis { score: Some(score), flagged, confidence, region, note }
}

#[cfg(test)]
pub(crate) mod tests {
    /// Deterministiskt brus (xorshift).
    pub struct Rng(pub u64);
    impl Rng {
        pub fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % 10_000) as f32 / 10_000.0
        }
    }

    /// Syntetiskt motiv med kanter och detalj i flera storlekar och kontraster, som gråskala 0–255.
    pub fn scene(w: usize, h: usize, seed: u64) -> Vec<f32> {
        let mut r = Rng(seed);
        let mut y = vec![128f32; w * h];
        for _ in 0..400 {
            let (cx, cy) = (r.next() * w as f32, r.next() * h as f32);
            let size = 4.0 + r.next().powi(3) * w as f32 / 6.0;
            let v = 30.0 + r.next() * 200.0;
            let square = r.next() < 0.5;
            let (x0, x1) = (((cx - size).max(0.0)) as usize, ((cx + size).min(w as f32 - 1.0)) as usize);
            let (y0, y1) = (((cy - size).max(0.0)) as usize, ((cy + size).min(h as f32 - 1.0)) as usize);
            for j in y0..y1 {
                for i in x0..x1 {
                    let (dx, dy) = (i as f32 - cx, j as f32 - cy);
                    if square || dx * dx + dy * dy < size * size {
                        y[j * w + i] = v;
                    }
                }
            }
        }
        y
    }

    /// Gaussisk oskärpa (separabel) med sigma i pixlar; 0 = oförändrad.
    pub fn blur(y: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
        if sigma <= 0.0 {
            return y.to_vec();
        }
        let rad = (sigma * 3.0).ceil() as isize;
        let k: Vec<f32> = (-rad..=rad).map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp()).collect();
        let sum: f32 = k.iter().sum();
        let k: Vec<f32> = k.iter().map(|v| v / sum).collect();
        let pass = |src: &[f32], horiz: bool| -> Vec<f32> {
            let mut o = vec![0f32; w * h];
            for j in 0..h as isize {
                for i in 0..w as isize {
                    let mut a = 0f32;
                    for (n, kv) in k.iter().enumerate() {
                        let d = n as isize - rad;
                        let (x, yy) = if horiz { ((i + d).clamp(0, w as isize - 1), j) } else { (i, (j + d).clamp(0, h as isize - 1)) };
                        a += kv * src[(yy * w as isize + x) as usize];
                    }
                    o[(j * w as isize + i) as usize] = a;
                }
            }
            o
        };
        pass(&pass(y, true), false)
    }

    pub fn rgb(y: &[f32]) -> Vec<u8> {
        y.iter().flat_map(|v| {
            let b = v.round().clamp(0.0, 255.0) as u8;
            [b, b, b]
        }).collect()
    }

    const W: usize = 3000;
    const H: usize = 2000;

    fn noisy(mut y: Vec<f32>, amount: f32, seed: u64) -> Vec<f32> {
        let mut r = Rng(seed);
        for v in &mut y {
            *v += (r.next() - 0.5) * amount;
        }
        y
    }

    fn run(y: &[f32], exposure: Option<f64>) -> super::Analysis {
        super::analyze_rgb(&rgb(y), W as u32, H as u32, exposure)
    }

    /// Rörelseoskärpa: medelvärde över `len` pixlar i x-led.
    fn smear(y: &[f32], len: usize) -> Vec<f32> {
        let mut o = y.to_vec();
        for j in 0..H {
            for i in 0..W {
                let a = i.min(W - len);
                o[j * W + i] = y[j * W + a..j * W + a + len].iter().sum::<f32>() / len as f32;
            }
        }
        o
    }

    #[test]
    fn sharp_is_kept_and_out_of_focus_is_flagged_at_any_noise() {
        let y = scene(W, H, 5);
        for (noise, seed) in [(0.0, 1), (8.0, 2), (18.0, 3)] {
            let a = run(&noisy(y.clone(), noise, seed), None);
            assert!(!a.flagged, "skarp bild flaggad vid brus {noise}: {a:?}");
            let b = run(&noisy(blur(&y, W, H, 3.0), noise, seed), None);
            assert!(b.flagged && b.confidence != "låg", "oskarp bild ska flaggas säkert vid brus {noise}: {b:?}");
        }
    }

    #[test]
    fn low_contrast_sharp_photo_is_not_flagged() {
        let y: Vec<f32> = scene(W, H, 6).iter().map(|v| 100.0 + (v - 128.0) * 0.35).collect();
        let a = run(&noisy(y, 4.0, 9), None);
        assert!(!a.flagged, "{a:?}");
    }

    #[test]
    fn shallow_depth_of_field_counts_the_sharp_region_and_marks_it() {
        // Skarpt motiv i vänstra tredjedelen, resten kraftigt oskarpt.
        let y = scene(W, H, 8);
        let soft = blur(&y, W, H, 5.0);
        let mixed: Vec<f32> = (0..W * H).map(|k| if k % W < W / 3 { y[k] } else { soft[k] }).collect();
        let a = run(&noisy(mixed, 6.0, 4), None);
        assert!(!a.flagged, "{a:?}");
        assert!(a.region[0] + a.region[2] <= 0.4, "den skarpaste regionen ska ligga i vänstra tredjedelen: {:?}", a.region);
    }

    #[test]
    fn panning_with_a_sharp_subject_is_not_flagged_but_camera_shake_is() {
        let y = scene(W, H, 11);
        let streaked = smear(&y, 25);
        // Panorering: bakgrunden utsmetad, motivet (en ruta i mitten) skarpt.
        let pan: Vec<f32> = (0..W * H).map(|k| {
            let (i, j) = (k % W, k / W);
            if (1200..1800).contains(&i) && (700..1300).contains(&j) { y[k] } else { streaked[k] }
        }).collect();
        assert!(!run(&noisy(pan, 6.0, 5), Some(1.0 / 30.0)).flagged);
        let shake = run(&noisy(streaked, 6.0, 5), None);
        assert!(shake.flagged, "skakning över hela bilden ska flaggas: {shake:?}");
    }

    #[test]
    fn sharp_horizontal_lines_are_not_mistaken_for_shake_but_vertical_shake_is_flagged() {
        // Persienner: bara vågräta kanter av olika bredd och kontrast, knivskarpa.
        let mut r = Rng(31);
        let mut rows = vec![0f32; H];
        let mut j = 0;
        while j < H {
            let n = 3 + (r.next() * 40.0) as usize;
            let v = 40.0 + r.next() * 180.0;
            for row in rows.iter_mut().skip(j).take(n) {
                *row = v;
            }
            j += n;
        }
        let blinds: Vec<f32> = (0..W * H).map(|k| rows[k / W]).collect();
        let a = run(&noisy(blinds, 6.0, 8), None);
        assert!(!a.flagged, "skarpa vågräta linjer: {a:?}");
        // Skakning i höjdled.
        let y = scene(W, H, 17);
        let mut v = y.clone();
        for i in 0..W {
            for j in 0..H {
                let a = j.min(H - 25);
                v[j * W + i] = (a..a + 25).map(|jj| y[jj * W + i]).sum::<f32>() / 25.0;
            }
        }
        assert!(run(&noisy(v, 6.0, 9), None).flagged, "skakning i höjdled ska flaggas");
    }

    #[test]
    fn catalog_run_stores_results_shows_them_per_photo_and_evaluates_against_picks() {
        let base = std::env::temp_dir().join(format!("fu-sharp-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let (card, job) = (base.join("kort"), base.join("jobb"));
        std::fs::create_dir_all(&card).unwrap();
        for (k, sigma) in [(0, 0.0), (1, 0.0), (2, 3.5), (3, 3.5)] {
            let y = noisy(blur(&scene(W, H, 40 + k), W, H, sigma), 6.0, k);
            std::fs::write(card.join(format!("IMG_{k:04}.JPG")), crate::preview::encode_rgb(&rgb(&y), W as u32, H as u32, 92).unwrap()).unwrap();
        }
        crate::import::run(&job, std::slice::from_ref(&card), false, &crate::import::Faults::from_env()).unwrap();
        let mut c = crate::db::open(&job).unwrap();
        assert!(!super::enabled(&c), "avstängd tills du slår på den");
        super::set_enabled(&c, true).unwrap();
        assert!(super::enabled(&c));
        assert_eq!(super::pending(&c, &job).unwrap().len(), 4);
        assert_eq!(super::run(&job, &|_, _| {}).unwrap(), 4);
        assert!(super::pending(&c, &job).unwrap().is_empty(), "bedömda bilder görs inte om");
        let photos = crate::query::photos(&c).unwrap();
        let flagged: Vec<(&str, bool)> = photos.iter().map(|p| (p.name.as_str(), p.sharp.as_ref().unwrap().flagged)).collect();
        assert_eq!(flagged, [("IMG_0000.JPG", false), ("IMG_0001.JPG", false), ("IMG_0002.JPG", true), ("IMG_0003.JPG", true)]);
        assert!(photos.iter().all(|p| p.rating == 0 && p.flag.is_empty()), "bedömningen ändrar aldrig märkningen");
        let id = |n: &str| photos.iter().find(|p| p.name == n).unwrap().id;
        crate::query::set_marks(&mut c, &[id("IMG_0000.JPG"), id("IMG_0002.JPG")], None, None, Some("pick")).unwrap();
        crate::query::set_marks(&mut c, &[id("IMG_0003.JPG")], None, None, Some("reject")).unwrap();
        let e = super::evaluate(&c).unwrap();
        assert_eq!((e.kept, e.kept_flagged, e.rejected, e.rejected_flagged, e.unknown), (2, 1, 1, 1, 0));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn long_exposure_lowers_confidence() {
        let y = noisy(blur(&scene(W, H, 13), W, H, 2.5), 6.0, 6);
        let (short, long) = (run(&y, Some(1.0 / 250.0)), run(&y, Some(0.5)));
        assert!(short.flagged && long.flagged);
        let rank = |c: &str| ["låg", "medel", "hög"].iter().position(|x| *x == c).unwrap();
        assert!(rank(long.confidence) < rank(short.confidence), "{short:?} {long:?}");
        assert!(long.note.contains("lång slutartid"));
    }

    #[test]
    fn featureless_or_tiny_images_are_not_judged() {
        let fog = noisy(vec![140.0; W * H], 6.0, 7);
        let a = run(&fog, None);
        assert!(a.score.is_none() && !a.flagged, "{a:?}");
        let small = super::analyze_rgb(&rgb(&scene(1600, 1000, 3)), 1600, 1000, None);
        assert!(small.score.is_none() && small.note.contains("för liten"), "{small:?}");
    }

    #[test]
    fn the_threshold_means_the_same_at_double_resolution() {
        // Samma motiv i dubbel upplösning med dubbelt så bred oskärpa ska bedömas likadant.
        let (w, h) = (6000, 4000);
        let big = scene(w, h, 21);
        let sharp = super::analyze_rgb(&rgb(&big), w as u32, h as u32, None);
        let soft = super::analyze_rgb(&rgb(&blur(&big, w, h, 6.0)), w as u32, h as u32, None);
        assert!(!sharp.flagged && soft.flagged, "{sharp:?} {soft:?}");
    }

    #[test]
    #[ignore]
    fn calibrate() {        let (w, h) = (3000, 2000);
        for seed in [1u64, 7, 42] {
            let y = scene(w, h, seed);
            for noise in [0.0f32, 6.0, 16.0] {
                for s in [0.0, 0.7, 1.0, 1.5, 2.0, 3.0, 4.0] {
                    let mut b = blur(&y, w, h, s);
                    // Sensorbrus, som i riktiga bilder: inget, lågt och högt ISO.
                    let mut r = Rng(seed + 99);
                    for v in &mut b {
                        *v += (r.next() - 0.5) * noise;
                    }
                    let a = super::analyze_rgb(&rgb(&b), w as u32, h as u32, None);
                    println!("seed {seed} brus {noise} sigma {s}: score {:?}", a.score);
                }
            }
        }
    }
}

// ---------- katalogen ----------

pub fn migrate(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS sharpness (
             file_id    INTEGER PRIMARY KEY REFERENCES file(id),
             version    INTEGER NOT NULL,
             score      REAL,
             flagged    INTEGER NOT NULL,
             confidence TEXT NOT NULL,
             rx REAL NOT NULL, ry REAL NOT NULL, rw REAL NOT NULL, rh REAL NOT NULL,
             note       TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS setting (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    )
}

/// Är skärpebedömningen påslagen för jobbet?
pub fn enabled(c: &Connection) -> bool {
    c.query_row("SELECT value FROM setting WHERE key = 'sharpness'", [], |r| r.get::<_, String>(0)).optional().ok().flatten().as_deref() == Some("on")
}

pub fn set_enabled(c: &Connection, on: bool) -> rusqlite::Result<()> {
    c.execute("INSERT INTO setting (key, value) VALUES ('sharpness', ?1) ON CONFLICT (key) DO UPDATE SET value = excluded.value", [if on { "on" } else { "off" }]).map(|_| ())
}

/// Bilder som saknar en aktuell bedömning: (id, sökväg i jobbet).
pub fn pending(c: &Connection, job: &Path) -> rusqlite::Result<Vec<(i64, std::path::PathBuf)>> {
    let mut s = c.prepare(
        "SELECT f.id, f.dest_rel FROM file f LEFT JOIN sharpness s ON s.file_id = f.id
         WHERE f.state = 'committed' AND f.dest_rel IS NOT NULL AND f.duration_ms = 0 AND (s.version IS NULL OR s.version != ?1)
         ORDER BY f.capture_ns",
    )?;
    let rows = s.query_map([VERSION], |r| Ok((r.get::<_, i64>(0)?, job.join(r.get::<_, String>(1)?))))?;
    rows.collect()
}

pub fn store(c: &Connection, id: i64, a: &Analysis) -> rusqlite::Result<()> {
    c.execute(
        "INSERT OR REPLACE INTO sharpness (file_id, version, score, flagged, confidence, rx, ry, rw, rh, note) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![id, VERSION, a.score, a.flagged, a.confidence, a.region[0], a.region[1], a.region[2], a.region[3], a.note],
    )
    .map(|_| ())
}

/// Slutartiden i sekunder ur filens EXIF, om den går att läsa (JPEG och TIFF-baserade RAW).
fn exposure(path: &Path) -> Option<f64> {
    let f = std::fs::File::open(path).ok()?;
    let e = exif::Reader::new().read_from_container(&mut std::io::BufReader::new(f)).ok()?;
    match e.get_field(exif::Tag::ExposureTime, exif::In::PRIMARY)?.value {
        exif::Value::Rational(ref v) if !v.is_empty() => Some(v[0].to_f64()),
        _ => None,
    }
}

/// Analyserar en fil: kamerans inbäddade bild i full storlek, roterad som den visas.
pub fn analyze_file(path: &Path, io: &crate::sched::Io) -> Result<Analysis, String> {
    let jpeg = crate::preview::render(path, crate::preview::Level::Full, crate::preview::SCREEN_EDGE, io)?;
    let (rgb, w, h) = crate::preview::decode_rgb(&jpeg)?;
    Ok(analyze_rgb(&rgb, w, h, exposure(path)))
}

/// Bedömer alla bilder som saknar en aktuell bedömning. `progress(klara, totalt)`.
pub fn run(job: &Path, progress: &dyn Fn(usize, usize)) -> Result<usize, String> {
    let c = crate::db::open(job).map_err(|e| e.to_string())?;
    let todo = pending(&c, job).map_err(|e| e.to_string())?;
    let io = crate::sched::Io::none();
    for (i, (id, p)) in todo.iter().enumerate() {
        progress(i, todo.len());
        let a = analyze_file(p, &io).unwrap_or_else(|e| Analysis { score: None, flagged: false, confidence: "", region: [0.0; 4], note: e });
        store(&c, *id, &a).map_err(|e| e.to_string())?;
    }
    progress(todo.len(), todo.len());
    Ok(todo.len())
}

/// Utvärdering mot dina egna val (SPEC 9): andelen flaggade bland valda bilder och bilder med minst tre stjärnor.
pub struct Eval {
    pub kept: usize,
    pub kept_flagged: usize,
    pub rejected: usize,
    pub rejected_flagged: usize,
    pub unknown: usize,
}

pub fn evaluate(c: &Connection) -> rusqlite::Result<Eval> {
    let q = |sql: &str| c.query_row(sql, [VERSION], |r| r.get::<_, i64>(0)).map(|n| n as usize);
    let base = "FROM file f JOIN sharpness s ON s.file_id = f.id AND s.version = ?1 WHERE f.state = 'committed'";
    Ok(Eval {
        kept: q(&format!("SELECT COUNT(*) {base} AND s.score IS NOT NULL AND (f.flag = 'pick' OR f.rating >= 3)"))?,
        kept_flagged: q(&format!("SELECT COUNT(*) {base} AND s.flagged = 1 AND (f.flag = 'pick' OR f.rating >= 3)"))?,
        rejected: q(&format!("SELECT COUNT(*) {base} AND s.score IS NOT NULL AND f.flag = 'reject'"))?,
        rejected_flagged: q(&format!("SELECT COUNT(*) {base} AND s.flagged = 1 AND f.flag = 'reject'"))?,
        unknown: q(&format!("SELECT COUNT(*) {base} AND s.score IS NULL"))?,
    })
}
