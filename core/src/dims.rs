//! Bildens mått i pixlar (för miniatyrernas detaljrad). Läses lazily med ExifTool och lagras i katalogen.
use crate::exiftool::ExifTool;
use rusqlite::Connection;
use std::path::Path;

/// Läser mått för committed bilder som saknar dem. Ger antalet rader som fick mått.
pub fn fill(c: &Connection, dir: &Path, et: &mut ExifTool) -> Result<usize, String> {
    let rows: Vec<(i64, String)> = c
        .prepare("SELECT id, dest_rel FROM file WHERE state = 'committed' AND width = 0 AND duration_ms = 0 AND dest_rel IS NOT NULL AND lower(dest_rel) NOT LIKE '%.xmp'")
        .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .map_err(|e| e.to_string())?;
    let mut done = 0;
    for chunk in rows.chunks(100) {
        let mut args: Vec<String> = ["-j", "-n", "-ImageSize"].map(String::from).into();
        args.extend(chunk.iter().map(|(_, rel)| dir.join(rel).to_string_lossy().into_owned()));
        let o = et.run(&args).map_err(|e| e.to_string())?;
        let v: serde_json::Value = serde_json::from_str(&o.stdout).unwrap_or_default();
        let list = v.as_array().map(Vec::as_slice).unwrap_or_default();
        if list.len() != chunk.len() {
            continue; // shortcut: en avvikande svarslista hoppas över och prövas vid nästa öppning
        }
        for (obj, (id, _)) in list.iter().zip(chunk) {
            // Composite:ImageSize är bildens egna mått; ImageWidth i en CR2 är förhandsvisningens.
            let size = obj.get("ImageSize").and_then(|x| x.as_str()).unwrap_or_default();
            let mut it = size.split(|c: char| c == ' ' || c == 'x').filter_map(|t| t.parse::<i64>().ok());
            // -1 = ExifTool hittade inga mått; då frågas filen inte om igen.
            let (w, h) = (it.next().unwrap_or(0), it.next().unwrap_or(0));
            let (w, h) = if w > 0 && h > 0 { (w, h) } else { (-1, -1) };
            c.execute("UPDATE file SET width = ?1, height = ?2 WHERE id = ?3", rusqlite::params![w, h, id]).map_err(|e| e.to_string())?;
            done += (w > 0) as usize;
        }
    }
    Ok(done)
}
