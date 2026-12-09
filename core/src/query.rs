//! Läsning av katalogen: tidslinje, kameror och kontroll av importerade filer.
use crate::copy::{self, Buf};
use crate::{fields, meta};
use rusqlite::{params, Connection};
use std::collections::BTreeMap;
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

/// Bild-enheter (t.ex. RAW+JPEG): filer i samma målmapp med samma originalstam, sekund och kameramodell.
/// Serienumret jämförs inte, eftersom Fujis JPEG saknar det, och sekunden räcker, eftersom LibRaw bara ger hela
/// sekunder för RAF/CR3 medan JPEG har delsekunder. Returnerar fil-id → enhetens id, som är den fil som visas:
/// kamerans JPEG om den finns, annars RAW, annars den första. XMP-filer och video ingår inte.
pub fn units(c: &Connection) -> rusqlite::Result<std::collections::HashMap<i64, i64>> {
    use std::collections::HashMap;
    let mut s = c.prepare(
        "SELECT f.id, f.name, f.capture_ns / 1000000000, lower(c.make), lower(c.model), f.dest_rel, f.import_seq FROM file f JOIN camera c ON c.id = f.camera_id
         WHERE f.state = 'committed' AND f.duration_ms = 0 AND lower(f.name) NOT LIKE '%.xmp' ORDER BY f.id",
    )?;
    let rows: Vec<(i64, String, i64, String, String, String, Option<i64>)> = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?.collect::<rusqlite::Result<_>>()?;
    let rank = |name: &str| {
        let p = Path::new(name);
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if ext == "jpg" || ext == "jpeg" { 0 } else if crate::preview::is_raw(p) { 1 } else { 2 }
    };
    let mut groups: HashMap<(Option<i64>, i64, String, String, String, String), Vec<(i64, &str)>> = HashMap::new();
    for (id, name, sec, make, model, dest_rel, seq) in &rows {
        if seq.is_some() {
            groups.entry((*seq, 0, String::new(), String::new(), String::new(), String::new())).or_default().push((*id, name));
            continue;
        }
        let stem = Path::new(name).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        // Adopted nested folders stay separate, while cards imported into the same flat
        // destination can still contribute RAW+JPEG members to one image unit.
        let folder = Path::new(dest_rel).parent().unwrap_or_else(|| Path::new(""));
        let folder = folder.to_string_lossy().replace('\\', "/").to_lowercase();
        groups.entry((None, *sec, stem, make.clone(), model.clone(), folder)).or_default().push((*id, name));
    }
    let mut out = HashMap::new();
    for m in groups.values() {
        let lead = m.iter().min_by_key(|(id, name)| (rank(name), *id)).unwrap().0;
        out.extend(m.iter().map(|(id, _)| (*id, lead)));
    }
    Ok(out)
}

