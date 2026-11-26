//! Mottagare för uppladdning (SPEC 6.2): server, protokoll och katalogmall. Inställningarna är JSON-filer i
//! `%APPDATA%\Fotourval\destinations` (eller `FU_DESTINATIONS`). Lösenord och nyckellösenord ligger i
//! operativsystemets nyckelring och aldrig i filerna, katalogen eller loggar. Kända värdnycklar för SSH ligger i
//! `known_hosts` bredvid mappen.
use crate::profile::{ascii_name, config_dir};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const PROTOCOLS: [&str; 10] = ["ftp", "ftps", "sftp", "scp", "s3", "webdav", "gdrive", "dropbox", "box", "onedrive"];
const KEYRING_SERVICE: &str = "Fotourval";

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Destination {
    pub name: String,
    /// ftp, ftps (explicit TLS), sftp, scp, s3, webdav, gdrive (Google Drive), dropbox, box eller onedrive; för de fyra sista ligger inloggningen i nyckelringen.
    pub protocol: String,
    /// Servernamn. För s3 tjänstens adress (`https://s3.eu-north-1.amazonaws.com`, `https://<konto>.r2.cloudflarestorage.com`),
    /// för webdav hela adressen till mappen (`https://moln.example.se/remote.php/dav/files/anna`).
    pub host: String,
    /// S3: bucket och region (`auto` för R2). Användaren är åtkomstnyckeln och hemligheten ligger i nyckelringen.
    pub bucket: String,
    pub region: String,
    /// 0 = standard (21 eller 22).
    pub port: u16,
    pub user: String,
    /// Katalog på servern, får vara en mall: `/inkommande/{jobb}/{datum:YYYY-MM-DD}`. Tom = inloggningskatalogen.
    pub remote_dir: String,
    /// Ladda upp som `namn.part` och döp om när filen är komplett. Av för servrar som inte tillåter namnbyte.
    pub temp_upload: bool,
    /// FTP: aktivt läge i stället för passivt.
    pub active_mode: bool,
    /// SSH: privat nyckel; tom = lösenord. Nyckelns lösenord ligger i nyckelringen.
    pub key_file: String,
    /// FTPS: extra rotcertifikat (PEM) utöver systemets, för servrar med egen CA.
    pub ca_cert: String,
    /// Mottagarprofil som används som standard vid sändning hit.
    pub profile: String,
    /// Samtidiga överföringar.
    pub parallel: usize,
}

impl Default for Destination {
    fn default() -> Self {
        Destination {
            name: String::new(),
            protocol: "sftp".into(),
            host: String::new(),
            bucket: String::new(),
            region: String::new(),
            port: 0,
            user: String::new(),
            remote_dir: String::new(),
            temp_upload: true,
            active_mode: false,
            key_file: String::new(),
            ca_cert: String::new(),
            profile: String::new(),
            parallel: 2,
        }
    }
}

impl Destination {
    pub fn port(&self) -> u16 {
        match (self.port, self.protocol.as_str()) {
            (0, "ftp" | "ftps") => 21,
            (0, _) => 22,
            (p, _) => p,
        }
    }

    pub fn check(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("mottagaren saknar namn".into());
        }
        if !PROTOCOLS.contains(&self.protocol.as_str()) {
            return Err(format!("okänt protokoll {}, välj {}", self.protocol, PROTOCOLS.join(", ")));
        }
        if self.host.trim().is_empty() && !self.is_cloud() {
            return Err("ange en server".into());
        }
        if self.is_http() && !(self.host.starts_with("https://") || self.host.starts_with("http://")) {
            return Err(format!("{} behöver en adress som börjar med https://", self.protocol));
        }
        if self.protocol == "s3" && self.bucket.trim().is_empty() {
            return Err("ange en bucket".into());
        }
        Ok(())
    }

    /// Kort beskrivning av vart filerna går, för listor och utskrifter.
    pub fn address(&self) -> String {
        match self.protocol.as_str() {
            "s3" => format!("s3 {} bucket {} ({})", self.host, self.bucket, self.user),
            "webdav" => format!("webdav {} ({})", self.host, self.user),
            "gdrive" => "Google Drive".into(),
            "dropbox" => "Dropbox".into(),
            "box" => "Box".into(),
            "onedrive" => "OneDrive".into(),
            _ => format!("{}://{}@{}:{}", self.protocol, self.user, self.host, self.port()),
        }
    }

    /// Molntjänster med inloggning i webbläsaren; inloggningen ligger i nyckelringen och servern är given.
    pub fn is_cloud(&self) -> bool {
        matches!(self.protocol.as_str(), "gdrive" | "dropbox" | "box" | "onedrive")
    }

    pub fn is_http(&self) -> bool {
        matches!(self.protocol.as_str(), "s3" | "webdav")
    }

    /// SCP kan inte döpa om eller fråga om storlek, så filen skrivs direkt under sitt namn. En S3-uppladdning syns
    /// först när den är hel, så ett tillfälligt namn behövs inte (och S3 kan inte döpa om). Samma sak för Drive.
    pub fn uses_temp(&self) -> bool {
        self.temp_upload && !matches!(self.protocol.as_str(), "scp" | "s3") && !self.is_cloud()
    }
}

