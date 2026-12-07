//! Steg 8: nyhetsfält i katalogen och XMP, mallar, mottagarprofiler med kontroll, leverans med full IIM + XMP och rättelse.
use urval_core::exiftool::{self, ExifTool};
use urval_core::preview;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

fn j(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn out(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

struct Job {
    t: Tmp,
    job: PathBuf,
}

impl Job {
    fn fu(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_fu")).args(args).env("FU_PROFILES", self.t.0.join("profiler")).output().unwrap()
    }
    fn ok(&self, args: &[&str]) -> String {
        let o = self.fu(args);
        assert!(o.status.success(), "{args:?}: {}", out(&o));
        out(&o)
    }
    fn mark(&self, name: &str, kv: &[&str]) {
        let mut a = vec!["mark", j(&self.job), name];
        a.extend(kv);
        self.ok(&a);
    }
}

fn job(name: &str) -> Option<Job> {
    if exiftool::find().is_none() {
        eprintln!("ExifTool saknas, testet hoppas över");
        return None;
    }
    let t = Tmp(std::env::temp_dir().join(format!("fu-news-{name}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())));
    let card = t.0.join("kort");
    fs::create_dir_all(&card).unwrap();
    for k in 0..2u8 {
        let rgb: Vec<u8> = (0..3200 * 2000u32).flat_map(|i| [(i % 3200 / 13) as u8, (i / 3200 / 8) as u8, k]).collect();
        fs::write(card.join(format!("Bild ö {k}.JPG")), preview::encode_rgb(&rgb, 3200, 2000, 85).unwrap()).unwrap();
    }
    let job = t.0.join("jobb");
    let o = Command::new(env!("CARGO_BIN_EXE_fu")).args(["import", j(&job), j(&card)]).output().unwrap();
    assert!(o.status.success(), "{}", out(&o));
    Some(Job { t, job })
}

fn read(p: &Path, tags: &[&str]) -> Value {
    let mut et = ExifTool::start().unwrap();
    let mut a: Vec<String> = ["-j", "-sep", ", "].iter().map(|s| s.to_string()).collect();
    a.extend(tags.iter().map(|t| format!("-{t}")));
    a.push(j(p).into());
    serde_json::from_str::<Value>(&et.run(&a).unwrap().stdout).unwrap()[0].clone()
}

#[test]
fn news_fields_sync_both_ways_through_xmp_and_templates_fill_per_image() {
    let Some(w) = job("sync") else { return };
    w.mark("Bild ö 0.JPG", &["city=Malmö", "country=Sweden", "supp_categories=SPO; fot,SPO", "persons=Anna A, Bo B", "event=Skördefest \"2026\" i Åhus"]);
    // Mall: fylls i med bildens egna värden när den sätts.
    w.mark("Bild ö 0.JPG", &["headline={STAD} firar", "object_name={fil}"]);
    w.ok(&["xmp", j(&w.job)]);
    let sc = w.job.join("Bild ö 0.JPG.xmp");
    let x = read(&sc, &["XMP-photoshop:City", "XMP-photoshop:Headline", "XMP-dc:Title", "XMP-photoshop:SupplementalCategories", "XMP-iptcExt:PersonInImage", "XMP-iptcExt:Event"]);
    assert_eq!(x["City"], "Malmö");
    assert_eq!(x["Headline"], "MALMÖ firar");
    assert_eq!(x["Title"], "Bild ö 0");
    assert_eq!(x["SupplementalCategories"], "SPO, fot");
    assert_eq!(x["PersonInImage"], "Anna A, Bo B");
    assert_eq!(x["Event"], "Skördefest \"2026\" i Åhus");

    // Ett annat program ändrar rubriken; synken hämtar in den.
    let mut et = ExifTool::start().unwrap();
    et.run(&["-overwrite_original".into(), "-XMP-photoshop:Headline=Ny rubrik".into(), "-XMP-iptcExt:Event=Vårmarknad".into(), j(&sc).into()]).unwrap();
    w.ok(&["xmp", j(&w.job)]);
    let c = urval_core::db::open(&w.job).unwrap();
    let h: String = c.query_row("SELECT headline FROM file WHERE dest_rel = 'Bild ö 0.JPG'", [], |r| r.get(0)).unwrap();
    assert_eq!(h, "Ny rubrik");
    let e: String = c.query_row("SELECT event FROM file WHERE dest_rel = 'Bild ö 0.JPG'", [], |r| r.get(0)).unwrap();
    assert_eq!(e, "Vårmarknad");

    let o = w.fu(&["mark", j(&w.job), "Bild ö 0.JPG", "headline={okänd}"]);
    assert!(!o.status.success() && out(&o).contains("okänd variabel"), "{}", out(&o));
}

#[test]
fn getty_profile_blocks_incomplete_delivery_then_writes_full_iptc_and_xmp() {
    let Some(w) = job("getty") else { return };
    let dest = w.t.0.join("leverans");
    let p = w.ok(&["profiles", "x"]);
    assert!(p.contains("Getty Images (redaktionellt)") && p.contains("Nyhetsbyrå (AP-stil)"), "{p}");

    w.mark("Bild ö 0.JPG", &["caption=Fans firar på Stortorget.", "city=Malmö", "country=Sweden", "country_code=SE", "creator=Åsa Berg", "category=SPO"]);
    w.mark("Bild ö 1.JPG", &["flag=reject"]);
    let o = w.fu(&["export", j(&w.job), j(&dest), "--not-rejected", "--profile", "getty images (redaktionellt)", "--run"]);
    let s = out(&o);
    assert_eq!(o.status.code(), Some(2), "{s}");
    assert!(s.contains("Rubrik saknas") && s.contains("Landskod") && s.contains("Kategori ska vara"), "{s}");
    assert!(!dest.exists() || fs::read_dir(&dest).unwrap().next().is_none(), "inget får skrivas när kontrollen har fel");

    w.mark("Bild ö 0.JPG", &["headline=Malmö FF vann", "country_code=SWE", "category=S"]);
    let s = w.ok(&["export", j(&w.job), j(&dest), "--not-rejected", "--profile", "Getty Images (redaktionellt)", "--run"]);
    assert!(s.contains("exporterade 1"), "{s}");
    let f = dest.join("Bild_o_0.jpg");
    assert!(f.exists(), "filnamnet ska vara ASCII: {:?}", fs::read_dir(&dest).unwrap().flatten().map(|e| e.file_name()).collect::<Vec<_>>());
    let t = read(&f, &["IPTC:all", "XMP-photoshop:all", "XMP-dc:Description", "XMP-iptcCore:CountryCode", "ImageWidth"]);
    let cap = t["Caption-Abstract"].as_str().unwrap();
    assert!(cap.starts_with("MALMÖ, SWEDEN - ") && cap.ends_with(": Fans firar på Stortorget. (Photo by Åsa Berg/Getty Images)"), "{cap}");
    assert_eq!(t["Description"], cap);
    for (k, v) in [("Headline", "Malmö FF vann"), ("City", "Malmö"), ("Country-PrimaryLocationName", "Sweden"), ("Country-PrimaryLocationCode", "SWE"), ("CountryCode", "SWE"), ("Credit", "Getty Images"), ("Source", "Getty Images"), ("Category", "S"), ("By-line", "Åsa Berg")] {
        assert_eq!(t[k], v, "{k}");
    }
    assert!(t["DateCreated"].as_str().is_some_and(|d| d.len() >= 10), "DateCreated saknas: {t}");
    assert_eq!(t["ImageWidth"], 3200);
    // Katalogen ändras inte av profilens fasta värden och formel.
    let c = urval_core::db::open(&w.job).unwrap();
    let (cap, credit): (String, String) = c.query_row("SELECT caption, credit FROM file WHERE dest_rel = 'Bild ö 0.JPG'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((cap.as_str(), credit.as_str()), ("Fans firar på Stortorget.", ""));
}

#[test]
fn retransmit_with_correction_and_size_floor() {
    let Some(w) = job("corr") else { return };
    w.mark("Bild ö 0.JPG", &["caption=Fans firar.", "city=Malmö", "country=Sweden", "creator=Åsa Berg", "object_name=FOTBOLL", "instructions=Ingen försäljning"]);
    w.mark("Bild ö 1.JPG", &["flag=reject"]);
    let ap = "Nyhetsbyrå (AP-stil)";
    let o = w.fu(&["export", j(&w.job), j(&w.t.0.join("liten")), "--not-rejected", "--profile", ap, "--size", "1200"]);
    assert!(out(&o).contains("mindre än profilens minsta 2000"), "{}", out(&o));

    let dest = w.t.0.join("rattelse");
    w.ok(&["export", j(&w.job), j(&dest), "--not-rejected", "--profile", ap, "--correct", "spelling of city", "--run"]);
    let t = read(&dest.join("Bild_o_0.jpg"), &["IPTC:Caption-Abstract", "IPTC:SpecialInstructions", "IPTC:ObjectName"]);
    let cap = t["Caption-Abstract"].as_str().unwrap();
    assert!(cap.starts_with("CORRECTS SPELLING OF CITY - MALMÖ, SWEDEN (") && cap.ends_with(") - Fans firar. (AP Photo/Åsa Berg)"), "{cap}");
    assert_eq!(t["SpecialInstructions"], "CORRECTION: spelling of city. Ingen försäljning");
    assert_eq!(t["ObjectName"], "FOTBOLL");
}

#[test]
fn persons_are_added_and_removed_without_touching_others() {
    let Some(w) = job("personer") else { return };
    w.mark("Bild ö 0.JPG", &["persons=Bo B"]);
    let mut c = urval_core::db::open(&w.job).unwrap();
    let id: i64 = c.query_row("SELECT id FROM file WHERE dest_rel = 'Bild ö 0.JPG'", [], |r| r.get(0)).unwrap();
    let persons = |c: &urval_core::rusqlite::Connection| c.query_row("SELECT persons, xmp_dirty FROM file WHERE id = ?1", [id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))).unwrap();
    c.execute("UPDATE file SET xmp_dirty = 0", []).unwrap();

    assert_eq!(urval_core::query::edit_persons(&mut c, &[id], Some(" Anna A "), None).unwrap(), 1);
    assert_eq!(persons(&c), ("Bo B, Anna A".to_string(), true));
    c.execute("UPDATE file SET xmp_dirty = 0", []).unwrap();
    assert_eq!(urval_core::query::edit_persons(&mut c, &[id], Some("anna a"), None).unwrap(), 0);
    assert_eq!(persons(&c), ("Bo B, Anna A".to_string(), false));
    urval_core::query::edit_persons(&mut c, &[id], None, Some("bo b")).unwrap();
    assert_eq!(persons(&c).0, "Anna A");
    for bad in ["Ek, Eva", "Ek; Eva", "  "] {
        assert!(urval_core::query::edit_persons(&mut c, &[id], Some(bad), None).is_err(), "{bad}");
    }
    assert_eq!(persons(&c).0, "Anna A");
}

#[cfg(feature = "faces")]
#[test]
fn faces_stay_with_their_image_after_the_name_is_written_into_the_file() {
    use urval_core::faces::{self, Found, Store};
    let Some(w) = job("ansikten") else { return };
    let data = w.t.0.join("ansiktsdata");
    std::env::set_var("FU_FACES_DIR", &data);
    let mut c = urval_core::db::open(&w.job).unwrap();
    let store = Store::open(&w.job).unwrap();
    let todo = store.pending(&c, &w.job).unwrap();
    assert_eq!(todo.len(), 2);
    let found = Found { rect: [0.0; 4], quality: 12.0, yaw: 0.5, embedding: vec![1.0], crop: vec![1] };
    store.put(&todo[0].0, &[found]).unwrap();
    store.put(&todo[1].0, &[]).unwrap();
    let id = store.faces().unwrap()[0].id;
    store.rename(&mut c, &w.job, &[id], "Anna", false).unwrap();
    let hash = |c: &urval_core::rusqlite::Connection| c.query_row("SELECT group_concat(hash) FROM file", [], |r| r.get::<_, String>(0)).unwrap();
    let before = hash(&c);
    w.ok(&["xmp", j(&w.job)]);
    assert_ne!(hash(&c), before, "förutsättningen: namnet bäddas in och filen ändras");

    assert!(store.pending(&c, &w.job).unwrap().is_empty(), "bilden får inte analyseras om");
    let key = store.faces().unwrap()[0].image.clone();
    assert!(faces::photos(&c, &w.job).unwrap().contains_key(&key), "ansiktet har tappat sin bild");
}
