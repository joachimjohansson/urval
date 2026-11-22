//! Steg 10: live-flöde. En FTP-klient spelar kamera och laddar upp till appens inbyggda server.
use fotourval_core::dest::{self, Destination};
use fotourval_core::live::{self, Config, Event, Forward};
use fotourval_core::{db, exiftool, preview, query, queue};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use suppaftp::FtpStream;

const PW: &str = "kamera-lösen";

fn base() -> &'static PathBuf {
    static B: OnceLock<PathBuf> = OnceLock::new();
    B.get_or_init(|| {
        let b = std::env::temp_dir().join(format!("fu-live-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&b).unwrap();
        // SAFETY: sätts en gång innan något test läser dem.
        unsafe {
            std::env::set_var("FU_DESTINATIONS", b.join("dest"));
            std::env::set_var("FU_OUTBOX", b.join("utkorg"));
            std::env::set_var("FU_PROFILES", b.join("profiler"));
        }
        b
    })
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn photo(k: u8) -> Vec<u8> {
    let rgb: Vec<u8> = (0..900 * 600u32).flat_map(|i| [(i % 900 / 4) as u8, (i / 900 / 3) as u8, k * 50]).collect();
    preview::encode_rgb(&rgb, 900, 600, 90).unwrap()
}

struct Run {
    job: PathBuf,
    port: u16,
    events: Arc<Mutex<Vec<Event>>>,
    _live: live::Live,
}

fn start(name: &str, cfg: Config) -> Option<Run> {
    if exiftool::find().is_none() {
        eprintln!("ExifTool saknas, testet hoppas över");
        return None;
    }
    let job = base().join(name).join("jobb");
    std::fs::create_dir_all(&job).unwrap();
    let port = free_port();
    let cfg = Config { port, ..cfg };
    let events = Arc::new(Mutex::new(vec![]));
    let ev = events.clone();
    let l = live::start(&job, &cfg, PW, Arc::new(move |e| ev.lock().unwrap().push(e))).unwrap();
    Some(Run { job, port, events, _live: l })
}

fn camera(port: u16) -> FtpStream {
    let mut f = FtpStream::connect(("127.0.0.1", port)).unwrap();
    f.login("kamera", PW).unwrap();
    f.transfer_type(suppaftp::types::FileType::Binary).unwrap();
    f
}

fn committed(job: &Path) -> Vec<(String, String)> {
    let c = db::open(job).unwrap();
    let mut s = c.prepare("SELECT dest_rel, creator FROM file WHERE state = 'committed' ORDER BY dest_rel").unwrap();
    s.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
}

fn wait<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let t0 = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(t0.elapsed() < Duration::from_secs(20), "väntade förgäves på {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn camera_uploads_land_in_the_job_verified_and_stamped_but_half_files_never_do() {
    let mut stamp = std::collections::BTreeMap::new();
    stamp.insert("creator".to_string(), "Åsa Berg".to_string());
    stamp.insert("rights".to_string(), "Åsa Berg {datum:YYYY}".to_string());
    let Some(r) = start("ta-emot", Config { stamp, ..Default::default() }) else { return };
    let mut cam = camera(r.port);
    cam.put_file("IMG_0001.JPG", &mut std::io::Cursor::new(photo(1))).unwrap();
    // Kameror som skriver under ett tillfälligt namn och döper om när filen är klar.
    cam.put_file("IMG_0002.tmp", &mut std::io::Cursor::new(photo(2))).unwrap();
    cam.rename("IMG_0002.tmp", "IMG_0002.JPG").unwrap();
    // Avbruten överföring: JPEG utan slutmarkör.
    let half = photo(3);
    cam.put_file("IMG_0003.JPG", &mut std::io::Cursor::new(half[..half.len() / 2].to_vec())).unwrap();

    // Stämpeln sätts direkt efter importen; händelsen Imported kommer först när båda är klara.
    let got = wait("två stämplade bilder i jobbet", || Some(committed(&r.job)).filter(|v| v.len() == 2 && v.iter().all(|g| !g.1.is_empty())));
    assert_eq!(got.iter().map(|g| g.0.as_str()).collect::<Vec<_>>(), ["IMG_0001.JPG", "IMG_0002.JPG"]);
    assert!(got.iter().all(|g| g.1 == "Åsa Berg"), "stämpeln ska fylla i tomma fält: {got:?}");
    assert_eq!(std::fs::read(r.job.join("IMG_0001.JPG")).unwrap(), photo(1));
    assert!(live::ready(&r.job).read_dir().unwrap().next().is_none(), "klar-mappen ska tömmas efter importen");
    assert!(r.events.lock().unwrap().iter().any(|e| matches!(e, Event::Incomplete { name } if name == "IMG_0003.JPG")));

    // Kameran skickar om den avbrutna filen, nu hel, och samma bild en gång till.
    cam.put_file("IMG_0003.JPG", &mut std::io::Cursor::new(photo(3))).unwrap();
    cam.put_file("IMG_0001.JPG", &mut std::io::Cursor::new(photo(1))).unwrap();
    let got = wait("tredje bilden", || Some(committed(&r.job)).filter(|v| v.len() == 3 && v.iter().all(|g| !g.1.is_empty())));
    assert_eq!(got[2].0, "IMG_0003.JPG");
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(committed(&r.job).len(), 3, "samma bild igen ska bli en dubblett, inte en ny bild");
    let c = db::open(&r.job).unwrap();
    let rights: String = c.query_row("SELECT rights FROM file WHERE dest_rel = 'IMG_0003.JPG'", [], |r| r.get(0)).unwrap();
    assert!(rights.starts_with("Åsa Berg 20"), "{rights}");
    let _ = cam.quit();
}

#[test]
fn wrong_password_is_refused() {
    let Some(r) = start("losen", Config::default()) else { return };
    let mut f = FtpStream::connect(("127.0.0.1", r.port)).unwrap();
    assert!(f.login("kamera", "fel").is_err());
    let mut f = FtpStream::connect(("127.0.0.1", r.port)).unwrap();
    assert!(f.login("någon-annan", PW).is_err());
}

#[test]
fn picks_with_caption_are_forwarded_to_the_agency() {
    // Byråns server.
    let agency = base().join("byra");
    std::fs::create_dir_all(&agency).unwrap();
    let aport = free_port();
    let root = agency.clone();
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
    rt.spawn(async move {
        libunftp::ServerBuilder::new(Box::new(move || unftp_sbe_fs::Filesystem::new(root.clone()).unwrap())).passive_ports(43000..=43039).build().unwrap().listen(format!("127.0.0.1:{aport}")).await.unwrap();
    });
    base();
    dest::save(&Destination { name: "Byrå".into(), protocol: "ftp".into(), host: "127.0.0.1".into(), port: aport, user: "foto".into(), remote_dir: "/in".into(), ..Default::default() }).unwrap();
    let forward = Forward { enabled: true, dest: "Byrå".into(), picks: true, require_caption: true, max_edge: 600, ..Default::default() };
    let Some(r) = start("vidare", Config { forward, ..Default::default() }) else { return };
    let mut cam = camera(r.port);
    for k in 1..=2 {
        cam.put_file(format!("IMG_000{k}.JPG"), &mut std::io::Cursor::new(photo(k))).unwrap();
    }
    wait("två bilder", || Some(committed(&r.job)).filter(|v| v.len() == 2));
    let mut c = db::open(&r.job).unwrap();
    let id = |c: &fotourval_core::rusqlite::Connection, n: &str| -> i64 { c.query_row("SELECT id FROM file WHERE dest_rel = ?1", [n], |r| r.get(0)).unwrap() };
    let (a, b) = (id(&c, "IMG_0001.JPG"), id(&c, "IMG_0002.JPG"));
    // Vald men utan bildtext: väntar. Bildtext men inte vald: skickas inte.
    query::set_marks(&mut c, &[a], None, None, Some("pick")).unwrap();
    query::set_text(&mut c, &[b], "caption", "Inte vald").unwrap();
    std::thread::sleep(Duration::from_millis(3000));
    assert!(queue::entries(&c).unwrap().is_empty(), "inget ska köas förrän regeln är uppfylld");
    query::set_text(&mut c, &[a], "caption", "Målet i 89:e minuten").unwrap();
    wait("vidaresändning i kön", || queue::entries(&c).unwrap().into_iter().find(|e| e.file_id == a));
    let rep = queue::run(&r.job, &|_: &Destination| Ok(Some("x".into()))).unwrap();
    assert_eq!(rep.sent, 1, "{:?}", rep.errors);
    assert_eq!(std::fs::read_dir(agency.join("in")).unwrap().count(), 1);
    assert_eq!(queue::entries(&c).unwrap().len(), 1, "bara den valda bilden med bildtext");
    let _ = cam.quit();
    rt.shutdown_background();
}
