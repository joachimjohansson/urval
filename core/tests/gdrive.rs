//! Steg 11: Google Drive mot en lokal server som svarar som Googles OAuth- och Drive-API (FU_GOOGLE_BASE).
//! Inloggning med PKCE och state, leverans genom kön med en uppladdning som avbryts och fortsätter, ingen
//! dubbelsändning, omsändning, delningslänk och en inloggning som har gått ut.
use fotourval_core::dest::{self, Destination};
use fotourval_core::export::{Mode, Selection};
use fotourval_core::{db, exiftool, gdrive, preview, queue};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

struct Item {
    name: String,
    parent: String,
    folder: bool,
    data: Vec<u8>,
}

struct Sess {
    name: String,
    parent: String,
    len: usize,
    data: Vec<u8>,
    done: bool,
}

#[derive(Default)]
struct Store {
    next: u64,
    port: u16,
    files: HashMap<String, Item>,
    sessions: HashMap<String, Sess>,
    challenge: String,
    interrupt: HashSet<String>,
    interrupted: Vec<String>,
    shared: Vec<String>,
}

type St = Arc<Mutex<Store>>;
type Res = hyper::Response<Full<Bytes>>;

fn resp(status: u16, body: Value) -> Res {
    let mut r = hyper::Response::new(Full::new(Bytes::from(body.to_string())));
    *r.status_mut() = hyper::StatusCode::from_u16(status).unwrap();
    r.headers_mut().insert("content-type", "application/json".parse().unwrap());
    r
}

fn between<'a>(s: &'a str, a: &str, b: &str) -> &'a str {
    let i = s.find(a).unwrap() + a.len();
    &s[i..i + s[i..].find(b).unwrap()]
}

