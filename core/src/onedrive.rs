//! OneDrive som mottagare och källa (SPEC 6.4), via Microsoft Graph. Inloggning i webbläsaren med appens klient-id
//! (registrerad i Microsoft Entra som "mobil- och skrivbordsprogram", PKCE, ingen klienthemlighet); omdirigeringen
//! `http://localhost:53682/callback` ska vara registrerad. Behörigheten är `Files.ReadWrite` (personliga konton och
//! jobb/skola via `common`).
//!
//! Filer adresseras med sökväg (`/me/drive/root:/a/b:`). En uppladdning till en sökväg skapar mapparna automatiskt.
//! Microsoft byter refresh-token vid varje förnyelse; den nya sparas direkt, under ett lås, som för Box.
use crate::dest::{self, Destination};
use crate::oauth;
use crate::transfer::{agent, http_err, ok, open_at, save, segments, Fail, Remote, Resp};
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Graph tar emot filer upp till 250 MB i ett anrop; större kräver en uppladdningssession.
const SIMPLE_MAX: u64 = 250 << 20;
const SCOPE: &str = "Files.ReadWrite offline_access";

fn base(real: &str) -> String {
    std::env::var("FU_ONEDRIVE_BASE").unwrap_or_else(|_| real.to_string())
}
fn graph() -> String {
    base("https://graph.microsoft.com") + "/v1.0/me/drive"
}
fn login_base() -> String {
    base("https://login.microsoftonline.com") + "/common/oauth2/v2.0"
}

/// Tecken som får stå kvar i en sökvägsdel; resten kodas (bland annat `:`, `#`, `?`, `%` och mellanslag).
const SEG: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

/// `root` eller `root:/a/b:` för sökvägen (tom = roten).
fn item(path: &str) -> String {
    let p: Vec<String> = segments(path).map(|s| utf8_percent_encode(s, SEG).to_string()).collect();
    if p.is_empty() { format!("{}/root", graph()) } else { format!("{}/root:/{}:", graph(), p.join("/")) }
}

/// Loggar in hos Microsoft och returnerar hemligheten som ska sparas i nyckelringen.
pub fn login(client_id: &str, open: &dyn Fn(&str)) -> Result<String, String> {
    let p = oauth::Provider {
        name: "Microsoft",
        auth_url: login_base() + "/authorize",
        token_url: login_base() + "/token",
        params: vec![("scope", SCOPE)],
        pkce: true,
        fixed_port: Some(oauth::FIXED_PORT),
    };
    let v = oauth::login(&p, client_id.trim(), None, open)?;
    Ok(json!({ "client_id": client_id.trim(), "refresh_token": v["refresh_token"] }).to_string())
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
    let v: Value = current.as_deref().and_then(|s| serde_json::from_str(s).ok()).ok_or_else(|| Fail::stop(format!("{} är inte inloggad hos Microsoft; logga in under Mottagare", d.name)))?;
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    let r = agent
        .post(login_base() + "/token")
        .send_form([("grant_type", "refresh_token"), ("refresh_token", s("refresh_token").as_str()), ("client_id", s("client_id").as_str()), ("scope", SCOPE)])
        .map_err(http_err)?;
    if matches!(r.status().as_u16(), 400 | 401) {
        return Err(Fail::stop("OneDrive-inloggningen gäller inte längre; logga in igen under Mottagare"));
    }
    let mut r = ok("Microsoft-inloggning", r)?;
    let t: Value = r.body_mut().read_json().map_err(|e| Fail::retry(e.to_string()))?;
    let Some(access) = t["access_token"].as_str() else { return Err(Fail::retry("Microsoft gav ingen åtkomsttoken")) };
    // Microsoft skickar oftast en ny refresh-token; den sparas innan den används.
    if let Some(refresh) = t["refresh_token"].as_str().filter(|r| *r != s("refresh_token")) {
        let saved = json!({ "client_id": s("client_id"), "refresh_token": refresh }).to_string();
        dest::set_secret(&d.name, Some(&saved)).map_err(|e| Fail::stop(format!("den nya Microsoft-inloggningen kunde inte sparas: {e}")))?;
    }
    let life = t["expires_in"].as_u64().unwrap_or(3600).saturating_sub(300);
    cache.insert(key, (access.to_string(), Instant::now() + Duration::from_secs(life)));
    Ok(access.to_string())
}

pub struct OneDrive {
    agent: ureq::Agent,
    token: String,
}

