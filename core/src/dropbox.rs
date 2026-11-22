//! Dropbox som mottagare och källa (SPEC 6.4). Inloggning i webbläsaren med PKCE utan klienthemlighet; appnyckeln
//! och refresh-token sparas i nyckelringen. Omdirigeringen `http://localhost:53682/callback` ska vara registrerad i
//! appens inställningar hos Dropbox. Stora filer skickas i bitar med en uppladdningssession som fortsätter från den
//! byte Dropbox anger; mappar skapas av Dropbox när filen sparas.
use crate::dest::Destination;
use crate::oauth;
use crate::transfer::{agent, http_err, ok, open_at, save, segments, Fail, Remote, Resp};
use serde_json::{json, Value};
use std::io::Read;
use std::path::Path;

/// Bitstorlek i uppladdningssessionen; filer upp till den här storleken skickas i ett anrop.
const CHUNK: u64 = 8 << 20;
const RETRIES: usize = 5;

/// Adresserna går att peka om till en lokal testserver med `FU_DROPBOX_BASE`.
fn base(real: &str) -> String {
    std::env::var("FU_DROPBOX_BASE").unwrap_or_else(|_| real.to_string())
}
fn api() -> String {
    base("https://api.dropboxapi.com")
}
fn content() -> String {
    base("https://content.dropboxapi.com")
}
fn token_url() -> String {
    api() + "/oauth2/token"
}

/// Loggar in hos Dropbox med appnyckeln och returnerar hemligheten som ska sparas i nyckelringen.
pub fn login(app_key: &str, open: &dyn Fn(&str)) -> Result<String, String> {
    let p = oauth::Provider {
        name: "Dropbox",
        auth_url: base("https://www.dropbox.com") + "/oauth2/authorize",
        token_url: token_url(),
        params: vec![("token_access_type", "offline")],
        pkce: true,
        fixed_port: Some(oauth::FIXED_PORT),
    };
    let v = oauth::login(&p, app_key.trim(), None, open)?;
    Ok(json!({ "client_id": app_key.trim(), "refresh_token": v["refresh_token"] }).to_string())
}

/// Dropbox vill ha argumentet i en rubrik, och där får bara ASCII förekomma; resten skrivs som `\uXXXX`.
fn arg(v: &Value) -> String {
    let mut out = String::new();
    for c in v.to_string().chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            for u in c.encode_utf16(&mut [0u16; 2]) {
                out.push_str(&format!("\\u{u:04x}"));
            }
        }
    }
    out
}

/// Sökväg i Dropbox: `/a/b`, eller tom sträng för roten.
fn dbx_path(p: &str) -> String {
    segments(p).map(|s| format!("/{s}")).collect()
}

pub struct Dropbox {
    agent: ureq::Agent,
    token: String,
}

/// Dropbox svarar 409 med `error_summary` för fel i själva anropet (finns inte, finns redan …).
fn summary(mut r: Resp) -> (u16, String) {
    let s = r.status().as_u16();
    let v: Value = r.body_mut().read_json().unwrap_or_default();
    (s, v["error_summary"].as_str().unwrap_or_default().to_string())
}

fn conflict(what: &str, sum: &str) -> Fail {
    let msg = format!("{what}: Dropbox: {sum}");
    if sum.contains("too_many") || sum.contains("internal_error") { Fail::retry(msg) } else { Fail::stop(msg) }
}

impl Dropbox {
    pub fn connect(d: &Destination, secret: Option<&str>) -> Result<Dropbox, Fail> {
        let v: Value = secret.and_then(|s| serde_json::from_str(s).ok()).ok_or_else(|| Fail::stop(format!("{} är inte inloggad hos Dropbox; logga in under Mottagare", d.name)))?;
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let agent = agent(d, true)?;
        let r = agent.post(&token_url()).send_form([("grant_type", "refresh_token"), ("refresh_token", s("refresh_token").as_str()), ("client_id", s("client_id").as_str())]).map_err(http_err)?;
        if matches!(r.status().as_u16(), 400 | 401) {
            return Err(Fail::stop("Dropbox-inloggningen gäller inte längre; logga in igen under Mottagare"));
        }
        let mut r = ok("Dropbox-inloggning", r)?;
        let t: Value = r.body_mut().read_json().map_err(|e| Fail::retry(e.to_string()))?;
        let token = t["access_token"].as_str().ok_or_else(|| Fail::retry("Dropbox gav ingen åtkomsttoken"))?.to_string();
        Ok(Dropbox { agent, token })
    }

