# Bildregistret, etapp 1: byggplan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ett register över all metadata, utanför programdata, med ögonblicksbilder i en molnsynkad mapp som går att återställa.

**Architecture:** `urval-core` får modulen `register` (en SQLite-fil, sammanslagning, ögonblicksbild) och `register::scan` (läser mappar, aldrig skriver i dem). Appen kör en bakgrundstråd och får dialogen Verktyg → Bildregistret.

**Tech Stack:** Rust, rusqlite (bundled), ExifTool via `exiftool::ExifTool`, Tauri 2, vanlig JavaScript. Inga nya beroenden.

**Spec:** `docs/superpowers/specs/2026-12-07-bildregister-design.md`. Etapp 2 (förhandsvisningar, sökvy) och etapp 3 (ansiktsdata) får egna planer.

## Global Constraints

- Registret **läser bara** bildmapparna. Anropa aldrig `db::open` på en mapp (den skapar `.urval`, migrerar och flyttar `.fotourval`); kataloger öppnas med `SQLITE_OPEN_READ_ONLY` och `busy_timeout`, som `import::ancestor_catalogs`.
- Molnfiler som inte ligger på disken (`volume::cloud_only`) läses aldrig och räknas inte som saknade.
- Registrets mapp: `FU_REGISTER`, annars `%USERPROFILE%\Urval-register`. Synkmappen är en inställning i registret; `FU_REGISTER_SYNC` går före (tester).
- En levande SQLite-databas läggs aldrig i synkmappen.
- Fältlistan är `fields::TEXT_FIELDS` plus `rating`, `color`, `flag`. Ingen egen lista.
- Gränssnittets texter på svenska, översatta via `tools/tr/*.py` och `python tools/build_i18n.py`.
- Repot är offentligt: inga riktiga sökvägar, namn eller bilder i kod eller tester.
- Tester: `cd core; cargo test --release --features faces -j 6` (med `URVAL_FACE_MODELS`). ExifTool-tester hoppar över sig själva om ExifTool saknas, som `tests/xmp.rs`.

## Review Focus

1. En äldre kopia av en mapp på en annan disk läses in efter originalet: nyare text får inte skrivas över (Task 1).
2. `.urval` eller XMP-filen tas bort och mappen läses om: registrets text får inte tömmas (Task 1).
3. Disken är urkopplad eller en undermapp går inte att läsa: inget markeras som saknat (Task 3).
4. Det lokala registret är tomt eller nytt och synkmappen har ögonblicksbilder: de får inte skrivas över (Task 4).
5. Stor mapp vid första inläsningen: storbilden får inte bli märkbart långsammare (Task 5).

---

### Task 1: Registret och sammanslagningen

**Files:** Create `core/src/register.rs`; Modify `core/src/lib.rs` (`pub mod register;`); Test `core/tests/register.rs`

**Interfaces (Produces):**
```rust
pub type Fields = BTreeMap<String, String>;            // saknad nyckel = källan vet inte
pub enum Source { Catalog, Sidecar, Embedded }
pub struct Seen {
    pub volume: String, pub path: String,              // volume::identity
    pub name: String, pub original: String,            // filnamn nu, och före namnbyte
    pub size: i64, pub mtime_ns: i64, pub sidecar_mtime_ns: i64,
    pub capture_ns: i64, pub estimated: bool, pub make: String, pub model: String, pub serial: String,
    pub video: bool,
    pub unit: Option<String>,                          // samma värde = samma bild (RAW+JPEG)
    pub source: Source, pub authoritative: bool,       // får ett tomt värde rensa?
    pub fields: Fields,
}
pub fn dir() -> PathBuf;
pub struct Register { /* Connection */ }
impl Register {
    pub fn open(dir: &Path) -> Result<Register, String>;          // PRAGMA user_version = 1
    pub fn apply(&mut self, seen: &[Seen]) -> Result<usize, String>; // antal ändrade bilder
    pub fn images(&self) -> Result<usize, String>;
    pub fn image(&self, volume: &str, path: &str) -> Result<Option<(i64, Fields)>, String>;
}
```
Tabeller: `image` (identitet och en kolumn per fält), `location` (unik på `volume, path`; `image_id`, namn, storlek, tider, `missing`, `seen` som JSON), `history` (`image_id, field, old, new, changed_at`), `root`, `setting`.

