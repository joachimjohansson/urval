//! Katalogen: en SQLite-fil per jobb i `<jobb>/.urval/catalog.db`.
use rusqlite::Connection;
use std::path::Path;
use std::time::Duration;

pub const CATALOG_DIR: &str = ".urval";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS source (
    id         INTEGER PRIMARY KEY,
    volume     TEXT NOT NULL,          -- volymens serienummer (Windows) eller 'local'
    root       TEXT NOT NULL,          -- sökväg inom volymen, utan enhetsbokstav
    path       TEXT NOT NULL,          -- senast kända fullständiga sökväg
    status     TEXT NOT NULL DEFAULT 'idle',
    last_error TEXT,
    UNIQUE (volume, root)
);
CREATE TABLE IF NOT EXISTS camera (
    id              INTEGER PRIMARY KEY,
    -- NOCASE: samma kamera heter 'FUJIFILM' i EXIF och 'Fujifilm' i LibRaw.
    make            TEXT NOT NULL COLLATE NOCASE,
    model           TEXT NOT NULL COLLATE NOCASE,
    serial          TEXT NOT NULL,     -- '' när kameran inte anger serienummer
    clock_offset_ms INTEGER NOT NULL DEFAULT 0,
    UNIQUE (make, model, serial)
);
-- Tillstånd: queued → copying → committed | duplicate | failed
CREATE TABLE IF NOT EXISTS file (
    id                INTEGER PRIMARY KEY,
    source_id         INTEGER NOT NULL REFERENCES source(id),
    rel_path          TEXT NOT NULL,
    name              TEXT NOT NULL,
    size              INTEGER NOT NULL,
    mtime_ns          INTEGER NOT NULL,
    state             TEXT NOT NULL,
    camera_id         INTEGER REFERENCES camera(id),
    capture_ns        INTEGER NOT NULL,  -- kamerans väggklocka som lokal tid i ns sedan 1970
    capture_estimated INTEGER NOT NULL,  -- 1 = ingen EXIF-tid, mtime används
    hash              TEXT,              -- xxh3-128 i hex
    dest_rel          TEXT UNIQUE,       -- reserverat eller använt namn i jobbmappen
    attempts          INTEGER NOT NULL DEFAULT 0,
    error             TEXT,
    UNIQUE (source_id, rel_path, size, mtime_ns)
);
CREATE INDEX IF NOT EXISTS file_state ON file (source_id, state);
";

pub fn open(job: &Path) -> rusqlite::Result<Connection> {
    let dir = job.join(CATALOG_DIR);
    // Jobb från tiden före namnbytet. Går katalogen inte att flytta (t.ex. öppen i en äldre version) skapas
    // ingen ny tom katalog bredvid, så att märkningen inte verkar borta.
    let old = job.join(".fotourval");
    crate::legacy::move_into(&old, &dir);
    if old.join("catalog.db").exists() && !dir.join("catalog.db").exists() {
        let e = std::io::Error::other(format!("katalogen i {} kunde inte flyttas till {CATALOG_DIR}; stäng äldre versioner av programmet och försök igen", old.display()));
        return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(e)));
    }
    std::fs::create_dir_all(&dir).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    let c = Connection::open(dir.join("catalog.db"))?;
    c.busy_timeout(Duration::from_secs(30))?;
    c.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA foreign_keys = ON;")?;
    c.execute_batch(SCHEMA)?;
    migrate(&c)?;
    Ok(c)
}

