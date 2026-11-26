//! Överföring till en server (SPEC 6.2): FTP och FTPS med suppaftp/rustls, SFTP och SCP med russh. Varje protokoll
//! ger samma få operationer, så att kön inte behöver veta vilket som används.
use crate::dest::{self, Destination};
use std::io::{Read, Seek, SeekFrom};
use std::net::ToSocketAddrs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(30);

/// Ett misslyckande. `retry` = nätet eller servern kan bli bättre; annars krävs en ändring av dig
/// (fel lösenord, okänd värdnyckel, certifikatfel).
#[derive(Debug, Clone)]
pub struct Fail {
    pub msg: String,
    pub retry: bool,
    /// SSH: serverns fingeravtryck när det inte är känt; bekräftas med `dest::trust_host`.
    pub host_key: Option<String>,
}

impl Fail {
    pub(crate) fn retry(msg: impl Into<String>) -> Fail {
        Fail { msg: msg.into(), retry: true, host_key: None }
    }
    pub(crate) fn stop(msg: impl Into<String>) -> Fail {
        Fail { msg: msg.into(), retry: false, host_key: None }
    }
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

pub trait Remote: Send {
    /// Filens storlek, `None` om den inte finns.
    fn size(&mut self, path: &str) -> Result<Option<u64>, Fail>;
    /// Skapar katalogen och dess föräldrar; befintliga kataloger är inget fel.
    fn mkdirs(&mut self, dir: &str) -> Result<(), Fail>;
    /// Skriver `local` till `remote` från byte `offset` (0 = hela filen, annars fortsättning).
    fn put(&mut self, local: &Path, remote: &str, offset: u64) -> Result<(), Fail>;
    fn rename(&mut self, from: &str, to: &str) -> Result<(), Fail>;
    fn remove(&mut self, path: &str) -> Result<(), Fail>;
    /// Kan fortsätta en avbruten överföring.
    fn can_resume(&self) -> bool {
        true
    }
    /// Alla filer under `dir`, rekursivt, som (sökväg, storlek). Används vid import från molnet.
    fn list(&mut self, _dir: &str) -> Result<Vec<(String, u64)>, Fail> {
        Err(Fail::stop("den här mottagartypen kan inte användas som källa för import (S3, WebDAV, Dropbox, Box och OneDrive)"))
    }
    /// Hämtar `remote` till `local` och returnerar antalet byte.
    fn get(&mut self, _remote: &str, _local: &Path) -> Result<u64, Fail> {
        Err(Fail::stop("den här mottagartypen kan inte användas som källa för import (S3, WebDAV, Dropbox, Box och OneDrive)"))
    }
}

pub fn connect(d: &Destination, secret: Option<&str>) -> Result<Box<dyn Remote>, Fail> {
    d.check().map_err(Fail::stop)?;
    match d.protocol.as_str() {
        "s3" => S3::connect(d, secret.unwrap_or("")).map(|f| Box::new(f) as Box<dyn Remote>),
        "webdav" => Dav::connect(d, secret.unwrap_or("")).map(|f| Box::new(f) as Box<dyn Remote>),
        "gdrive" => crate::gdrive::Drive::connect(d, secret).map(|f| Box::new(f) as Box<dyn Remote>),
        "dropbox" => crate::dropbox::Dropbox::connect(d, secret).map(|f| Box::new(f) as Box<dyn Remote>),
        "box" => crate::boxcom::BoxCom::connect(d, secret).map(|f| Box::new(f) as Box<dyn Remote>),
        "onedrive" => crate::onedrive::OneDrive::connect(d, secret).map(|f| Box::new(f) as Box<dyn Remote>),
        "ftp" | "ftps" => Ftp::connect(d, secret.unwrap_or("")).map(|f| Box::new(f) as Box<dyn Remote>),
        _ => Ssh::connect(d, secret).map(|s| Box::new(s) as Box<dyn Remote>),
    }
}

/// Delningslänk till mappen `dir` hos mottagaren (Google Drive, Dropbox, Box och OneDrive). Alla med länken kan se mappen.
pub fn share_link(d: &Destination, secret: Option<&str>, dir: &str) -> Result<String, String> {
    let r = match d.protocol.as_str() {
        "gdrive" => crate::gdrive::Drive::connect(d, secret).and_then(|mut g| g.share(dir)),
        "dropbox" => crate::dropbox::Dropbox::connect(d, secret).and_then(|mut g| g.share(dir)),
        "box" => crate::boxcom::BoxCom::connect(d, secret).and_then(|mut g| g.share(dir)),
        "onedrive" => crate::onedrive::OneDrive::connect(d, secret).and_then(|mut g| g.share(dir)),
        _ => return Err(format!("{} kan inte ge delningslänkar (bara Google Drive, Dropbox, Box och OneDrive)", d.name)),
    };
    r.map_err(|f| f.msg)
}

fn parent_dirs(dir: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = if dir.starts_with('/') { "/".to_string() } else { String::new() };
    for part in dir.split('/').filter(|p| !p.is_empty()) {
        if !cur.is_empty() && !cur.ends_with('/') {
            cur.push('/');
        }
        cur.push_str(part);
        out.push(cur.clone());
    }
    out
}

pub(crate) fn open_at(local: &Path, offset: u64) -> Result<std::fs::File, Fail> {
    let mut f = std::fs::File::open(local).map_err(|e| Fail::stop(format!("{}: {e}", local.display())))?;
    f.seek(SeekFrom::Start(offset)).map_err(|e| Fail::stop(e.to_string()))?;
    Ok(f)
}

// ---------- FTP och FTPS ----------

use suppaftp::types::FileType;
use suppaftp::{FtpError, RustlsConnector, RustlsFtpStream};

/// `size_ok` blir falsk om servern inte kan SIZE; då kan storleken inte kontrolleras och sändningen inte fortsättas.
struct Ftp(RustlsFtpStream, bool);

fn tls_config(d: &Destination) -> Result<rustls::ClientConfig, Fail> {
    let mut roots = rustls::RootCertStore::empty();
    for c in rustls_native_certs::load_native_certs().certs {
        roots.add(c).ok();
    }
    if !d.ca_cert.is_empty() {
        use rustls::pki_types::pem::PemObject;
        let certs = rustls::pki_types::CertificateDer::pem_file_iter(&d.ca_cert).map_err(|e| Fail::stop(format!("{}: {e}", d.ca_cert)))?;
        for c in certs {
            roots.add(c.map_err(|e| Fail::stop(format!("{}: {e}", d.ca_cert)))?).map_err(|e| Fail::stop(format!("{}: {e}", d.ca_cert)))?;
        }
    }
    Ok(rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| Fail::stop(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth())
}

fn ftp_err(e: FtpError) -> Fail {
    match &e {
        FtpError::SecureError(_) => Fail::stop(format!("TLS: {e}")),
        FtpError::UnexpectedResponse(r) if r.status.code() == 530 => Fail::stop(format!("inloggningen nekades: {e}")),
        _ => Fail::retry(e.to_string()),
    }
}

impl Ftp {
    fn connect(d: &Destination, password: &str) -> Result<Ftp, Fail> {
        let addr = (d.host.as_str(), d.port()).to_socket_addrs().map_err(|e| Fail::retry(format!("{}: {e}", d.host)))?.next().ok_or_else(|| Fail::retry(format!("{}: ingen adress", d.host)))?;
        let mut s = RustlsFtpStream::connect_timeout(addr, TIMEOUT).map_err(|e| Fail::retry(format!("ingen kontakt med {}:{} ({e})", d.host, d.port())))?;
        if d.active_mode {
            s = s.active_mode(TIMEOUT);
        }
        if d.protocol == "ftps" {
            s = s.into_secure(RustlsConnector::from(Arc::new(tls_config(d)?)), &d.host).map_err(|e| Fail::stop(format!("TLS: {e}")))?;
        }
        s.get_ref().set_read_timeout(Some(TIMEOUT)).ok();
        s.login(d.user.as_str(), password).map_err(|e| match e {
            FtpError::UnexpectedResponse(_) => Fail::stop(format!("inloggningen nekades: {e}")),
            e => ftp_err(e),
        })?;
        s.transfer_type(FileType::Binary).map_err(ftp_err)?;
        Ok(Ftp(s, true))
    }
}

impl Remote for Ftp {
    fn size(&mut self, path: &str) -> Result<Option<u64>, Fail> {
        match self.0.size(path) {
            Ok(n) => Ok(Some(n as u64)),
            Err(FtpError::UnexpectedResponse(r)) if r.status.code() == 550 => Ok(None),
            Err(FtpError::UnexpectedResponse(r)) if [500, 502, 504].contains(&r.status.code()) => {
                self.1 = false;
                Ok(None)
            }
            Err(e) => Err(ftp_err(e)),
        }
    }
    fn mkdirs(&mut self, dir: &str) -> Result<(), Fail> {
        for p in parent_dirs(dir) {
            let _ = self.0.mkdir(&p); // finns redan eller får inte skapas; put säger till om katalogen saknas
        }
        Ok(())
    }
    fn put(&mut self, local: &Path, remote: &str, offset: u64) -> Result<(), Fail> {
        let mut f = open_at(local, offset)?;
        // APPE i stället för REST+STOR vid fortsättning: fler servrar stöder det.
        if offset > 0 { self.0.append_file(remote, &mut f) } else { self.0.put_file(remote, &mut f) }.map(|_| ()).map_err(ftp_err)
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), Fail> {
        self.0.rename(from, to).map_err(ftp_err)
    }
    fn remove(&mut self, path: &str) -> Result<(), Fail> {
        self.0.rm(path).map_err(ftp_err)
    }
    fn can_resume(&self) -> bool {
        self.1
    }
}

impl Drop for Ftp {
    fn drop(&mut self) {
        let _ = self.0.quit();
    }
}

// ---------- SFTP och SCP ----------

use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{OpenFlags, StatusCode};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

struct HostCheck {
    expected: Option<String>,
    seen: Arc<Mutex<Option<String>>>,
}

impl russh::client::Handler for HostCheck {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let fp = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.fingerprint(HashAlg::Sha256).to_string(),
            PublicKeyOrCertificate::Certificate(c) => c.public_key().fingerprint(HashAlg::Sha256).to_string(),
        };
        let ok = self.expected.as_deref() == Some(fp.as_str());
        *self.seen.lock().unwrap() = Some(fp);
        Ok(ok)
    }
}