**Regler:**
- Känd plats: samma bild som förut, oavsett tid och storlek. Ett fält ändras bara om det skiljer sig från platsens förra värde. Tomt värde rensar bara om `authoritative`.
- Ny plats: kopplas till befintlig bild bara om samma `unit`, eller om tiden inte är uppskattad, serienumret finns och är lika, hela sekunden och originalstammen är lika och `video` är lika. Annars ny bild. En ny plats fyller bara tomma fält.
- `flag = pick` rensas bara av `Source::Catalog` (XMP kan inte uttrycka Vald).
- Skrivs ett icke-tomt värde över sparas det gamla i `history`.

- [ ] **Steg 1: skriv testerna** (hjälpfunktion `seen(volume, path, fields)` med rimliga standardvärden)
  - `older_copy_only_fills_gaps`: A har `caption=ny`; B (samma identitet, ny plats) har `caption=gammal`, `city=X` → `caption=ny`, `city=X`, `images()==1`.
  - `edit_at_known_location_wins_and_is_logged`: samma plats `caption` a → b ger b, och a finns i `history`.
  - `lost_catalog_does_not_clear`: samma plats igen med `Source::Embedded`, `authoritative=false`, `caption=""` → texten kvar. Med `authoritative=true` → tom, och i `history`.
  - `sidecar_never_clears_pick`.
  - `no_serial_means_no_merge`: två platser utan serienummer, samma stam och sekund → 2 bilder.
  - `estimated_time_follows_location`: uppskattad tid; samma plats med ny storlek och tid → fortfarande 1 bild; ny plats → 2.
  - `pair_shares_one_image`: JPEG utan serienummer och RAF med (delsekunder skiljer) med samma `unit` → 1.
  - `different_names_same_second_stay_apart`; `video_does_not_merge_with_photo`.
- [ ] **Steg 2:** kör `cargo test --release --test register` — förväntat: kompileringsfel, modulen saknas.
- [ ] **Steg 3:** skriv `register.rs`. Kolumnerna för textfälten läggs till i en slinga över `TEXT_FIELDS`, som i `db::migrate`.
- [ ] **Steg 4:** kör igen — förväntat: alla gröna.
- [ ] **Steg 5:** commit `Bildregistret: databas och sammanslagning`.

### Task 2: Läsa en mapp utan att skriva i den

**Files:** Create `core/src/register/scan.rs`; Modify `core/src/xmp.rs` (`read_theirs`, `spec`, `LABELS`, `sidecar_rel` blir `pub(crate)`); Test `core/tests/register.rs`

**Interfaces:**
- Consumes: `Seen`, `Source` (Task 1); `meta::read`, `volume::identity`, `query::units`.
- Produces: `pub fn folder(dir: &Path, et: &mut ExifTool, known: &Known) -> Result<Listing, String>` (en mapp, inte undermapparna). `Listing { seen: Vec<Seen>, present: HashSet<String>, subfolders: Vec<PathBuf> }`. `Known` ger platsens `(size, mtime_ns, sidecar_mtime_ns)` och sparade kamerauppgifter, så att oförändrade filer inte öppnas.

