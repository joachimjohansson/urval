//! Textfälten i katalogen och hur de lagras i XMP och i IPTC (IIM), samt mallar med variabler (SPEC 6.1).
//! Ett gemensamt register används av XMP-synken, exporten, mallarna och kontrollen mot mottagarprofiler.
use crate::meta;
use rusqlite::Connection;
use std::collections::BTreeMap;

pub struct TextField {
    /// Kolumn i katalogen.
    pub key: &'static str,
    pub label: &'static str,
    /// Variabelnamn i mallar (svenska).
    pub var: &'static str,
    pub xmp: &'static str,
    /// Nyckeln ExifTool använder i JSON för XMP-taggen.
    pub json: &'static str,
    /// IIM-taggar (och äldre EXIF-taggar som många program läser) som fältet skrivs till vid leverans.
    pub iim: &'static [&'static str],
    /// IIM:s längdgräns i byte (per värde för listor); längre värden kapas av mottagare som läser IIM.
    pub iim_max: usize,
    pub list: bool,
}

const fn f(key: &'static str, label: &'static str, var: &'static str, xmp: &'static str, json: &'static str, iim: &'static [&'static str], iim_max: usize, list: bool) -> TextField {
    TextField { key, label, var, xmp, json, iim, iim_max, list }
}

/// Alla textfält. De fyra första fanns från steg 4; resten är nyhetsfälten från steg 8.
pub const TEXT_FIELDS: &[TextField] = &[
    f("caption", "Bildtext", "bildtext", "XMP-dc:Description", "Description", &["IPTC:Caption-Abstract", "EXIF:ImageDescription"], 2000, false),
    f("keywords", "Nyckelord", "nyckelord", "XMP-dc:Subject", "Subject", &["IPTC:Keywords"], 64, true),
    f("creator", "Fotograf", "fotograf", "XMP-dc:Creator", "Creator", &["IPTC:By-line", "EXIF:Artist"], 32, false),
    f("rights", "Upphovsrätt", "upphovsrätt", "XMP-dc:Rights", "Rights", &["IPTC:CopyrightNotice", "EXIF:Copyright"], 128, false),
    f("headline", "Rubrik", "rubrik", "XMP-photoshop:Headline", "Headline", &["IPTC:Headline"], 256, false),
    f("object_name", "Titel/slug", "titel", "XMP-dc:Title", "Title", &["IPTC:ObjectName"], 64, false),
    f("city", "Stad", "stad", "XMP-photoshop:City", "City", &["IPTC:City"], 32, false),
    f("sublocation", "Platsdetalj", "platsdetalj", "XMP-iptcCore:Location", "Location", &["IPTC:Sub-location"], 32, false),
    // Inte "state": den kolumnen är filens importtillstånd.
    f("province", "Region/delstat", "region", "XMP-photoshop:State", "State", &["IPTC:Province-State"], 32, false),
    f("country", "Land", "land", "XMP-photoshop:Country", "Country", &["IPTC:Country-PrimaryLocationName"], 64, false),
    f("country_code", "Landskod", "landskod", "XMP-iptcCore:CountryCode", "CountryCode", &["IPTC:Country-PrimaryLocationCode"], 3, false),
    f("credit", "Credit", "credit", "XMP-photoshop:Credit", "Credit", &["IPTC:Credit"], 32, false),
    f("source", "Källa (Source)", "källa", "XMP-photoshop:Source", "Source", &["IPTC:Source"], 32, false),
    f("byline_title", "Fotografens titel", "yrkestitel", "XMP-photoshop:AuthorsPosition", "AuthorsPosition", &["IPTC:By-lineTitle"], 32, false),
    f("instructions", "Specialinstruktioner", "instruktioner", "XMP-photoshop:Instructions", "Instructions", &["IPTC:SpecialInstructions"], 256, false),
    f("transmission_ref", "Sändningsreferens", "sändningsref", "XMP-photoshop:TransmissionReference", "TransmissionReference", &["IPTC:OriginalTransmissionReference"], 32, false),
    f("category", "Kategori", "kategori", "XMP-photoshop:Category", "Category", &["IPTC:Category"], 3, false),
    f("supp_categories", "Tilläggskategorier", "tilläggskategorier", "XMP-photoshop:SupplementalCategories", "SupplementalCategories", &["IPTC:SupplementalCategories"], 32, true),
    f("persons", "Personer i bild", "personer", "XMP-iptcExt:PersonInImage", "PersonInImage", &[], 0, true),
    f("event", "Tillfälle", "tillfälle", "XMP-iptcExt:Event", "Event", &[], 0, false),
    // Position i decimalgrader (negativ = söder/väster); `#` som nedan, så att ExifTool tar talet som det är.
    f("gps_lat", "GPS latitud", "latitud", "XMP-exif:GPSLatitude#", "GPSLatitude", &[], 0, false),
    f("gps_lon", "GPS longitud", "longitud", "XMP-exif:GPSLongitude#", "GPSLongitude", &[], 0, false),
    // IPTC PLUS: om bilden får användas för att träna AI. Värdet är koden (t.ex. `DMI-PROHIBITED-AIMLTRAINING`);
    // `#` gör att ExifTool skriver koden som den är i stället för att vänta sig sin engelska beskrivning.
    f("data_mining", "AI-träning (Data Mining)", "datautvinning", "XMP-plus:DataMining#", "DataMining", &[], 0, false),
];

/// Värdena för `data_mining` med svensk text, i den ordning de visas.
pub const DATA_MINING: &[(&str, &str)] = &[
    ("DMI-PROHIBITED-AIMLTRAINING", "Förbjuden för AI-träning"),
    ("DMI-PROHIBITED-GENAIMLTRAINING", "Förbjuden för träning av generativ AI"),
    ("DMI-PROHIBITED-EXCEPTSEARCHENGINEINDEXING", "Förbjuden utom för sökmotorer"),
    ("DMI-PROHIBITED", "Förbjuden"),
    ("DMI-ALLOWED", "Tillåten"),
    ("DMI-UNSPECIFIED", "Inte angiven"),
];

/// Nyhetsfälten (allt utom de fyra ursprungliga).
pub fn news() -> &'static [TextField] {
    &TEXT_FIELDS[4..]
}

