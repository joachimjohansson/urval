//! Lokal FTP-server för att prova uppladdning i appen: `cargo run --example ftpserver -- <port> <mapp>`.
//! Tar emot alla användare och lösenord. Bara för test på den egna datorn.
#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let port: u16 = a.get(1).and_then(|p| p.parse().ok()).unwrap_or(2121);
    let root = std::path::PathBuf::from(a.get(2).cloned().unwrap_or_else(|| ".".into()));
    std::fs::create_dir_all(&root).unwrap();
    println!("FTP på 127.0.0.1:{port}, mapp {}", root.display());
    libunftp::ServerBuilder::new(Box::new(move || unftp_sbe_fs::Filesystem::new(root.clone()).unwrap()))
        .passive_ports(50100..=50140)
        .build()
        .unwrap()
        .listen(format!("127.0.0.1:{port}"))
        .await
        .unwrap();
}
