//! Box som mottagare och källa (SPEC 6.4). Inloggning i webbläsaren med klient-id och klienthemlighet; omdirigeringen
//! `http://localhost:53682/callback` ska vara registrerad i appens inställningar hos Box.
//!
//! Box refresh-token gäller en gång: varje förnyelse ger en ny som måste sparas direkt, annars är inloggningen
//! förlorad. Förnyelsen sker därför under ett lås, med den senast sparade token från nyckelringen, och den nya sparas
//! innan den används. Åtkomsttoken återanvänds mellan anslutningar tills den nästan har gått ut.
use crate::dest::{self, Destination};
use crate::oauth;
use crate::transfer::{agent, http_err, ok, open_at, save, segments, Fail, Remote, Resp};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Box tar emot filer upp till 50 MB i ett anrop; större kräver uppladdning i delar med SHA-1 per del.
const SIMPLE_MAX: u64 = 50 << 20;

fn base(real: &str) -> String {
    std::env::var("FU_BOX_BASE").unwrap_or_else(|_| real.to_string())
}
fn api() -> String {
    base("https://api.box.com") + "/2.0"
}
fn upload() -> String {
    base("https://upload.box.com") + "/api/2.0"
}
fn token_url() -> String {
    base("https://api.box.com") + "/oauth2/token"
}

/// Loggar in hos Box och returnerar hemligheten som ska sparas i nyckelringen.
pub fn login(client_id: &str, client_secret: &str, open: &dyn Fn(&str)) -> Result<String, String> {
    let p = oauth::Provider { name: "Box", auth_url: base("https://account.box.com") + "/api/oauth2/authorize", token_url: token_url(), params: vec![], pkce: false, fixed_port: Some(oauth::FIXED_PORT) };
    let v = oauth::login(&p, client_id.trim(), Some(client_secret.trim()), open)?;
    Ok(json!({ "client_id": client_id.trim(), "client_secret": client_secret.trim(), "refresh_token": v["refresh_token"] }).to_string())
}

/// Mottagarens namn → (åtkomsttoken, giltig till). Låset gör också att bara en förnyelse sker åt gången.
static TOKENS: Mutex<Option<HashMap<String, (String, Instant)>>> = Mutex::new(None);

fn access_token(d: &Destination, agent: &ureq::Agent, given: Option<&str>) -> Result<String, Fail> {
    let mut g = TOKENS.lock().unwrap_or_else(|e| e.into_inner());
    let cache = g.get_or_insert_with(HashMap::new);
    let key = d.name.to_lowercase();
    if let Some((t, until)) = cache.get(&key) {
        if Instant::now() < *until {
            return Ok(t.clone());
        }
    }
    // Den senast sparade hemligheten vinner: en annan sändning kan just ha förnyat och sparat en ny token.
    let current = dest::secret(&d.name).ok().flatten().or_else(|| given.map(str::to_string));
    let v: Value = current.as_deref().and_then(|s| serde_json::from_str(s).ok()).ok_or_else(|| Fail::stop(format!("{} är inte inloggad hos Box; logga in under Mottagare", d.name)))?;
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    let r = agent
        .post(&token_url())
        .send_form([("grant_type", "refresh_token"), ("refresh_token", s("refresh_token").as_str()), ("client_id", s("client_id").as_str()), ("client_secret", s("client_secret").as_str())])
        .map_err(http_err)?;
    if matches!(r.status().as_u16(), 400 | 401) {
        return Err(Fail::stop("Box-inloggningen gäller inte längre (den gäller 60 dagar utan användning); logga in igen under Mottagare"));
    }
    let mut r = ok("Box-inloggning", r)?;
    let t: Value = r.body_mut().read_json().map_err(|e| Fail::retry(e.to_string()))?;
    let (Some(access), Some(refresh)) = (t["access_token"].as_str(), t["refresh_token"].as_str()) else {
        return Err(Fail::retry("Box gav ingen ny token"));
    };
    let saved = json!({ "client_id": s("client_id"), "client_secret": s("client_secret"), "refresh_token": refresh }).to_string();
    dest::set_secret(&d.name, Some(&saved)).map_err(|e| Fail::stop(format!("den nya Box-inloggningen kunde inte sparas: {e}")))?;
    let life = t["expires_in"].as_u64().unwrap_or(3600).saturating_sub(300);
    cache.insert(key, (access.to_string(), Instant::now() + Duration::from_secs(life)));
    Ok(access.to_string())
}

pub struct BoxCom {
    agent: ureq::Agent,
    token: String,
    folders: HashMap<String, String>,
}

