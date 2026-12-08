//! GPS från en spårlogg (GPX) och ortnamn från koordinaterna, som Photo Mechanics geotaggning.
//! - Spårets tider är UTC; bildens tid är kamerans väggklocka (med kamerans klockkorrigering). `tz_offset_s` är
//!   kamerans tidszon (sekunder öster om UTC), så att UTC = bildens tid − tz_offset_s.
//! - En bild mellan två punkter får en interpolerad position om punkterna ligger högst `max_gap_s` isär; annars den
//!   närmaste punkten om den är högst `max_gap_s` bort. Bilder utanför spåret får ingen position.
//! - Ortnamnen hämtas från OpenStreetMap (Nominatim) och fyller bara tomma fält (stad, region, land, landskod).
use crate::{fields, meta, query};
use rusqlite::{params, Connection};
use std::collections::HashMap;

/// En punkt i spåret: (tid i ns UTC, latitud, longitud).
pub type Point = (i64, f64, f64);

/// Läser punkterna (`trkpt`, och `rtept`/`wpt` med tid) ur en GPX-fil, sorterade på tid.
pub fn parse_gpx(xml: &str) -> Result<Vec<Point>, String> {
    let mut pts = vec![];
    let mut rest = xml;
    while let Some((i, name)) = ["trkpt", "rtept", "wpt"].iter().filter_map(|t| rest.find(&format!("<{t}")).map(|i| (i, *t))).min_by_key(|x| x.0) {
        rest = &rest[i..];
        let head = &rest[..rest.find('>').unwrap_or(rest.len())];
        // Ett självstängande element (`<trkpt …/>`) har ingen tid; annars slutar det vid sin egen sluttagg.
        let el = if head.ends_with('/') { head } else { &rest[..rest.find(&format!("</{name}>")).unwrap_or(rest.len())] };
        let attr = |name: &str| {
            let k = head.find(&format!("{name}=\""))? + name.len() + 2;
            head[k..].split('"').next()?.trim().parse::<f64>().ok()
        };
        let time = el.find("<time>").and_then(|k| el[k + 6..].split("</time>").next()).and_then(parse_time);
        if let (Some(lat), Some(lon), Some(t)) = (attr("lat"), attr("lon"), time) {
            pts.push((t, lat, lon));
        }
        rest = &rest[1..];
    }
    if pts.is_empty() {
        return Err("spårloggen har inga punkter med tid (GPX med trkpt och time)".into());
    }
    pts.sort_by_key(|p| p.0);
    Ok(pts)
}

/// "2026-06-14T10:00:03Z", med delsekunder och/eller tidszon ("+02:00"), som ns UTC.
fn parse_time(s: &str) -> Option<i64> {
    let s = s.trim();
    let n = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let base = meta::civil_ns(n(0, 4)?, n(5, 7)?, n(8, 10)?, n(11, 13)?, n(14, 16)?, n(17, 19)?);
    let mut rest = &s[19..];
    let mut frac = 0i64;
    if let Some(r) = rest.strip_prefix('.') {
        let digits: String = r.chars().take_while(|c| c.is_ascii_digit()).collect();
        frac = format!("{:0<9}", &digits[..digits.len().min(9)]).parse().ok()?;
        rest = &r[digits.len()..];
    }
    let off = match rest.chars().next() {
        Some(sign @ ('+' | '-')) => {
            let (h, m) = (rest.get(1..3)?.parse::<i64>().ok()?, rest.get(4..6).and_then(|m| m.parse::<i64>().ok()).unwrap_or(0));
            (h * 3600 + m * 60) * if sign == '-' { -1 } else { 1 }
        }
        _ => 0,
    };
    Some(base + frac - off * 1_000_000_000)
}

/// Positionen vid tiden `t` (ns UTC) enligt reglerna i modulens beskrivning.
pub fn position(pts: &[Point], t: i64, max_gap_s: i64) -> Option<(f64, f64)> {
    let gap = max_gap_s * 1_000_000_000;
    let i = pts.partition_point(|p| p.0 <= t);
    let (before, after) = (i.checked_sub(1).map(|k| pts[k]), pts.get(i).copied());
    match (before, after) {
        (Some(a), Some(b)) if b.0 - a.0 <= gap => {
            let f = if b.0 == a.0 { 0.0 } else { (t - a.0) as f64 / (b.0 - a.0) as f64 };
            Some((a.1 + (b.1 - a.1) * f, a.2 + (b.2 - a.2) * f))
        }
        _ => [before, after].into_iter().flatten().filter(|p| (p.0 - t).abs() <= gap).min_by_key(|p| (p.0 - t).abs()).map(|p| (p.1, p.2)),
    }
}

