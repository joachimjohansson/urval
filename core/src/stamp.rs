//! Det som ska stå på alla bilder: fotograf, upphovsrätt och förbud mot AI-träning, och en bildtext som sätts
//! ihop av personer, rubrik, ort, land och år. Avstängt tills ett namn är ifyllt. Körs efter XMP-synken, som
//! sedan skriver ändringarna. Andra värden för fotograf och upphovsrätt skrivs över, men antecknas först i
//! `.urval/ersatta-uppgifter.txt`. En bildtext som skrivits för hand rörs aldrig.
use crate::exiftool::ExifTool;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const NO_AI: &str = "DMI-PROHIBITED-AIMLTRAINING";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Tomt = allt här är avstängt.
    pub name: String,
    /// `{år}` är tagningsåret, `{namn}` namnet ovan.
    pub rights: String,
    pub captions: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { name: String::new(), rights: "{år}: {namn}. All rights reserved.".into(), captions: true }
    }
}

pub fn path() -> PathBuf {
    crate::profile::config_dir("FU_STAMP", "upphovsrätt.json")
}

pub fn load() -> Settings {
    std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save(s: &Settings) -> Result<(), String> {
    let p = path();
    let fail = |e: std::io::Error| format!("{}: {e}", p.display());
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(fail)?;
    }
    std::fs::write(&p, serde_json::to_string_pretty(s).map_err(|e| e.to_string())?).map_err(fail)
}

/// "Anna och Bo. Swimrun. Käringön, Sverige, 2016." Delar som saknas utelämnas; bara ett årtal ger ingenting.
pub fn compose(persons: &str, headline: &str, city: &str, country: &str, year: Option<i64>) -> String {
    if [persons, headline, city, country].iter().all(|s| s.trim().is_empty()) {
        return String::new();
    }
    let names: Vec<&str> = persons.split(',').map(str::trim).filter(|n| !n.is_empty()).collect();
    let names = match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} och {last}", rest.join(", ")),
        _ => names.concat(),
    };
    let year = year.map(|y| y.to_string()).unwrap_or_default();
    let place: Vec<&str> = [city.trim(), country.trim(), year.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
    [names.as_str(), headline.trim(), &place.join(", ")]
        .iter()
        .filter(|s| !s.is_empty())
        .map(|s| if s.ends_with(['.', '!', '?']) { s.to_string() } else { format!("{s}.") })
        .collect::<Vec<_>>()
        .join(" ")
}

struct Change {
    id: i64,
    rel: String,
    creator: String,
    rights: String,
    /// (gamla fotografen, gamla upphovsrätten) när de skrivs över.
    old: Option<(String, String)>,
    caption: String,
    caption_auto: String,
    /// creator, rights, caption och caption_auto som de var vid läsningen.
    before: [String; 4],
}

/// Ändrar det som behöver ändras i katalogen och märker filerna för synk. Returnerar antalet.
pub fn apply(c: &mut Connection, job: &Path, s: &Settings, et: &mut ExifTool) -> Result<usize, String> {
    let name = crate::fields::normalize("creator", &s.name);
    if name.is_empty() {
        return Ok(0);
    }
    let text = |e: rusqlite::Error| e.to_string();
    let mut changes = vec![];
    {
        let mut q = c
            .prepare(
                "SELECT f.id, f.dest_rel, f.capture_ns + k.clock_offset_ms * 1000000, f.capture_estimated, f.creator, f.rights, f.data_mining,
                        f.caption, f.caption_auto, f.persons, f.headline, f.city, f.country, x.file_id IS NOT NULL
                 FROM file f JOIN camera k ON k.id = f.camera_id LEFT JOIN xmp_state x ON x.file_id = f.id
                 WHERE f.state = 'committed' AND f.id NOT IN
                       (SELECT file_id FROM xmp_conflict WHERE field IN ('creator', 'rights', 'data_mining', 'caption'))",
            )
            .map_err(text)?;
        let mut rows = q.query([]).map_err(text)?;
        while let Some(r) = rows.next().map_err(text)? {
            let get = |i: usize| r.get::<_, String>(i).map_err(text);
            let rel = get(1)?;
            // En sidecar som synken inte läst än (t.ex. från Lightroom): vänta, annars blir det en konflikt.
            if !r.get::<_, bool>(13).map_err(text)? && job.join(crate::xmp::sidecar_rel(&rel)).exists() {
                continue;
            }
            // Filer som bara finns i molnet (eller saknas) rörs inte: att skriva i dem skulle ladda ner dem.
            if std::fs::metadata(job.join(&rel)).map_or(true, |m| crate::volume::cloud_only(&m)) {
                continue;
            }
            let year = crate::meta::civil(r.get(2).map_err(text)?).0;
            let estimated: bool = r.get(3).map_err(text)?;
            let rights = crate::fields::normalize("rights", &s.rights.replace("{år}", &year.to_string()).replace("{namn}", &name));
            let (old_creator, old_rights, mining, caption, auto) = (get(4)?, get(5)?, get(6)?, get(7)?, get(8)?);
            let (mut new_caption, mut new_auto) = (caption.clone(), auto.clone());
            if s.captions && (caption.is_empty() || caption == auto) {
                // Ett uppskattat år (filens tid) hör inte hemma i en bildtext.
                new_caption = crate::fields::normalize("caption", &compose(&get(9)?, &get(10)?, &get(11)?, &get(12)?, (!estimated).then_some(year)));
                new_auto = new_caption.clone();
            }
            if old_creator == name && old_rights == rights && mining.ends_with(NO_AI) && new_caption == caption && new_auto == auto {
                continue;
            }
            let before = [old_creator.clone(), old_rights.clone(), caption, auto];
            let overwrites = (old_creator != name || old_rights != rights).then(|| (old_creator, old_rights));
            changes.push(Change { id: r.get(0).map_err(text)?, rel, creator: name.clone(), rights, old: overwrites, caption: new_caption, caption_auto: new_auto, before });
        }
    }
    if changes.is_empty() {
        return Ok(0);
    }
    record(job, &changes, et)?;
    let tx = c.transaction().map_err(text)?;
    let mut done = 0;
    for w in &changes {
        // Bara om raden är som när den lästes: det användaren sparat under tiden får inte skrivas över.
        done += tx
            .execute(
                "UPDATE file SET creator = ?1, rights = ?2, data_mining = ?3, caption = ?4, caption_auto = ?5, xmp_dirty = 1
                 WHERE id = ?6 AND creator = ?7 AND rights = ?8 AND caption = ?9 AND caption_auto = ?10",
                params![w.creator, w.rights, NO_AI, w.caption, w.caption_auto, w.id, w.before[0], w.before[1], w.before[2], w.before[3]],
            )
            .map_err(text)?;
    }
    tx.commit().map_err(text)?;
    Ok(done)
}