struct Ssh {
    rt: tokio::runtime::Runtime,
    handle: russh::client::Handle<HostCheck>,
    sftp: Option<SftpSession>,
}

fn ssh_err(e: impl std::fmt::Display) -> Fail {
    Fail::retry(e.to_string())
}

fn sftp_err(e: russh_sftp::client::error::Error) -> Fail {
    match &e {
        russh_sftp::client::error::Error::Status(s) if s.status_code == StatusCode::PermissionDenied => Fail::stop(format!("åtkomst nekad: {e}")),
        _ => Fail::retry(e.to_string()),
    }
}

impl Ssh {
    fn connect(d: &Destination, secret: Option<&str>) -> Result<Ssh, Fail> {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(ssh_err)?;
        let seen = Arc::new(Mutex::new(None));
        let check = HostCheck { expected: dest::known_host(&d.host, d.port()), seen: seen.clone() };
        let config = Arc::new(russh::client::Config { inactivity_timeout: Some(Duration::from_secs(120)), ..Default::default() });
        let (handle, sftp) = rt.block_on(async {
            let mut h = match tokio::time::timeout(TIMEOUT, russh::client::connect(config, (d.host.as_str(), d.port()), check)).await {
                Err(_) => return Err(Fail::retry(format!("{}: ingen kontakt inom {} s", d.host, TIMEOUT.as_secs()))),
                Ok(Err(russh::Error::UnknownKey)) => {
                    let fp = seen.lock().unwrap().clone().unwrap_or_default();
                    let known = dest::known_host(&d.host, d.port());
                    let msg = match known {
                        Some(k) => format!("serverns värdnyckel har ändrats (nu {fp}, tidigare {k}); kontrollera med serverns ägare innan du litar på den"),
                        None => format!("okänd server; bekräfta värdnyckeln {fp}"),
                    };
                    return Err(Fail { msg, retry: false, host_key: Some(fp) });
                }
                Ok(Err(e)) => return Err(ssh_err(e)),
                Ok(Ok(h)) => h,
            };
            let auth = if d.key_file.is_empty() {
                h.authenticate_password(d.user.as_str(), secret.unwrap_or("")).await.map_err(ssh_err)?
            } else {
                let key = russh::keys::load_secret_key(&d.key_file, secret).map_err(|e| Fail::stop(format!("{}: {e}", d.key_file)))?;
                let alg = h.best_supported_rsa_hash().await.map_err(ssh_err)?.flatten();
                h.authenticate_publickey(d.user.as_str(), PrivateKeyWithHashAlg::new(Arc::new(key), alg)).await.map_err(ssh_err)?
            };
            if !auth.success() {
                return Err(Fail::stop(format!("inloggningen nekades för {}", d.user)));
            }
            let sftp = if d.protocol == "sftp" {
                let ch = h.channel_open_session().await.map_err(ssh_err)?;
                ch.request_subsystem(true, "sftp").await.map_err(ssh_err)?;
                Some(SftpSession::new(ch.into_stream()).await.map_err(sftp_err)?)
            } else {
                None
            };
            Ok((h, sftp))
        })?;
        Ok(Ssh { rt, handle, sftp })
    }

