//! Steg 11: OneDrive mot en lokal server som svarar som Microsoft Graph och Microsofts inloggning (FU_ONEDRIVE_BASE).
//! Inloggning i webbläsaren med PKCE, leverans genom kön med en ny refresh-token vid varje förnyelse, omsändning,
//! delningslänk, import med sidbläddring, namn med specialtecken och utgången inloggning.
use urval_core::dest::{self, Destination};
use urval_core::export::{Mode, Selection};
use urval_core::{db, exiftool, fetch, onedrive, preview, queue, transfer};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

type Res = hyper::Response<Full<Bytes>>;

struct Req {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: hyper::HeaderMap,
    body: Vec<u8>,
}

fn resp(status: u16, body: Value) -> Res {
    let mut r = hyper::Response::new(Full::new(Bytes::from(body.to_string())));
    *r.status_mut() = hyper::StatusCode::from_u16(status).unwrap();
    r.headers_mut().insert("content-type", "application/json".parse().unwrap());
    r
}

fn serve(h: fn(Req) -> Res) -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap().block_on(async move {
            let l = tokio::net::TcpListener::from_std(l).unwrap();
            loop {
                let (sock, _) = l.accept().await.unwrap();
                tokio::spawn(async move {
                    let svc = hyper::service::service_fn(move |req: hyper::Request<hyper::body::Incoming>| async move {
                        let (parts, body) = req.into_parts();
                        let body = body.collect().await.unwrap().to_bytes().to_vec();
                        let u = url::Url::parse(&format!("http://x{}", parts.uri)).unwrap();
                        let r = Req { method: parts.method.to_string(), path: u.path().to_string(), query: u.query_pairs().into_owned().collect(), headers: parts.headers, body };
                        Ok::<_, std::convert::Infallible>(h(r))
                    });
                    let _ = hyper::server::conn::http1::Builder::new().serve_connection(hyper_util::rt::TokioIo::new(sock), svc).await;
                });
            }
        });
    });
    port
}

// ---------- Graph-servern ----------

#[derive(Default)]
struct Graph {
    port: u16,
    /// Sökväg → (mapp, innehåll). Roten är "".
    items: BTreeMap<String, (bool, Vec<u8>)>,
    refresh: String,
    refreshes: usize,
    rejected: usize,
    challenge: String,
}

fn graph() -> &'static Arc<Mutex<Graph>> {
    static S: OnceLock<Arc<Mutex<Graph>>> = OnceLock::new();
    S.get_or_init(|| Arc::new(Mutex::new(Graph::default())))
}

fn parent(p: &str) -> String {
    p.rsplit_once('/').map_or(String::new(), |(a, _)| a.to_string())
}

fn meta(p: &str, folder: bool, data: &[u8]) -> Value {
    let name = p.rsplit('/').next().unwrap();
    if folder { json!({ "name": name, "folder": { "childCount": 0 } }) } else { json!({ "name": name, "size": data.len(), "file": {} }) }
}