pub fn dir() -> PathBuf {
    config_dir("FU_DESTINATIONS", "destinations")
}

pub fn list() -> Result<Vec<Destination>, String> {
    let d = dir();
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir(&d) else { return Ok(out) };
    for e in rd.flatten() {
        if e.path().extension().is_some_and(|x| x == "json") {
            let s = std::fs::read_to_string(e.path()).map_err(|er| format!("{}: {er}", e.path().display()))?;
            out.push(serde_json::from_str::<Destination>(&s).map_err(|er| format!("{}: {er}", e.path().display()))?);
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(out)
}

pub fn load(name: &str) -> Result<Destination, String> {
    list()?.into_iter().find(|d| d.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("ingen mottagare heter \"{name}\" (finns i {})", dir().display()))
}

pub fn save(d: &Destination) -> Result<(), String> {
    d.check()?;
    let p = dir();
    std::fs::create_dir_all(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let f = p.join(format!("{}.json", ascii_name(&d.name)));
    std::fs::write(&f, serde_json::to_string_pretty(d).unwrap()).map_err(|e| format!("{}: {e}", f.display()))
}

pub fn remove(name: &str) -> Result<(), String> {
    let d = load(name)?;
    std::fs::remove_file(dir().join(format!("{}.json", ascii_name(&d.name)))).map_err(|e| e.to_string())?;
    set_secret(&d.name, None)
}

// ---------- hemligheter ----------

fn entry(name: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(KEYRING_SERVICE, &format!("mottagare:{}", name.to_lowercase())).map_err(|e| format!("nyckelringen: {e}"))
}

/// Lösenordet (eller nyckelns lösenord) från nyckelringen; `None` om inget är sparat.
pub fn secret(name: &str) -> Result<Option<String>, String> {
    match entry(name)?.get_password() {
        Ok(s) => Ok(Some(s)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(format!("nyckelringen: {e}")),
    }
}

/// Sparar eller (med `None`) tar bort lösenordet.
pub fn set_secret(name: &str, secret: Option<&str>) -> Result<(), String> {
    let e = entry(name)?;
    match secret {
        Some(s) => e.set_password(s).map_err(|e| format!("nyckelringen: {e}")),
        None => match e.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(format!("nyckelringen: {e}")),
        },
    }
}

// ---------- kända värdar ----------

fn known_hosts_path() -> PathBuf {
    dir().with_file_name("known_hosts")
}

fn host_key(host: &str, port: u16) -> String {
    format!("{}:{port}", host.to_lowercase())
}

/// Fingeravtrycket (`SHA256:…`) vi litar på för servern, om något.
pub fn known_host(host: &str, port: u16) -> Option<String> {
    let k = host_key(host, port);
    std::fs::read_to_string(known_hosts_path()).ok()?.lines().find_map(|l| l.split_once(' ').filter(|(h, _)| *h == k).map(|(_, f)| f.trim().to_string()))
}

/// Litar på servern med detta fingeravtryck (ersätter ett tidigare).
pub fn trust_host(host: &str, port: u16, fingerprint: &str) -> Result<(), String> {
    let k = host_key(host, port);
    let p = known_hosts_path();
    let old = std::fs::read_to_string(&p).unwrap_or_default();
    let mut lines: Vec<String> = old.lines().filter(|l| l.split_once(' ').is_none_or(|(h, _)| h != k)).map(str::to_string).collect();
    lines.push(format!("{k} {}", fingerprint.trim()));
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(&p, lines.join("\n") + "\n").map_err(|e| format!("{}: {e}", p.display()))
}