    fn rpc(&self, endpoint: &str, body: Value) -> Result<Resp, Fail> {
        self.agent
            .post(format!("{}/2/{endpoint}", api()))
            .header("authorization", format!("Bearer {}", self.token))
            .header("content-type", "application/json")
            .send(body.to_string())
            .map_err(http_err)
    }

    /// Anrop till innehållsadressen med argumentet i rubriken och `len` byte från `body` som innehåll.
    fn content(&self, endpoint: &str, a: Value, body: Option<(&mut dyn Read, u64)>) -> Result<Resp, Fail> {
        let b = ureq::http::Request::post(format!("{}/2/{endpoint}", content()))
            .header("authorization", format!("Bearer {}", self.token))
            .header("dropbox-api-arg", arg(&a));
        let r = match body {
            Some((rd, len)) => self.agent.run(b.header("content-type", "application/octet-stream").header("content-length", len).body(ureq::SendBody::from_reader(rd)).map_err(|e| Fail::stop(e.to_string()))?),
            None => self.agent.run(b.body(()).map_err(|e| Fail::stop(e.to_string()))?),
        };
        r.map_err(http_err)
    }

    /// Delningslänk till mappen (alla med länken kan se den).
    pub fn share(&mut self, dir: &str) -> Result<String, Fail> {
        let path = dbx_path(dir);
        let r = self.rpc("sharing/create_shared_link_with_settings", json!({ "path": path }))?;
        if r.status().as_u16() != 409 {
            let mut r = ok("delning", r)?;
            let v: Value = r.body_mut().read_json().map_err(|e| Fail::retry(e.to_string()))?;
            return v["url"].as_str().map(str::to_string).ok_or_else(|| Fail::retry("Dropbox gav ingen länk"));
        }
        let (_, sum) = summary(r);
        if !sum.starts_with("shared_link_already_exists") {
            return Err(conflict(dir, &sum));
        }
        let mut r = ok("delning", self.rpc("sharing/list_shared_links", json!({ "path": path, "direct_only": true }))?)?;
        let v: Value = r.body_mut().read_json().map_err(|e| Fail::retry(e.to_string()))?;
        v["links"][0]["url"].as_str().map(str::to_string).ok_or_else(|| Fail::retry("Dropbox gav ingen länk"))
    }

