# Ansiktsförslag, del 2 (flagga, två byggen, namngivning i ett jobb) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ett eget lokalt bygge av Urval där man kan hitta, gruppera och namnge ansikten i ett jobb, medan offentliga releaser inte innehåller något av det.

**Architecture:** Cargo-flaggan `faces` (av som standard) styr `core/src/faces/`, `app/src-tauri/src/faces.rs` och gränssnittet `app/faces/faces.js`, som bäddas in och körs in i huvudfönstret bara i det bygget. Det egna bygget har egen målmapp så att det aldrig kan hamna i en release.

**Tech Stack:** Rust, `tract-onnx` 0.23 (valfritt beroende), rusqlite, Tauri 2, PowerShell.

**Spec:** `docs/superpowers/specs/2026-12-07-ansiktsforslag-design.md` (referenskod: `core/examples/faces_spike.rs`)

Ansiktsrutor i XMP (specens steg 4) och igenkänning mellan jobb (steg 5) får en egen plan.

## Global Constraints

- Utan flaggan: ingen ansiktskod i programfilen, inga modeller, inget i gränssnittet, inga ansiktsdata skapas.
- Eget bygge söker inte efter uppdateringar och laddas aldrig upp.
- Avtryck aldrig i jobbmappen eller bildfiler. En fil per jobb i `%LOCALAPPDATA%\Urval\faces\` (test: `FU_FACES_DIR`), `PRAGMA secure_delete=ON`.
- Avstängt per jobb från början. Inget namn skrivs utan att användaren angett eller bekräftat det.
- Modellerna läggs inte i git. SHA-256: YuNet `8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4`, SFace `0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79`.
- Gruppering: säkert ansikte = avtryckets längd ≥ 9.0 och näsläge 0.15–0.85; tröskel 0.363; osäkra läggs till grupp med minst 5 säkra vid likhet ≥ 0.45.
- Gränssnittet i `faces.js` är bara på svenska (eget bruk).
- Repot är offentligt: inga bilder, utsnitt, namn eller jobbsökvägar i commits.

## Review Focus

- Det egna bygget får aldrig kunna publiceras: `release.ps1` ska vägra om programfilen innehåller märket (Task 1).
- Namn med komma eller semikolon avvisas, så att en person inte blir två (Task 3).
- En fil som bytt namn eller en katalograd som återanvänts: ansiktena följer bildens innehåll, inte radnumret (Task 2, nyckeln `content`).
- Trasig bild eller saknad modell: jobbet går att använda som vanligt och felet syns en gång (Task 4).
- Borttagen fel träff kommer inte tillbaka i samma grupp vid nästa gruppering (Task 2, `excluded`).

---

### Task 1: Flaggan och de två byggena

**Files:**
- Modify: `core/Cargo.toml` (`[features] faces = ["dep:tract-onnx"]`, `tract-onnx = { version = "0.23", optional = true }`), `app/src-tauri/Cargo.toml` (`[features] faces = ["urval-core/faces"]`), `app/src-tauri/src/main.rs`, `app/package.ps1`, `app/release.ps1`, `.gitignore`
- Create: `app/faces/faces.js`, `app/src-tauri/tauri.faces.conf.json`

**Interfaces:**
- Produces: `package.ps1 -Faces` → `app/src-tauri/target-faces/release/bundle/nsis/Urval_<version>_x64-faces-setup.exe`; `faces.js` börjar med raden `// URVAL-FACES-BUILD` och körs efter `app.js` i fönstret `main`.

