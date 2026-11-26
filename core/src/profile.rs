//! Mottagarprofiler (SPEC 6.1): vad en mottagare kräver av en leverans – format, storlek, fält som måste vara
//! ifyllda, regler för fältens form, fasta värden och bildtextformel. Profilerna är JSON-filer i
//! `%APPDATA%\se.urval.app\profiles` (eller `FU_PROFILES`) så att de kan redigeras och delas. Förinställningarna
//! skrivs dit första gången och är utgångspunkter: mottagarens aktuella instruktioner gäller före dem.
use crate::export::Mode;
use crate::fields::{self, Ctx};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    pub note: String,
    /// "jpeg" eller "original".
    pub format: String,
    /// Långsida vid JPEG; 0 = full storlek.
    pub max_edge: u32,
    /// Minsta långsida mottagaren tar emot; mindre bilder ger fel.
    pub min_edge: u32,
    pub quality: i32,
    /// Filnamn med bara A–Z, 0–9, `-`, `_` och `.` (å → a, mellanslag → _).
    pub ascii_names: bool,
    /// Vattenmärke (Inställningar > Vattenmärke) på JPEG-bilderna.
    pub watermark: bool,
    /// Fält som måste vara ifyllda.
    pub required: Vec<String>,
    pub rules: Vec<Rule>,
    /// Sätts vid leverans och ersätter katalogens värde; får vara mallar.
    pub fixed: BTreeMap<String, String>,
    /// Bildtextformel vid leverans, t.ex. `{STAD}, {PLATS} - {datum:MMMM D}: {bildtext}`. Tom = bildtexten som den är.
    pub caption_template: String,
    /// Vid omsändning med rättelse: bildtext och specialinstruktioner. `{rättelse}` är det man skriver vid leveransen.
    pub correction_caption: String,
    pub correction_instructions: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Rule {
    pub field: String,
    /// Värdet måste vara ett av dessa.
    pub one_of: Vec<String>,
    /// Form tecken för tecken: `A` = versal A–Z, `9` = siffra, annat måste stå som det är. Längden måste stämma.
    pub shape: String,
    /// Texter som inte får förekomma.
    pub forbid: Vec<String>,
    /// Listfält: regeln gäller varje värde för sig.
    pub each: bool,
    /// "error" stoppar leveransen, "warn" visas bara.
    pub severity: String,
    pub message: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Issue {
    pub file: String,
    pub field: String,
    pub error: bool,
    pub message: String,
}

impl Profile {
    pub fn mode(&self) -> Mode {
        if self.format == "original" {
            Mode::Original
        } else {
            Mode::Jpeg { max_edge: self.max_edge, quality: if self.quality > 0 { self.quality.clamp(1, 100) } else { 90 }, watermark: self.watermark }
        }
    }

    /// Fältens värden som de levereras: fasta värden, bildtextformel och rättelse. `correction` tom = ingen rättelse.
    pub fn apply(&self, ctx: &mut Ctx, correction: &str) -> Result<(), String> {
        ctx.correction = correction.to_string();
        for (k, t) in &self.fixed {
            if fields::get(k).is_none() {
                return Err(format!("profilen {}: okänt fält {k}", self.name));
            }
            let v = fields::normalize(k, &fields::render(t, ctx)?);
            ctx.values.insert(k.clone(), v);
        }
        let set = |key: &str, template: &str, ctx: &mut Ctx| -> Result<(), String> {
            if !template.is_empty() {
                let v = fields::normalize(key, &fields::render(template, ctx)?);
                ctx.values.insert(key.into(), v);
            }
            Ok(())
        };
        set("caption", &self.caption_template, ctx)?;
        if !correction.trim().is_empty() {
            let cap = if self.correction_caption.is_empty() { "CORRECTS {RÄTTELSE}. {bildtext}" } else { &self.correction_caption };
            let ins = if self.correction_instructions.is_empty() { "CORRECTION: {rättelse}. {instruktioner}" } else { &self.correction_instructions };
            set("caption", cap, ctx)?;
            set("instructions", ins, ctx)?;
        }
        Ok(())
    }

    /// Kontrollerar en bilds levererade värden mot profilen och mot IIM:s längdgränser.
    pub fn check(&self, file: &str, values: &BTreeMap<String, String>) -> Vec<Issue> {
        let mut out = vec![];
        let mut push = |field: &str, error: bool, message: String| out.push(Issue { file: file.into(), field: field.into(), error, message });
        let get = |k: &str| values.get(k).map(String::as_str).unwrap_or("");
        for k in &self.required {
            if get(k).trim().is_empty() {
                push(k, true, format!("{} saknas", label(k)));
            }
        }
        for r in &self.rules {
            let v = get(&r.field);
            if v.is_empty() {
                continue;
            }
            let parts: Vec<&str> = if r.each { v.split(", ").collect() } else { vec![v] };
            for p in parts {
                let bad = (!r.one_of.is_empty() && !r.one_of.iter().any(|o| o == p))
                    || (!r.shape.is_empty() && !fits(p, &r.shape))
                    || r.forbid.iter().any(|f| p.contains(f.as_str()));
                if bad {
                    let msg = if r.message.is_empty() { format!("{} har fel form: {p}", label(&r.field)) } else { format!("{}: {p}", r.message) };
                    push(&r.field, r.severity != "warn", msg);
                }
            }
        }
        for f in fields::TEXT_FIELDS.iter().filter(|f| f.iim_max > 0) {
            let v = get(f.key);
            let parts: Vec<&str> = if f.list { v.split(", ").collect() } else { vec![v] };
            if let Some(p) = parts.iter().find(|p| p.len() > f.iim_max) {
                push(f.key, false, format!("{} är {} byte; IPTC (IIM) tar {} och mottagare som läser IIM kapar resten: {}", f.label, p.len(), f.iim_max, short(p)));
            }
        }
        out
    }
}

fn label(k: &str) -> &str {
    fields::get(k).map_or(k, |f| f.label)
}

fn short(s: &str) -> String {
    if s.chars().count() > 40 { format!("{}…", s.chars().take(40).collect::<String>()) } else { s.to_string() }
}

fn fits(v: &str, shape: &str) -> bool {
    v.chars().count() == shape.chars().count()
        && v.chars().zip(shape.chars()).all(|(c, s)| match s {
            'A' => c.is_ascii_uppercase(),
            '9' => c.is_ascii_digit(),
            s => c == s,
        })
}

/// Filnamn med bara ASCII: å/ä → a, ö → o, é → e, mellanslag och annat → _.
pub fn ascii_name(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            'å' | 'ä' | 'à' | 'á' | 'â' => 'a',
            'Å' | 'Ä' | 'À' | 'Á' | 'Â' => 'A',
            'ö' | 'ø' | 'ó' | 'ò' | 'ô' => 'o',
            'Ö' | 'Ø' | 'Ó' | 'Ò' | 'Ô' => 'O',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'É' | 'È' | 'Ê' | 'Ë' => 'E',
            'ü' | 'ú' => 'u',
            'Ü' | 'Ú' => 'U',
            c if c.is_ascii_alphanumeric() || "-_.".contains(c) => c,
            _ => '_',
        })
        .collect()
}