    fn upload_session(&self, local: &Path, path: &str, len: u64) -> Result<(), Fail> {
        let mut r = ok(path, self.content("files/upload_session/start", json!({ "close": false }), Some((&mut std::io::empty(), 0)))?)?;
        let sid = r.body_mut().read_json::<Value>().map_err(|e| Fail::retry(e.to_string()))?["session_id"].as_str().ok_or_else(|| Fail::retry("Dropbox gav ingen session"))?.to_string();
        let (mut offset, mut failures) = (0u64, 0);
        while offset < len {
            let n = CHUNK.min(len - offset);
            let mut f = open_at(local, offset)?.take(n);
            let res = self.content("files/upload_session/append_v2", json!({ "cursor": { "session_id": sid, "offset": offset }, "close": false }), Some((&mut f, n)));
            match res {
                Ok(r) if r.status().is_success() => offset += n,
                Ok(r) if r.status().as_u16() == 409 => {
                    let mut r = r;
                    let v: Value = r.body_mut().read_json().unwrap_or_default();
                    // Dropbox har redan fått en del (t.ex. när svaret gick förlorat): fortsätt där.
                    match v["error"]["correct_offset"].as_u64() {
                        Some(c) => offset = c,
                        None => return Err(conflict(path, v["error_summary"].as_str().unwrap_or_default())),
                    }
                }
                Ok(r) if r.status().as_u16() < 500 && r.status().as_u16() != 429 => return ok(path, r).map(|_| ()),
                _ if failures < RETRIES => {
                    failures += 1;
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
                Ok(r) => return ok(path, r).map(|_| ()),
                Err(f) => return Err(f),
            }
        }
        let commit = json!({ "cursor": { "session_id": sid, "offset": len }, "commit": { "path": path, "mode": "add", "autorename": false, "mute": true } });
        let r = self.content("files/upload_session/finish", commit, Some((&mut std::io::empty(), 0)))?;
        if r.status().as_u16() == 409 {
            return Err(conflict(path, &summary(r).1));
        }
        ok(path, r).map(|_| ())
    }

    fn list_into(&self, mut r: Resp, out: &mut Vec<(String, u64)>) -> Result<Option<String>, Fail> {
        let v: Value = r.body_mut().with_config().limit(64 << 20).read_json().map_err(|e| Fail::retry(e.to_string()))?;
        for e in v["entries"].as_array().into_iter().flatten() {
            if e[".tag"] == "file" {
                let p = e["path_display"].as_str().unwrap_or_default();
                // Relativt till Dropbox rot, utan inledande snedstreck, som för S3 och WebDAV.
                out.push((p.trim_start_matches('/').to_string(), e["size"].as_u64().unwrap_or(0)));
            }
        }
        Ok(if v["has_more"] == true { v["cursor"].as_str().map(str::to_string) } else { None })
    }
}

impl Remote for Dropbox {
    fn size(&mut self, path: &str) -> Result<Option<u64>, Fail> {
        let r = self.rpc("files/get_metadata", json!({ "path": dbx_path(path) }))?;
        if r.status().as_u16() == 409 {
            let (_, sum) = summary(r);
            return if sum.starts_with("path/not_found") { Ok(None) } else { Err(conflict(path, &sum)) };
        }
        let mut r = ok(path, r)?;
        let v: Value = r.body_mut().read_json().map_err(|e| Fail::retry(e.to_string()))?;
        Ok((v[".tag"] == "file").then(|| v["size"].as_u64().unwrap_or(0)))
    }
    fn mkdirs(&mut self, _dir: &str) -> Result<(), Fail> {
        Ok(()) // Dropbox skapar mapparna när filen sparas
    }
    fn put(&mut self, local: &Path, remote: &str, _offset: u64) -> Result<(), Fail> {
        let path = dbx_path(remote);
        let len = std::fs::metadata(local).map_err(|e| Fail::stop(format!("{}: {e}", local.display())))?.len();
        if len > CHUNK {
            return self.upload_session(local, &path, len);
        }
        let mut f = open_at(local, 0)?;
        let r = self.content("files/upload", json!({ "path": path, "mode": "add", "autorename": false, "mute": true }), Some((&mut f, len)))?;
        if r.status().as_u16() == 409 {
            return Err(conflict(remote, &summary(r).1));
        }
        ok(remote, r).map(|_| ())
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), Fail> {
        let r = self.rpc("files/move_v2", json!({ "from_path": dbx_path(from), "to_path": dbx_path(to), "autorename": false }))?;
        if r.status().as_u16() == 409 {
            return Err(conflict(to, &summary(r).1));
        }
        ok(to, r).map(|_| ())
    }
    fn remove(&mut self, path: &str) -> Result<(), Fail> {
        let r = self.rpc("files/delete_v2", json!({ "path": dbx_path(path) }))?;
        if r.status().as_u16() == 409 {
            let (_, sum) = summary(r);
            return if sum.contains("not_found") { Ok(()) } else { Err(conflict(path, &sum)) };
        }
        ok(path, r).map(|_| ())
    }
    fn can_resume(&self) -> bool {
        false // fortsättningen sker inom put, med Dropbox egen session
    }
    fn list(&mut self, dir: &str) -> Result<Vec<(String, u64)>, Fail> {
        let root = dbx_path(dir);
        let mut out = vec![];
        let r = self.rpc("files/list_folder", json!({ "path": root, "recursive": true, "limit": 2000 }))?;
        if r.status().as_u16() == 409 {
            return Err(conflict(dir, &summary(r).1));
        }
        let mut cursor = self.list_into(ok(dir, r)?, &mut out)?;
        while let Some(c) = cursor {
            let r = ok(dir, self.rpc("files/list_folder/continue", json!({ "cursor": c }))?)?;
            cursor = self.list_into(r, &mut out)?;
        }
        out.sort();
        Ok(out)
    }
    fn get(&mut self, remote: &str, local: &Path) -> Result<u64, Fail> {
        let r = self.content("files/download", json!({ "path": dbx_path(remote) }), None)?;
        if r.status().as_u16() == 409 {
            return Err(conflict(remote, &summary(r).1));
        }
        save(ok(remote, r)?, local)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn header_argument_is_ascii_only() {
        let a = super::arg(&serde_json::json!({ "path": "/Leveranser/Göteborg 😀" }));
        assert!(a.is_ascii(), "{a}");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&a).unwrap()["path"], "/Leveranser/Göteborg 😀");
        assert_eq!(super::dbx_path("/a//b/"), "/a/b");
        assert_eq!(super::dbx_path(""), "");
    }
}
