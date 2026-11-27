//! Steg 9: uppladdningskön mot riktiga servrar i testprocessen – FTP och FTPS (libunftp) samt SFTP och SCP (russh).
//! Testar sändning med verifiering, tillfälligt namn, ingen dubbelsändning, omsändning, värdnyckel som måste
//! bekräftas, fortsättning av en avbruten överföring, fel lösenord, nätfel med nytt försök och krasch mitt i.
use urval_core::dest::{self, Destination};
use urval_core::export::{Mode, Selection};
use urval_core::{db, exiftool, preview, queue};
use russh::server::{Auth, Msg, Server as _, Session};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{Attrs, File, FileAttributes, Handle, Name, OpenFlags, Status, StatusCode, Version};
use std::collections::HashMap;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const PASSWORD: &str = "hemligt";

/// Gemensam mapp för mottagare, kända värdar och utkorg (miljövariablerna gäller hela testprocessen).
fn base() -> &'static PathBuf {
    static B: OnceLock<PathBuf> = OnceLock::new();
    B.get_or_init(|| {
        let b = std::env::temp_dir().join(format!("fu-upload-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&b).unwrap();
        // SAFETY: sätts en gång innan något test läser dem.
        unsafe {
            std::env::set_var("FU_DESTINATIONS", b.join("dest"));
            std::env::set_var("FU_OUTBOX", b.join("utkorg"));
        }
        b
    })
}

fn rt() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap())
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn wait_for(port: u16) {
    for _ in 0..100 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("servern på port {port} startade inte");
}

/// Jobb med tre importerade bilder, eller None om ExifTool saknas.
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

fn destination(name: &str, protocol: &str, port: u16, remote_dir: &str) -> Destination {
    let d = Destination { name: name.into(), protocol: protocol.into(), host: "127.0.0.1".into(), port, user: "foto".into(), remote_dir: remote_dir.into(), ..Default::default() };
    dest::save(&d).unwrap();
    d
}

fn secret(_: &Destination) -> Result<Option<String>, String> {
    Ok(Some(PASSWORD.into()))
}

fn send(job: &Path, d: &Destination, resend: bool) -> queue::Enqueued {
    let mut c = db::open(job).unwrap();
    let r = queue::Request { dest: d, sel: Selection::default(), mode: Mode::Jpeg { max_edge: 600, quality: 80, watermark: false }, profile: None, correction: "", resend };
    queue::enqueue(&mut c, job, &r, &|_, _| {}).unwrap()
}

fn states(job: &Path, d: &str) -> Vec<queue::Entry> {
    queue::entries(&db::open(job).unwrap()).unwrap().into_iter().filter(|e| e.dest == d).collect()
}

fn files(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    v
}

// ---------- FTP-server ----------

fn ftp_server(root: &Path, tls: Option<(PathBuf, PathBuf)>) -> u16 {
    static PASV: AtomicU16 = AtomicU16::new(41000);
    std::fs::create_dir_all(root).unwrap();
    let port = free_port();
    let pasv = PASV.fetch_add(40, Ordering::SeqCst);
    let root = root.to_path_buf();
    rt().spawn(async move {
        let mut b = libunftp::ServerBuilder::new(Box::new(move || unftp_sbe_fs::Filesystem::new(root.clone()).unwrap())).passive_ports(pasv..=pasv + 39);
        if let Some((cert, key)) = tls {
            b = b.ftps(cert, key);
        }
        b.build().unwrap().listen(format!("127.0.0.1:{port}")).await.unwrap();
    });
    wait_for(port);
    port
}

