//! Läsning av katalogen: tidslinje, kameror och kontroll av importerade filer.
use crate::copy::{self, Buf};
use crate::meta;
use rusqlite::{params, Connection};
use std::path::Path;

pub struct Row {
    pub time: String,
    pub estimated: bool,
    pub camera: String,
    pub name: String,
    pub state: String,
    pub dest: Option<String>,
}

/// Jobbets tidslinje i den dokumenterade ordningen (SPEC 4.3):
/// korrigerad tid → kamerans serienummer → filnamn → katalogens id.
/// Beror bara på metadata, aldrig på i vilken ordning kopieringen blev klar.
pub fn timeline(c: &Connection) -> rusqlite::Result<Vec<Row>> {
    let mut s = c.prepare(
        "SELECT f.capture_ns + c.clock_offset_ms * 1000000 AS t, f.capture_estimated, c.make, c.model, c.serial, f.name, f.state, f.dest_rel
         FROM file f JOIN camera c ON c.id = f.camera_id
         ORDER BY t, c.serial, f.name, f.id",
    )?;
    let rows = s.query_map([], |r| {
        let (make, model, serial): (String, String, String) = (r.get(2)?, r.get(3)?, r.get(4)?);
        Ok(Row {
            time: meta::format_ns(r.get(0)?),
            estimated: r.get(1)?,
            camera: format!("{make} {model} {serial}").trim().to_string(),
            name: r.get(5)?,
            state: r.get(6)?,
            dest: r.get(7)?,
        })
    })?;
    rows.collect()
}

#[derive(Debug, Clone)]
pub struct Photo {
    pub id: i64,
    pub name: String,
    pub time: String,
    pub estimated: bool,
    pub camera: String,
    pub rating: i64,
    pub color: String,
    pub flag: String,
    pub caption: String,
    pub keywords: String,
    pub creator: String,
    pub rights: String,
    /// Fält med XMP-konflikt som användaren behöver lösa.
    pub conflicts: Vec<String>,
    /// Video: längd i ms (0 för bilder) och kodek.
    pub duration_ms: i64,
    pub codec: String,
}

/// Importerade bilder med märkning, i tidslinjens ordning (samma ordning som `items`).
pub fn photos(c: &Connection) -> rusqlite::Result<Vec<Photo>> {
    let mut s = c.prepare(
        "SELECT f.id, f.dest_rel, f.capture_ns + c.clock_offset_ms * 1000000 AS t, f.capture_estimated,
                CASE WHEN c.model LIKE c.make || '%' THEN c.model ELSE trim(c.make || ' ' || c.model) END,
                f.rating, f.color, f.flag, f.caption, f.keywords, f.creator, f.rights,
                (SELECT group_concat(field) FROM xmp_conflict x WHERE x.file_id = f.id), f.duration_ms, f.codec
         FROM file f JOIN camera c ON c.id = f.camera_id
         WHERE f.state = 'committed' ORDER BY t, c.serial, f.name, f.id",
    )?;
    let rows = s.query_map([], |r| {
        Ok(Photo {
            id: r.get(0)?,
            name: r.get(1)?,
            time: meta::format_ns(r.get(2)?),
            estimated: r.get(3)?,
            camera: r.get(4)?,
            rating: r.get(5)?,
            color: r.get(6)?,
            flag: r.get(7)?,
            caption: r.get(8)?,
            keywords: r.get(9)?,
            creator: r.get(10)?,
            rights: r.get(11)?,
            conflicts: r.get::<_, Option<String>>(12)?.map(|s| s.split(',').map(str::to_string).collect()).unwrap_or_default(),
            duration_ms: r.get(13)?,
            codec: r.get(14)?,
        })
    })?;
    rows.collect()
}

