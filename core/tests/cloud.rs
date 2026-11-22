//! Steg 11: S3 och WebDAV mot riktiga servrar i testprocessen (s3s-fs och dav-server). Leverans genom samma kö som
//! FTP/SFTP, fel nyckel som stoppar, och import från molnet som bara hämtar nya filer.
use fotourval_core::dest::{self, Destination};
use fotourval_core::export::{Mode, Selection};
use fotourval_core::{db, exiftool, fetch, preview, queue};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

const KEY: &str = "AKFOTO";
const SECRET: &str = "hemlig-nyckel";

fn base() -> &'static PathBuf {
    static B: OnceLock<PathBuf> = OnceLock::new();
    B.get_or_init(|| {
        let b = std::env::temp_dir().join(format!("fu-cloud-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&b).unwrap();
        // SAFETY: sätts en gång innan något test läser dem.
        unsafe {
            std::env::set_var("FU_DESTINATIONS", b.join("dest"));
            std::env::set_var("FU_OUTBOX", b.join("utkorg"));
        }
        b
    })
}

fn rt() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap())
}

fn listener() -> (std::net::TcpListener, u16) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let p = l.local_addr().unwrap().port();
    (l, p)
}

fn photo(k: u8) -> Vec<u8> {
    let rgb: Vec<u8> = (0..1200 * 800u32).flat_map(|i| [(i % 1200 / 5) as u8, (i / 1200 / 4) as u8, k * 60]).collect();
    preview::encode_rgb(&rgb, 1200, 800, 90).unwrap()
}

/// Jobb med tre importerade bilder, eller None om ExifTool saknas.
fn job(name: &str) -> Option<PathBuf> {
    if exiftool::find().is_none() {
        eprintln!("ExifTool saknas, testet hoppas över");
        return None;
    }
    let t = base().join(name);
    let card = t.join("kort");
    std::fs::create_dir_all(&card).unwrap();
    for k in 0..3u8 {
        std::fs::write(card.join(format!("IMG_{k:04}.JPG")), photo(k)).unwrap();
    }
    let job = t.join("jobb");
    let o = Command::new(env!("CARGO_BIN_EXE_fu")).args(["import", job.to_str().unwrap(), card.to_str().unwrap()]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    Some(job)
}

fn send(job: &Path, d: &Destination, resend: bool) -> queue::Enqueued {
    let mut c = db::open(job).unwrap();
    let r = queue::Request { dest: d, sel: Selection::default(), mode: Mode::Jpeg { max_edge: 600, quality: 80 }, profile: None, correction: "", resend };
    queue::enqueue(&mut c, job, &r, &|_, _| {}).unwrap()
}

fn files(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    v
}

fn committed(job: &Path) -> Vec<String> {
    let c = db::open(job).unwrap();
    let mut s = c.prepare("SELECT dest_rel FROM file WHERE state = 'committed' ORDER BY dest_rel").unwrap();
    s.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
}

// ---------- WebDAV-server med Basic-inloggning ----------

fn dav_server(root: &Path) -> u16 {
    use base64::Engine;
    std::fs::create_dir_all(root).unwrap();
    let (l, port) = listener();
    let dav = dav_server::DavHandler::builder().filesystem(dav_server::localfs::LocalFs::new(root, false, false, false)).locksystem(dav_server::fakels::FakeLs::new()).strip_prefix("/dav").build_handler();
    let want = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("foto:{SECRET}")));
    rt().spawn(async move {
        let l = tokio::net::TcpListener::from_std(l).unwrap();
        loop {
            let (s, _) = l.accept().await.unwrap();
            let (dav, want) = (dav.clone(), want.clone());
            tokio::spawn(async move {
                let svc = hyper::service::service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                    let (dav, want) = (dav.clone(), want.clone());
                    async move {
                        if req.headers().get("authorization").and_then(|v| v.to_str().ok()) != Some(want.as_str()) {
                            let mut r = hyper::Response::new(dav_server::body::Body::from("ingen åtkomst".to_string()));
                            *r.status_mut() = hyper::StatusCode::UNAUTHORIZED;
                            return Ok::<_, std::convert::Infallible>(r);
                        }
                        Ok(dav.handle(req).await)
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new().serve_connection(hyper_util::rt::TokioIo::new(s), svc).await;
            });
        }
    });
    port
}

