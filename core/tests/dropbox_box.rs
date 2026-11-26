//! Steg 11: Dropbox och Box mot lokala servrar som svarar som deras API:er (FU_DROPBOX_BASE, FU_BOX_BASE).
//! Inloggning i webbläsaren, leverans genom kön, stor fil i bitar där ett svar går förlorat, Box engångstoken med
//! två samtidiga sändningar, delningslänk, import och utgången inloggning.
use urval_core::dest::{self, Destination};
use urval_core::export::{Mode, Selection};
use urval_core::{boxcom, db, dropbox, exiftool, fetch, oauth, preview, queue, transfer};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

type Res = hyper::Response<Full<Bytes>>;
type Handler = Arc<dyn Fn(Req) -> Pin<Box<dyn Future<Output = Res> + Send>> + Send + Sync>;

struct Req {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: hyper::HeaderMap,
    body: Vec<u8>,
}

impl Req {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
    fn header(&self, k: &str) -> String {
        self.headers.get(k).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default()
    }
    fn form(&self) -> HashMap<String, String> {
        url::form_urlencoded::parse(&self.body).into_owned().collect()
    }
}

fn resp(status: u16, body: Value) -> Res {
    let mut r = hyper::Response::new(Full::new(Bytes::from(body.to_string())));
    *r.status_mut() = hyper::StatusCode::from_u16(status).unwrap();
    r.headers_mut().insert("content-type", "application/json".parse().unwrap());
    r
}

fn bytes(b: Vec<u8>) -> Res {
    hyper::Response::new(Full::new(Bytes::from(b)))
}

fn serve(h: Handler) -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap().block_on(async move {
            let l = tokio::net::TcpListener::from_std(l).unwrap();
            loop {
                let (sock, _) = l.accept().await.unwrap();
                let h = h.clone();
                tokio::spawn(async move {
                    let svc = hyper::service::service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                        let h = h.clone();
                        async move {
                            let (parts, body) = req.into_parts();
                            let body = body.collect().await.unwrap().to_bytes().to_vec();
                            let u = url::Url::parse(&format!("http://x{}", parts.uri)).unwrap();
                            let r = Req { method: parts.method.to_string(), path: u.path().to_string(), query: u.query_pairs().into_owned().collect(), headers: parts.headers, body };
                            Ok::<_, std::convert::Infallible>(h(r).await)
                        }
                    });
                    let _ = hyper::server::conn::http1::Builder::new().serve_connection(hyper_util::rt::TokioIo::new(sock), svc).await;
                });
            }
        });
    });
    port
}

fn sync(f: impl Fn(Req) -> Res + Send + Sync + 'static) -> Handler {
    let f = Arc::new(f);
    Arc::new(move |r| {
        let f = f.clone();
        Box::pin(async move { f(r) })
    })
}

// ---------- Dropbox-servern ----------

#[derive(Default)]
struct Dbx {
    files: HashMap<String, (String, Vec<u8>)>, // gemener → (path_display, innehåll)
    sessions: HashMap<String, Vec<u8>>,
    challenge: String,
    lose_response: bool,
    lost: usize,
    links: usize,
}

fn dbx() -> &'static Arc<Mutex<Dbx>> {
    static S: OnceLock<Arc<Mutex<Dbx>>> = OnceLock::new();
    S.get_or_init(|| Arc::new(Mutex::new(Dbx::default())))
}