pub fn get(key: &str) -> Option<&'static TextField> {
    TEXT_FIELDS.iter().find(|f| f.key == key)
}

/// "a;  b,,c, A" → "a, b, c" (komma eller semikolon skiljer, dubbletter bort utan hänsyn till versaler).
pub fn normalize_list(s: &str) -> String {
    let mut out: Vec<&str> = vec![];
    for k in s.split([',', ';']).map(str::trim).filter(|k| !k.is_empty()) {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(k)) {
            out.push(k);
        }
    }
    out.join(", ")
}

/// Normaliserar ett värde för lagring: listor som "a, b", annat trimmat; radbrytningar blir mellanslag
/// (ExifTool tar emot argument radvis).
pub fn normalize(key: &str, v: &str) -> String {
    let v = v.replace(['\r', '\n'], " ");
    if get(key).is_some_and(|f| f.list) {
        normalize_list(&v)
    } else {
        v.trim().to_string()
    }
}

// ---------- mallar ----------

/// Det en mall kan referera till för en bild.
#[derive(Default)]
pub struct Ctx {
    pub values: BTreeMap<String, String>,
    pub capture_ns: i64,
    pub job: String,
    pub file: String,
    pub camera: String,
    /// Text för rättelse vid omsändning (`{rättelse}`).
    pub correction: String,
    pub serial: String,
    /// Bildfilen, för exponeringsvariablerna; läses först när en mall använder dem.
    pub path: Option<std::path::PathBuf>,
    pub shooting: std::cell::OnceCell<meta::Shooting>,
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
/// AP-stil: Jan., Feb., Aug., Sept., Oct., Nov. och Dec. förkortas med datum; mars–juli skrivs ut.
const AP_MONTHS: [&str; 12] = ["Jan.", "Feb.", "March", "April", "May", "June", "July", "Aug.", "Sept.", "Oct.", "Nov.", "Dec."];
const WEEKDAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

fn weekday(ns: i64) -> &'static str {
    let days = ns.div_euclid(86_400_000_000_000);
    WEEKDAYS[((days + 3).rem_euclid(7)) as usize] // 1970-01-01 var en torsdag
}