// ---------- S3-server ----------

fn s3_server(root: &Path, bucket: &str) -> u16 {
    std::fs::create_dir_all(root.join(bucket)).unwrap();
    let (l, port) = listener();
    let mut b = s3s::service::S3ServiceBuilder::new(s3s_fs::FileSystem::new(root).unwrap());
    b.set_auth(s3s::auth::SimpleAuth::from_single(KEY, SECRET));
    let svc = b.build();
    rt().spawn(async move {
        let l = tokio::net::TcpListener::from_std(l).unwrap();
        loop {
            let (s, _) = l.accept().await.unwrap();
            let svc = svc.clone();
            tokio::spawn(async move {
                let _ = hyper::server::conn::http1::Builder::new().serve_connection(hyper_util::rt::TokioIo::new(s), svc).await;
            });
        }
    });
    port
}

fn dav_dest(name: &str, port: u16, remote_dir: &str) -> Destination {
    let d = Destination { name: name.into(), protocol: "webdav".into(), host: format!("http://127.0.0.1:{port}/dav"), user: "foto".into(), remote_dir: remote_dir.into(), ..Default::default() };
    dest::save(&d).unwrap();
    d
}

fn s3_dest(name: &str, port: u16, bucket: &str, remote_dir: &str) -> Destination {
    let d = Destination { name: name.into(), protocol: "s3".into(), host: format!("http://127.0.0.1:{port}"), bucket: bucket.into(), region: "us-east-1".into(), user: KEY.into(), remote_dir: remote_dir.into(), ..Default::default() };
    dest::save(&d).unwrap();
    d
}

fn secret(_: &Destination) -> Result<Option<String>, String> {
    Ok(Some(SECRET.into()))
}

#[test]
fn webdav_delivers_with_temp_name_and_never_twice() {
    let Some(job) = job("dav") else { return };
    let root = base().join("dav-root");
    let d = dav_dest("Nextcloud", dav_server(&root), "Leveranser/{jobb}");
    assert_eq!(send(&job, &d, false).queued, 3);
    let r = queue::run(&job, &secret).unwrap();
    assert_eq!((r.sent, r.failed), (3, 0), "{:?}", r.errors);
    let dir = root.join("Leveranser").join("jobb");
    assert_eq!(files(&dir), ["IMG_0000.jpg", "IMG_0001.jpg", "IMG_0002.jpg"], "inga .part-filer får finnas kvar");
    assert!(image_ok(&dir.join("IMG_0001.jpg")));
    let e = send(&job, &d, false);
    assert_eq!((e.queued, e.skipped.len()), (0, 3));
    // Omsändning ersätter filen på servern.
    std::fs::write(dir.join("IMG_0001.jpg"), b"gammal").unwrap();
    assert_eq!(send(&job, &d, true).queued, 3);
    let r = queue::run(&job, &secret).unwrap();
    assert_eq!(r.sent, 3, "{:?}", r.errors);
    assert!(image_ok(&dir.join("IMG_0001.jpg")));
}

fn image_ok(p: &Path) -> bool {
    std::fs::read(p).is_ok_and(|b| b.starts_with(&[0xFF, 0xD8]) && b.ends_with(&[0xFF, 0xD9]))
}

#[test]
fn webdav_wrong_password_stops_without_retrying() {
    let Some(job) = job("dav-fel") else { return };
    let d = dav_dest("Fel lösen", dav_server(&base().join("dav-fel-root")), "");
    send(&job, &d, false);
    let r = queue::run(&job, &|_: &Destination| Ok(Some("fel".into()))).unwrap();
    assert_eq!(r.sent, 0);
    let c = db::open(&job).unwrap();
    let e = queue::entries(&c).unwrap();
    assert!(e.iter().all(|e| e.state == "failed" && e.error.as_deref().is_some_and(|m| m.contains("nekades"))), "{e:?}");
}