fn dbx_handle(r: Req) -> Res {
    let mut s = dbx().lock().unwrap();
    if r.path == "/oauth2/token" {
        let f = r.form();
        assert!(!f.contains_key("client_secret"), "Dropbox med PKCE ska inte få någon hemlighet");
        return match f["grant_type"].as_str() {
            "authorization_code" if f["code"] == "kod-d" && f["client_id"] == "appnyckel" && oauth::challenge(&f["code_verifier"]) == s.challenge => resp(200, json!({ "access_token": "dat", "refresh_token": "drt", "token_type": "bearer" })),
            "refresh_token" if f["refresh_token"] == "drt" && f["client_id"] == "appnyckel" => resp(200, json!({ "access_token": "dat", "expires_in": 14400 })),
            _ => resp(400, json!({ "error": "invalid_grant" })),
        };
    }
    assert_eq!(r.header("authorization"), "Bearer dat");
    let arg: Value = if r.headers.contains_key("dropbox-api-arg") {
        let a = r.header("dropbox-api-arg");
        assert!(a.is_ascii());
        serde_json::from_str(&a).unwrap()
    } else if r.body.is_empty() || r.header("content-type") == "application/octet-stream" {
        Value::Null
    } else {
        r.json()
    };
    let key = |p: &Value| p.as_str().unwrap().to_lowercase();
    let not_found = || resp(409, json!({ "error_summary": "path/not_found/..", "error": { ".tag": "path" } }));
    match r.path.as_str() {
        "/2/files/get_metadata" => match s.files.get(&key(&arg["path"])) {
            Some((_, b)) => resp(200, json!({ ".tag": "file", "size": b.len() })),
            None => not_found(),
        },
        "/2/files/upload" => {
            assert_eq!(arg["mode"], "add");
            if s.files.contains_key(&key(&arg["path"])) {
                return resp(409, json!({ "error_summary": "path/conflict/file/.." }));
            }
            s.files.insert(key(&arg["path"]), (arg["path"].as_str().unwrap().into(), r.body));
            resp(200, json!({ "size": 0 }))
        }
        "/2/files/upload_session/start" => {
            let sid = format!("s{}", s.sessions.len());
            s.sessions.insert(sid.clone(), vec![]);
            resp(200, json!({ "session_id": sid }))
        }
        "/2/files/upload_session/append_v2" => {
            let sid = arg["cursor"]["session_id"].as_str().unwrap().to_string();
            let off = arg["cursor"]["offset"].as_u64().unwrap() as usize;
            let have = s.sessions[&sid].len();
            if off != have {
                return resp(409, json!({ "error_summary": "incorrect_offset/..", "error": { ".tag": "incorrect_offset", "correct_offset": have } }));
            }
            s.sessions.get_mut(&sid).unwrap().extend_from_slice(&r.body);
            if s.lose_response && have > 0 {
                // Biten kom fram men svaret gick förlorat.
                s.lose_response = false;
                s.lost += 1;
                return resp(503, json!({}));
            }
            resp(200, Value::Null)
        }
        "/2/files/upload_session/finish" => {
            let sid = arg["cursor"]["session_id"].as_str().unwrap().to_string();
            let data = s.sessions.remove(&sid).unwrap();
            assert_eq!(arg["cursor"]["offset"].as_u64().unwrap() as usize, data.len());
            let p = &arg["commit"]["path"];
            s.files.insert(key(p), (p.as_str().unwrap().into(), data));
            resp(200, json!({}))
        }
        "/2/files/move_v2" => match s.files.remove(&key(&arg["from_path"])) {
            Some((_, b)) => {
                s.files.insert(key(&arg["to_path"]), (arg["to_path"].as_str().unwrap().into(), b));
                resp(200, json!({}))
            }
            None => not_found(),
        },
        "/2/files/delete_v2" => match s.files.remove(&key(&arg["path"])) {
            Some(_) => resp(200, json!({})),
            None => resp(409, json!({ "error_summary": "path_lookup/not_found/.." })),
        },
        "/2/files/list_folder" | "/2/files/list_folder/continue" => {
            // Två poster per sida, så att fortsättningen med cursor används.
            let (prefix, from) = match arg.get("cursor").and_then(Value::as_str) {
                Some(c) => {
                    let (p, n) = c.rsplit_once('|').unwrap();
                    (p.to_string(), n.parse::<usize>().unwrap())
                }
                None => (format!("{}/", key(&arg["path"])), 0),
            };
            let mut all: Vec<_> = s.files.iter().filter(|(k, _)| k.starts_with(&prefix)).map(|(_, (d, b))| json!({ ".tag": "file", "path_display": d, "size": b.len() })).collect();
            all.sort_by_key(|v| v["path_display"].as_str().unwrap().to_string());
            let page: Vec<_> = all.iter().skip(from).take(2).cloned().collect();
            let more = from + 2 < all.len();
            resp(200, json!({ "entries": page, "has_more": more, "cursor": format!("{prefix}|{}", from + 2) }))
        }
        "/2/files/download" => match s.files.get(&key(&arg["path"])) {
            Some((_, b)) => bytes(b.clone()),
            None => not_found(),
        },
        "/2/sharing/create_shared_link_with_settings" => {
            s.links += 1;
            if s.links > 1 {
                return resp(409, json!({ "error_summary": "shared_link_already_exists/.." }));
            }
            resp(200, json!({ "url": "https://www.dropbox.com/scl/fo/abc/leverans" }))
        }
        "/2/sharing/list_shared_links" => resp(200, json!({ "links": [{ "url": "https://www.dropbox.com/scl/fo/abc/leverans" }] })),
        p => resp(404, json!({ "path": p })),
    }
}

