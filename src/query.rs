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