async fn handle(req: hyper::Request<hyper::body::Incoming>, st: St) -> Result<Res, std::convert::Infallible> {
    let (parts, body) = req.into_parts();
    let body = body.collect().await.unwrap().to_bytes().to_vec();
    let u = url::Url::parse(&format!("http://x{}", parts.uri)).unwrap();
    let q: HashMap<String, String> = u.query_pairs().into_owned().collect();
    let path = u.path().to_string();
    let m = parts.method.as_str();
    let mut s = st.lock().unwrap();
    s.next += 1;
    let new_id = format!("id{}", s.next);

    if path == "/token" {
        let f: HashMap<String, String> = url::form_urlencoded::parse(&body).into_owned().collect();
        return Ok(match f["grant_type"].as_str() {
            "authorization_code" if f["code"] == "kod-123" && gdrive::challenge(&f["code_verifier"]) == s.challenge && f["client_secret"] == "hemlis" => resp(200, json!({ "access_token": "at", "refresh_token": "rt", "expires_in": 3599 })),
            "refresh_token" if f["refresh_token"] == "rt" => resp(200, json!({ "access_token": "at", "expires_in": 3599 })),
            _ => resp(400, json!({ "error": "invalid_grant" })),
        });
    }
    if parts.headers.get("authorization").map(|v| v.to_str().unwrap()) != Some("Bearer at") {
        return Ok(resp(401, json!({ "error": "unauthorized" })));
    }
    let j = || serde_json::from_slice::<Value>(&body).unwrap();
    Ok(match (m, path.as_str()) {
        ("GET", "/drive/v3/files") => {
            let qq = &q["q"];
            let (name, parent, folder) = (between(qq, "name = '", "' and '"), between(qq, "and '", "' in parents"), qq.contains("mimeType = '"));
            let files: Vec<Value> = s.files.iter().filter(|(_, f)| f.name == name && f.parent == parent && f.folder == folder).map(|(id, f)| json!({ "id": id, "size": f.data.len().to_string() })).collect();
            resp(200, json!({ "files": files }))
        }
        ("POST", "/drive/v3/files") => {
            let v = j();
            assert_eq!(v["mimeType"], "application/vnd.google-apps.folder");
            s.files.insert(new_id.clone(), Item { name: v["name"].as_str().unwrap().into(), parent: v["parents"][0].as_str().unwrap().into(), folder: true, data: vec![] });
            resp(200, json!({ "id": new_id }))
        }
        ("POST", "/upload/drive/v3/files") => {
            assert_eq!(q["uploadType"], "resumable");
            let v = j();
            let len = parts.headers["x-upload-content-length"].to_str().unwrap().parse().unwrap();
            s.sessions.insert(new_id.clone(), Sess { name: v["name"].as_str().unwrap().into(), parent: v["parents"][0].as_str().unwrap().into(), len, data: vec![], done: false });
            let mut r = resp(200, json!({}));
            r.headers_mut().insert("location", format!("http://127.0.0.1:{}/upload/session/{new_id}", s.port).parse().unwrap());
            r
        }
        ("PUT", p) if p.starts_with("/upload/session/") => {
            let sid = p.rsplit('/').next().unwrap().to_string();
            let range = parts.headers.get("content-range").map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
            let sess = s.sessions.get(&sid).unwrap();
            if range.starts_with("bytes */") {
                if sess.done {
                    return Ok(resp(200, json!({})));
                }
                let mut r = resp(308, json!({}));
                if !sess.data.is_empty() {
                    r.headers_mut().insert("range", format!("bytes=0-{}", sess.data.len() - 1).parse().unwrap());
                }
                return Ok(r);
            }
            let from: usize = between(&range, "bytes ", "-").parse().unwrap();
            assert_eq!(from, sess.data.len(), "fortsättningen ska börja där servern slutade");
            let name = sess.name.clone();
            if s.interrupt.remove(&name) {
                s.interrupted.push(name);
                let half = body.len() / 2;
                s.sessions.get_mut(&sid).unwrap().data.extend_from_slice(&body[..half]);
                return Ok(resp(503, json!({ "error": "backendError" })));
            }
            let sess = s.sessions.get_mut(&sid).unwrap();
            sess.data.extend_from_slice(&body);
            assert!(sess.data.len() <= sess.len);
            if sess.data.len() < sess.len {
                return Ok(resp(308, json!({})));
            }
            sess.done = true;
            let (name, parent, data) = (sess.name.clone(), sess.parent.clone(), sess.data.clone());
            s.files.insert(new_id.clone(), Item { name, parent, folder: false, data });
            resp(200, json!({ "id": new_id }))
        }
        (_, p) if p.starts_with("/drive/v3/files/") => {
            let rest: Vec<&str> = p["/drive/v3/files/".len()..].split('/').collect();
            let id = rest[0].to_string();
            match (m, rest.get(1)) {
                ("POST", Some(&"permissions")) => {
                    assert_eq!(j()["type"], "anyone");
                    s.shared.push(id);
                    resp(200, json!({ "id": "anyoneWithLink" }))
                }
                ("GET", None) => resp(200, json!({ "id": id, "webViewLink": format!("https://drive.google.com/drive/folders/{id}") })),
                ("PATCH", None) => {
                    s.files.get_mut(&id).unwrap().name = j()["name"].as_str().unwrap().into();
                    resp(200, json!({ "id": id }))
                }
                ("DELETE", None) => match s.files.remove(&id) {
                    Some(_) => resp(204, json!({})),
                    None => resp(404, json!({})),
                },
                _ => resp(404, json!({})),
            }
        }
        _ => resp(404, json!({ "path": path })),
    })
}