    /// SCP: kör ett kommando och returnerar (utdata, slutkod).
    fn exec(&mut self, cmd: &str) -> Result<(String, u32), Fail> {
        self.rt.block_on(async {
            let mut ch = self.handle.channel_open_session().await.map_err(ssh_err)?;
            ch.exec(true, cmd).await.map_err(ssh_err)?;
            let (mut out, mut code) = (Vec::new(), 1);
            while let Some(m) = ch.wait().await {
                match m {
                    russh::ChannelMsg::Data { data } | russh::ChannelMsg::ExtendedData { data, .. } => out.extend_from_slice(&data),
                    russh::ChannelMsg::ExitStatus { exit_status } => code = exit_status,
                    _ => {}
                }
            }
            Ok((String::from_utf8_lossy(&out).trim().to_string(), code))
        })
    }

    fn scp_put(&mut self, local: &Path, remote: &str) -> Result<(), Fail> {
        let (dir, name) = remote.rsplit_once('/').unwrap_or(("", remote));
        let size = std::fs::metadata(local).map_err(|e| Fail::stop(e.to_string()))?.len();
        let mut f = open_at(local, 0)?;
        self.rt.block_on(async {
            let ch = self.handle.channel_open_session().await.map_err(ssh_err)?;
            ch.exec(true, format!("scp -t {}", quote(if dir.is_empty() { "." } else { dir }))).await.map_err(ssh_err)?;
            let mut s = ch.into_stream();
            async fn ack<S: tokio::io::AsyncRead + Unpin>(s: &mut S) -> Result<(), Fail> {
                let mut b = [0u8; 1];
                s.read_exact(&mut b).await.map_err(ssh_err)?;
                if b[0] == 0 {
                    return Ok(());
                }
                let mut msg = Vec::new();
                let mut c = [0u8; 1];
                while s.read_exact(&mut c).await.is_ok() && c[0] != b'\n' {
                    msg.push(c[0]);
                }
                Err(Fail::retry(format!("scp: {}", String::from_utf8_lossy(&msg))))
            }
            ack(&mut s).await?;
            s.write_all(format!("C0644 {size} {name}\n").as_bytes()).await.map_err(ssh_err)?;
            ack(&mut s).await?;
            let mut buf = vec![0u8; 256 * 1024];
            loop {
                let n = f.read(&mut buf).map_err(|e| Fail::stop(e.to_string()))?;
                if n == 0 {
                    break;
                }
                s.write_all(&buf[..n]).await.map_err(ssh_err)?;
            }
            s.write_all(&[0]).await.map_err(ssh_err)?;
            ack(&mut s).await?;
            s.shutdown().await.ok();
            Ok(())
        })
    }
}