**Regler:**
- Katalogen (`.urval` eller `.fotourval`, i mappen eller närmaste övermapp som har filen) matchas på `dest_rel`, aldrig `rel_path` eller `source` (de pekar på minneskortet). Rader med `state='committed'` används; `missing`/`recycled` räknas inte som närvarande; `duplicate`, `failed`, `queued`, `copying` och `.xmp` hoppas över. Kolumner som saknas i en gammal katalog läses som okända.
- `authoritative` för katalograder bara om raden har `xmp_state` eller `xmp_dirty=1`.
- Utan katalograd: XMP-filen (`Source::Sidecar`, auktoritativ); annars inbäddat (`Source::Embedded`).
- Inbäddat läses med `-G0`: `XMP:<json>`, och om tomt fältets `iim`-taggar i ordning; GPS även ur `Composite:GPSLatitude`/`Longitude`. ExifTool anropas i grupper om 50, som `read_theirs`.
- `unit`: ur `query::units` för katalograder; annars filer i samma mapp med samma stam, sekund, märke och modell.

- [ ] **Steg 1: tester**
  - `scan_leaves_folder_untouched`: mapp utan `.urval` med två JPEG → fillista och alla `mtime` oförändrade efteråt.
  - `reads_catalog_values_and_pick`: jobb skapat med `fu import`, sedan `query::set_text` och `set_marks(pick)` → `Source::Catalog`, båda värdena.
  - `reads_sidecar_without_catalog`.
  - `reads_embedded_iptc`: ExifTool skriver bara `IPTC:Keywords=åre` → `keywords=åre`, `Source::Embedded`.
  - `unchanged_files_are_not_reopened`: andra anropet med `known` från det första ger samma värden utan ExifTool-anrop för inbäddade filer.
- [ ] **Steg 2:** kör, förväntat rött. **Steg 3:** skriv `scan.rs`. **Steg 4:** grönt. **Steg 5:** commit `Bildregistret: läsning av mappar`.

### Task 3: Rötter och saknade filer

**Files:** Modify `core/src/register.rs`; Test `core/tests/register.rs`

**Interfaces (Produces):**
```rust
impl Register {
    pub fn add_root(&mut self, dir: &Path, recursive: bool) -> Result<(), String>; // redan täckt = inget
    pub fn remove_root(&mut self, volume: &str, path: &str) -> Result<(), String>;  // bilderna blir kvar
    pub fn roots(&self) -> Result<Vec<Root>, String>;   // Root { volume, path, dir, recursive, connected }
    pub fn update(&mut self, dir: &Path, recursive: bool, et: &mut ExifTool, stop: &AtomicBool) -> Result<Report, String>;
}                                                        // Report { changed, missing, errors }
```
Mappar som börjar med `.` och `dng::ORIGINALS` hoppas över, som `import::browse`. Varje mapp skrivs i en egen transaktion, så att ett avbrott behåller det som hunnits.

- [ ] **Steg 1: tester**
  - `removed_file_is_marked_not_deleted`: ta bort en fil, `update` → platsen `missing`, `images()` oförändrat, texten kvar.
  - `moved_file_is_relinked` (fil med tid och serienummer, satta med ExifTool).
  - `unreachable_root_marks_nothing`: roten finns inte → fel i `Report`, inga `missing`.
- [ ] **Steg 2–4:** rött, skriv, grönt. **Steg 5:** commit.

### Task 4: Ögonblicksbild och återställning

**Files:** Modify `core/src/register.rs`; Test `core/tests/register.rs`

**Interfaces (Produces):**
```rust
impl Register {
    pub fn sync_dir(&self) -> Option<PathBuf>;
    pub fn set_sync_dir(&mut self, dir: Option<&Path>) -> Result<(), String>;
    pub fn snapshot(&self, to: &Path, computer: &str, today: &str) -> Result<bool, String>; // false = tomt, inget skrivet
}
pub fn snapshots(from: &Path) -> Vec<PathBuf>;                       // nyast först
pub fn restore(local: &Path, snapshot: &Path) -> Result<usize, String>; // vägrar om det lokala har bilder
```
I `<synkmapp>/Urval-register/`: `<dator>-<ÅÅÅÅ-MM-DD>.db` (`VACUUM INTO` till `.tmp`, sedan namnbyte) och `<dator>.jsonl` (en rad per bild med fält och platser, samma sätt). De 30 nyaste per dator sparas. Går namnbytet inte (synkprogrammet håller filen) ligger den förra kvar och felet returneras.