- [ ] **Step 1:** `release.ps1`: före `gh release create`, kasta fel om `src-tauri\target\release\urval.exe` innehåller `URVAL-FACES-BUILD` (läs som Latin-1). Test: kopiera `release.ps1 -WhatIf`-körningen mot en målmapp där märket lagts till i en kopia av programfilen → fel; mot den riktiga → inget fel.
- [ ] **Step 2:** `main.rs`: `#[cfg(not(feature = "faces"))]` runt uppdaterarpluginet (gränssnittet hanterar redan att `window.__TAURI__.updater` saknas). `#[cfg(feature = "faces")]`: `.on_page_load` kör `include_str!("../../faces/faces.js")` när `main` laddat klart. `faces.js` lägger tills vidare bara knappen **Ansikten: av** i statusraden bredvid `#sharp`.
- [ ] **Step 3:** `package.ps1 -Faces`: sätt `CARGO_TARGET_DIR` till `src-tauri\target-faces`; ingen versionshöjning och `tauri.conf.json` skrivs inte om; kopiera modellerna från `$env:URVAL_FACE_MODELS` (annars `C:\dev\urval-modeller`) till `resources\faces\` efter kontroll av SHA-256; lägg till `--features faces --config src-tauri/tauri.faces.conf.json` (resursen `resources/faces/` → `faces/`); döp om installationsfilen till `-x64-faces-setup.exe` enligt Interfaces. `.gitignore`: `app/src-tauri/target-faces/`.
- [ ] **Step 4:** Bygg båda. Expected: `URVAL-FACES-BUILD` finns i `target-faces\release\urval.exe` men inte i `target\release\urval.exe`; den offentliga installationsmappen har ingen fil med `faces` i namnet.
- [ ] **Step 5:** Commit `Flagga för ansiktsfunktionen och eget bygge`.

### Task 2: Analys, lagring och gruppering i kärnan

**Files:**
- Create: `core/src/faces/mod.rs` (lagring, gruppering), `core/src/faces/model.rs` (flyttad ur provet: `similarity`, `apply`, `align`, `tensor`, `detect`)
- Modify: `core/src/lib.rs` (`#[cfg(feature = "faces")] pub mod faces;`), `core/src/query.rs` (`units` blir `pub(crate)`), `core/Cargo.toml` (ta bort dev-beroendet `tract-onnx`)
- Delete: `core/examples/faces_spike.rs`

**Interfaces (Produces):**
- `Models::load(dir: &Path) -> Result<Models, String>`; `Models::analyze(&self, path: &Path, io: &Io) -> Result<Vec<Found>, String>`; `Found { rect: [f32;4] /* 0..1 */, quality: f32, yaw: f32, embedding: Vec<f32> /* normaliserad */, crop: Vec<u8> /* JPEG 112 px */ }`
- `Store::open(job: &Path) -> Result<Store, String>` (fil `<xxh3 av jobbets absoluta sökväg i gemener>.db`); `enabled()`, `set_enabled(bool)`, `pending(catalog: &Connection, job: &Path) -> Vec<(String /* content */, PathBuf)>` (bara parets huvudbild, ingen video), `put(content, &[Found])`, `faces() -> Vec<Face { id: i64, content: String, quality, yaw, embedding, person: String, excluded: bool }>`, `crop(id) -> Vec<u8>`, `set_person(&[i64], &str)`, `exclude(&[i64])`
- `group(faces: &[Face]) -> Vec<Group { person: String /* tom = onamngiven */, ids: Vec<i64> }>`: samma namn = en grupp; onamngivna grupperas för sig, med namngivnas säkra ansikten som färdiga grupper; `excluded` ingår aldrig; onamngivna grupper under 3 ansikten utelämnas; störst först.
- `delete_all() -> Result<(), String>` tar bort alla filer i ansiktsmappen.

- [ ] **Step 1: Test** (syntetiska avtryck, enhetsvektorer i 128 dim):

```rust
#[test] fn same_name_is_one_group_and_excluded_never_returns() { /* två skilda avtryck namngivna "Anna" → en grupp med båda; exclude(ett) → inte med i någon grupp */ }
#[test] fn unsure_faces_join_only_groups_with_five_sure() { /* 5 säkra + 1 osäkert lika → 6; 4 säkra + 1 osäkert → 4 */ }
#[test] fn store_lives_outside_job_and_follows_content() { /* FU_FACES_DIR; jobbmappen får inga nya filer; put på content "h1" hittas efter att filen bytt namn i katalogen */ }
#[test] fn delete_all_removes_files() { /* ansiktsmappen tom efteråt */ }
```
  Flytta provets `similarity_…` och `align_outside_image_is_black` till `model.rs`.
- [ ] **Step 2:** `cargo test --manifest-path core/Cargo.toml --features faces faces` → FAIL.
- [ ] **Step 3:** Implementera enligt Interfaces. `analyze` följer provet (förhandsvisning 2560 px, detektion på 640 px, minsta bredd 40 px); `quality` är avtryckets längd före normalisering.
- [ ] **Step 4:** Samma kommando → PASS. `cargo test --manifest-path core/Cargo.toml` (utan flaggan) → PASS.
- [ ] **Step 5:** Commit `Ansikten: analys, lagring och gruppering`.