/// En gemensam testserver för hela testprocessen; FU_GOOGLE_BASE pekar dit.
fn server() -> &'static St {
    static S: OnceLock<(St, PathBuf)> = OnceLock::new();
    &S.get_or_init(|| {
        let b = std::env::temp_dir().join(format!("fu-gdrive-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&b).unwrap();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let port = l.local_addr().unwrap().port();
        let st: St = Arc::new(Mutex::new(Store { port, ..Default::default() }));
        // SAFETY: sätts en gång innan något test läser dem.
        unsafe {
            std::env::set_var("FU_DESTINATIONS", b.join("dest"));
            std::env::set_var("FU_OUTBOX", b.join("utkorg"));
            std::env::set_var("FU_GOOGLE_BASE", format!("http://127.0.0.1:{port}"));
        }
        let st2 = st.clone();
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap().block_on(async move {
                let l = tokio::net::TcpListener::from_std(l).unwrap();
                loop {
                    let (sock, _) = l.accept().await.unwrap();
                    let st = st2.clone();
                    tokio::spawn(async move {
                        let svc = hyper::service::service_fn(move |r| handle(r, st.clone()));
                        let _ = hyper::server::conn::http1::Builder::new().serve_connection(hyper_util::rt::TokioIo::new(sock), svc).await;
                    });
                }
            });
        });
        (st, b)
    })
    .0
}

fn base() -> PathBuf {
    server();
    PathBuf::from(std::env::var("FU_DESTINATIONS").unwrap()).parent().unwrap().to_path_buf()
}

fn job(name: &str) -> Option<PathBuf> {
    if exiftool::find().is_none() {
        eprintln!("ExifTool saknas, testet hoppas över");
        return None;
    }
    let t = base().join(name);
    let card = t.join("kort");
    std::fs::create_dir_all(&card).unwrap();
    for k in 0..3u8 {
        let rgb: Vec<u8> = (0..1200 * 800u32).flat_map(|i| [(i % 1200 / 5) as u8, (i / 1200 / 4) as u8, k * 60]).collect();
        std::fs::write(card.join(format!("IMG_{k:04}.JPG")), preview::encode_rgb(&rgb, 1200, 800, 90).unwrap()).unwrap();
    }
    let job = t.join("jobb");
    let o = Command::new(env!("CARGO_BIN_EXE_fu")).args(["import", job.to_str().unwrap(), card.to_str().unwrap()]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    Some(job)
}

/// Spelar webbläsaren: först ett svar med fel state (en gammal flik), sedan Googles riktiga omdirigering.
fn browser(url: &str) {
    let u = url::Url::parse(url).unwrap();
    let q: HashMap<String, String> = u.query_pairs().into_owned().collect();
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["scope"], "https://www.googleapis.com/auth/drive.file");
    server().lock().unwrap().challenge = q["code_challenge"].clone();
    let (redirect, state) = (q["redirect_uri"].clone(), q["state"].clone());
    std::thread::spawn(move || {
        let a: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
        let bad = a.get(format!("{redirect}/?code=stulen&state=fel")).call().unwrap().into_body().read_to_string().unwrap();
        assert!(bad.contains("misslyckades"), "{bad}");
        let good = a.get(format!("{redirect}/?code=kod-123&state={state}")).call().unwrap().into_body().read_to_string().unwrap();
        assert!(good.contains("Klart"), "{good}");
    });
}

fn login() -> String {
    gdrive::login(&gdrive::Client { client_id: "klient".into(), client_secret: "hemlis".into() }, &browser).unwrap()
}

fn send(job: &Path, d: &Destination, resend: bool) -> queue::Enqueued {
    let mut c = db::open(job).unwrap();
    let r = queue::Request { dest: d, sel: Selection::default(), mode: Mode::Jpeg { max_edge: 600, quality: 80 }, profile: None, correction: "", resend };
    queue::enqueue(&mut c, job, &r, &|_, _| {}).unwrap()
}

/// Filerna i mappen `path` (från Min enhet) hos testservern: namn → innehåll.
fn drive_files(path: &str) -> Vec<(String, Vec<u8>)> {
    let s = server().lock().unwrap();
    let mut parent = "root".to_string();
    for seg in path.split('/') {
        parent = s.files.iter().find(|(_, f)| f.folder && f.name == seg && f.parent == parent).map(|(id, _)| id.clone()).unwrap_or_default();
    }
    let mut v: Vec<_> = s.files.values().filter(|f| !f.folder && f.parent == parent).map(|f| (f.name.clone(), f.data.clone())).collect();
    v.sort();
    v
}