// ---------- lagring ----------

/// `%APPDATA%\se.urval.app\<sub>`, eller miljövariabeln `env` om den är satt (används av testerna).
pub fn config_dir(env: &str, sub: &str) -> PathBuf {
    if let Some(d) = std::env::var_os(env) {
        return d.into();
    }
    let base = std::env::var_os("APPDATA").or_else(|| std::env::var_os("XDG_CONFIG_HOME")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join(crate::legacy::APP_DIR).join(sub)
}

pub fn dir() -> PathBuf {
    config_dir("FU_PROFILES", "profiles")
}

fn file_name(name: &str) -> String {
    format!("{}.json", ascii_name(name))
}

/// Alla profiler, sorterade efter namn. Skriver förinställningarna om mappen saknas.
pub fn list() -> Result<Vec<Profile>, String> {
    let d = dir();
    if !d.exists() {
        std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
        for p in presets() {
            save(&p)?;
        }
    }
    let mut out = vec![];
    for e in std::fs::read_dir(&d).map_err(|e| format!("{}: {e}", d.display()))?.flatten() {
        if e.path().extension().is_some_and(|x| x == "json") {
            let s = std::fs::read_to_string(e.path()).map_err(|er| format!("{}: {er}", e.path().display()))?;
            let p: Profile = serde_json::from_str(&s).map_err(|er| format!("{}: {er}", e.path().display()))?;
            out.push(p);
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(out)
}

pub fn load(name: &str) -> Result<Profile, String> {
    list()?.into_iter().find(|p| p.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("ingen profil heter \"{name}\" (finns i {})", dir().display()))
}

pub fn save(p: &Profile) -> Result<(), String> {
    if p.name.trim().is_empty() {
        return Err("profilen saknar namn".into());
    }
    let d = dir();
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    let path = d.join(file_name(&p.name));
    std::fs::write(&path, serde_json::to_string_pretty(p).unwrap()).map_err(|e| format!("{}: {e}", path.display()))
}

fn rule(field: &str, severity: &str, message: &str) -> Rule {
    Rule { field: field.into(), severity: severity.into(), message: message.into(), ..Default::default() }
}

/// Förinställningar. Getty-profilen följer Gettys bildtextformel för redaktionella bilder; nyhetsbyråprofilen är en
/// allmän AP-stil som ska justeras efter uppdragets instruktioner – ingen av dem är mottagarens officiella specifikation.
pub fn presets() -> Vec<Profile> {
    let caption_rules = || {
        vec![
            Rule { one_of: ["A", "E", "S", "I"].map(String::from).to_vec(), ..rule("category", "error", "Kategori ska vara A (allmänt/nyheter), E (nöje), S (sport) eller I (övrigt)") },
            Rule { shape: "AAA".into(), ..rule("country_code", "error", "Landskod ska vara tre versaler enligt ISO 3166 (SWE, NOR, USA)") },
            Rule { forbid: vec!["©".into()], ..rule("rights", "warn", "Upphovsrättsfältet ska inte innehålla ©-tecknet") },
        ]
    };
    vec![
        Profile {
            name: "Getty Images (redaktionellt)".into(),
            note: "Gettys bildtextformel: STAD, LAND - MÅNAD DAG: Beskrivning. (Photo by Namn/Getty Images). Stäm av mot uppdragets instruktioner.".into(),
            format: "jpeg".into(),
            min_edge: 3000,
            quality: 95,
            ascii_names: true,
            required: ["headline", "caption", "city", "country", "country_code", "creator", "credit", "category"].map(String::from).to_vec(),
            rules: caption_rules(),
            fixed: [("credit", "Getty Images"), ("source", "Getty Images")].map(|(k, v)| (k.to_string(), v.to_string())).into(),
            caption_template: "{STAD}, {PLATS} - {datum:MMMM D}: {bildtext} (Photo by {fotograf}/Getty Images)".into(),
            ..Default::default()
        },
        Profile {
            name: "Nyhetsbyrå (AP-stil)".into(),
            note: "Allmän AP-stil: datumrad med stad i versaler, veckodag och datum, bildbyline (AP Photo/Namn). Justera efter byråns instruktioner.".into(),
            format: "jpeg".into(),
            max_edge: 0,
            min_edge: 2000,
            quality: 90,
            ascii_names: true,
            required: ["caption", "city", "country", "creator", "credit", "object_name"].map(String::from).to_vec(),
            rules: caption_rules(),
            fixed: [("credit", "AP")].map(|(k, v)| (k.to_string(), v.to_string())).into(),
            caption_template: "{STAD}, {LAND} ({ap_datum}) - {bildtext} (AP Photo/{fotograf})".into(),
            correction_caption: "CORRECTS {RÄTTELSE} - {bildtext}".into(),
            correction_instructions: "CORRECTION: {rättelse}. {instruktioner}".into(),
            ..Default::default()
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta;

    fn ctx() -> Ctx {
        let values = [("caption", "Fans firar"), ("city", "Malmö"), ("country", "Sweden"), ("country_code", "SWE"), ("creator", "Åsa Berg"), ("category", "S"), ("headline", "Firande"), ("instructions", "")]
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .into();
        Ctx { values, capture_ns: meta::civil_ns(2026, 6, 13, 21, 0, 0), job: String::new(), file: "IMG_1".into(), ..Default::default() }
    }

    #[test]
    fn getty_formula_fixed_values_and_check() {
        let g = &presets()[0];
        let mut c = ctx();
        g.apply(&mut c, "").unwrap();
        assert_eq!(c.values["caption"], "MALMÖ, SWEDEN - June 13: Fans firar (Photo by Åsa Berg/Getty Images)");
        assert_eq!(c.values["credit"], "Getty Images");
        assert!(g.check("IMG_1.jpg", &c.values).is_empty());

        c.values.insert("category".into(), "SPO".into());
        c.values.insert("country_code".into(), "SE".into());
        c.values.insert("rights".into(), "© Åsa".into());
        c.values.insert("city".into(), String::new());
        let issues = g.check("IMG_1.jpg", &c.values);
        let fields: Vec<(&str, bool)> = issues.iter().map(|i| (i.field.as_str(), i.error)).collect();
        assert_eq!(fields, vec![("city", true), ("category", true), ("country_code", true), ("rights", false)]);
    }

    #[test]
    fn correction_and_iim_length() {
        let ap = &presets()[1];
        let mut c = ctx();
        ap.apply(&mut c, "spelling of name").unwrap();
        assert_eq!(c.values["caption"], "CORRECTS SPELLING OF NAME - MALMÖ, SWEDEN (Saturday, June 13, 2026) - Fans firar (AP Photo/Åsa Berg)");
        assert_eq!(c.values["instructions"], "CORRECTION: spelling of name.");
        c.values.insert("city".into(), "Ö".repeat(20)); // 40 byte i UTF-8
        assert!(ap.check("a", &c.values).iter().any(|i| i.field == "city" && !i.error));
    }

    #[test]
    fn names_and_shapes() {
        assert_eq!(ascii_name("Bröllop på Ön 1.jpg"), "Brollop_pa_On_1.jpg");
        assert!(fits("SWE", "AAA") && !fits("SWEDEN", "AAA") && !fits("swe", "AAA"));
    }
}