#[test]
fn ftp_sends_with_temp_name_verifies_and_never_sends_twice() {
    let Some(job) = job("ftp") else { return };
    let root = base().join("ftp-root");
    let port = ftp_server(&root, None);
    let d = destination("FTP-test", "ftp", port, "/in/{jobb}");
    let e = send(&job, &d, false);
    assert_eq!(e.queued, 3);
    let c = db::open(&job).unwrap();
    let (local, remote): (String, String) = c
        .query_row("SELECT local, remote FROM send ORDER BY id LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    let expected = std::fs::read(local).unwrap();
    let stale_part = root.join(format!("in/jobb/{}.part", remote.rsplit('/').next().unwrap()));
    std::fs::create_dir_all(stale_part.parent().unwrap()).unwrap();
    std::fs::write(&stale_part, vec![0x5a; expected.len()]).unwrap();
    let r = queue::run(&job, &secret).unwrap();
    assert_eq!((r.sent, r.failed), (3, 0), "{:?}", r.errors);
    let dir = root.join("in").join("jobb");
    assert_eq!(files(&dir), ["IMG_0000.jpg", "IMG_0001.jpg", "IMG_0002.jpg"], "inga .part-filer får finnas kvar");
    assert_eq!(std::fs::read(dir.join(remote.rsplit('/').next().unwrap())).unwrap(), expected, "en .part-fil med rätt storlek men fel innehåll ska skickas om från början");
    assert!(states(&job, "FTP-test").iter().all(|e| e.state == "sent" && e.sent_at.is_some()));
    let c = db::open(&job).unwrap();
    let locals: Vec<String> = c.prepare("SELECT local FROM send").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    assert!(locals.iter().all(|l| !Path::new(l).exists() && !Path::new(l).parent().unwrap().exists()), "utkorgen ska tömmas");

    // Samma urval igen skickas inte; omsändning ersätter filerna.
    let e = send(&job, &d, false);
    assert_eq!((e.queued, e.skipped.len()), (0, 3));
    std::fs::write(dir.join("IMG_0001.jpg"), b"gammal").unwrap();
    let e = send(&job, &d, true);
    assert_eq!(e.queued, 3);
    let r = queue::run(&job, &secret).unwrap();
    assert_eq!(r.sent, 3, "{:?}", r.errors);
    assert!(std::fs::metadata(dir.join("IMG_0001.jpg")).unwrap().len() > 100);
    assert_eq!(states(&job, "FTP-test").len(), 6, "historiken behåller båda sändningarna");
}

#[test]
fn existing_file_is_not_overwritten_without_resend() {
    let Some(job) = job("ftp-exists") else { return };
    let root = base().join("ftp-exists-root");
    let port = ftp_server(&root, None);
    std::fs::write(root.join("IMG_0000.jpg"), b"kundens egen fil").unwrap();
    let d = destination("FTP-finns", "ftp", port, "");
    send(&job, &d, false);
    let r = queue::run(&job, &secret).unwrap();
    assert_eq!((r.sent, r.failed), (2, 1), "{:?}", r.errors);
    assert_eq!(std::fs::read(root.join("IMG_0000.jpg")).unwrap(), b"kundens egen fil");
    let failed: Vec<_> = states(&job, "FTP-finns").into_iter().filter(|e| e.state == "failed").collect();
    assert!(failed[0].error.as_deref().unwrap().contains("finns redan"), "{:?}", failed[0].error);
}

#[test]
fn same_size_file_is_not_assumed_to_be_the_uploaded_file() {
    let Some(job) = job("ftp-same-size") else { return };
    let root = base().join("ftp-same-size-root");
    let port = ftp_server(&root, None);
    let mut d = destination("FTP-samma-storlek", "ftp", port, "");
    d.parallel = 1;
    dest::save(&d).unwrap();
    send(&job, &d, false);

    let c = db::open(&job).unwrap();
    let (local, remote, size): (String, String, u64) = c
        .query_row("SELECT local, remote, size FROM send ORDER BY id DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap();
    let remote_file = root.join(remote.trim_start_matches('/'));
    std::fs::create_dir_all(remote_file.parent().unwrap()).unwrap();
    let local_bytes = std::fs::read(&local).unwrap();
    assert_eq!(local_bytes.len() as u64, size);
    let unrelated = vec![0x5a; local_bytes.len()];
    assert_ne!(local_bytes, unrelated);
    std::fs::write(&remote_file, &unrelated).unwrap();

    let r = queue::run(&job, &secret).unwrap();

    assert_eq!((r.sent, r.failed), (2, 1), "{:?}", r.errors);
    assert_eq!(std::fs::read(&remote_file).unwrap(), unrelated);
    assert!(Path::new(&local).is_file(), "en overhoppad fil ska finnas kvar i utkorgen");
    let failed: Vec<_> = states(&job, "FTP-samma-storlek").into_iter().filter(|e| e.remote == remote).collect();
    assert_eq!(failed.len(), 1);
    assert!(failed[0].error.as_deref().unwrap().contains("innehållet kan inte verifieras"));
}

#[test]
fn ftps_needs_a_trusted_certificate() {
    let Some(job) = job("ftps") else { return };
    let dir = base().join("ftps-cert");
    std::fs::create_dir_all(&dir).unwrap();
    let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let ca = ca_params.self_signed(&ca_key).unwrap();
    let issuer = rcgen::Issuer::new(ca_params, ca_key);
    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let leaf = rcgen::CertificateParams::new(vec!["127.0.0.1".to_string()]).unwrap().signed_by(&leaf_key, &issuer).unwrap();
    let (ca_pem, cert, key) = (dir.join("ca.pem"), dir.join("cert.pem"), dir.join("key.pem"));
    std::fs::write(&ca_pem, ca.pem()).unwrap();
    std::fs::write(&cert, leaf.pem()).unwrap();
    std::fs::write(&key, leaf_key.serialize_pem()).unwrap();
    let root = base().join("ftps-root");
    let port = ftp_server(&root, Some((cert, key)));

    // Utan serverns CA: certifikatet godtas inte och kön stoppas utan nya försök.
    let d = destination("FTPS-okänd", "ftps", port, "/in");
    send(&job, &d, false);
    let r = queue::run(&job, &secret).unwrap();
    assert_eq!(r.sent, 0);
    let st = states(&job, "FTPS-okänd");
    assert!(st.iter().all(|e| e.state == "failed" && e.error.as_deref().unwrap_or("").contains("TLS")), "{st:?}");

    let mut d = destination("FTPS-test", "ftps", port, "/in");
    d.ca_cert = ca_pem.to_string_lossy().into_owned();
    dest::save(&d).unwrap();
    send(&job, &d, false);
    let r = queue::run(&job, &secret).unwrap();
    assert_eq!(r.sent, 3, "{:?}", r.errors);
    assert_eq!(files(&root.join("in")).len(), 3);
}

#[test]
fn network_errors_are_retried_later_and_a_crash_midway_resumes() {
    let Some(job) = job("nat") else { return };
    let d = destination("Nere", "ftp", free_port(), ""); // ingen server lyssnar
    send(&job, &d, false);
    let r = queue::run(&job, &secret).unwrap();
    assert_eq!((r.sent, r.failed), (0, 0));
    let st = states(&job, "Nere");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    assert!(st.iter().any(|e| e.state == "queued" && e.attempts == 1 && e.next_try > now && e.error.is_some()), "{st:?}");

    // Servern kommer upp, och en rad stod på "sending" när appen kraschade.
    let root = base().join("nat-root");
    let port = ftp_server(&root, None);
    let mut d = d;
    d.port = port;
    dest::save(&d).unwrap();
    let c = db::open(&job).unwrap();
    c.execute("UPDATE send SET next_try = 0", []).unwrap();
    c.execute("UPDATE send SET state = 'sending' WHERE id = (SELECT MIN(id) FROM send)", []).unwrap();
    let r = queue::run(&job, &secret).unwrap();
    assert_eq!(r.sent, 3, "{:?}", r.errors);
    assert_eq!(files(&root).len(), 3);
}

// ---------- SSH-server med SFTP och SCP ----------

#[derive(Clone)]
struct SshServer {
    root: PathBuf,
    written: Arc<AtomicU64>,
}

impl russh::server::Server for SshServer {
    type Handler = SshSession;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> SshSession {
        SshSession { root: self.root.clone(), written: self.written.clone(), channels: HashMap::new() }
    }
}

struct SshSession {
    root: PathBuf,
    written: Arc<AtomicU64>,
    channels: HashMap<ChannelId, Channel<Msg>>,
}

fn local(root: &Path, p: &str) -> PathBuf {
    root.join(p.trim().trim_matches('\'').trim_start_matches('/'))
}

impl russh::server::Handler for SshSession {
    type Error = russh::Error;

    async fn auth_password(&mut self, _: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if password == PASSWORD { Auth::Accept } else { Auth::reject() })
    }

    async fn channel_open_session(&mut self, channel: Channel<Msg>, reply: russh::server::ChannelOpenHandle, _: &mut Session) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(&mut self, id: ChannelId, name: &str, s: &mut Session) -> Result<(), Self::Error> {
        let ch = self.channels.remove(&id).unwrap();
        if name != "sftp" {
            return s.channel_failure(id);
        }
        s.channel_success(id)?;
        russh_sftp::server::run(ch.into_stream(), Fs { root: self.root.clone(), written: self.written.clone(), open: HashMap::new(), n: 0 }).await;
        Ok(())
    }

    async fn exec_request(&mut self, id: ChannelId, data: &[u8], s: &mut Session) -> Result<(), Self::Error> {
        let cmd = String::from_utf8_lossy(data).into_owned();
        let ch = self.channels.remove(&id).unwrap();
        s.channel_success(id)?;
        let (h, root, written) = (s.handle(), self.root.clone(), self.written.clone());
        tokio::spawn(async move {
            let mut st = ch.into_stream();
            let ok = if let Some(d) = cmd.strip_prefix("mkdir -p ") {
                std::fs::create_dir_all(local(&root, d)).is_ok()
            } else if let Some(p) = cmd.strip_prefix("rm -f ") {
                std::fs::remove_file(local(&root, p)).ok();
                true
            } else if let Some(d) = cmd.strip_prefix("scp -t ") {
                // SCP-mottagare: \0, "C0644 storlek namn\n", \0, data, \0, \0.
                let dir = local(&root, d);
                st.write_all(&[0]).await.unwrap();
                let mut line = Vec::new();
                let mut b = [0u8; 1];
                while st.read_exact(&mut b).await.is_ok() && b[0] != b'\n' {
                    line.push(b[0]);
                }
                let line = String::from_utf8(line).unwrap();
                let mut parts = line.splitn(3, ' ');
                let (_, size, name) = (parts.next(), parts.next().unwrap().parse::<usize>().unwrap(), parts.next().unwrap().to_string());
                st.write_all(&[0]).await.unwrap();
                let mut body = vec![0u8; size];
                st.read_exact(&mut body).await.unwrap();
                st.read_exact(&mut b).await.unwrap();
                written.fetch_add(size as u64, Ordering::SeqCst);
                std::fs::write(dir.join(name), body).unwrap();
                st.write_all(&[0]).await.unwrap();
                true
            } else {
                false
            };
            let _ = h.exit_status_request(id, if ok { 0 } else { 1 }).await;
            let _ = h.eof(id).await;
            let _ = h.close(id).await;
        });
        Ok(())
    }
}

struct Fs {
    root: PathBuf,
    written: Arc<AtomicU64>,
    open: HashMap<String, std::fs::File>,
    n: u64,
}

fn ok(id: u32) -> Status {
    Status { id, status_code: StatusCode::Ok, error_message: "Ok".into(), language_tag: "en-US".into() }
}

impl Fs {
    fn path(&self, p: &str) -> PathBuf {
        local(&self.root, p)
    }
    fn attrs(&self, id: u32, p: &str) -> Result<Attrs, StatusCode> {
        let m = std::fs::metadata(self.path(p)).map_err(|_| StatusCode::NoSuchFile)?;
        let mut attrs = FileAttributes::empty();
        attrs.size = Some(m.len());
        Ok(Attrs { id, attrs })
    }
}

impl russh_sftp::server::Handler for Fs {
    type Error = StatusCode;
    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }
    async fn init(&mut self, _: u32, _: HashMap<String, String>) -> Result<Version, StatusCode> {
        Ok(Version::new())
    }
    async fn open(&mut self, id: u32, filename: russh_sftp::protocol::SftpString, pflags: OpenFlags, _: FileAttributes) -> Result<Handle, StatusCode> {
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(pflags.contains(OpenFlags::CREATE))
            .truncate(pflags.contains(OpenFlags::TRUNCATE))
            .open(self.path(&filename))
            .map_err(|_| StatusCode::NoSuchFile)?;
        self.n += 1;
        self.open.insert(self.n.to_string(), f);
        Ok(Handle { id, handle: self.n.to_string().into() })
    }
    async fn write(&mut self, id: u32, handle: russh_sftp::protocol::SftpHandle, offset: u64, data: Vec<u8>) -> Result<Status, StatusCode> {
        let f = self.open.get_mut(&*String::from_utf8_lossy(handle.as_bytes())).ok_or(StatusCode::Failure)?;
        f.seek(SeekFrom::Start(offset)).map_err(|_| StatusCode::Failure)?;
        f.write_all(&data).map_err(|_| StatusCode::Failure)?;
        self.written.fetch_add(data.len() as u64, Ordering::SeqCst);
        Ok(ok(id))
    }
    async fn close(&mut self, id: u32, handle: russh_sftp::protocol::SftpHandle) -> Result<Status, StatusCode> {
        self.open.remove(&*String::from_utf8_lossy(handle.as_bytes()));
        Ok(ok(id))
    }
    async fn stat(&mut self, id: u32, path: russh_sftp::protocol::SftpString) -> Result<Attrs, StatusCode> {
        self.attrs(id, &path)
    }
    async fn lstat(&mut self, id: u32, path: russh_sftp::protocol::SftpString) -> Result<Attrs, StatusCode> {
        self.attrs(id, &path)
    }
    async fn mkdir(&mut self, id: u32, path: russh_sftp::protocol::SftpString, _: FileAttributes) -> Result<Status, StatusCode> {
        std::fs::create_dir(self.path(&path)).map(|_| ok(id)).map_err(|_| StatusCode::Failure)
    }
    async fn rename(&mut self, id: u32, old: russh_sftp::protocol::SftpString, new: russh_sftp::protocol::SftpString) -> Result<Status, StatusCode> {
        std::fs::rename(self.path(&old), self.path(&new)).map(|_| ok(id)).map_err(|_| StatusCode::Failure)
    }
    async fn remove(&mut self, id: u32, f: russh_sftp::protocol::SftpString) -> Result<Status, StatusCode> {
        std::fs::remove_file(self.path(&f)).map(|_| ok(id)).map_err(|_| StatusCode::NoSuchFile)
    }
    async fn realpath(&mut self, id: u32, path: russh_sftp::protocol::SftpString) -> Result<Name, StatusCode> {
        Ok(Name { id, files: vec![File::dummy(path)] })
    }
}