/// Kolumner som tillkommit efter att katalogen skapats. Lägger bara till det som saknas.
fn migrate(c: &Connection) -> rusqlite::Result<()> {
    let have: Vec<String> = c.prepare("SELECT name FROM pragma_table_info('file')")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    for (col, def) in [
        ("rating", "INTEGER NOT NULL DEFAULT 0"), // 0–5 stjärnor
        ("date_v", "INTEGER NOT NULL DEFAULT 0"), // 1 = fil utan tagningstid är omläst efter XMP-datum
        ("color", "TEXT NOT NULL DEFAULT ''"),    // '', red, yellow, green, blue, purple
        ("flag", "TEXT NOT NULL DEFAULT ''"),     // '', pick, reject
        ("caption", "TEXT NOT NULL DEFAULT ''"),  // dc:description
        ("keywords", "TEXT NOT NULL DEFAULT ''"), // dc:subject, "a, b, c"
        ("creator", "TEXT NOT NULL DEFAULT ''"),  // dc:creator
        ("rights", "TEXT NOT NULL DEFAULT ''"),   // dc:rights
        ("xmp_dirty", "INTEGER NOT NULL DEFAULT 0"), // 1 = katalogen har ändringar som inte skrivits till XMP
        ("duration_ms", "INTEGER NOT NULL DEFAULT 0"), // video: längd
        ("codec", "TEXT NOT NULL DEFAULT ''"),          // video: kodek enligt ffprobe
        ("width", "INTEGER NOT NULL DEFAULT 0"),  // pixlar, 0 = ej läst, -1 = okänt
        ("height", "INTEGER NOT NULL DEFAULT 0"),
        ("import_name", "TEXT"),                      // fast namn även om kopieringen avbryts
        ("import_seq", "INTEGER"),                     // löpnummer för hela bildgruppen
        ("caption_auto", "TEXT NOT NULL DEFAULT ''"), // bildtexten som stamp::apply satte ihop senast
    ] {
        if !have.iter().any(|h| h == col) {
            c.execute_batch(&format!("ALTER TABLE file ADD COLUMN {col} {def}"))?;
        }
    }
    // 0.4.4 lagrade förhandsvisningens mått (ImageWidth); de läses om som ImageSize.
    if !have.iter().any(|h| h == "dims_v") {
        c.execute_batch("ALTER TABLE file ADD COLUMN dims_v INTEGER NOT NULL DEFAULT 1; UPDATE file SET width = 0, height = 0;")?;
    }
    // Nyhetsfälten (steg 8), definierade i fields.rs.
    for f in crate::fields::news() {
        debug_assert!(!SCHEMA.contains(&format!("\n    {} ", f.key)), "fältet {} krockar med en befintlig kolumn", f.key);
        if !have.iter().any(|h| h == f.key) {
            c.execute_batch(&format!("ALTER TABLE file ADD COLUMN {} TEXT NOT NULL DEFAULT ''", f.key))?;
        }
    }
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS xmp_state (
             file_id  INTEGER PRIMARY KEY REFERENCES file(id),
             sidecar  TEXT NOT NULL,     -- relativt jobbmappen
             hash     TEXT NOT NULL,     -- xxh3-128 av sidecar-filen när vi senast läste eller skrev den
             size     INTEGER NOT NULL,
             mtime_ns INTEGER NOT NULL,
             seen     TEXT NOT NULL,     -- JSON: fältens värden i filen då
             base     TEXT NOT NULL      -- JSON: senast överenskomna värden, basen för trevägssammanslagning
         );
         CREATE TABLE IF NOT EXISTS rename_op (
             id       INTEGER PRIMARY KEY,
             template TEXT NOT NULL,
             state    TEXT NOT NULL,     -- running, done, rolled_back, undone
             phase    INTEGER NOT NULL DEFAULT 1, -- 1: filerna på väg till tillfälliga namn, 2: på väg till nya namn
             created  INTEGER NOT NULL,
             undo_of  INTEGER REFERENCES rename_op(id)
         );
         CREATE TABLE IF NOT EXISTS rename_step (
             op_id   INTEGER NOT NULL REFERENCES rename_op(id),
             seq     INTEGER NOT NULL,
             file_id INTEGER NOT NULL REFERENCES file(id),
             sidecar INTEGER NOT NULL,   -- 1 = XMP-sidecar som följer filen
             from_rel TEXT NOT NULL,
             tmp_rel  TEXT NOT NULL,
             to_rel   TEXT NOT NULL,
             PRIMARY KEY (op_id, seq)
         );
         -- Uppladdningskön (steg 9): queued → sending → sent, eller failed med orsak.
         CREATE TABLE IF NOT EXISTS send (
             id        INTEGER PRIMARY KEY,
             dest      TEXT NOT NULL,     -- mottagarens namn
             file_id   INTEGER NOT NULL REFERENCES file(id),
             local     TEXT NOT NULL,     -- den förberedda filen i utkorgen
             remote    TEXT NOT NULL,     -- sökväg på servern
             size      INTEGER NOT NULL,
             state     TEXT NOT NULL,
             attempts  INTEGER NOT NULL DEFAULT 0,
             next_try  INTEGER NOT NULL DEFAULT 0, -- ms sedan 1970
             error     TEXT,
             host_key  TEXT,              -- okänd SSH-värdnyckel som väntar på bekräftelse
             resend    INTEGER NOT NULL DEFAULT 0,
             created   INTEGER NOT NULL,
             sent_at   INTEGER
         );
         CREATE INDEX IF NOT EXISTS send_state ON send (state, dest);
         CREATE TABLE IF NOT EXISTS xmp_conflict (
             file_id INTEGER NOT NULL REFERENCES file(id),
             field   TEXT NOT NULL,
             ours    TEXT NOT NULL,
             theirs  TEXT NOT NULL,
             PRIMARY KEY (file_id, field)
         );",
    )?;
    crate::sharp::migrate(c)
}