impl BoxCom {
    pub fn connect(d: &Destination, secret: Option<&str>) -> Result<BoxCom, Fail> {
        let agent = agent(d, true)?;
        let token = access_token(d, &agent, secret)?;
        Ok(BoxCom { agent, token, folders: HashMap::new() })
    }

    fn call(&self, method: &str, url: &str, body: Option<Value>) -> Result<Resp, Fail> {
        let b = ureq::http::Request::builder().method(method).uri(url).header("authorization", format!("Bearer {}", self.token));
        let r = match body {
            Some(j) => self.agent.run(b.header("content-type", "application/json").body(j.to_string()).map_err(|e| Fail::stop(e.to_string()))?),
            None => self.agent.run(b.body(()).map_err(|e| Fail::stop(e.to_string()))?),
        };
        r.map_err(http_err)
    }

    fn json(&self, what: &str, method: &str, url: &str, body: Option<Value>) -> Result<Value, Fail> {
        let mut r = ok(what, self.call(method, url, body)?)?;
        r.body_mut().with_config().limit(64 << 20).read_json().map_err(|e| Fail::retry(format!("{what}: {e}")))
    }

    /// Alla poster i mappen: (typ, id, namn, storlek).
    fn items(&self, folder: &str) -> Result<Vec<(String, String, String, u64)>, Fail> {
        let mut out = vec![];
        loop {
            let v = self.json("mapp", "GET", &format!("{}/folders/{folder}/items?fields=id,type,name,size&limit=1000&offset={}", api(), out.len()), None)?;
            let entries = v["entries"].as_array().cloned().unwrap_or_default();
            for e in &entries {
                out.push((e["type"].as_str().unwrap_or_default().into(), e["id"].as_str().unwrap_or_default().into(), e["name"].as_str().unwrap_or_default().into(), e["size"].as_u64().unwrap_or(0)));
            }
            if entries.is_empty() || out.len() as u64 >= v["total_count"].as_u64().unwrap_or(0) {
                return Ok(out);
            }
        }
    }

    fn find(&self, folder: &str, name: &str, kind: &str) -> Result<Option<(String, u64)>, Fail> {
        Ok(self.items(folder)?.into_iter().find(|i| i.0 == kind && i.2 == name).map(|i| (i.1, i.3)))
    }

    /// Id för mappen `dir` (från roten "0"), skapad vid behov; `None` om den saknas och inte ska skapas.
    fn folder(&mut self, dir: &str, create: bool) -> Result<Option<String>, Fail> {
        let (mut id, mut path) = ("0".to_string(), String::new());
        for seg in segments(dir) {
            path = if path.is_empty() { seg.to_string() } else { format!("{path}/{seg}") };
            if let Some(known) = self.folders.get(&path) {
                id = known.clone();
                continue;
            }
            id = match self.find(&id, seg, "folder")? {
                Some((f, _)) => f,
                None if create => {
                    let r = self.call("POST", &format!("{}/folders?fields=id", api()), Some(json!({ "name": seg, "parent": { "id": id } })))?;
                    if r.status().as_u16() == 409 {
                        // Skapad av en annan sändning samtidigt.
                        self.find(&id, seg, "folder")?.map(|f| f.0).ok_or_else(|| Fail::retry(format!("mappen {seg} gick inte att skapa")))?
                    } else {
                        let mut r = ok(seg, r)?;
                        r.body_mut().read_json::<Value>().map_err(|e| Fail::retry(e.to_string()))?["id"].as_str().ok_or_else(|| Fail::retry("Box gav inget mapp-id"))?.to_string()
                    }
                }
                None => return Ok(None),
            };
            self.folders.insert(path.clone(), id.clone());
        }
        Ok(Some(id))
    }

    fn file(&mut self, path: &str) -> Result<Option<(String, u64)>, Fail> {
        let parts: Vec<&str> = segments(path).collect();
        let Some((name, dir)) = parts.split_last() else { return Ok(None) };
        match self.folder(&dir.join("/"), false)? {
            Some(p) => self.find(&p, name, "file"),
            None => Ok(None),
        }
    }

    /// Delningslänk till mappen (alla med länken kan se den).
    pub fn share(&mut self, dir: &str) -> Result<String, Fail> {
        let id = self.folder(dir, false)?.ok_or_else(|| Fail::stop(format!("mappen {dir} finns inte i Box än; skicka något dit först")))?;
        let v = self.json("delning", "PUT", &format!("{}/folders/{id}?fields=shared_link", api()), Some(json!({ "shared_link": { "access": "open" } })))?;
        v["shared_link"]["url"].as_str().map(str::to_string).ok_or_else(|| Fail::stop("Box gav ingen länk; öppna delning kan vara avstängd för kontot"))
    }