/// Lägger till de andra filerna i varje bild-enhet, så att märkning och export gäller hela enheten.
pub fn with_members(c: &Connection, ids: &[i64]) -> rusqlite::Result<Vec<i64>> {
    let u = units(c)?;
    let leads: std::collections::HashSet<i64> = ids.iter().map(|id| u.get(id).copied().unwrap_or(*id)).collect();
    let mut out: Vec<i64> = u.iter().filter(|(_, l)| leads.contains(l)).map(|(id, _)| *id).chain(ids.iter().copied()).collect();
    out.sort_unstable();
    out.dedup();
    Ok(out)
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
    /// Nyhetsfälten (fields::news), nyckel = kolumn.
    pub news: BTreeMap<String, String>,
    /// Fält med XMP-konflikt som användaren behöver lösa.
    pub conflicts: Vec<String>,
    /// Video: längd i ms (0 för bilder) och kodek.
    pub duration_ms: i64,
    pub codec: String,
    /// Skärpebedömningen, om bilden är bedömd med aktuell version.
    pub sharp: Option<Sharp>,
    /// De andra filerna i bild-enheten (t.ex. `IMG_0001.CR3` bakom `IMG_0001.JPG`); märkning gäller alla.
    pub pair: Vec<String>,
    /// Storleken i byte på filen som visas.
    pub size: i64,
    /// Pixlar (0 tills de lästs).
    pub width: i64,
    pub height: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Sharp {
    pub flagged: bool,
    /// "hög", "medel", "låg" eller tom när bilden inte kunde bedömas.
    pub confidence: String,
    /// Den skarpaste regionen (x, y, bredd, höjd) i andelar av bilden.
    pub region: [f64; 4],
    pub note: String,
}

/// Importerade bilder med märkning, i tidslinjens ordning (samma ordning som `items`).
pub fn photos(c: &Connection) -> rusqlite::Result<Vec<Photo>> {
    let news = fields::news();
    let mut s = c.prepare(&format!(
        "SELECT f.id, f.dest_rel, f.capture_ns + c.clock_offset_ms * 1000000 AS t, f.capture_estimated,
                CASE WHEN c.model LIKE c.make || '%' THEN c.model ELSE trim(c.make || ' ' || c.model) END,
                f.rating, f.color, f.flag, f.caption, f.keywords, f.creator, f.rights,
                (SELECT group_concat(field) FROM xmp_conflict x WHERE x.file_id = f.id), f.duration_ms, f.codec, {},
                s.flagged, s.confidence, s.rx, s.ry, s.rw, s.rh, s.note, f.size, f.width, f.height
         FROM file f JOIN camera c ON c.id = f.camera_id
         LEFT JOIN sharpness s ON s.file_id = f.id AND s.version = {}
         WHERE f.state = 'committed' ORDER BY t, c.serial, f.name, f.id",
        news.iter().map(|f| format!("f.{}", f.key)).collect::<Vec<_>>().join(", "),
        crate::sharp::VERSION
    ))?;
    let sc = 15 + news.len();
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
            news: news.iter().enumerate().map(|(i, f)| Ok((f.key.to_string(), r.get(15 + i)?))).collect::<rusqlite::Result<_>>()?,
            conflicts: r.get::<_, Option<String>>(12)?.map(|s| s.split(',').map(str::to_string).collect()).unwrap_or_default(),
            duration_ms: r.get(13)?,
            codec: r.get(14)?,
            sharp: match r.get::<_, Option<bool>>(sc)? {
                Some(flagged) => Some(Sharp { flagged, confidence: r.get(sc + 1)?, region: [r.get(sc + 2)?, r.get(sc + 3)?, r.get(sc + 4)?, r.get(sc + 5)?], note: r.get(sc + 6)? }),
                None => None,
            },
            pair: vec![],
            size: r.get(sc + 7)?,
            width: r.get::<_, i64>(sc + 8)?.max(0),
            height: r.get::<_, i64>(sc + 9)?.max(0),
        })
    })?;
    // En rad per bild-enhet: den fil som visas, med de andra filernas namn (t.ex. RAW-filen bakom kamerans JPEG).
    let all: Vec<Photo> = rows.collect::<rusqlite::Result<_>>()?;
    let u = units(c)?;
    let names: std::collections::HashMap<i64, String> = all.iter().map(|p| (p.id, p.name.clone())).collect();
    let mut pairs: std::collections::HashMap<i64, Vec<String>> = std::collections::HashMap::new();
    for (id, lead) in &u {
        if id != lead {
            pairs.entry(*lead).or_default().extend(names.get(id).cloned());
        }
    }
    Ok(all
        .into_iter()
        .filter(|p| u.get(&p.id).is_none_or(|l| *l == p.id) && !p.name.to_ascii_lowercase().ends_with(".xmp"))
        .map(|mut p| {
            p.pair = pairs.remove(&p.id).unwrap_or_default();
            p.pair.sort();
            p
        })
        .collect())
}