/// Citerar för ett skal på servern (SCP och mkdir -p).
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

impl Remote for Ssh {
    fn size(&mut self, path: &str) -> Result<Option<u64>, Fail> {
        let Some(sftp) = &self.sftp else { return Ok(None) }; // SCP kan inte fråga
        match self.rt.block_on(sftp.metadata(path.to_string())) {
            Ok(m) => Ok(Some(m.len())),
            Err(russh_sftp::client::error::Error::Status(s)) if s.status_code == StatusCode::NoSuchFile => Ok(None),
            Err(e) => Err(sftp_err(e)),
        }
    }
    fn mkdirs(&mut self, dir: &str) -> Result<(), Fail> {
        if dir.is_empty() {
            return Ok(());
        }
        match &self.sftp {
            Some(sftp) => {
                for p in parent_dirs(dir) {
                    let _ = self.rt.block_on(sftp.create_dir(p));
                }
                Ok(())
            }
            None => {
                let (out, code) = self.exec(&format!("mkdir -p {}", quote(dir)))?;
                if code == 0 { Ok(()) } else { Err(Fail::retry(format!("mkdir {dir}: {out}"))) }
            }
        }
    }
    fn put(&mut self, local: &Path, remote: &str, offset: u64) -> Result<(), Fail> {
        let Some(sftp) = &self.sftp else { return self.scp_put(local, remote) };
        let mut f = open_at(local, offset)?;
        self.rt.block_on(async {
            let flags = OpenFlags::CREATE | OpenFlags::WRITE | if offset == 0 { OpenFlags::TRUNCATE } else { OpenFlags::empty() };
            let mut rf = sftp.open_with_flags(remote.to_string(), flags).await.map_err(sftp_err)?;
            rf.seek(SeekFrom::Start(offset)).await.map_err(ssh_err)?;
            let mut buf = vec![0u8; 256 * 1024];
            loop {
                let n = f.read(&mut buf).map_err(|e| Fail::stop(e.to_string()))?;
                if n == 0 {
                    break;
                }
                rf.write_all(&buf[..n]).await.map_err(ssh_err)?;
            }
            rf.shutdown().await.map_err(ssh_err)
        })
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), Fail> {
        match &self.sftp {
            Some(sftp) => self.rt.block_on(sftp.rename(from.to_string(), to.to_string())).map_err(sftp_err),
            None => Err(Fail::stop("SCP kan inte döpa om filer")),
        }
    }
    fn remove(&mut self, path: &str) -> Result<(), Fail> {
        match &self.sftp {
            Some(sftp) => self.rt.block_on(sftp.remove_file(path.to_string())).map_err(sftp_err),
            None => {
                let (out, code) = self.exec(&format!("rm -f {}", quote(path)))?;
                if code == 0 { Ok(()) } else { Err(Fail::retry(format!("rm {path}: {out}"))) }
            }
        }
    }
    fn can_resume(&self) -> bool {
        self.sftp.is_some()
    }
}