// ---------- Box-servern ----------

struct BoxItem {
    name: String,
    parent: String,
    folder: bool,
    data: Vec<u8>,
}

#[derive(Default)]
struct BoxSt {
    port: u16,
    next: u64,
    items: HashMap<String, BoxItem>,
    refresh: String,
    refreshes: usize,
    rejected: usize,
}

fn boxs() -> &'static Arc<Mutex<BoxSt>> {
    static S: OnceLock<Arc<Mutex<BoxSt>>> = OnceLock::new();
    S.get_or_init(|| Arc::new(Mutex::new(BoxSt::default())))
}

fn box_handle(r: Req) -> Res {
    let mut s = boxs().lock().unwrap();
    s.next += 1;
    let new_id = s.next.to_string();
    if r.path == "/oauth2/token" {
        let f = r.form();
        assert_eq!((f["client_id"].as_str(), f["client_secret"].as_str()), ("boxklient", "bhemlis"));
        return match f["grant_type"].as_str() {
            "authorization_code" if f["code"] == "kod-b" => {
                s.refresh = "brt0".into();
                resp(200, json!({ "access_token": "bat", "refresh_token": "brt0", "expires_in": 3600 }))
            }
            // Engångstoken: varje förnyelse ger en ny, och en använd token nekas.
            "refresh_token" if f["refresh_token"] == s.refresh => {
                s.refreshes += 1;
                s.refresh = format!("brt{}", s.refreshes);
                resp(200, json!({ "access_token": "bat", "refresh_token": s.refresh, "expires_in": 3600 }))
            }
            _ => {
                s.rejected += 1;
                resp(400, json!({ "error": "invalid_grant" }))
            }
        };
    }
    if let Some(id) = r.path.strip_prefix("/dl/") {
        return bytes(s.items[id].data.clone());
    }
    assert_eq!(r.header("authorization"), "Bearer bat");
    let parts: Vec<&str> = r.path.trim_start_matches('/').split('/').collect();
    match (r.method.as_str(), parts.as_slice()) {
        ("GET", ["2.0", "folders", id, "items"]) => {
            let mut all: Vec<_> = s.items.iter().filter(|(_, i)| i.parent == *id).map(|(k, i)| json!({ "type": if i.folder { "folder" } else { "file" }, "id": k, "name": i.name, "size": i.data.len() })).collect();
            all.sort_by_key(|v| v["name"].as_str().unwrap().to_string());
            let off: usize = r.query.get("offset").map_or(0, |o| o.parse().unwrap());
            let page: Vec<_> = all.iter().skip(off).take(2).cloned().collect(); // två per sida: sidbläddringen används
            resp(200, json!({ "entries": page, "total_count": all.len() }))
        }
        ("POST", ["2.0", "folders"]) => {
            let v = r.json();
            let (name, parent) = (v["name"].as_str().unwrap().to_string(), v["parent"]["id"].as_str().unwrap().to_string());
            if s.items.values().any(|i| i.folder && i.name == name && i.parent == parent) {
                return resp(409, json!({ "code": "item_name_in_use" }));
            }
            s.items.insert(new_id.clone(), BoxItem { name, parent, folder: true, data: vec![] });
            resp(201, json!({ "id": new_id }))
        }
        ("POST", ["api", "2.0", "files", "content"]) => {
            let ct = r.header("content-type");
            let boundary = format!("--{}", ct.split("boundary=").nth(1).unwrap());
            let b = &r.body;
            let find = |hay: &[u8], needle: &[u8], from: usize| hay[from..].windows(needle.len()).position(|w| w == needle).map(|i| i + from).unwrap();
            let a0 = find(b, b"\r\n\r\n", 0) + 4;
            let attrs: Value = serde_json::from_slice(&b[a0..find(b, b"\r\n", a0)]).unwrap();
            let f0 = find(b, b"\r\n\r\n", find(b, b"name=\"file\"", 0)) + 4;
            let f1 = find(b, format!("\r\n{boundary}--").as_bytes(), f0);
            let (name, parent) = (attrs["name"].as_str().unwrap().to_string(), attrs["parent"]["id"].as_str().unwrap().to_string());
            if s.items.values().any(|i| !i.folder && i.name == name && i.parent == parent) {
                return resp(409, json!({ "code": "item_name_in_use" }));
            }
            s.items.insert(new_id.clone(), BoxItem { name, parent, folder: false, data: b[f0..f1].to_vec() });
            resp(201, json!({ "entries": [{ "id": new_id }] }))
        }
        ("PUT", ["2.0", "files", id]) => {
            let name = r.json()["name"].as_str().unwrap().to_string();
            s.items.get_mut(*id).unwrap().name = name;
            resp(200, json!({ "id": id }))
        }
        ("DELETE", ["2.0", "files", id]) => match s.items.remove(*id) {
            Some(_) => resp(204, json!({})),
            None => resp(404, json!({})),
        },
        ("GET", ["2.0", "files", id, "content"]) => {
            let mut res = resp(302, json!({}));
            res.headers_mut().insert("location", format!("http://127.0.0.1:{}/dl/{id}", s.port).parse().unwrap());
            res
        }
        ("PUT", ["2.0", "folders", id]) => {
            assert_eq!(r.json()["shared_link"]["access"], "open");
            resp(200, json!({ "shared_link": { "url": format!("https://app.box.com/s/{id}") } }))
        }
        _ => resp(404, json!({ "path": r.path })),
    }
}

