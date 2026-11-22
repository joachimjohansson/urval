//! Google Drive som mottagare (SPEC 6.4). Inloggningen sker i webbläsaren med OAuth för skrivbordsappar: omdirigering
//! till 127.0.0.1 och PKCE. Klient-id, klienthemlighet och refresh-token sparas tillsammans i nyckelringen som
//! mottagarens hemlighet. Behörigheten är `drive.file`, så Urval ser bara filer och mappar som Urval självt skapat.
//! Filer laddas upp med Drives återupptagbara uppladdning och fortsätter där de avbröts.
use crate::dest::Destination;
use crate::transfer::{agent, http_err, ok, open_at, segments, Fail, Remote, Resp};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

const SCOPE: &str = "https://www.googleapis.com/auth/drive.file";
const FOLDER: &str = "application/vnd.google-apps.folder";

/// Adresserna går att peka om till en lokal testserver med `FU_GOOGLE_BASE`.
fn base(real: &str) -> String {
    std::env::var("FU_GOOGLE_BASE").unwrap_or_else(|_| real.to_string())
}
fn auth_url() -> String {
    base("https://accounts.google.com") + "/o/oauth2/v2/auth"
}
fn token_url() -> String {
    base("https://oauth2.googleapis.com") + "/token"
}
fn api() -> String {
    base("https://www.googleapis.com")
}

#[derive(Clone, Debug)]
pub struct Client {
    pub client_id: String,
    pub client_secret: String,
}

/// Läser klientfilen som Google Cloud Console laddar ner (`client_secret_….json`, typen *Desktop app*).
pub fn read_client_file(p: &Path) -> Result<Client, String> {
    let s = std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let v: Value = serde_json::from_str(&s).map_err(|e| format!("{}: {e}", p.display()))?;
    let i = v.get("installed").ok_or("filen är inte en klient av typen Desktop app (nyckeln \"installed\" saknas)")?;
    let get = |k: &str| i.get(k).and_then(Value::as_str).map(str::to_string).ok_or(format!("{k} saknas i klientfilen"));
    Ok(Client { client_id: get("client_id")?, client_secret: get("client_secret")? })
}

pub use crate::oauth::{challenge, open_browser};

/// Loggar in hos Google i webbläsaren och returnerar hemligheten som ska sparas i nyckelringen.
pub fn login(c: &Client, open: &dyn Fn(&str)) -> Result<String, String> {
    let p = crate::oauth::Provider {
        name: "Google Drive",
        auth_url: auth_url(),
        token_url: token_url(),
        // prompt=consent: annars ges ingen ny refresh-token vid en andra inloggning.
        params: vec![("scope", SCOPE), ("access_type", "offline"), ("prompt", "consent")],
        pkce: true,
        fixed_port: None,
    };
    let v = crate::oauth::login(&p, &c.client_id, Some(&c.client_secret), open)?;
    Ok(json!({ "client_id": c.client_id, "client_secret": c.client_secret, "refresh_token": v["refresh_token"] }).to_string())
}

pub struct Drive {
    agent: ureq::Agent,
    token: String,
    /// Mappsökväg → id, så att varje mapp letas upp en gång per anslutning.
    folders: HashMap<String, String>,
}