impl Drop for Ssh {
    fn drop(&mut self) {
        let h = &self.handle;
        let _ = self.rt.block_on(h.disconnect(russh::Disconnect::ByApplication, "", ""));
    }
}

// ---------- S3 och WebDAV över HTTP(S) ----------

/// HTTP-klient för S3, WebDAV och Drive. `redirects = false` när 3xx är svar i protokollet (Drives 308).
pub(crate) fn agent(d: &Destination, redirects: bool) -> Result<ureq::Agent, Fail> {
    use ureq::tls::{RootCerts, TlsConfig};
    let roots = if d.ca_cert.is_empty() {
        RootCerts::PlatformVerifier
    } else {
        let pem = std::fs::read(&d.ca_cert).map_err(|e| Fail::stop(format!("{}: {e}", d.ca_cert)))?;
        let certs: Vec<_> = ureq::tls::parse_pem(&pem).filter_map(|i| match i {
            Ok(ureq::tls::PemItem::Certificate(c)) => Some(c),
            _ => None,
        }).collect();
        RootCerts::new_with_certs(&certs)
    };
    Ok(ureq::Agent::config_builder()
        .http_status_as_error(false)
        .allow_non_standard_methods(true)
        .max_redirects(if redirects { 10 } else { 0 })
        .timeout_connect(Some(TIMEOUT))
        .timeout_recv_response(Some(Duration::from_secs(120)))
        .tls_config(TlsConfig::builder().root_certs(roots).build())
        .build()
        .into())
}

pub(crate) fn http_err(e: ureq::Error) -> Fail {
    match e {
        ureq::Error::Io(_) | ureq::Error::Timeout(_) | ureq::Error::HostNotFound | ureq::Error::ConnectionFailed | ureq::Error::Protocol(_) | ureq::Error::BodyStalled => Fail::retry(e.to_string()),
        // TLS-fel och felaktiga adresser blir inte bättre av ett nytt försök.
        e => Fail::stop(e.to_string()),
    }
}

pub(crate) type Resp = ureq::http::Response<ureq::Body>;

/// Lyckat svar eller ett fel med serverns förklaring (S3:s `<Code>`/`<Message>` eller början av texten).
pub(crate) fn ok(what: &str, mut r: Resp) -> Result<Resp, Fail> {
    let s = r.status().as_u16();
    if (200..300).contains(&s) {
        return Ok(r);
    }
    let body = r.body_mut().read_to_string().unwrap_or_default();
    let why = match (elements(&body, "Code").first(), elements(&body, "Message").first()) {
        (Some(c), Some(m)) => format!("{c}: {m}"),
        (Some(c), None) => c.to_string(),
        _ => body.chars().take(200).collect::<String>().trim().to_string(),
    };
    let msg = format!("{what}: HTTP {s} {why}").trim().to_string();
    Err(match s {
        401 | 403 => Fail::stop(format!("inloggningen nekades ({msg})")),
        408 | 429 | 500..=599 => Fail::retry(msg),
        _ => Fail::stop(msg),
    })
}

pub(crate) fn length(r: &Resp) -> Option<u64> {
    r.headers().get("content-length")?.to_str().ok()?.parse().ok()
}