fn handle(r: Req) -> Res {
    let mut s = graph().lock().unwrap();
    if r.path == "/common/oauth2/v2.0/token" {
        let f: HashMap<String, String> = url::form_urlencoded::parse(&r.body).into_owned().collect();
        assert_eq!(f["client_id"], "prog-id");
        assert!(!f.contains_key("client_secret"), "en skrivbordsapp har ingen hemlighet");
        return match f["grant_type"].as_str() {
            "authorization_code" => {
                assert_eq!(f["code"], "kod-m");
                let v = f["code_verifier"].clone();
                assert_eq!(urval_core::oauth::challenge(&v), s.challenge, "PKCE");
                s.refresh = "mrt0".into();
                resp(200, json!({ "access_token": "mat", "refresh_token": "mrt0", "expires_in": 3600 }))
            }
            // Microsoft byter refresh-token vid varje förnyelse; här nekas en gammal, så att den nya måste sparas.
            "refresh_token" if f["refresh_token"] == s.refresh => {
                assert_eq!(f["scope"], "Files.ReadWrite offline_access");
                s.refreshes += 1;
                s.refresh = format!("mrt{}", s.refreshes);
                resp(200, json!({ "access_token": "mat", "refresh_token": s.refresh, "expires_in": 3600 }))
            }
            _ => {
                s.rejected += 1;
                resp(400, json!({ "error": "invalid_grant" }))
            }
        };
    }
    if let Some(p) = r.path.strip_prefix("/dl/") {
        let p = percent_encoding::percent_decode_str(p).decode_utf8().unwrap().to_string();
        return hyper::Response::new(Full::new(Bytes::from(s.items[&p].1.clone())));
    }
    assert_eq!(r.headers.get("authorization").unwrap(), "Bearer mat");
    // /v1.0/me/drive/root | /v1.0/me/drive/root:/a/b: följt av /content, /children, /createLink eller inget.
    let rest = r.path.strip_prefix("/v1.0/me/drive/root").expect("okänd adress");
    let (p, action) = match rest.strip_prefix(":/") {
        Some(x) => {
            let (p, a) = x.split_once(':').unwrap();
            (percent_encoding::percent_decode_str(p).decode_utf8().unwrap().to_string(), a.to_string())
        }
        None => (String::new(), rest.to_string()),
    };
    assert!(!p.contains("%"), "sökvägen ska avkodas en gång: {p}");
    let port = s.port;
    match (r.method.as_str(), action.as_str()) {
        ("GET", "") => match s.items.get(&p) {
            Some((folder, data)) => resp(200, meta(&p, *folder, data)),
            None if p.is_empty() => resp(200, json!({ "name": "root", "folder": {} })),
            None => resp(404, json!({ "error": { "code": "itemNotFound" } })),
        },
        ("PUT", "/content") => {
            assert_eq!(r.query["@microsoft.graph.conflictBehavior"], "fail");
            if s.items.contains_key(&p) {
                return resp(409, json!({ "error": { "code": "nameAlreadyExists" } }));
            }
            // En uppladdning till en sökväg skapar mapparna.
            let mut q = parent(&p);
            while !q.is_empty() {
                s.items.entry(q.clone()).or_insert((true, vec![]));
                q = parent(&q);
            }
            s.items.insert(p.clone(), (false, r.body.clone()));
            resp(201, meta(&p, false, &r.body))
        }
        ("POST", "/children") => {
            let v: Value = serde_json::from_slice(&r.body).unwrap();
            let child = if p.is_empty() { v["name"].as_str().unwrap().to_string() } else { format!("{p}/{}", v["name"].as_str().unwrap()) };
            if s.items.contains_key(&child) {
                return resp(409, json!({ "error": { "code": "nameAlreadyExists" } }));
            }
            s.items.insert(child.clone(), (true, vec![]));
            resp(201, meta(&child, true, &[]))
        }
        ("GET", "/children") => {
            let kids: Vec<Value> = s.items.iter().filter(|(k, _)| parent(k) == p && !k.is_empty()).map(|(k, (f, d))| meta(k, *f, d)).collect();
            let skip: usize = r.query.get("skip").map_or(0, |v| v.parse().unwrap());
            // Två per sida, så att sidbläddringen (@odata.nextLink) används.
            let mut v = json!({ "value": kids.iter().skip(skip).take(2).cloned().collect::<Vec<_>>() });
            if skip + 2 < kids.len() {
                v["@odata.nextLink"] = json!(format!("http://127.0.0.1:{port}{}?skip={}", r.path, skip + 2));
            }
            resp(200, v)
        }
        ("PATCH", "") => {
            let name = serde_json::from_slice::<Value>(&r.body).unwrap()["name"].as_str().unwrap().to_string();
            let item = s.items.remove(&p).unwrap();
            let to = if parent(&p).is_empty() { name } else { format!("{}/{name}", parent(&p)) };
            s.items.insert(to.clone(), item.clone());
            resp(200, meta(&to, item.0, &item.1))
        }
        ("DELETE", "") => match s.items.remove(&p) {
            Some(_) => resp(204, json!({})),
            None => resp(404, json!({})),
        },
        ("GET", "/content") => {
            let mut res = resp(302, json!({}));
            let enc = percent_encoding::utf8_percent_encode(&p, percent_encoding::NON_ALPHANUMERIC).to_string();
            res.headers_mut().insert("location", format!("http://127.0.0.1:{port}/dl/{enc}").parse().unwrap());
            res
        }
        ("POST", "/createLink") => {
            let v: Value = serde_json::from_slice(&r.body).unwrap();
            assert_eq!((v["type"].as_str(), v["scope"].as_str()), (Some("view"), Some("anonymous")));
            resp(201, json!({ "link": { "webUrl": format!("https://1drv.ms/f/{}", p.replace('/', "-")) } }))
        }
        _ => resp(404, json!({ "path": r.path })),
    }
}

// ---------- gemensamt ----------

