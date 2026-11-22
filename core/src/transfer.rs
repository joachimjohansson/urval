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
    fn retry(msg: impl Into<String>) -> Fail {
        Fail { msg: msg.into(), retry: true, host_key: None }
    }
    fn stop(msg: impl Into<String>) -> Fail {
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
}

pub fn connect(d: &Destination, secret: Option<&str>) -> Result<Box<dyn Remote>, Fail> {
    d.check().map_err(Fail::stop)?;
    match d.protocol.as_str() {
        "ftp" | "ftps" => Ftp::connect(d, secret.unwrap_or("")).map(|f| Box::new(f) as Box<dyn Remote>),
        _ => Ssh::connect(d, secret).map(|s| Box::new(s) as Box<dyn Remote>),
    }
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

fn open_at(local: &Path, offset: u64) -> Result<std::fs::File, Fail> {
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

#[cfg(test)]
mod tests {
    #[test]
    fn parents_and_quoting() {
        assert_eq!(super::parent_dirs("/in/a/b"), ["/in", "/in/a", "/in/a/b"]);
        assert_eq!(super::parent_dirs("in/a/"), ["in", "in/a"]);
        assert_eq!(super::quote("it's"), r"'it'\''s'");
    }
}