/// Sätter bildtext, nyckelord, kreatör eller upphovsrätt på flera bilder. Radbrytningar blir mellanslag
/// (ExifTool tar emot argument radvis).
pub fn set_text(c: &mut Connection, ids: &[i64], field: &str, value: &str) -> Result<usize, String> {
    if !["caption", "keywords", "creator", "rights"].contains(&field) {
        return Err(format!("okänt fält {field}"));
    }
    let value = value.replace(['\r', '\n'], " ");
    let value = if field == "keywords" { normalize_keywords(&value) } else { value.trim().to_string() };
    let tx = c.transaction().map_err(|e| e.to_string())?;
    let mut n = 0;
    for id in ids {
        n += tx
            .execute(&format!("UPDATE file SET {field} = ?1, xmp_dirty = 1 WHERE id = ?2 AND state = 'committed'"), params![value, id])
            .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(n)
}

/// "bröllop;  trappa,,Kyrka " → "bröllop, trappa, Kyrka" (komma eller semikolon skiljer, dubbletter bort).
pub fn normalize_keywords(s: &str) -> String {
    let mut out: Vec<&str> = vec![];
    for k in s.split([',', ';']).map(str::trim).filter(|k| !k.is_empty()) {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(k)) {
            out.push(k);
        }
    }
    out.join(", ")
}

/// Sätter betyg, färg och/eller flagga på flera bilder i en transaktion. `None` = ändra inte.
pub fn set_marks(c: &mut Connection, ids: &[i64], rating: Option<i64>, color: Option<&str>, flag: Option<&str>) -> Result<usize, String> {
    if rating.is_some_and(|r| !(0..=5).contains(&r)) {
        return Err("betyget måste vara 0–5".into());
    }
    if color.is_some_and(|c| !["", "red", "yellow", "green", "blue", "purple"].contains(&c)) {
        return Err("okänd färg".into());
    }
    if flag.is_some_and(|f| !["", "pick", "reject"].contains(&f)) {
        return Err("okänd flagga".into());
    }
    let tx = c.transaction().map_err(|e| e.to_string())?;
    let mut n = 0;
    for id in ids {
        n += tx
            .execute(
                "UPDATE file SET rating = COALESCE(?1, rating), color = COALESCE(?2, color), flag = COALESCE(?3, flag), xmp_dirty = 1 WHERE id = ?4 AND state = 'committed'",
                params![rating, color, flag, id],
            )
            .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(n)
}

/// Importerade filer som förhandsvisningsobjekt, i tidslinjens ordning.
pub fn items(c: &Connection, job: &Path) -> rusqlite::Result<Vec<crate::preview::Item>> {
    let device = crate::volume::identity(job).0;
    let mut s = c.prepare(
        "SELECT f.id, f.dest_rel, f.hash, f.capture_ns + c.clock_offset_ms * 1000000 AS t
         FROM file f JOIN camera c ON c.id = f.camera_id
         WHERE f.state = 'committed' ORDER BY t, c.serial, f.name, f.id",
    )?;
    let rows = s.query_map([], |r| {
        Ok(crate::preview::Item { id: r.get(0)?, path: job.join(r.get::<_, String>(1)?), content: r.get(2)?, device: device.clone() })
    })?;
    rows.collect()
}

pub fn cameras(c: &Connection) -> rusqlite::Result<Vec<(i64, String, i64, i64)>> {
    let mut s = c.prepare(
        "SELECT c.id, trim(c.make || ' ' || c.model || ' ' || c.serial), c.clock_offset_ms, COUNT(f.id)
         FROM camera c LEFT JOIN file f ON f.camera_id = c.id GROUP BY c.id ORDER BY c.id",
    )?;
    let rows = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    rows.collect()
}

/// Klockkorrigering för ett kamerahus i jobbet. Ändrar bara katalogen, aldrig originalen.
pub fn set_offset(c: &Connection, camera: i64, ms: i64) -> rusqlite::Result<usize> {
    c.execute("UPDATE camera SET clock_offset_ms = ?1 WHERE id = ?2", params![ms, camera])
}

/// Läser om varje importerad fil förbi OS-cachen och jämför med katalogens kontrollsumma.
/// Returnerar (kontrollerade, avvikelser med beskrivning).
pub fn verify(c: &Connection, job: &Path) -> rusqlite::Result<(usize, Vec<String>)> {
    let mut s = c.prepare("SELECT dest_rel, hash FROM file WHERE state = 'committed' ORDER BY id")?;
    let rows: Vec<(String, String)> = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    let mut buf = Buf::new();
    let bad = rows
        .iter()
        .filter_map(|(d, h)| match copy::hash_file(&job.join(d), &mut buf, true) {
            Ok((got, _)) if &got == h => None,
            Ok(_) => Some(format!("{d}: kontrollsumman stämmer inte")),
            Err(e) => Some(format!("{d}: {e}")),
        })
        .collect();
    Ok((rows.len(), bad))
}