#[test]
fn login_deliver_resume_and_share() {
    let Some(job) = job("leverans") else { return };
    let secret = login();
    let v: Value = serde_json::from_str(&secret).unwrap();
    assert_eq!((v["client_id"].as_str(), v["refresh_token"].as_str()), (Some("klient"), Some("rt")));

    let d = Destination { name: "Min Drive".into(), protocol: "gdrive".into(), remote_dir: "Leveranser/{jobb}".into(), ..Default::default() };
    dest::save(&d).unwrap();
    server().lock().unwrap().interrupt.insert("IMG_0001.jpg".into());
    let sec = secret.clone();
    let secrets = move |_: &Destination| Ok(Some(sec.clone()));
    assert_eq!(send(&job, &d, false).queued, 3);
    let r = queue::run(&job, &secrets).unwrap();
    assert_eq!((r.sent, r.failed), (3, 0), "{:?}", r.errors);
    assert_eq!(server().lock().unwrap().interrupted, ["IMG_0001.jpg"], "uppladdningen ska ha avbrutits en gång");
    let files = drive_files("Leveranser/jobb");
    assert_eq!(files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["IMG_0000.jpg", "IMG_0001.jpg", "IMG_0002.jpg"]);
    assert!(files.iter().all(|(_, b)| b.starts_with(&[0xFF, 0xD8]) && b.ends_with(&[0xFF, 0xD9])), "hela JPEG-filer, även den som fortsattes");

    assert_eq!(send(&job, &d, false).queued, 0, "redan skickade");
    assert_eq!(send(&job, &d, true).queued, 3);
    assert_eq!(queue::run(&job, &secrets).unwrap().sent, 3);
    assert_eq!(drive_files("Leveranser/jobb").len(), 3, "omsändningen ersätter, Drive får inga dubbletter");

    let link = fotourval_core::transfer::share_link(&d, Some(&secret), "Leveranser/jobb").unwrap();
    let shared = server().lock().unwrap().shared.clone();
    assert_eq!(shared.len(), 1);
    assert_eq!(link, format!("https://drive.google.com/drive/folders/{}", shared[0]));
    assert!(fotourval_core::transfer::share_link(&d, Some(&secret), "Finns/inte").is_err());
}

#[test]
fn expired_or_missing_login_stops_without_retrying() {
    server();
    let d = Destination { name: "Utgången".into(), protocol: "gdrive".into(), ..Default::default() };
    let old = json!({ "client_id": "klient", "client_secret": "hemlis", "refresh_token": "återkallad" }).to_string();
    let e = fotourval_core::transfer::connect(&d, Some(&old)).err().unwrap();
    assert!(!e.retry && e.msg.contains("logga in igen"), "{e}");
    let e = fotourval_core::transfer::connect(&d, None).err().unwrap();
    assert!(!e.retry && e.msg.contains("inte inloggad"), "{e}");
}

#[test]
fn client_file_must_be_a_desktop_client() {
    let dir = base().join("klientfil");
    std::fs::create_dir_all(&dir).unwrap();
    let ok = dir.join("desktop.json");
    std::fs::write(&ok, r#"{"installed":{"client_id":"123.apps.googleusercontent.com","client_secret":"s","redirect_uris":["http://localhost"]}}"#).unwrap();
    assert_eq!(gdrive::read_client_file(&ok).unwrap().client_id, "123.apps.googleusercontent.com");
    let web = dir.join("web.json");
    std::fs::write(&web, r#"{"web":{"client_id":"x","client_secret":"y"}}"#).unwrap();
    assert!(gdrive::read_client_file(&web).unwrap_err().contains("Desktop app"));
}