/// Startar en SSH-server; returnerar (port, byte som servern tagit emot).
fn ssh_server(root: &Path) -> (u16, Arc<AtomicU64>) {
    std::fs::create_dir_all(root).unwrap();
    let written = Arc::new(AtomicU64::new(0));
    let mut server = SshServer { root: root.to_path_buf(), written: written.clone() };
    let key = russh::keys::PrivateKey::from(russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&[7u8; 32]));
    let config = Arc::new(russh::server::Config { keys: vec![key], auth_rejection_time: std::time::Duration::from_millis(10), ..Default::default() });
    let listener: &'static tokio::net::TcpListener = Box::leak(Box::new(rt().block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap()));
    let port = listener.local_addr().unwrap().port();
    rt().spawn(async move {
        let _ = server.run_on_socket(config, listener).await;
    });
    (port, written)
}

#[test]
fn sftp_asks_for_the_host_key_then_resumes_an_interrupted_upload() {
    let Some(job) = job("sftp") else { return };
    let root = base().join("sftp-root");
    let (port, written) = ssh_server(&root);
    let d = destination("SFTP-test", "sftp", port, "/inkommande/{jobb}");
    assert_eq!(send(&job, &d, false).queued, 3);

    // Okänd server: inget skickas förrän värdnyckeln är bekräftad.
    let r = queue::run(&job, &secret).unwrap();
    assert_eq!(r.sent, 0);
    let st = states(&job, "SFTP-test");
    let fp = st[0].host_key.clone().expect("fingeravtrycket ska sparas för bekräftelse");
    assert!(fp.starts_with("SHA256:") && st.iter().all(|e| e.state == "failed"), "{st:?}");

    // En tidigare överföring hann skicka halva första filen under det tillfälliga namnet.
    let c = db::open(&job).unwrap();
    let first = st.iter().min_by_key(|e| e.id).unwrap();
    let local_file: String = c.query_row("SELECT local FROM send WHERE id = ?1", [first.id], |r| r.get(0)).unwrap();
    let body = std::fs::read(&local_file).unwrap();
    let half = body.len() / 2;
    let dir = root.join("inkommande").join("jobb");
    std::fs::create_dir_all(&dir).unwrap();
    let name = first.remote.rsplit('/').next().unwrap();
    std::fs::write(dir.join(format!("{name}.part")), &body[..half]).unwrap();
    let total: u64 = st.iter().map(|e| std::fs::metadata(c.query_row("SELECT local FROM send WHERE id = ?1", [e.id], |r| r.get::<_, String>(0)).unwrap()).unwrap().len()).sum();

    assert_eq!(queue::trust_and_retry(&c, "SFTP-test", &fp).unwrap(), 3);
    let r = queue::run(&job, &secret).unwrap();
    assert_eq!(r.sent, 3, "{:?}", r.errors);
    assert_eq!(std::fs::read(dir.join(name)).unwrap(), body, "den fortsatta filen ska vara hel");
    assert_eq!(files(&dir).len(), 3);
    assert_eq!(written.load(Ordering::SeqCst), total - half as u64, "bara resten av den avbrutna filen ska skickas");
}