/// Skriver svaret till `local` via `local.part` och returnerar antalet byte.
pub(crate) fn save(mut r: Resp, local: &Path) -> Result<u64, Fail> {
    if let Some(d) = local.parent() {
        std::fs::create_dir_all(d).map_err(|e| Fail::stop(format!("{}: {e}", d.display())))?;
    }
    let part = local.with_extension(format!("{}.part", local.extension().and_then(|x| x.to_str()).unwrap_or("")));
    let mut f = std::fs::File::create(&part).map_err(|e| Fail::stop(format!("{}: {e}", part.display())))?;
    let n = std::io::copy(&mut r.body_mut().with_config().limit(u64::MAX).reader(), &mut f).map_err(|e| Fail::retry(e.to_string()))?;
    f.sync_all().map_err(|e| Fail::stop(e.to_string()))?;
    drop(f);
    std::fs::rename(&part, local).map_err(|e| Fail::stop(format!("{}: {e}", local.display())))?;
    Ok(n)
}

fn put_file(agent: &ureq::Agent, req: ureq::http::request::Builder, local: &Path) -> Result<Resp, Fail> {
    let len = std::fs::metadata(local).map_err(|e| Fail::stop(format!("{}: {e}", local.display())))?.len();
    let mut f = open_at(local, 0)?;
    let req = req.header("content-length", len).body(ureq::SendBody::from_reader(&mut f)).map_err(|e| Fail::stop(e.to_string()))?;
    agent.run(req).map_err(http_err)
}

/// Innehållet i alla element med det lokala namnet `name`, oavsett prefix (`<d:href>`, `<D:href>`, `<href>`).
/// shortcut: hanterar inte nästlade element med samma namn eller CDATA; räcker för PROPFIND- och S3-svar.
fn elements<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let mut out = vec![];
    let mut rest = xml;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        let Some(end) = rest.find('>') else { break };
        let tag = &rest[..end];
        if tag.starts_with(['/', '?', '!']) {
            continue;
        }
        let tname = tag.split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("");
        if tname.rsplit(':').next() != Some(name) {
            continue;
        }
        if tag.ends_with('/') {
            out.push("");
            continue;
        }
        let body = &rest[end + 1..];
        if let Some(j) = body.find(&format!("</{tname}>")) {
            out.push(&body[..j]);
        }
    }
    out
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

pub(crate) fn segments(p: &str) -> impl Iterator<Item = &str> {
    p.split('/').filter(|s| !s.is_empty())
}

struct S3 {
    agent: ureq::Agent,
    bucket: rusty_s3::Bucket,
    creds: rusty_s3::Credentials,
}

const SIGN: Duration = Duration::from_secs(3600);

impl S3 {
    fn connect(d: &Destination, secret: &str) -> Result<S3, Fail> {
        use rusty_s3::S3Action;
        let url = url::Url::parse(d.host.trim()).map_err(|e| Fail::stop(format!("{}: {e}", d.host)))?;
        // AWS vill ha bucketen i värdnamnet; R2, B2, Wasabi och MinIO klarar sökvägsformen, som inte kräver DNS per bucket.
        let style = if url.host_str().is_some_and(|h| h.ends_with("amazonaws.com")) { rusty_s3::UrlStyle::VirtualHost } else { rusty_s3::UrlStyle::Path };
        let region = if d.region.trim().is_empty() { "us-east-1" } else { d.region.trim() };
        let bucket = rusty_s3::Bucket::new(url, style, d.bucket.trim().to_string(), region.to_string()).map_err(|e| Fail::stop(e.to_string()))?;
        let s = S3 { agent: agent(d, true)?, bucket, creds: rusty_s3::Credentials::new(d.user.trim(), secret) };
        // Fel nyckel eller bucket syns direkt, inte först vid första filen.
        let mut l = s.bucket.list_objects_v2(Some(&s.creds));
        l.with_max_keys(1);
        ok("bucket", s.agent.get(l.sign(SIGN).as_str()).call().map_err(http_err)?)?;
        Ok(s)
    }
}

fn s3_key(p: &str) -> &str {
    p.trim_start_matches('/')
}