impl OneDrive {
    pub fn connect(d: &Destination, secret: Option<&str>) -> Result<OneDrive, Fail> {
        let agent = agent(d, true)?;
        let token = access_token(d, &agent, secret)?;
        Ok(OneDrive { agent, token })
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

    /// Posten på sökvägen, `None` om den inte finns.
    fn meta(&self, path: &str) -> Result<Option<Value>, Fail> {
        let r = self.call("GET", &item(path), None)?;
        if r.status().as_u16() == 404 {
            return Ok(None);
        }
        let mut r = ok(path, r)?;
        r.body_mut().read_json().map(Some).map_err(|e| Fail::retry(format!("{path}: {e}")))
    }

    /// Delningslänk till mappen (alla med länken kan se den).
    pub fn share(&mut self, dir: &str) -> Result<String, Fail> {
        if self.meta(dir)?.is_none() {
            return Err(Fail::stop(format!("mappen {dir} finns inte i OneDrive än; skicka något dit först")));
        }
        let v = self.json("delning", "POST", &format!("{}/createLink", item(dir)), Some(json!({ "type": "view", "scope": "anonymous" })))?;
        v["link"]["webUrl"].as_str().map(str::to_string).ok_or_else(|| Fail::stop("Microsoft gav ingen länk; länkar för alla kan vara avstängda för kontot"))
    }

    fn walk(&self, dir: &str, rel: &str, out: &mut Vec<(String, u64)>) -> Result<(), Fail> {
        let mut url = format!("{}/children?$top=200", item(dir));
        loop {
            let v = self.json("mapp", "GET", &url, None)?;
            for e in v["value"].as_array().into_iter().flatten() {
                let name = e["name"].as_str().unwrap_or_default();
                let p = if rel.is_empty() { name.to_string() } else { format!("{rel}/{name}") };
                if e.get("folder").is_some() {
                    self.walk(&p, &p, out)?;
                } else if e.get("file").is_some() {
                    out.push((p, e["size"].as_u64().unwrap_or(0)));
                }
            }
            match v["@odata.nextLink"].as_str() {
                Some(next) => url = next.to_string(),
                None => return Ok(()),
            }
        }
    }
}

impl Remote for OneDrive {
    fn size(&mut self, path: &str) -> Result<Option<u64>, Fail> {
        Ok(self.meta(path)?.filter(|v| v.get("file").is_some()).map(|v| v["size"].as_u64().unwrap_or(0)))
    }
    fn mkdirs(&mut self, dir: &str) -> Result<(), Fail> {
        let mut parent = String::new();
        for seg in segments(dir) {
            let r = self.call("POST", &format!("{}/children", item(&parent)), Some(json!({ "name": seg, "folder": {}, "@microsoft.graph.conflictBehavior": "fail" })))?;
            if r.status().as_u16() != 409 {
                ok(seg, r)?; // 409: finns redan
            }
            parent = if parent.is_empty() { seg.to_string() } else { format!("{parent}/{seg}") };
        }
        Ok(())
    }
    fn put(&mut self, local: &Path, remote: &str, _offset: u64) -> Result<(), Fail> {
        let len = std::fs::metadata(local).map_err(|e| Fail::stop(format!("{}: {e}", local.display())))?.len();
        if len > SIMPLE_MAX {
            // shortcut: uppladdningssession (i delar) saknas; behövs för video över 250 MB.
            return Err(Fail::stop(format!("{remote}: OneDrive tar bara emot filer upp till 250 MB från Urval än")));
        }
        let mut body = open_at(local, 0)?;
        let req = ureq::http::Request::put(format!("{}/content?@microsoft.graph.conflictBehavior=fail", item(remote)))
            .header("authorization", format!("Bearer {}", self.token))
            .header("content-type", "application/octet-stream")
            .header("content-length", len)
            .body(ureq::SendBody::from_reader(&mut body))
            .map_err(|e| Fail::stop(e.to_string()))?;
        let r = self.agent.run(req).map_err(http_err)?;
        if r.status().as_u16() == 409 {
            return Err(Fail::stop(format!("{remote} finns redan i OneDrive; välj omsändning för att ersätta den")));
        }
        ok(remote, r).map(|_| ())
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), Fail> {
        let name = segments(to).last().unwrap_or_default().to_string();
        self.json(to, "PATCH", &item(from), Some(json!({ "name": name }))).map(|_| ())
    }
    fn remove(&mut self, path: &str) -> Result<(), Fail> {
        let r = self.call("DELETE", &item(path), None)?;
        if r.status().as_u16() == 404 { Ok(()) } else { ok(path, r).map(|_| ()) }
    }
    fn can_resume(&self) -> bool {
        false
    }
    fn list(&mut self, dir: &str) -> Result<Vec<(String, u64)>, Fail> {
        if self.meta(dir)?.is_none() {
            return Err(Fail::stop(format!("mappen {dir} finns inte i OneDrive")));
        }
        let rel = segments(dir).collect::<Vec<_>>().join("/");
        let mut out = vec![];
        self.walk(dir, &rel, &mut out)?;
        out.sort();
        Ok(out)
    }
    fn get(&mut self, remote: &str, local: &Path) -> Result<u64, Fail> {
        // Svaret är en omdirigering till en tillfällig nedladdningsadress, som klienten följer.
        let r = self.call("GET", &format!("{}/content", item(remote)), None)?;
        if r.status().as_u16() == 404 {
            return Err(Fail::stop(format!("{remote} finns inte i OneDrive")));
        }
        save(ok(remote, r)?, local)
    }
}