// ---------- gemensamt ----------

fn base() -> &'static PathBuf {
    static B: OnceLock<PathBuf> = OnceLock::new();
    B.get_or_init(|| {
        let b = std::env::temp_dir().join(format!("fu-dbxbox-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&b).unwrap();
        let dport = serve(sync(dbx_handle));
        let bport = serve(sync(box_handle));
        boxs().lock().unwrap().port = bport;
        // SAFETY: sätts en gång innan något test läser dem.
        unsafe {
            std::env::set_var("FU_DESTINATIONS", b.join("dest"));
            std::env::set_var("FU_OUTBOX", b.join("utkorg"));
            std::env::set_var("FU_DROPBOX_BASE", format!("http://127.0.0.1:{dport}"));
            std::env::set_var("FU_BOX_BASE", format!("http://127.0.0.1:{bport}"));
        }
        b
    })
}

/// Inloggningarna delar den fasta porten 53682 och får inte gå samtidigt.
static LOGIN: Mutex<()> = Mutex::new(());

/// Spelar webbläsaren: ett svar med fel state först, sedan tjänstens riktiga omdirigering med `code`.
fn browser(code: &'static str, pkce: bool) -> impl Fn(&str) {
    move |url: &str| {
        let q: HashMap<String, String> = url::Url::parse(url).unwrap().query_pairs().into_owned().collect();
        assert_eq!(q["redirect_uri"], "http://localhost:53682/callback");
        assert_eq!(q.contains_key("code_challenge"), pkce);
        if pkce {
            dbx().lock().unwrap().challenge = q["code_challenge"].clone();
        }
        let state = q["state"].clone();
        std::thread::spawn(move || {
            let a: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
            let bad = a.get("http://127.0.0.1:53682/callback?code=stulen&state=fel").call().unwrap().into_body().read_to_string().unwrap();
            assert!(bad.contains("misslyckades"));
            a.get(format!("http://127.0.0.1:53682/callback?code={code}&state={state}")).call().unwrap();
        });
    }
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

fn send(job: &Path, d: &Destination, resend: bool) -> queue::Enqueued {
    let mut c = db::open(job).unwrap();
    let r = queue::Request { dest: d, sel: Selection::default(), mode: Mode::Jpeg { max_edge: 600, quality: 80, watermark: false }, profile: None, correction: "", resend };
    queue::enqueue(&mut c, job, &r, &|_, _| {}).unwrap()
}

fn committed(job: &Path) -> usize {
    db::open(job).unwrap().query_row("SELECT COUNT(*) FROM file WHERE state = 'committed'", [], |r| r.get::<_, i64>(0)).unwrap() as usize
}

fn big_file(name: &str, mb: usize) -> (PathBuf, Vec<u8>) {
    let p = base().join(name);
    let data: Vec<u8> = (0..mb << 20).map(|i| (i * 31 % 251) as u8).collect();
    std::fs::write(&p, &data).unwrap();
    (p, data)
}

#[test]
fn dropbox_login_deliver_big_file_share_and_import() {
    let Some(job) = job("dropbox") else { return };
    let secret = {
        let _g = LOGIN.lock().unwrap_or_else(|e| e.into_inner());
        dropbox::login("appnyckel", &browser("kod-d", true)).unwrap()
    };
    let d = Destination { name: "Dropbox".into(), protocol: "dropbox".into(), remote_dir: "Leveranser/{jobb}".into(), ..Default::default() };
    dest::save(&d).unwrap();
    let sec = secret.clone();
    let secrets = move |_: &Destination| Ok(Some(sec.clone()));
    assert_eq!(send(&job, &d, false).queued, 3);
    let r = queue::run(&job, &secrets).unwrap();
    assert_eq!((r.sent, r.failed), (3, 0), "{:?}", r.errors);
    let names = |prefix: &str| {
        let mut v: Vec<String> = dbx().lock().unwrap().files.values().map(|f| f.0.clone()).filter(|p| p.starts_with(prefix)).collect();
        v.sort();
        v
    };
    assert_eq!(names("/Leveranser/jobb/"), ["/Leveranser/jobb/IMG_0000.jpg", "/Leveranser/jobb/IMG_0001.jpg", "/Leveranser/jobb/IMG_0002.jpg"]);
    assert_eq!(send(&job, &d, false).queued, 0);
    assert_eq!(send(&job, &d, true).queued, 3);
    assert_eq!(queue::run(&job, &secrets).unwrap().sent, 3);
    assert_eq!(names("/Leveranser/jobb/").len(), 3, "omsändningen ersätter");

    // Stor fil i bitar, med ett svar som går förlorat mitt i, och ett namn med å, ä och ö.
    let (p, data) = big_file("stor.bin", 20);
    dbx().lock().unwrap().lose_response = true;
    let mut r = transfer::connect(&d, Some(&secret)).unwrap();
    r.put(&p, "Stora/fil från Åre.bin", 0).unwrap();
    assert_eq!(r.size("Stora/fil från Åre.bin").unwrap(), Some(data.len() as u64));
    let s = dbx().lock().unwrap();
    assert_eq!(s.lost, 1, "ett svar ska ha gått förlorat");
    assert!(s.files["/stora/fil från åre.bin"].1 == data, "filen ska vara hel och i rätt ordning");
    drop(s);
    drop(r);

    let link = transfer::share_link(&d, Some(&secret), "Leveranser/jobb").unwrap();
    assert_eq!(transfer::share_link(&d, Some(&secret), "Leveranser/jobb").unwrap(), link, "en befintlig länk återanvänds");

    let f = fetch::run(&base().join("dropbox-import"), &d, Some(&secret), "Leveranser/jobb", &|_, _| {}).unwrap();
    assert_eq!((f.found, f.downloaded), (3, 3), "{:?}", f.errors);
    assert_eq!(committed(&base().join("dropbox-import")), 3);

    let old = json!({ "client_id": "appnyckel", "refresh_token": "återkallad" }).to_string();
    let e = transfer::connect(&d, Some(&old)).err().unwrap();
    assert!(!e.retry && e.msg.contains("logga in igen"), "{e}");
}

/// Tar bort testets Box-inloggning ur nyckelringen även om testet misslyckas.
struct Forget(&'static str);
impl Drop for Forget {
    fn drop(&mut self) {
        let _ = dest::set_secret(self.0, None);
    }
}

#[test]
fn box_rotating_tokens_deliver_share_and_import() {
    let Some(job) = job("box") else { return };
    const NAME: &str = "Box-test (tas bort)";
    let _forget = Forget(NAME);
    let secret = {
        let _g = LOGIN.lock().unwrap_or_else(|e| e.into_inner());
        boxcom::login("boxklient", "bhemlis", &browser("kod-b", false)).unwrap()
    };
    let d = Destination { name: NAME.into(), protocol: "box".into(), remote_dir: "Kund/{jobb}".into(), parallel: 2, ..Default::default() };
    dest::save(&d).unwrap();
    // Kön får den ursprungliga hemligheten; Box förnyar och sparar en ny, och två samtidiga sändningar får inte
    // förnya med samma engångstoken.
    let sec = secret.clone();
    let secrets = move |_: &Destination| Ok(Some(sec.clone()));
    assert_eq!(send(&job, &d, false).queued, 3);
    let r = queue::run(&job, &secrets).unwrap();
    assert_eq!((r.sent, r.failed), (3, 0), "{:?}", r.errors);
    {
        let s = boxs().lock().unwrap();
        assert_eq!((s.refreshes, s.rejected), (1, 0), "en förnyelse, ingen nekad");
        let saved = dest::secret(NAME).unwrap().unwrap();
        assert!(saved.contains(&format!("\"{}\"", s.refresh)), "den nya refresh-token ska vara sparad");
        let files = s.items.values().filter(|i| !i.folder).count();
        assert_eq!(files, 3);
        assert!(s.items.values().filter(|i| !i.folder).all(|i| i.data.starts_with(&[0xFF, 0xD8]) && i.data.ends_with(&[0xFF, 0xD9])));
    }
    assert_eq!(send(&job, &d, true).queued, 3);
    assert_eq!(queue::run(&job, &secrets).unwrap().sent, 3);
    assert_eq!(boxs().lock().unwrap().items.values().filter(|i| !i.folder).count(), 3, "omsändningen ersätter");

    let link = transfer::share_link(&d, None, "Kund/jobb").unwrap();
    assert!(link.starts_with("https://app.box.com/s/"), "{link}");

    let into = base().join("box-import");
    let f = fetch::run(&into, &d, None, "Kund/jobb", &|_, _| {}).unwrap();
    assert_eq!((f.found, f.downloaded), (3, 3), "{:?}", f.errors);
    assert_eq!(committed(&into), 3);

    let (p, _) = big_file("for-stor.bin", 51);
    let mut r = transfer::connect(&d, None).unwrap();
    let e = r.put(&p, "Kund/video.mov", 0).unwrap_err();
    assert!(!e.retry && e.msg.contains("50 MB"), "{e}");

    let other = Destination { name: "Box utgången (finns inte i nyckelringen)".into(), ..d.clone() };
    let old = json!({ "client_id": "boxklient", "client_secret": "bhemlis", "refresh_token": "brt0" }).to_string();
    let e = transfer::connect(&other, Some(&old)).err().unwrap();
    assert!(!e.retry && e.msg.contains("logga in igen"), "{e}");
}