impl Remote for S3 {
    fn size(&mut self, path: &str) -> Result<Option<u64>, Fail> {
        use rusty_s3::S3Action;
        let r = self.agent.head(self.bucket.head_object(Some(&self.creds), s3_key(path)).sign(SIGN).as_str()).call().map_err(http_err)?;
        if r.status().as_u16() == 404 {
            return Ok(None);
        }
        let r = ok(path, r)?;
        Ok(length(&r))
    }
    fn mkdirs(&mut self, _dir: &str) -> Result<(), Fail> {
        Ok(()) // S3 har inga kataloger, bara nycklar med snedstreck
    }
    fn put(&mut self, local: &Path, remote: &str, _offset: u64) -> Result<(), Fail> {
        use rusty_s3::S3Action;
        let url = self.bucket.put_object(Some(&self.creds), s3_key(remote)).sign(SIGN);
        ok(remote, put_file(&self.agent, ureq::http::Request::put(url.as_str()), local)?).map(|_| ())
    }
    fn rename(&mut self, _from: &str, _to: &str) -> Result<(), Fail> {
        Err(Fail::stop("S3 kan inte döpa om filer"))
    }
    fn remove(&mut self, path: &str) -> Result<(), Fail> {
        use rusty_s3::S3Action;
        let r = self.agent.delete(self.bucket.delete_object(Some(&self.creds), s3_key(path)).sign(SIGN).as_str()).call().map_err(http_err)?;
        if r.status().as_u16() == 404 { Ok(()) } else { ok(path, r).map(|_| ()) }
    }
    fn can_resume(&self) -> bool {
        false // shortcut: hela filen skickas om; multipart-uppladdning behövs först för filer över 5 GB
    }
    fn list(&mut self, dir: &str) -> Result<Vec<(String, u64)>, Fail> {
        use rusty_s3::S3Action;
        let prefix = segments(dir).collect::<Vec<_>>().join("/");
        let prefix = if prefix.is_empty() { prefix } else { prefix + "/" };
        let (mut out, mut token) = (vec![], None::<String>);
        loop {
            let mut l = self.bucket.list_objects_v2(Some(&self.creds));
            if !prefix.is_empty() {
                l.with_prefix(prefix.as_str());
            }
            if let Some(t) = &token {
                l.with_continuation_token(t.as_str());
            }
            let mut r = ok("lista", self.agent.get(l.sign(SIGN).as_str()).call().map_err(http_err)?)?;
            let body = r.body_mut().with_config().limit(64 << 20).read_to_string().map_err(http_err)?;
            let page = rusty_s3::actions::ListObjectsV2::parse_response(&body).map_err(|e| Fail::retry(format!("svaret från S3 gick inte att läsa: {e}")))?;
            out.extend(page.contents.into_iter().filter(|c| !c.key.ends_with('/')).map(|c| (c.key, c.size.unwrap_or(0))));
            match page.next_continuation_token {
                Some(t) => token = Some(t),
                None => return Ok(out),
            }
        }
    }
    fn get(&mut self, remote: &str, local: &Path) -> Result<u64, Fail> {
        use rusty_s3::S3Action;
        let r = self.agent.get(self.bucket.get_object(Some(&self.creds), s3_key(remote)).sign(SIGN).as_str()).call().map_err(http_err)?;
        save(ok(remote, r)?, local)
    }
}

struct Dav {
    agent: ureq::Agent,
    base: url::Url,
    auth: Option<String>,
}