/// Datumformat: YYYY, YY, MMMM (engelskt månadsnamn), MMM (AP-förkortning), MM, M, DD, D, dddd (veckodag), hh, mm, ss.
pub fn format_date(ns: i64, fmt: &str) -> String {
    let (y, mo, d, h, mi, s, _) = meta::civil(ns);
    let mut out = String::new();
    let mut rest = fmt;
    while !rest.is_empty() {
        let token = ["YYYY", "MMMM", "dddd", "MMM", "YY", "MM", "DD", "hh", "mm", "ss", "M", "D"].into_iter().find(|t| rest.starts_with(t));
        match token {
            Some(t) => {
                out.push_str(&match t {
                    "YYYY" => format!("{y:04}"),
                    "YY" => format!("{:02}", y % 100),
                    "MMMM" => MONTHS[(mo - 1) as usize].to_string(),
                    "MMM" => AP_MONTHS[(mo - 1) as usize].to_string(),
                    "MM" => format!("{mo:02}"),
                    "M" => mo.to_string(),
                    "DD" => format!("{d:02}"),
                    "D" => d.to_string(),
                    "dddd" => weekday(ns).to_string(),
                    "hh" => format!("{h:02}"),
                    "mm" => format!("{mi:02}"),
                    _ => format!("{s:02}"),
                });
                rest = &rest[t.len()..];
            }
            None => {
                let c = rest.chars().next().unwrap();
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    out
}

/// Fyller i en mall. Variabler: fältens svenska namn (`{bildtext}`, `{stad}`, `{landskod}` …), `{plats}` (region om
/// den finns, annars land), `{datum[:format]}`, `{ap_datum}` ("Saturday, June 14, 2026" i AP-stil), `{tid}`,
/// `{jobb}`, `{fil}`, `{kamera}`, `{serienummer}`, `{rättelse}` och exponeringen: `{iso}`, `{bländare}` (f/2.8),
/// `{slutartid}` (1/250), `{brännvidd}` (85 mm) och `{objektiv}`. Skrivs namnet med versaler (`{STAD}`) blir värdet versalt.
pub fn render(template: &str, c: &Ctx) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let end = rest[i..].find('}').ok_or("mallen har en { utan }")? + i;
        let inner = &rest[i + 1..end];
        let (name, arg) = inner.split_once(':').map_or((inner, None), |(n, a)| (n, Some(a)));
        let upper = name.chars().any(char::is_alphabetic) && name.chars().filter(|c| c.is_alphabetic()).all(char::is_uppercase);
        let lname = name.to_lowercase();
        let value = |key: &str| c.values.get(key).cloned().unwrap_or_default();
        let v = match lname.as_str() {
            "datum" => format_date(c.capture_ns, arg.unwrap_or("YYYY-MM-DD")),
            "tid" => format_date(c.capture_ns, arg.unwrap_or("hh:mm")),
            "ap_datum" => format_date(c.capture_ns, "dddd, MMM D, YYYY"),
            "plats" => Some(value("province")).filter(|s| !s.is_empty()).unwrap_or_else(|| value("country")),
            "jobb" => c.job.clone(),
            "fil" => c.file.clone(),
            "kamera" => c.camera.clone(),
            "rättelse" => c.correction.clone(),
            "serienummer" => c.serial.clone(),
            "iso" | "bländare" | "slutartid" | "brännvidd" | "objektiv" => {
                let s = c.shooting.get_or_init(|| c.path.as_deref().map(meta::shooting).unwrap_or_default());
                match lname.as_str() {
                    "iso" => s.iso.clone(),
                    "bländare" => s.aperture.clone(),
                    "slutartid" => s.shutter.clone(),
                    "brännvidd" => s.focal.clone(),
                    _ => s.lens.clone(),
                }
            }
            other => match TEXT_FIELDS.iter().find(|f| f.var == other || f.key == other) {
                Some(f) => value(f.key),
                None => return Err(format!("okänd variabel {{{name}}}")),
            },
        };
        out.push_str(&if upper { v.to_uppercase() } else { v });
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Mallens sammanhang för en bild i katalogen.
pub fn context(c: &Connection, id: i64, job: &str) -> rusqlite::Result<Ctx> {
    let cols: Vec<&str> = TEXT_FIELDS.iter().map(|f| f.key).collect();
    let sql = format!(
        "SELECT f.capture_ns + c.clock_offset_ms * 1000000, f.dest_rel, trim(c.make || ' ' || c.model), c.serial, {} FROM file f JOIN camera c ON c.id = f.camera_id WHERE f.id = ?1",
        cols.iter().map(|k| format!("f.{k}")).collect::<Vec<_>>().join(", ")
    );
    c.query_row(&sql, [id], |r| {
        let file: String = r.get(1)?;
        let mut values = BTreeMap::new();
        for (i, k) in cols.iter().enumerate() {
            values.insert(k.to_string(), r.get::<_, String>(4 + i)?);
        }
        // Jobbets mapp är katalogens mapps förälder (`<jobb>/.urval/catalog.db`).
        let path = c.path().map(std::path::Path::new).and_then(|p| p.parent()?.parent()).map(|j| j.join(&file));
        Ok(Ctx {
            values,
            capture_ns: r.get(0)?,
            job: job.to_string(),
            file: file.rsplit_once('.').map_or(file.clone(), |(s, _)| s.to_string()),
            camera: r.get(2)?,
            serial: r.get(3)?,
            path,
            ..Default::default()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ctx() -> Ctx {
        let mut values = BTreeMap::new();
        for (k, v) in [("caption", "Brudparet på trappan"), ("city", "Göteborg"), ("country", "Sweden"), ("creator", "Åsa Berg"), ("province", "")] {
            values.insert(k.to_string(), v.to_string());
        }
        Ctx { values, capture_ns: meta::civil_ns(2026, 6, 13, 15, 4, 0), job: "Andersson".into(), file: "IMG_0001".into(), camera: "Canon EOS R5".into(), correction: "spelling of name".into(), ..Default::default() }
    }

    #[test]
    fn variables_dates_and_uppercase() {
        let c = ctx();
        assert_eq!(render("{STAD}, {PLATS} - {datum:MMMM D}: {bildtext} (Photo by {fotograf}/Getty Images)", &c).unwrap(), "GÖTEBORG, SWEDEN - June 13: Brudparet på trappan (Photo by Åsa Berg/Getty Images)");
        assert_eq!(render("{ap_datum}", &c).unwrap(), "Saturday, June 13, 2026");
        assert_eq!(format_date(meta::civil_ns(2026, 9, 1, 8, 5, 0), "dddd, MMM D, YYYY hh:mm"), "Tuesday, Sept. 1, 2026 08:05");
        assert_eq!(render("CORRECTS {rättelse}: {bildtext}", &c).unwrap(), "CORRECTS spelling of name: Brudparet på trappan");
        assert!(render("{finnsinte}", &c).is_err());
        let s = meta::Shooting { iso: "3200".into(), aperture: "f/2.8".into(), shutter: "1/500".into(), focal: "70 mm".into(), lens: "RF70-200mm F2.8 L IS USM".into() };
        let c = Ctx { shooting: s.into(), serial: "123".into(), ..ctx() };
        assert_eq!(render("{brännvidd}, {bländare}, {slutartid}, ISO {iso} ({objektiv}, hus {serienummer})", &c).unwrap(), "70 mm, f/2.8, 1/500, ISO 3200 (RF70-200mm F2.8 L IS USM, hus 123)");
        assert!(render("{stad", &c).is_err());
    }

    #[test]
    fn lists_are_normalized() {
        assert_eq!(normalize("supp_categories", "POL;spo, SPO ,FIN"), "POL, spo, FIN");
        assert_eq!(normalize("caption", "  rad ett\nrad två "), "rad ett rad två");
    }
}
