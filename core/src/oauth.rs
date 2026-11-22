//! Inloggning i webbläsaren för molntjänster (Google Drive, Dropbox, Box): OAuth med omdirigering till den här
//! datorn, `state` mot förfalskade svar och PKCE där tjänsten stöder det. Svaret från tjänstens tokenadress
//! returneras som JSON; varje tjänst sparar det den behöver i nyckelringen.
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

const LOGIN_WAIT: Duration = Duration::from_secs(300);

/// Fast port för tjänster som kräver en registrerad omdirigering med exakt port (Dropbox och Box):
/// `http://localhost:53682/callback`.
pub const FIXED_PORT: u16 = 53682;

pub struct Provider<'a> {
    /// Tjänstens namn i texterna.
    pub name: &'a str,
    pub auth_url: String,
    pub token_url: String,
    /// Extra parametrar till inloggningssidan (scope, offline-åtkomst).
    pub params: Vec<(&'a str, &'a str)>,
    pub pkce: bool,
    /// `None`: `http://127.0.0.1:<valfri port>` (Google). `Some(port)`: `http://localhost:<port>/callback`.
    pub fixed_port: Option<u16>,
}

pub fn random(n: usize) -> String {
    use ring::rand::SecureRandom;
    const CH: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
    let mut b = vec![0u8; n];
    ring::rand::SystemRandom::new().fill(&mut b).expect("slumptal");
    b.iter().map(|x| CH[*x as usize % CH.len()] as char).collect()
}

pub fn challenge(verifier: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()))
}

/// Öppnar adressen i användarens webbläsare.
pub fn open_browser(url: &str) {
    #[cfg(windows)]
    let _ = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

fn reply(s: &mut std::net::TcpStream, ok: bool, text: &str) {
    let body = format!("<!doctype html><meta charset=utf-8><title>Urval</title><body style=\"font:16px system-ui;margin:3em\"><h1>{}</h1><p>{text}</p>", if ok { "Klart" } else { "Inloggningen misslyckades" });
    let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
}

/// Loggar in: `open` får inloggningsadressen (normalt `open_browser`). Väntar högst fem minuter och returnerar
/// tjänstens tokensvar (med `refresh_token`).
pub fn login(p: &Provider, client_id: &str, client_secret: Option<&str>, open: &dyn Fn(&str)) -> Result<Value, String> {
    let (l, redirect) = match p.fixed_port {
        None => {
            let l = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
            let port = l.local_addr().map_err(|e| e.to_string())?.port();
            (l, format!("http://127.0.0.1:{port}"))
        }
        Some(port) => {
            let l = std::net::TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("porten {port} för inloggningen är upptagen: {e}"))?;
            (l, format!("http://localhost:{port}/callback"))
        }
    };
    let (verifier, state) = (random(64), random(24));
    let mut u = url::Url::parse(&p.auth_url).map_err(|e| e.to_string())?;
    {
        let mut q = u.query_pairs_mut();
        q.append_pair("client_id", client_id).append_pair("redirect_uri", &redirect).append_pair("response_type", "code").append_pair("state", &state);
        if p.pkce {
            q.append_pair("code_challenge", &challenge(&verifier)).append_pair("code_challenge_method", "S256");
        }
        for (k, v) in &p.params {
            q.append_pair(k, v);
        }
    }
    open(u.as_str());

    l.set_nonblocking(true).map_err(|e| e.to_string())?;
    let t0 = Instant::now();
    let code = loop {
        if t0.elapsed() > LOGIN_WAIT {
            return Err("ingen inloggning inom fem minuter".into());
        }
        let mut s = match l.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        s.set_nonblocking(false).ok();
        s.set_read_timeout(Some(Duration::from_secs(10))).ok();
        let mut line = String::new();
        BufReader::new(&s).read_line(&mut line).ok();
        let path = line.split_whitespace().nth(1).unwrap_or("/");
        let q: HashMap<String, String> = url::Url::parse(&format!("http://x{path}")).map(|u| u.query_pairs().into_owned().collect()).unwrap_or_default();
        if q.get("state") != Some(&state) {
            reply(&mut s, false, "Svaret hörde inte till den här inloggningen."); // t.ex. favicon eller en gammal flik
            continue;
        }
        if let Some(e) = q.get("error") {
            reply(&mut s, false, "Du kan stänga fliken.");
            return Err(format!("{} nekade inloggningen: {e}", p.name));
        }
        let Some(code) = q.get("code") else { continue };
        reply(&mut s, true, &format!("Urval är inloggat hos {}. Du kan stänga fliken.", p.name));
        break code.clone();
    };

    let mut form = vec![("client_id", client_id), ("code", code.as_str()), ("grant_type", "authorization_code"), ("redirect_uri", redirect.as_str())];
    if let Some(s) = client_secret {
        form.push(("client_secret", s));
    }
    if p.pkce {
        form.push(("code_verifier", verifier.as_str()));
    }
    let a: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
    let mut r = a.post(&p.token_url).send_form(form).map_err(|e| e.to_string())?;
    let v: Value = r.body_mut().read_json().map_err(|e| format!("{}: {e}", p.name))?;
    if v.get("refresh_token").and_then(Value::as_str).is_none() {
        return Err(format!("{} gav ingen refresh-token: {v}", p.name));
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    #[test]
    fn pkce_challenge_is_base64url_sha256() {
        // Värdet räknat fristående med Pythons hashlib och base64.urlsafe_b64encode.
        assert_eq!(super::challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWXcxXwk"), "EuhrCo_9Wfk7QtQZDJNx1EJWnXsXjDTl488XD7FPmHU");
    }
}