impl Dav {
    fn connect(d: &Destination, secret: &str) -> Result<Dav, Fail> {
        use base64::Engine;
        let base = url::Url::parse(d.host.trim()).map_err(|e| Fail::stop(format!("{}: {e}", d.host)))?;
        let auth = (!d.user.is_empty()).then(|| format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{}:{secret}", d.user))));
        let s = Dav { agent: agent(d, true)?, base, auth };
        // Fel lösenord eller adress syns direkt.
        ok("mappen", s.send("PROPFIND", "", &[("depth", "0")])?)?;
        Ok(s)
    }

    fn url(&self, p: &str, dir: bool) -> url::Url {
        let mut u = self.base.clone();
        {
            let mut s = u.path_segments_mut().expect("http-adress");
            s.pop_if_empty().extend(segments(p));
            if dir {
                s.push("");
            }
        }
        u
    }

    fn req(&self, method: &str, u: &url::Url) -> ureq::http::request::Builder {
        let b = ureq::http::Request::builder().method(method).uri(u.as_str());
        match &self.auth {
            Some(a) => b.header("authorization", a),
            None => b,
        }
    }

    fn send(&self, method: &str, p: &str, headers: &[(&str, &str)]) -> Result<Resp, Fail> {
        let mut b = self.req(method, &self.url(p, method == "MKCOL" || method == "PROPFIND"));
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        self.agent.run(b.body(()).map_err(|e| Fail::stop(e.to_string()))?).map_err(http_err)
    }
}

impl Remote for Dav {
    fn size(&mut self, path: &str) -> Result<Option<u64>, Fail> {
        let r = self.send("HEAD", path, &[])?;
        if r.status().as_u16() == 404 {
            return Ok(None);
        }
        Ok(length(&ok(path, r)?))
    }
    fn mkdirs(&mut self, dir: &str) -> Result<(), Fail> {
        for p in parent_dirs(dir) {
            let r = self.send("MKCOL", &p, &[])?;
            // 405 = finns redan. Andra fel visar sig när filen skickas.
            if matches!(r.status().as_u16(), 401 | 403) {
                ok(&p, r)?;
            }
        }
        Ok(())
    }
    fn put(&mut self, local: &Path, remote: &str, _offset: u64) -> Result<(), Fail> {
        let u = self.url(remote, false);
        ok(remote, put_file(&self.agent, self.req("PUT", &u), local)?).map(|_| ())
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), Fail> {
        let dest = self.url(to, false);
        ok(to, self.send("MOVE", from, &[("destination", dest.as_str()), ("overwrite", "T")])?).map(|_| ())
    }
    fn remove(&mut self, path: &str) -> Result<(), Fail> {
        let r = self.send("DELETE", path, &[])?;
        if r.status().as_u16() == 404 { Ok(()) } else { ok(path, r).map(|_| ()) }
    }
    fn can_resume(&self) -> bool {
        false // WebDAV har ingen standard för att fortsätta en PUT
    }
    fn list(&mut self, dir: &str) -> Result<Vec<(String, u64)>, Fail> {
        // Depth: infinity är ofta avstängt på servrar, så katalogerna gås igenom en i taget.
        let root = percent_encoding::percent_decode_str(self.base.path()).decode_utf8_lossy().trim_end_matches('/').to_string();
        let (mut out, mut dirs) = (vec![], vec![segments(dir).collect::<Vec<_>>().join("/")]);
        while let Some(d) = dirs.pop() {
            let mut r = ok(&d, self.send("PROPFIND", &d, &[("depth", "1")])?)?;
            let body = r.body_mut().with_config().limit(64 << 20).read_to_string().map_err(http_err)?;
            for resp in elements(&body, "response") {
                let Some(href) = elements(resp, "href").first().map(|h| unescape(h)) else { continue };
                // href är en sökväg eller en hel adress; gör om den till en sökväg under mottagarens mapp.
                let path = url::Url::parse(&href).map(|u| u.path().to_string()).unwrap_or(href);
                let path = percent_encoding::percent_decode_str(&path).decode_utf8_lossy().to_string();
                let Some(rel) = path.strip_prefix(&root) else { continue };
                let rel = segments(rel).collect::<Vec<_>>().join("/");
                if rel == d {
                    continue;
                }
                if elements(resp, "resourcetype").first().is_some_and(|t| !elements(t, "collection").is_empty()) {
                    dirs.push(rel);
                } else {
                    let size = elements(resp, "getcontentlength").first().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
                    out.push((rel, size));
                }
            }
        }
        out.sort();
        Ok(out)
    }
    fn get(&mut self, remote: &str, local: &Path) -> Result<u64, Fail> {
        save(ok(remote, self.send("GET", remote, &[])?)?, local)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn xml_elements_ignore_prefixes() {
        let x = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:"><d:response><d:href>/dav/a%20b.jpg</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>12</d:getcontentlength></d:prop></d:propstat></d:response><D:response><D:href>/dav/sub/</D:href><D:resourcetype><D:collection/></D:resourcetype></D:response></d:multistatus>"#;
        let r = super::elements(x, "response");
        assert_eq!(r.len(), 2);
        assert_eq!(super::elements(r[0], "href"), ["/dav/a%20b.jpg"]);
        assert_eq!(super::elements(r[0], "getcontentlength"), ["12"]);
        assert!(super::elements(super::elements(r[0], "resourcetype")[0], "collection").is_empty());
        assert_eq!(super::elements(super::elements(r[1], "resourcetype")[0], "collection"), [""]);
    }

    #[test]
    fn parents_and_quoting() {
        assert_eq!(super::parent_dirs("/in/a/b"), ["/in", "/in/a", "/in/a/b"]);
        assert_eq!(super::parent_dirs("in/a/"), ["in", "in/a"]);
        assert_eq!(super::quote("it's"), r"'it'\''s'");
    }
}