#[test]
fn wrong_password_stops_the_destination_without_retries() {
    let Some(job) = job("losen") else { return };
    let root = base().join("losen-root");
    let (port, _) = ssh_server(&root);
    let d = destination("SFTP-lösen", "sftp", port, "");
    let c = db::open(&job).unwrap();
    // Värdnyckeln är redan känd (samma fasta testnyckel som i testet ovan).
    let fp = russh::keys::PrivateKey::from(russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&[7u8; 32])).public_key().fingerprint(russh::keys::HashAlg::Sha256).to_string();
    dest::trust_host("127.0.0.1", port, &fp).unwrap();
    send(&job, &d, false);
    let r = queue::run(&job, &|_: &Destination| Ok(Some("fel".to_string()))).unwrap();
    assert_eq!(r.sent, 0);
    let st = states(&job, "SFTP-lösen");
    assert!(st.iter().all(|e| e.state == "failed" && e.error.as_deref().unwrap_or("").contains("nekades")), "{st:?}");
    assert_eq!(queue::retry(&c, None).unwrap(), 3);
    let r = queue::run(&job, &secret).unwrap();
    assert_eq!(r.sent, 3, "{:?}", r.errors);
}

#[test]
fn scp_writes_directly_without_temp_name() {
    let Some(job) = job("scp") else { return };
    let root = base().join("scp-root");
    let (port, written) = ssh_server(&root);
    let fp = russh::keys::PrivateKey::from(russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&[7u8; 32])).public_key().fingerprint(russh::keys::HashAlg::Sha256).to_string();
    dest::trust_host("127.0.0.1", port, &fp).unwrap();
    let d = destination("SCP-test", "scp", port, "/ut/{jobb}");
    send(&job, &d, false);
    let r = queue::run(&job, &secret).unwrap();
    assert_eq!(r.sent, 3, "{:?}", r.errors);
    assert_eq!(files(&root.join("ut").join("jobb")), ["IMG_0000.jpg", "IMG_0001.jpg", "IMG_0002.jpg"]);
    assert!(written.load(Ordering::SeqCst) > 0);
}
