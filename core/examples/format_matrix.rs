//! Formatmatrisen (SPEC 5, kriterium 12): kör varje provfil genom import, miniatyr, full upplösning, metadata,
//! märkning och JPEG-export i ett eget tillfälligt jobb och skriver en tabell per fil.
//! `cargo run --release --example format_matrix -- <mapp med provfiler> [rapport.json]`
//! Provfilerna kopieras; mappen ändras inte. Kräver ExifTool, och FFmpeg för HEIC/TIFF/PNG/WebP/AVIF/JPEG XL.
use urval_core::exiftool::ExifTool;
use urval_core::preview::{self, Level};
use urval_core::sched::Io;
use urval_core::{db, export, import, query, xmp};
use std::path::{Path, PathBuf};

/// Resultat per cell: "ok …", "fel: …" eller "–" (gäller inte).
#[derive(serde::Serialize)]
struct Row {
    file: String,
    camera: String,
    import: String,
    thumb: String,
    full: String,
    meta_read: String,
    meta_write: String,
    export: String,
}

fn size(j: &[u8]) -> (u32, u32) {
    let mut i = 2;
    while i + 9 < j.len() {
        let (m, len) = (j[i + 1], u16::from_be_bytes([j[i + 2], j[i + 3]]) as usize);
        if (0xC0..=0xCF).contains(&m) && ![0xC4, 0xC8, 0xCC].contains(&m) {
            return (u16::from_be_bytes([j[i + 7], j[i + 8]]) as u32, u16::from_be_bytes([j[i + 5], j[i + 6]]) as u32);
        }
        i += 2 + len;
    }
    (0, 0)
}

fn cell<T>(r: Result<T, String>, ok: impl FnOnce(T) -> String) -> String {
    match r {
        Ok(v) => ok(v),
        Err(e) => format!("fel: {}", e.lines().next().unwrap_or("").chars().take(80).collect::<String>()),
    }
}

fn exif_value(et: &mut ExifTool, p: &Path, tag: &str) -> String {
    et.run(&["-s3", "-n", &format!("-{tag}"), &p.to_string_lossy()].map(String::from)).map(|o| o.stdout.trim().to_string()).unwrap_or_default()
}

fn one(src: &Path, work: &Path, et: &mut ExifTool) -> Row {
    let name = src.file_name().unwrap().to_string_lossy().into_owned();
    let card = work.join("kort");
    let job = work.join("jobb");
    std::fs::create_dir_all(&card).unwrap();
    std::fs::copy(src, card.join(&name)).unwrap();
    let mut row = Row { file: name.clone(), camera: String::new(), import: String::new(), thumb: "–".into(), full: "–".into(), meta_read: "–".into(), meta_write: "–".into(), export: "–".into() };

    row.import = cell(import::run(&job, &[card.clone()], false, &import::Faults::default()), |r| {
        let s = &r[0];
        if s.committed == 1 { "ok".into() } else { format!("fel: klara {} fel {} kvar {}", s.committed, s.failed, s.remaining) }
    });
    let Ok(mut c) = db::open(&job) else { return row };
    let Some(p) = query::photos(&c).ok().and_then(|v| v.into_iter().next()) else { return row };
    row.camera = p.camera.clone();
    let path = job.join(&p.name);
    let io = Io::none();
    row.thumb = cell(preview::render(&path, Level::Thumb, preview::SCREEN_EDGE, &io), |j| format!("ok {}×{}", size(&j).0, size(&j).1));
    row.full = cell(preview::render(&path, Level::Full, preview::SCREEN_EDGE, &io), |j| {
        let (w, h) = size(&j);
        let raw = j[..32.min(j.len())].windows(preview::RAW_MARK.len()).any(|x| x == preview::RAW_MARK);
        format!("ok {w}×{h}{}", if raw { " RAW-avkodad" } else { "" })
    });
    row.meta_read = {
        let t = exif_value(et, &path, "FileType");
        let tid = if p.estimated { "tid saknas (filens tid)" } else { "tid ur filen" };
        if t.is_empty() { "fel: ExifTool läser inte filen".into() } else { format!("ok {t}, {tid}") }
    };
    row.meta_write = cell(
        (|| {
            query::set_marks(&mut c, &[p.id], Some(3), Some("blue"), None)?;
            xmp::sync(&mut c, &job, et)?;
            let side = job.join(xmp::sidecar_rel(&p.name));
            let in_side = exif_value(et, &side, "XMP-xmp:Rating") == "3";
            let inside = exif_value(et, &path, "XMP-xmp:Rating") == "3";
            Ok::<_, String>((in_side, inside))
        })(),
        |(s, i)| match (s, i) {
            (true, true) => "ok sidecar + inbäddad".into(),
            (true, false) => "ok sidecar".into(),
            _ => "fel: betyget hittades inte".into(),
        },
    );
    let out = work.join("ut");
    row.export = cell(
        (|| {
            let mode = export::Mode::Jpeg { max_edge: 1024, quality: 85, watermark: false };
            let plan = export::plan(&c, &job, &out, &export::Selection::default(), mode)?;
            let r = export::run(&job, &out, &plan, mode, 2, &|_, _| {})?;
            if let Some(e) = r.errors.first() {
                return Err(e.clone());
            }
            let f = std::fs::read_dir(&out).map_err(|e| e.to_string())?.flatten().next().ok_or("ingen fil")?.path();
            Ok((size(&std::fs::read(&f).map_err(|e| e.to_string())?), r.decoded_raw > 0))
        })(),
        |((w, h), raw)| format!("ok JPEG {w}×{h}{}", if raw { " RAW-avkodad" } else { "" }),
    );
    row
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = PathBuf::from(a.get(1).expect("mapp med provfiler"));
    let mut et = ExifTool::start().expect("ExifTool");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    files.sort();
    let mut rows = vec![];
    for (i, f) in files.iter().enumerate() {
        let work = std::env::temp_dir().join(format!("fu-matrix-{}-{i}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);
        rows.push(one(f, &work, &mut et));
        let _ = std::fs::remove_dir_all(&work);
    }
    println!("| Fil | Kamera | Import | Miniatyr | Full upplösning | Metadata läs | Metadata skriv | JPEG-export |\n|---|---|---|---|---|---|---|---|");
    for r in &rows {
        println!("| {} | {} | {} | {} | {} | {} | {} | {} |", r.file, r.camera, r.import, r.thumb, r.full, r.meta_read, r.meta_write, r.export);
    }
    if let Some(out) = a.get(2) {
        std::fs::write(out, serde_json::to_string_pretty(&serde_json::json!({ "os": std::env::consts::OS, "rows": rows })).unwrap()).unwrap();
    }
}