fn base() -> &'static PathBuf {
    static B: OnceLock<PathBuf> = OnceLock::new();
    B.get_or_init(|| {
        let b = std::env::temp_dir().join(format!("fu-onedrive-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&b).unwrap();
        let port = serve(handle);
        graph().lock().unwrap().port = port;
        // SAFETY: sätts en gång innan något test läser dem.
        unsafe {
            std::env::set_var("FU_DESTINATIONS", b.join("dest"));
            std::env::set_var("FU_OUTBOX", b.join("utkorg"));
            std::env::set_var("FU_ONEDRIVE_BASE", format!("http://127.0.0.1:{port}"));
        }
        b
    })
}

/// Spelar webbläsaren: kontrollerar inloggningssidans parametrar och svarar med Microsofts omdirigering.
fn browser(url: &str) {
    let q: HashMap<String, String> = url::Url::parse(url).unwrap().query_pairs().into_owned().collect();
    assert_eq!(q["redirect_uri"], "http://localhost:53682/callback");
    assert_eq!(q["scope"], "Files.ReadWrite offline_access");
    assert_eq!(q["code_challenge_method"], "S256");
    graph().lock().unwrap().challenge = q["code_challenge"].clone();
    let state = q["state"].clone();
    std::thread::spawn(move || {
        let a: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
        a.get(format!("http://127.0.0.1:53682/callback?code=kod-m&state={state}")).call().unwrap();
    });
}

struct Forget(&'static str);
impl Drop for Forget {
    fn drop(&mut self) {
        let _ = dest::set_secret(self.0, None);
    }
}

#[test]
fn onedrive_login_deliver_share_and_import() {
    if exiftool::find().is_none() {
        eprintln!("ExifTool saknas, testet hoppas över");
        return;
    }
    let t = base().join("onedrive");
    let card = t.join("kort");
    std::fs::create_dir_all(&card).unwrap();
    for k in 0..3u8 {
        let rgb: Vec<u8> = (0..1200 * 800u32).flat_map(|i| [(i % 1200 / 5) as u8, (i / 1200 / 4) as u8, k * 60]).collect();
        std::fs::write(card.join(format!("IMG_{k:04}.JPG")), preview::encode_rgb(&rgb, 1200, 800, 90).unwrap()).unwrap();
    }
    let job = t.join("jobb");
    let o = Command::new(env!("CARGO_BIN_EXE_fu")).args(["import", job.to_str().unwrap(), card.to_str().unwrap()]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));

    const NAME: &str = "OneDrive-test (tas bort)";
    let _forget = Forget(NAME);
    let secret = onedrive::login("prog-id", &browser).unwrap();
    // Mappen har mellanslag, å och #, som måste kodas i Graph-sökvägen.
    let d = Destination { name: NAME.into(), protocol: "onedrive".into(), remote_dir: "Kund #1/Bröllop {jobb}".into(), parallel: 2, ..Default::default() };
    dest::save(&d).unwrap();
    let sec = secret.clone();
    let secrets = move |_: &Destination| Ok(Some(sec.clone()));
    let send = |resend: bool| {
        let mut c = db::open(&job).unwrap();
        let r = queue::Request { dest: &d, sel: Selection::default(), mode: Mode::Jpeg { max_edge: 600, quality: 80, watermark: false }, profile: None, correction: "", resend };
        queue::enqueue(&mut c, &job, &r, &|_, _| {}).unwrap()
    };
    assert_eq!(send(false).queued, 3);
    let r = queue::run(&job, &secrets).unwrap();
    assert_eq!((r.sent, r.failed), (3, 0), "{:?}", r.errors);
    {
        let s = graph().lock().unwrap();
        assert_eq!((s.refreshes, s.rejected), (1, 0), "en förnyelse, ingen nekad");
        let saved = dest::secret(NAME).unwrap().unwrap();
        assert!(saved.contains(&format!("\"{}\"", s.refresh)), "den nya refresh-token ska vara sparad");
        let files: Vec<&String> = s.items.iter().filter(|(_, (f, _))| !f).map(|(k, _)| k).collect();
        assert_eq!(files.len(), 3, "{files:?}");
        assert!(files.iter().all(|k| k.starts_with("Kund #1/Bröllop jobb/")), "{files:?}");
        assert!(s.items.values().filter(|(f, _)| !f).all(|(_, d)| d.starts_with(&[0xFF, 0xD8]) && d.ends_with(&[0xFF, 0xD9])));
    }
    assert_eq!(send(true).queued, 3);
    assert_eq!(queue::run(&job, &secrets).unwrap().sent, 3);
    assert_eq!(graph().lock().unwrap().items.values().filter(|(f, _)| !f).count(), 3, "omsändningen ersätter");

    let link = transfer::share_link(&d, None, "Kund #1/Bröllop jobb").unwrap();
    assert!(link.starts_with("https://1drv.ms/f/"), "{link}");

    let into = base().join("onedrive-import");
    let f = fetch::run(&into, &d, None, "Kund #1/Bröllop jobb", &|_, _| {}).unwrap();
    assert_eq!((f.found, f.downloaded), (3, 3), "{:?}", f.errors);
    let n: i64 = db::open(&into).unwrap().query_row("SELECT COUNT(*) FROM file WHERE state = 'committed'", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 3);

    let other = Destination { name: "OneDrive utgången (finns inte i nyckelringen)".into(), ..d.clone() };
    let old = json!({ "client_id": "prog-id", "refresh_token": "mrt0" }).to_string();
    let e = transfer::connect(&other, Some(&old)).err().unwrap();
    assert!(!e.retry && e.msg.contains("logga in igen"), "{e}");
}