/// Koordinat som text, som ExifTool skriver ut den (högst sex decimaler, utan nollor på slutet).
fn coord(v: f64) -> String {
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Sätter GPS på bilderna som spåret täcker. Returnerar (fick position, utanför spåret).
pub fn geotag(c: &mut Connection, ids: &[i64], pts: &[Point], tz_offset_s: i64, max_gap_s: i64) -> Result<(usize, usize), String> {
    let ids = query::with_members(c, ids).map_err(|e| e.to_string())?;
    let tx = c.transaction().map_err(|e| e.to_string())?;
    let (mut tagged, mut outside) = (0, 0);
    for id in ids {
        let Ok(local) = tx.query_row(
            "SELECT f.capture_ns + c.clock_offset_ms * 1000000 FROM file f JOIN camera c ON c.id = f.camera_id WHERE f.id = ?1 AND f.state = 'committed'",
            [id],
            |r| r.get::<_, i64>(0),
        ) else {
            continue;
        };
        match position(pts, local - tz_offset_s * 1_000_000_000, max_gap_s) {
            Some((lat, lon)) => {
                tx.execute("UPDATE file SET gps_lat = ?1, gps_lon = ?2, xmp_dirty = 1 WHERE id = ?3", params![coord(lat), coord(lon), id]).map_err(|e| e.to_string())?;
                tagged += 1;
            }
            None => outside += 1,
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok((tagged, outside))
}

/// Ortnamn för en koordinat: (stad, region, land, landskod).
pub type Place = (String, String, String, String);

/// (region, land, landskod) ur en Nominatim-träff.
fn place(a: &serde_json::Value) -> Place {
    let s = |keys: &[&str]| keys.iter().find_map(|k| a[k].as_str()).unwrap_or_default().to_string();
    (s(&["city", "town", "village", "municipality", "hamlet", "island", "locality"]), s(&["state", "county", "region"]), s(&["country"]), s(&["country_code"]).to_uppercase())
}

/// Orter som heter `name`, som förslag på region och land. Heter ingen träff exakt så visas alla.
/// Träffar med samma region och land slås ihop.
fn matches(name: &str, found: &serde_json::Value) -> Vec<Place> {
    let all: Vec<&serde_json::Value> = found.as_array().into_iter().flatten().collect();
    let exact: Vec<&serde_json::Value> = all.iter().copied().filter(|v| v["name"].as_str().is_some_and(|n| n.to_lowercase() == name.trim().to_lowercase())).collect();
    let mut out: Vec<Place> = vec![];
    for v in if exact.is_empty() { all } else { exact } {
        let mut p = place(&v["address"]);
        p.0 = v["name"].as_str().unwrap_or(&p.0).to_string();
        if !p.2.is_empty() && !out.iter().any(|o| (&o.1, &o.3) == (&p.1, &p.3)) {
            out.push(p);
        }
    }
    out
}

/// Söker en ort hos OpenStreetMap. Nominatims regler förbjuder förslag medan man skriver, så det här
/// anropas bara när fältet är ifyllt och lämnas.
pub fn search(name: &str, lang: &str) -> Result<Vec<Place>, String> {
    let base = std::env::var("FU_NOMINATIM").unwrap_or_else(|_| "https://nominatim.openstreetmap.org".into());
    let mut r = ureq::get(&format!("{base}/search"))
        .query("format", "jsonv2")
        .query("addressdetails", "1")
        .query("limit", "10")
        .query("featureType", "settlement")
        .query("accept-language", lang)
        .query("q", name.trim())
        .header("User-Agent", "Urval/0.1 (fotoprogram)")
        .call()
        .map_err(|e| format!("OpenStreetMap: {e}"))?;
    let v: serde_json::Value = r.body_mut().read_json().map_err(|e| format!("OpenStreetMap: {e}"))?;
    Ok(matches(name, &v))
}

fn nominatim(lat: f64, lon: f64, lang: &str) -> Result<Place, String> {
    let base = std::env::var("FU_NOMINATIM").unwrap_or_else(|_| "https://nominatim.openstreetmap.org".into());
    let url = format!("{base}/reverse?format=jsonv2&zoom=10&lat={lat}&lon={lon}&accept-language={lang}");
    // Nominatims regler: ett namn på programmet i User-Agent och högst ett anrop i sekunden (se `place_names`).
    let mut r = ureq::get(&url).header("User-Agent", "Urval/0.1 (fotoprogram)").call().map_err(|e| format!("OpenStreetMap: {e}"))?;
    let v: serde_json::Value = r.body_mut().read_json().map_err(|e| format!("OpenStreetMap: {e}"))?;
    Ok(place(&v["address"]))
}

/// Fyller tomma ortfält på bilder med GPS. `lookup` gör uppslaget (Nominatim i appen, en fast tabell i testerna).
/// Koordinaterna avrundas till ungefär en kilometer, så att närliggande bilder bara kostar ett uppslag.
pub fn place_names(c: &mut Connection, ids: &[i64], lookup: &mut dyn FnMut(f64, f64) -> Result<Place, String>) -> Result<(usize, Vec<String>), String> {
    let ids = query::with_members(c, ids).map_err(|e| e.to_string())?;
    let mut cache: HashMap<(i64, i64), Place> = HashMap::new();
    let (mut filled, mut errors) = (0, vec![]);
    for id in ids {
        let Ok((lat, lon)) = c.query_row("SELECT gps_lat, gps_lon FROM file WHERE id = ?1 AND state = 'committed'", [id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) else { continue };
        let (Ok(lat), Ok(lon)) = (lat.parse::<f64>(), lon.parse::<f64>()) else { continue };
        let key = ((lat * 100.0).round() as i64, (lon * 100.0).round() as i64);
        let place = match cache.get(&key) {
            Some(p) => p.clone(),
            None => match lookup(lat, lon) {
                Ok(p) => {
                    cache.insert(key, p.clone());
                    p
                }
                Err(e) => {
                    errors.push(e);
                    if errors.len() >= 3 {
                        break; // nätet eller tjänsten fungerar inte; fortsätt inte bild för bild
                    }
                    continue;
                }
            },
        };
        let mut any = false;
        for (k, v) in [("city", &place.0), ("province", &place.1), ("country", &place.2), ("country_code", &place.3)] {
            let cur: String = c.query_row(&format!("SELECT {k} FROM file WHERE id = ?1"), [id], |r| r.get(0)).map_err(|e| e.to_string())?;
            if cur.trim().is_empty() && !v.is_empty() {
                c.execute(&format!("UPDATE file SET {k} = ?1, xmp_dirty = 1 WHERE id = ?2"), params![fields::normalize(k, v), id]).map_err(|e| e.to_string())?;
                any = true;
            }
        }
        filled += any as usize;
    }
    Ok((filled, errors))
}

/// Ortnamn från OpenStreetMap, högst ett uppslag i sekunden.
pub fn openstreetmap(lang: &str) -> impl FnMut(f64, f64) -> Result<Place, String> + '_ {
    let mut last: Option<std::time::Instant> = None;
    move |lat, lon| {
        if let Some(t) = last {
            let wait = std::time::Duration::from_millis(1100).saturating_sub(t.elapsed());
            std::thread::sleep(wait);
        }
        last = Some(std::time::Instant::now());
        nominatim(lat, lon, lang)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GPX: &str = r#"<?xml version="1.0"?><gpx><trk><trkseg>
        <trkpt lat="57.700" lon="11.960"><ele>5</ele><time>2026-06-14T10:00:00Z</time></trkpt>
        <trkpt lat="57.710" lon="11.980"><time>2026-06-14T12:02:00.500+02:00</time></trkpt>
        <trkpt lat="57.800" lon="12.100"><time>2026-06-14T11:00:00Z</time></trkpt>
        <trkpt lat="1" lon="2"></trkpt>
    </trkseg></trk></gpx>"#;

    #[test]
    fn city_suggestions_prefer_exact_names_and_merge_same_region() {
        let found = serde_json::json!([
            {"name": "Berga", "address": {"village": "Berga", "county": "Kalmar län", "country": "Sverige", "country_code": "se"}},
            {"name": "Berga", "address": {"village": "Berga", "county": "Kalmar län", "country": "Sverige", "country_code": "se"}},
            {"name": "Berga", "address": {"town": "Berga", "state": "Catalunya", "country": "Spanien", "country_code": "es"}},
            {"name": "Bergamo", "address": {"city": "Bergamo", "state": "Lombardiet", "country": "Italien", "country_code": "it"}}
        ]);
        let got = matches(" berga ", &found);
        assert_eq!(got, vec![
            ("Berga".into(), "Kalmar län".into(), "Sverige".into(), "SE".into()),
            ("Berga".into(), "Catalunya".into(), "Spanien".into(), "ES".into()),
        ]);
        assert_eq!(matches("Bergam", &found).len(), 3, "ingen exakt: alla visas");
    }

    #[test]
    fn track_points_and_positions() {
        let p = parse_gpx(GPX).unwrap();
        assert_eq!(p.len(), 3, "punkten utan tid hoppas över");
        let t0 = meta::civil_ns(2026, 6, 14, 10, 0, 0);
        assert_eq!(p[1].0, t0 + 120_500_000_000, "tidszon och delsekunder");
        // Mitt emellan de två första punkterna (60 s isär) interpoleras.
        let (lat, lon) = position(&p, t0 + 60_250_000_000, 300).unwrap();
        assert!((lat - 57.705).abs() < 1e-6 && (lon - 11.970).abs() < 1e-6, "{lat} {lon}");
        // Mellan punkt två och tre är det 58 minuter: närmaste punkt om den är inom gränsen, annars inget.
        assert_eq!(position(&p, t0 + 180_000_000_000, 300), Some((57.710, 11.980)));
        assert_eq!(position(&p, t0 + 1_800_000_000_000, 300), None);
        assert_eq!(position(&p, t0 - 400_000_000_000, 300), None, "före spåret");
        assert_eq!(coord(11.98), "11.98");
        assert!(parse_gpx("<gpx></gpx>").is_err());
    }
}