/// Antecknar det som skrivs över: katalogens värden och de som ligger inbäddade i filerna (som Urval annars
/// inte läser). Går det inte att anteckna ändras ingenting.
fn record(job: &Path, changes: &[Change], et: &mut ExifTool) -> Result<(), String> {
    let overwritten: Vec<&Change> = changes.iter().filter(|w| w.old.is_some()).collect();
    let mut lines = vec![];
    let embedded: HashMap<String, &Change> = overwritten.iter().filter(|w| crate::xmp::embeds(&w.rel)).map(|w| (job.join(&w.rel).to_string_lossy().replace('\\', "/").to_lowercase(), *w)).collect();
    let paths: Vec<String> = overwritten.iter().filter(|w| crate::xmp::embeds(&w.rel)).map(|w| job.join(&w.rel).to_string_lossy().into_owned()).collect();
    for chunk in paths.chunks(50) {
        let mut args: Vec<String> = ["-j", "-sep", ", ", "-G1", "-XMP-dc:Creator", "-XMP-dc:Rights", "-ExifIFD:Photographer", "-IFD0:Artist", "-IFD0:Copyright", "-IPTC:By-line", "-IPTC:CopyrightNotice"].iter().map(|s| s.to_string()).collect();
        args.extend(chunk.iter().cloned());
        let out = et.run(&args).map_err(|e| e.to_string())?;
        let found: serde_json::Value = serde_json::from_str(&out.stdout).map_err(|e| format!("ExifTool-JSON: {e}"))?;
        for o in found.as_array().into_iter().flatten().filter_map(|v| v.as_object()) {
            let source = o.get("SourceFile").and_then(|v| v.as_str()).unwrap_or_default().replace('\\', "/").to_lowercase();
            let Some(w) = embedded.get(&source) else { continue };
            for (tag, v) in o.iter().filter(|(k, _)| *k != "SourceFile") {
                let v = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
                if !v.trim().is_empty() && v != w.creator && v != w.rights {
                    lines.push(format!("{}\t{tag}\t{v}", w.rel));
                }
            }
        }
    }
    for w in overwritten {
        let (creator, rights) = w.old.as_ref().unwrap();
        for (field, old, new) in [("fotograf", creator, &w.creator), ("upphovsrätt", rights, &w.rights)] {
            if !old.is_empty() && old != new {
                lines.push(format!("{}\t{field}\t{old}", w.rel));
            }
        }
    }
    if lines.is_empty() {
        return Ok(());
    }
    let log = job.join(crate::db::CATALOG_DIR).join("ersatta-uppgifter.txt");
    let fail = |e: std::io::Error| format!("{}: {e}", log.display());
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&log).map_err(fail)?;
    for l in lines {
        writeln!(f, "{l}").map_err(fail)?;
    }
    f.sync_all().map_err(fail)
}