/// Citerar ett namn i en Drive-sökning.
fn q_str(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn split(path: &str) -> (String, String) {
    let parts: Vec<&str> = segments(path).collect();
    let (name, dir) = parts.split_last().map(|(n, d)| (n.to_string(), d.join("/"))).unwrap_or_default();
    (dir, name)
}

impl Drive {
    pub fn connect(d: &Destination, secret: Option<&str>) -> Result<Drive, Fail> {
        let v: Value = secret.and_then(|s| serde_json::from_str(s).ok()).ok_or_else(|| Fail::stop(format!("{} är inte inloggad hos Google; logga in under Mottagare", d.name)))?;
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default();
        let agent = agent(d, false)?;
        let mut r = agent
            .post(&token_url())
            .send_form([("client_id", s("client_id")), ("client_secret", s("client_secret")), ("refresh_token", s("refresh_token")), ("grant_type", "refresh_token")])
            .map_err(http_err)?;
        if r.status().as_u16() == 400 || r.status().as_u16() == 401 {
            let body = r.body_mut().read_to_string().unwrap_or_default();
            return Err(Fail::stop(format!("Google-inloggningen gäller inte längre; logga in igen under Mottagare ({})", body.trim())));
        }
        let mut r = ok("Google-inloggning", r)?;
        let t: Value = r.body_mut().read_json().map_err(|e| Fail::retry(e.to_string()))?;
        let token = t.get("access_token").and_then(Value::as_str).ok_or_else(|| Fail::retry("Google gav ingen åtkomsttoken"))?.to_string();
        Ok(Drive { agent, token, folders: HashMap::new() })
    }

    fn req(&self, method: &str, url: &str) -> ureq::http::request::Builder {
        ureq::http::Request::builder().method(method).uri(url).header("authorization", format!("Bearer {}", self.token))
    }

    fn call(&self, method: &str, url: &str, body: Option<Value>) -> Result<Resp, Fail> {
        let b = self.req(method, url);
        let r = match body {
            Some(j) => self.agent.run(b.header("content-type", "application/json; charset=UTF-8").body(j.to_string()).map_err(|e| Fail::stop(e.to_string()))?),
            None => self.agent.run(b.body(()).map_err(|e| Fail::stop(e.to_string()))?),
        };
        r.map_err(http_err)
    }

    fn json(&self, what: &str, method: &str, url: &str, body: Option<Value>) -> Result<Value, Fail> {
        let mut r = ok(what, self.call(method, url, body)?)?;
        r.body_mut().read_json().map_err(|e| Fail::retry(format!("{what}: {e}")))
    }

    /// Första filen (eller mappen) med namnet i föräldern: (id, storlek).
    fn find(&self, parent: &str, name: &str, folder: bool) -> Result<Option<(String, Option<u64>)>, Fail> {
        let q = format!("name = {} and {} in parents and trashed = false and mimeType {} '{FOLDER}'", q_str(name), q_str(parent), if folder { "=" } else { "!=" });
        let mut u = url::Url::parse(&format!("{}/drive/v3/files", api())).map_err(|e| Fail::stop(e.to_string()))?;
        u.query_pairs_mut().append_pair("q", &q).append_pair("fields", "files(id,size)").append_pair("spaces", "drive");
        let v = self.json(name, "GET", u.as_str(), None)?;
        Ok(v["files"].as_array().and_then(|f| f.first()).map(|f| (f["id"].as_str().unwrap_or_default().to_string(), f["size"].as_str().and_then(|s| s.parse().ok()))))
    }

    /// Id för mappen `dir` (från Min enhet), skapad vid behov; `None` om den saknas och inte ska skapas.
    fn folder(&mut self, dir: &str, create: bool) -> Result<Option<String>, Fail> {
        let mut id = "root".to_string();
        let mut path = String::new();
        for seg in segments(dir) {
            path = if path.is_empty() { seg.to_string() } else { format!("{path}/{seg}") };
            if let Some(known) = self.folders.get(&path) {
                id = known.clone();
                continue;
            }
            id = match self.find(&id, seg, true)? {
                Some((f, _)) => f,
                None if create => {
                    let v = self.json(seg, "POST", &format!("{}/drive/v3/files?fields=id", api()), Some(json!({ "name": seg, "mimeType": FOLDER, "parents": [id] })))?;
                    v["id"].as_str().ok_or_else(|| Fail::retry("Drive gav inget mapp-id"))?.to_string()
                }
                None => return Ok(None),
            };
            self.folders.insert(path.clone(), id.clone());
        }
        Ok(Some(id))
    }

    fn file(&mut self, path: &str) -> Result<Option<(String, Option<u64>)>, Fail> {
        let (dir, name) = split(path);
        match self.folder(&dir, false)? {
            Some(p) => self.find(&p, &name, false),
            None => Ok(None),
        }
    }

    /// Skickar filen från `from` till sessionen. `Ok(true)` = klar, `Ok(false)` = avbruten och kan fortsätta.
    fn upload_from(&self, session: &str, local: &Path, from: u64, len: u64) -> Result<bool, Fail> {
        let mut f = open_at(local, from)?;
        let b = self.req("PUT", session).header("content-length", len - from);
        let b = if len > 0 { b.header("content-range", format!("bytes {from}-{}/{len}", len - 1)) } else { b };
        match self.agent.run(b.body(ureq::SendBody::from_reader(&mut f)).map_err(|e| Fail::stop(e.to_string()))?) {
            Ok(r) if matches!(r.status().as_u16(), 200 | 201) => Ok(true),
            Ok(r) if r.status().as_u16() >= 500 || r.status().as_u16() == 308 => Ok(false),
            Ok(r) => ok("uppladdning", r).map(|_| true),
            Err(e) => {
                let f = http_err(e);
                if f.retry { Ok(false) } else { Err(f) }
            }
        }
    }

    /// Frågar sessionen hur mycket som har kommit fram (`None` = klar).
    fn received(&self, session: &str, len: u64) -> Result<Option<u64>, Fail> {
        let r = self.agent.run(self.req("PUT", session).header("content-length", 0).header("content-range", format!("bytes */{len}")).body(()).map_err(|e| Fail::stop(e.to_string()))?).map_err(http_err)?;
        match r.status().as_u16() {
            200 | 201 => Ok(None),
            308 => Ok(Some(
                r.headers().get("range").and_then(|v| v.to_str().ok()).and_then(|v| v.rsplit('-').next()).and_then(|n| n.parse::<u64>().ok()).map_or(0, |last| last + 1),
            )),
            _ => Err(ok("uppladdning", r).err().unwrap_or_else(|| Fail::retry("uppladdningen gick inte att fortsätta"))),
        }
    }

    /// Gör mappen läsbar för alla med länken och returnerar länken.
    pub fn share(&mut self, dir: &str) -> Result<String, Fail> {
        let id = self.folder(dir, false)?.ok_or_else(|| Fail::stop(format!("mappen {dir} finns inte i Drive än; skicka något dit först")))?;
        self.json("delning", "POST", &format!("{}/drive/v3/files/{id}/permissions", api()), Some(json!({ "type": "anyone", "role": "reader" })))?;
        let v = self.json("länk", "GET", &format!("{}/drive/v3/files/{id}?fields=webViewLink", api()), None)?;
        v["webViewLink"].as_str().map(str::to_string).ok_or_else(|| Fail::retry("Drive gav ingen länk"))
    }
}

/// Försök att fortsätta inom samma sändning innan felet lämnas till kön.
const RESUMES: usize = 5;

impl Remote for Drive {
    fn size(&mut self, path: &str) -> Result<Option<u64>, Fail> {
        Ok(self.file(path)?.map(|(_, s)| s.unwrap_or(0)))
    }
    fn mkdirs(&mut self, dir: &str) -> Result<(), Fail> {
        self.folder(dir, true).map(|_| ())
    }
    fn put(&mut self, local: &Path, remote: &str, _offset: u64) -> Result<(), Fail> {
        let (dir, name) = split(remote);
        let parent = self.folder(&dir, true)?.unwrap_or_else(|| "root".into());
        let len = std::fs::metadata(local).map_err(|e| Fail::stop(format!("{}: {e}", local.display())))?.len();
        let r = self.agent
            .run(self.req("POST", &format!("{}/upload/drive/v3/files?uploadType=resumable&fields=id", api()))
                .header("content-type", "application/json; charset=UTF-8")
                .header("x-upload-content-length", len)
                .body(json!({ "name": name, "parents": [parent] }).to_string())
                .map_err(|e| Fail::stop(e.to_string()))?)
            .map_err(http_err)?;
        let r = ok(remote, r)?;
        let session = r.headers().get("location").and_then(|v| v.to_str().ok()).ok_or_else(|| Fail::retry("Drive gav ingen uppladdningsadress"))?.to_string();
        let mut from = 0;
        for _ in 0..RESUMES {
            if self.upload_from(&session, local, from, len)? {
                return Ok(());
            }
            std::thread::sleep(Duration::from_secs(1));
            match self.received(&session, len)? {
                None => return Ok(()),
                Some(n) => from = n.min(len),
            }
        }
        // shortcut: sessionen sparas inte i kön, så nästa försök från kön börjar om filen; räcker för bildstorlekar.
        Err(Fail::retry(format!("{remote}: uppladdningen avbröts upprepade gånger")))
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), Fail> {
        let (id, _) = self.file(from)?.ok_or_else(|| Fail::retry(format!("{from} finns inte")))?;
        self.json(to, "PATCH", &format!("{}/drive/v3/files/{id}?fields=id", api()), Some(json!({ "name": split(to).1 }))).map(|_| ())
    }
    fn remove(&mut self, path: &str) -> Result<(), Fail> {
        let Some((id, _)) = self.file(path)? else { return Ok(()) };
        let r = self.call("DELETE", &format!("{}/drive/v3/files/{id}", api()), None)?;
        if r.status().as_u16() == 404 { Ok(()) } else { ok(path, r).map(|_| ()) }
    }
    fn can_resume(&self) -> bool {
        false // fortsättningen sker inom put, med Drives egen session
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_are_quoted_and_paths_split() {
        assert_eq!(super::q_str("Anna's \\ bilder"), r"'Anna\'s \\ bilder'");
        assert_eq!(super::split("/Leveranser/jobb/IMG_1.jpg"), ("Leveranser/jobb".into(), "IMG_1.jpg".into()));
        assert_eq!(super::split("IMG_1.jpg"), (String::new(), "IMG_1.jpg".into()));
    }
}