### Task 3: Namnen i bildernas metadata

**Files:** Modify `core/src/query.rs`; test `core/tests/news.rs`

**Interfaces (Produces):** `query::edit_persons(c: &mut Connection, ids: &[i64], add: Option<&str>, remove: Option<&str>) -> Result<usize, String>`: ändrar listan `persons` utan att röra andra namn, för alla filer i paret, sätter `xmp_dirty`. Namn med `,` eller `;`, eller tomt `add`, ger fel.

- [ ] **Step 1: Test** `persons_are_added_and_removed_without_touching_others`: bild med `persons=Bo B`; add "Anna A" → "Bo B, Anna A"; add igen → oförändrat; remove "Bo B" → "Anna A"; add "Ek, Eva" → fel.
- [ ] **Step 2:** `cargo test --manifest-path core/Cargo.toml --test news persons_are` → FAIL.
- [ ] **Step 3:** Implementera med `fields::normalize`.
- [ ] **Step 4:** Samma → PASS.
- [ ] **Step 5:** Commit `Lägg till och ta bort personnamn utan att skriva över listan`.

### Task 4: Appen och gränssnittet

**Files:**
- Create: `app/src-tauri/src/faces.rs`
- Modify: `app/src-tauri/src/main.rs` (modul, kommandon med `#[cfg(feature = "faces")]` i `generate_handler!`, start efter öppnat jobb och stopp vid mappbyte som skärpan), `app/faces/faces.js`, `app/ui/app.js` (`applyFilter` visar bara `window.onlyIds` när den är satt; `filterActive` räknar den)

**Interfaces:**
- Consumes: Task 2 och 3.
- Produces kommandon: `faces_status() -> {enabled, left, error}`, `faces_set(on)`, `faces_people() -> [{person, faces: [{folder, id, photo, crop /* data-URL */}]}]`, `faces_name(faces: [(folder, id)], name)` (tomt namn = ta bort namnet), `faces_exclude(faces)`, `faces_delete_all()`. Analysen köas med `sched::P_SHARPNESS`, nyckel `faces:{gen}:…`, och skickar `faces-progress` (antal kvar).

- [ ] **Step 1:** `faces.rs`: modellerna laddas en gång (`resource_dir/faces`, annars `URVAL_FACE_MODELS`); laddningsfel sätts i `error` och inget köas. Fel för en enskild bild lagras som analyserad utan ansikten. `faces_name` skriver namnet med `edit_persons` på gruppens bilder och tar bort det gamla namnet från bilder där inget annat ansikte har det; `faces_exclude` gör samma borttagning. Gruppering sker över jobbets alla mappar.
- [ ] **Step 2:** `faces.js`: statusknappen slår av/på (bekräftelsetext: bearbetningen är biometrisk, avsedd för egna privata bilder) och öppnar dialogen **Personer i jobbet**: per grupp ett ansikte, antal bilder, namnfält, **Visa bilderna**, **Hoppa över**; i en öppnad grupp kan enskilda ansikten tas bort eller flyttas genom att skriva ett annat namn. Samma namn på två grupper slår ihop dem. **Radera alla ansiktsdata** läggs i Inställningar med bekräftelse. Efter namngivning anropas `refreshPhotos()`.
- [ ] **Step 3:** Prova i webbläsarstubben med påhittade grupper: namnge, visa bilderna (rutnätet filtreras och filtret går att slå av), ta bort ett ansikte. Expected: inga fel i konsolen.
- [ ] **Step 4:** `cargo build --manifest-path app/src-tauri/Cargo.toml` med och utan `--features faces` → utan varningar. `cargo test --manifest-path core/Cargo.toml` → PASS.
- [ ] **Step 5:** Släpp den offentliga versionen enligt rutinen, kör därefter `package.ps1 -Faces`, kopiera båda installationsfilerna till utmappen, committa och pusha. Notera i minnet att rutinen nu omfattar båda byggena.
- [ ] **Step 6:** Be användaren installera faces-bygget och prova på ett eget privat jobb.