/// Sätter ett textfält (fields::TEXT_FIELDS) på flera bilder. Innehåller värdet `{` är det en mall som fylls i
/// per bild med bildens egna värden, t.ex. `{STAD}, {land} ({datum:MMMM D})` (`{jobb}` är tom här).
pub fn set_text(c: &mut Connection, ids: &[i64], field: &str, value: &str) -> Result<usize, String> {
    if fields::get(field).is_none() {
        return Err(format!("okänt fält {field}"));
    }
    // Kodersättningar (`\kod\`) byts först, så att en kod kan innehålla mallvariabler.
    let expanded = if value.contains('\\') { crate::codes::expand(value, &crate::codes::parse(&crate::codes::load_text())) } else { value.to_string() };
    let value = expanded.as_str();
    let ids = &with_members(c, ids).map_err(|e| e.to_string())?;
    let tx = c.transaction().map_err(|e| e.to_string())?;
    let mut n = 0;
    for id in ids {
        let v = if value.contains('{') {
            match fields::context(&tx, *id, "") {
                Ok(ctx) => fields::render(value, &ctx)?,
                Err(rusqlite::Error::QueryReturnedNoRows) => continue,
                Err(e) => return Err(e.to_string()),
            }
        } else {
            value.to_string()
        };
        n += tx
            .execute(&format!("UPDATE file SET {field} = ?1, xmp_dirty = 1 WHERE id = ?2 AND state = 'committed'"), params![fields::normalize(field, &v), id])
            .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(n)
}

/// Lägger till och/eller tar bort ett namn bland personerna i bild, utan att röra övriga namn.
/// Returnerar antalet filer som ändrades.
pub fn edit_persons(c: &mut Connection, ids: &[i64], add: Option<&str>, remove: Option<&str>) -> Result<usize, String> {
    let add = add.map(str::trim);
    if add.is_some_and(|n| n.is_empty() || n.contains([',', ';'])) {
        return Err("ett namn får inte vara tomt eller innehålla komma eller semikolon".into());
    }
    let ids = &with_members(c, ids).map_err(|e| e.to_string())?;
    let tx = c.transaction().map_err(|e| e.to_string())?;
    let mut changed = 0;
    for id in ids {
        let Ok(old) = tx.query_row("SELECT persons FROM file WHERE id = ?1 AND state = 'committed'", [id], |r| r.get::<_, String>(0)) else { continue };
        let same = |a: &str, b: &str| a.to_lowercase() == b.trim().to_lowercase();
        let mut names: Vec<&str> = old.split(", ").filter(|n| !n.is_empty() && !remove.is_some_and(|r| same(n, r))).collect();
        if let Some(a) = add.filter(|a| !names.iter().any(|n| same(n, a))) {
            names.push(a);
        }
        let new = fields::normalize("persons", &names.join(", "));
        if new != old {
            changed += tx.execute("UPDATE file SET persons = ?1, xmp_dirty = 1 WHERE id = ?2", params![new, id]).map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(changed)
}

/// Sök och ersätt i textfälten (alla, eller bara `field`) på flera bilder. Returnerar antalet ändrade bilder.
pub fn replace_text(c: &mut Connection, ids: &[i64], field: Option<&str>, find: &str, with: &str, ignore_case: bool) -> Result<usize, String> {
    if find.is_empty() {
        return Err("skriv vad som ska ersättas".into());
    }
    let keys: Vec<&str> = match field {
        Some(f) => vec![fields::get(f).ok_or_else(|| format!("okänt fält {f}"))?.key],
        None => fields::TEXT_FIELDS.iter().filter(|f| !["data_mining", "gps_lat", "gps_lon"].contains(&f.key)).map(|f| f.key).collect(),
    };
    let ids = &with_members(c, ids).map_err(|e| e.to_string())?;
    let tx = c.transaction().map_err(|e| e.to_string())?;
    let mut changed = 0;
    for id in ids {
        let mut any = false;
        for k in &keys {
            let Ok(old) = tx.query_row(&format!("SELECT {k} FROM file WHERE id = ?1 AND state = 'committed'"), [id], |r| r.get::<_, String>(0)) else { continue };
            let new = if ignore_case { replace_ci(&old, find, with) } else { old.replace(find, with) };
            if new != old {
                tx.execute(&format!("UPDATE file SET {k} = ?1, xmp_dirty = 1 WHERE id = ?2"), params![fields::normalize(k, &new), id]).map_err(|e| e.to_string())?;
                any = true;
            }
        }
        changed += any as usize;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(changed)
}

/// Ersätter utan hänsyn till versaler, tecken för tecken (så att t.ex. "Ö" och "ö" räknas som lika).
fn replace_ci(s: &str, find: &str, with: &str) -> String {
    let low = |c: char| c.to_lowercase().next().unwrap_or(c);
    let f: Vec<char> = find.chars().map(low).collect();
    let sc: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < sc.len() {
        if i + f.len() <= sc.len() && sc[i..i + f.len()].iter().map(|&c| low(c)).eq(f.iter().copied()) {
            out.push_str(with);
            i += f.len();
        } else {
            out.push(sc[i]);
            i += 1;
        }
    }
    out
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
    let ids = &with_members(c, ids).map_err(|e| e.to_string())?;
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
        "SELECT f.id, f.dest_rel, COALESCE(f.hash, printf('q%d-%d-%d', f.id, f.size, f.mtime_ns)), f.capture_ns + c.clock_offset_ms * 1000000 AS t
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
    let mut s = c.prepare("SELECT dest_rel, hash FROM file WHERE state = 'committed' AND hash IS NOT NULL ORDER BY id")?;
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

/// Namnen ur ett antal personfält, för namnförslag: varje person en gång, i sin vanligaste stavning, de oftast
/// förekommande först.
pub fn suggestions(values: impl IntoIterator<Item = String>, list: bool) -> Vec<String> {
    let mut seen = BTreeMap::<String, BTreeMap<String, usize>>::new();
    for value in values {
        // Bara listfält delas: en rubrik med komma i är ett enda värde.
        let parts: Vec<&str> = if list { value.split([',', ';']).collect() } else { vec![value.as_str()] };
        for name in parts.into_iter().map(str::trim).filter(|n| !n.is_empty()) {
            *seen.entry(name.to_lowercase()).or_default().entry(name.to_string()).or_default() += 1;
        }
    }
    let mut out: Vec<(usize, String)> = seen
        .into_values()
        .map(|spellings| {
            let total = spellings.values().sum();
            let best = spellings.into_iter().max_by_key(|(_, n)| *n).map(|(s, _)| s).unwrap_or_default();
            (total, best)
        })
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
    out.into_iter().map(|(_, name)| name).collect()
}

#[cfg(test)]
mod person_tests {
    #[test]
    fn names_are_split_counted_and_listed_once_in_the_usual_spelling() {
        let values = ["Anna Ek, Zlatan Ibrahimović", "zlatan ibrahimović", "Zlatan Ibrahimović; Bo", "", "Anna Ek"];
        assert_eq!(super::suggestions(values.map(String::from), true), ["Zlatan Ibrahimović", "Anna Ek", "Bo"]);
        let headlines = ["Stockholm, Sverige", "Vår; höst", "Stockholm, Sverige"];
        assert_eq!(super::suggestions(headlines.map(String::from), false), ["Stockholm, Sverige", "Vår; höst"]);
    }
}