#[test]
fn s3_delivers_into_the_bucket_and_resends() {
    let Some(job) = job("s3") else { return };
    let root = base().join("s3-root");
    let d = s3_dest("R2", s3_server(&root, "leverans"), "leverans", "/kund/{jobb}");
    assert_eq!(send(&job, &d, false).queued, 3);
    let r = queue::run(&job, &secret).unwrap();
    assert_eq!((r.sent, r.failed), (3, 0), "{:?}", r.errors);
    let dir = root.join("leverans").join("kund").join("jobb");
    assert_eq!(files(&dir).iter().filter(|f| f.ends_with(".jpg")).count(), 3, "{:?}", files(&dir));
    assert!(image_ok(&dir.join("IMG_0002.jpg")));
    assert_eq!(send(&job, &d, false).queued, 0, "redan skickade");
    assert_eq!(send(&job, &d, true).queued, 3);
    assert_eq!(queue::run(&job, &secret).unwrap().sent, 3);
}

#[test]
fn s3_wrong_secret_is_refused_at_connect() {
    let root = base().join("s3-fel-root");
    let d = s3_dest("S3 fel", s3_server(&root, "b"), "b", "");
    let e = fotourval_core::transfer::connect(&d, Some("fel")).err().expect("fel nyckel ska nekas");
    assert!(!e.retry, "{e}");
    let d = Destination { bucket: "finns-inte".into(), ..d };
    assert!(fotourval_core::transfer::connect(&d, Some(SECRET)).is_err(), "okänd bucket ska nekas");
}

fn import_twice(d: &Destination, put: &dyn Fn(&str, &[u8]), name: &str) {
    if exiftool::find().is_none() {
        return;
    }
    put("2026-06-14/IMG_1001.JPG", &photo(1));
    put("2026-06-14/sub/IMG_1002.JPG", &photo(2));
    put("2026-06-14/notes.txt", b"inte en bild");
    put("annat/IMG_9999.JPG", &photo(3));
    let job = base().join(name).join("jobb");
    let f = fetch::run(&job, d, Some(SECRET), "/2026-06-14/", &|_, _| {}).unwrap();
    assert_eq!((f.found, f.downloaded), (2, 2), "{:?}", f.errors);
    assert_eq!(committed(&job), ["IMG_1001.JPG", "IMG_1002.JPG"], "mappar plattas till som från ett kort");
    assert_eq!(std::fs::read(job.join("IMG_1001.JPG")).unwrap(), photo(1), "bit för bit som i molnet");
    let staged = fetch::staging(&job, &d.name).join("filer");
    let left: Vec<_> = walk(&staged);
    assert!(left.is_empty(), "mellanlagringen ska tömmas: {left:?}");

    // Andra gången hämtas bara det som är nytt.
    put("2026-06-14/IMG_1003.JPG", &photo(4));
    let f = fetch::run(&job, d, Some(SECRET), "2026-06-14", &|_, _| {}).unwrap();
    assert_eq!((f.found, f.downloaded), (3, 1), "{:?}", f.errors);
    assert_eq!(committed(&job).len(), 3);
}

fn walk(p: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    for e in std::fs::read_dir(p).into_iter().flatten().flatten() {
        if e.path().is_dir() { out.extend(walk(&e.path())) } else { out.push(e.path()) }
    }
    out
}

fn put_on_disk(root: PathBuf) -> impl Fn(&str, &[u8]) {
    move |rel, b| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b).unwrap();
    }
}

#[test]
fn import_from_webdav_fetches_only_new_files() {
    let root = base().join("dav-src");
    let d = dav_dest("Moln-källa", dav_server(&root), "");
    import_twice(&d, &put_on_disk(root), "dav-import");
}

#[test]
fn import_from_s3_fetches_only_new_files() {
    let root = base().join("s3-src");
    let d = s3_dest("S3-källa", s3_server(&root, "foto"), "foto", "");
    import_twice(&d, &put_on_disk(root.join("foto")), "s3-import");
}