    fn walk(&self, folder: &str, rel: &str, out: &mut Vec<(String, u64)>) -> Result<(), Fail> {
        for (kind, id, name, size) in self.items(folder)? {
            let p = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            match kind.as_str() {
                "folder" => self.walk(&id, &p, out)?,
                "file" => out.push((p, size)),
                _ => {}
            }
        }
        Ok(())
    }
}

impl Remote for BoxCom {
    fn size(&mut self, path: &str) -> Result<Option<u64>, Fail> {
        Ok(self.file(path)?.map(|f| f.1))
    }
    fn mkdirs(&mut self, dir: &str) -> Result<(), Fail> {
        self.folder(dir, true).map(|_| ())
    }
    fn put(&mut self, local: &Path, remote: &str, _offset: u64) -> Result<(), Fail> {
        let parts: Vec<&str> = segments(remote).collect();
        let (name, dir) = parts.split_last().ok_or_else(|| Fail::stop("tomt filnamn"))?;
        let parent = self.folder(&dir.join("/"), true)?.unwrap_or_else(|| "0".into());
        let len = std::fs::metadata(local).map_err(|e| Fail::stop(format!("{}: {e}", local.display())))?.len();
        if len > SIMPLE_MAX {
            // shortcut: uppladdning i delar (med SHA-1 per del) saknas; behövs för video över 50 MB.
            return Err(Fail::stop(format!("{remote}: Box tar bara emot filer upp till 50 MB från Urval än")));
        }
        let boundary = format!("urval{}", oauth::random(24).replace(['-', '.', '~'], "x"));
        let head = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"attributes\"\r\n\r\n{}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"fil\"\r\nContent-Type: application/octet-stream\r\n\r\n",
            json!({ "name": name, "parent": { "id": parent } })
        );
        let tail = format!("\r\n--{boundary}--\r\n");
        let total = head.len() as u64 + len + tail.len() as u64;
        let mut body = head.as_bytes().chain(open_at(local, 0)?).chain(tail.as_bytes());
        let req = ureq::http::Request::post(format!("{}/files/content?fields=id", upload()))
            .header("authorization", format!("Bearer {}", self.token))
            .header("content-type", format!("multipart/form-data; boundary={boundary}"))
            .header("content-length", total)
            .body(ureq::SendBody::from_reader(&mut body))
            .map_err(|e| Fail::stop(e.to_string()))?;
        let r = self.agent.run(req).map_err(http_err)?;
        if r.status().as_u16() == 409 {
            return Err(Fail::stop(format!("{remote} finns redan i Box; välj omsändning för att ersätta den")));
        }
        ok(remote, r).map(|_| ())
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), Fail> {
        let (id, _) = self.file(from)?.ok_or_else(|| Fail::retry(format!("{from} finns inte")))?;
        let name = segments(to).last().unwrap_or_default().to_string();
        self.json(to, "PUT", &format!("{}/files/{id}?fields=id", api()), Some(json!({ "name": name }))).map(|_| ())
    }
    fn remove(&mut self, path: &str) -> Result<(), Fail> {
        let Some((id, _)) = self.file(path)? else { return Ok(()) };
        let r = self.call("DELETE", &format!("{}/files/{id}", api()), None)?;
        if r.status().as_u16() == 404 { Ok(()) } else { ok(path, r).map(|_| ()) }
    }
    fn can_resume(&self) -> bool {
        false
    }
    fn list(&mut self, dir: &str) -> Result<Vec<(String, u64)>, Fail> {
        let id = self.folder(dir, false)?.ok_or_else(|| Fail::stop(format!("mappen {dir} finns inte i Box")))?;
        let rel = segments(dir).collect::<Vec<_>>().join("/");
        let mut out = vec![];
        self.walk(&id, &rel, &mut out)?;
        out.sort();
        Ok(out)
    }
    fn get(&mut self, remote: &str, local: &Path) -> Result<u64, Fail> {
        let (id, _) = self.file(remote)?.ok_or_else(|| Fail::stop(format!("{remote} finns inte i Box")))?;
        // Svaret är en omdirigering till en tillfällig nedladdningsadress, som klienten följer.
        save(ok(remote, self.call("GET", &format!("{}/files/{id}/content", api()), None)?)?, local)
    }
}