- [ ] **Steg 1: tester**
  - `restore_gives_back_the_same_rows`: bygg, `snapshot`, radera den lokala mappen, `restore` → samma `images()`, samma fält, platser och `history`.
  - `empty_register_never_writes`.
  - `restore_refuses_to_replace_content`.
  - `jsonl_has_one_line_per_image`.
  - `keeps_thirty_snapshots_per_computer` (andra datorers filer rörs inte).
- [ ] **Steg 2–4:** rött, skriv, grönt. **Steg 5:** commit.

### Task 5: I programmet

**Files:** Create `app/src-tauri/src/register.rs`; Modify `app/src-tauri/src/main.rs`, `app/ui/index.html`, `app/ui/app.js`, `tools/tr/02_dialoger.py`, `app/ui/i18n.js`

**Interfaces (Consumes):** Task 1, 3, 4. **Produces** kommandona `register_status`, `register_add_root(dir)`, `register_remove_root(volume, path)`, `register_set_sync(dir)`, `register_run`, `register_restore(snapshot)`.

**Beteende:**
- En bakgrundstråd i `THREAD_MODE_BACKGROUND_BEGIN`, med egen ExifTool. Vid start: alla rötter. Öppnade mappar (`view.folders`) läggs till som rötter utan undermappar och läses om varje minut så länge de är öppna.
- Efter en omgång med ändringar skrivs ögonblicksbilden, högst var tionde minut, och alltid vid start om något ändrats sedan den förra.
- Dialogen (Verktyg → Bildregistret): mappar med lägg till/ta bort och ”inte inkopplad”, molnmapp, antal bilder, senast uppdaterat, senaste fel, ”Uppdatera nu”. Är registret tomt och molnmappen har ögonblicksbilder erbjuds återställning (`await confirm`).

- [ ] **Steg 1:** kommandon och tråd. **Steg 2:** dialog och översättningar.
- [ ] **Steg 3: verifiera** i det byggda programmet mot en påhittad mapp (`FU_REGISTER`, `FU_CACHE_DIR`, `FU_OUTBOX` till en tillfällig mapp): lägg till mapp, välj molnmapp, skriv en bildtext, vänta en minut, kontrollera `.jsonl`; stäng, ta bort registermappen, återställ.
- [ ] **Steg 4:** mät bildbyte i storbild under en inläsning av 2 000 påhittade filer jämfört med utan. Förväntat: ingen märkbar skillnad (under 20 ms).
- [ ] **Steg 5:** hela testsviten, `app/package.ps1 -Faces`, kopiera till utdatamappen, commit, push.

### Task 6 (om användaren vill): inställningarna i molnkopian

**Files:** Modify `core/src/register.rs`; Test `core/tests/register.rs`

`snapshot` kopierar även `kodersättningar.txt`, `vattenmärke.json`, `profiles/` och `destinations/` (`profile::config_dir`) till `<synkmapp>/Urval-register/<dator>-inställningar/`; `restore` lägger tillbaka dem som saknas. Lösenord ligger i Windows autentiseringshanterare och följer inte med.

- [ ] Test `settings_survive_restore` (miljövariablerna `FU_CODES`, `FU_WATERMARK`, `FU_PROFILES`, `FU_DESTINATIONS`), rött, skriv, grönt, commit.

---

## Innan registret körs på riktiga mappar

Kräver ett uttryckligt ja, för en namngiven mapp och ett ungefärligt antal filer: hur många som saknar tagningstid eller serienummer (de slås aldrig ihop mellan diskar), och hur lång första inläsningen tar.
