# Ansiktsförslag, del 1 (Tillfälle och prov) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Släppa fältet Tillfälle, och ta reda på om YuNet + SFace grupperar ansikten tillräckligt bra på riktiga jobb för att resten ska byggas.

**Architecture:** Tillfälle är en rad i fältregistret `core/src/fields.rs`; katalogkolumn, XMP-synk, export och panel följer av registret. Provet är ett fristående exempelprogram i `core/examples/` som inte påverkar det som byggs till användaren.

**Tech Stack:** Rust (`urval_core`), ExifTool, `tract-onnx` (endast dev-beroende; `ort` om tract inte klarar modellerna).

**Spec:** `docs/superpowers/specs/2026-12-07-ansiktsforslag-design.md`

Specens steg 3–5 (namngivning, ansiktsrutor, igenkänning mellan jobb) planeras efter provet, eftersom de beror på resultatet.

## Global Constraints

- Allt körs lokalt. Inga bilder eller ansiktsdata lämnar datorn.
- Original-RAW ändras aldrig. Provet skriver inget i jobbmappen; allt det skapar hamnar i en separat utmapp.
- Ansiktsavtryck skrivs aldrig i bildfiler.
- Modeller: YuNet (MIT) `face_detection_yunet_2023mar.onnx`, SFace (Apache 2.0) `face_recognition_sface_2021dec.onnx`, båda från `github.com/opencv/opencv_zoo`. Läggs inte i git.
- Be om lov före nedladdningen (filnamn, källa, storlek).
- Analys på förhandsvisningen, 2560 px. Video analyseras inte.
- Tillfälle: `XMP-iptcExt:Event`, mallvariabel `{tillfälle}`.
- Appändringar släpps automatiskt (bygg, committa, pusha, publicera). Provet släpps inte.

## Review Focus

- Roterade bilder: ansikten ska hittas i den uppvända bilden (Task 2, kontaktarket visar utsnitten rättvända).
- RAW + JPEG av samma tagning: räknas en gång (Task 2, test `pairs_are_analyzed_once`).
- Bild utan ansikten eller trasig fil: hoppas över och räknas i sammanfattningen, körningen fortsätter (Task 2).
- Ansikte vid bildkanten: utsnittet fylls med svart utanför bilden, ingen krasch (Task 2, test `align_outside_image_is_black`).
- Tillfälle med å, ä, ö och citattecken överlever XMP tur och retur (Task 1).

---

### Task 1: Fältet Tillfälle

**Files:**
- Modify: `core/src/fields.rs` (`TEXT_FIELDS`, efter `persons`), `core/src/main.rs:21` (hjälptextens fältlista, lägg till `event`)
- Create: `tools/tr/12_tillfalle.py` (`T = [(sv,en,de,fr,es,it,el)]`); regenererar `app/ui/i18n.js`
- Test: `core/tests/news.rs`

**Interfaces:**
- Produces: nyckeln `event`:
  `f("event", "Tillfälle", "tillfälle", "XMP-iptcExt:Event", "Event", &[], 0, false)`
  Katalogkolumn, panelfält, massifyllning, Sök och ersätt och export kommer av registret.

- [ ] **Step 1: Skriv det felande testet** i `news_fields_sync_both_ways_through_xmp_and_templates_fill_per_image`: lägg `"event=Skördefest \"2026\" i Åhus"` till första `w.mark`, lägg `"XMP-iptcExt:Event"` till `read`-anropet och

```rust
assert_eq!(x["Event"], "Skördefest \"2026\" i Åhus");
```

I blocket där ett annat program ändrar rubriken, lägg även `"-XMP-iptcExt:Event=Vårmarknad".into()` och efter synken

```rust
let e: String = c.query_row("SELECT event FROM file WHERE dest_rel = 'Bild ö 0.JPG'", [], |r| r.get(0)).unwrap();
assert_eq!(e, "Vårmarknad");
```

- [ ] **Step 2:** `cargo test --manifest-path core/Cargo.toml --test news` → FAIL (okänt fält `event`). Om testet rapporterar "ExifTool saknas" har inget provats; sätt sökvägen till ExifTool först.
- [ ] **Step 3:** Lägg till fältraden, hjälptexten och översättningen `("Tillfälle", "Event", "Ereignis", "Événement", "Evento", "Evento", "Εκδήλωση")`.
- [ ] **Step 4:** Samma testkommando → PASS. Sedan `cargo test --manifest-path core/Cargo.toml` → inga fel.
- [ ] **Step 5:** `python tools/build_i18n.py`, `node tools/kvar.js` → "Tillfälle" listas inte.
- [ ] **Step 6:** Kontrollera panelen i webbläsarstubben: fältet syns under nyhetsfälten, på svenska och engelska.
- [ ] **Step 7:** Släpp enligt rutinen: `app/package.ps1`, kopiera installationsfilen, `git add core app/src-tauri app/ui tools` (kontrollera `git status` att inga `.urval`-filer följer med), committa, pusha, `app/release.ps1 -Notes "Nytt fält: Tillfälle"`.

---

### Task 2: Prov av ansiktsmodellerna

**Files:**
- Create: `core/examples/faces_spike.rs` (hela provet, tester i samma fil)
- Modify: `core/Cargo.toml` (`tract-onnx` under `[dev-dependencies]`), `.gitignore` (`*.onnx`)

**Interfaces:**
- Consumes: `preview::render(path, Level::Screen, 2560, &Io::none())` (ger uppvänd JPEG), `preview::decode_rgb`.
- Produces: körning `cargo run --release --manifest-path core/Cargo.toml --example faces_spike -- <jobbmapp> <modellmapp> <utmapp> [tröskel=0.363]`; skriver `<utmapp>/index.html`.

- [ ] **Step 1: Hämta lov och underlag.** Fråga vilket jobb som ska användas. Slå upp filstorlekarna på opencv_zoo och be om lov att ladda ner. Lägg modellerna i en mapp utanför repot.
- [ ] **Step 2: Ladda båda modellerna** i tract med fasta indatamått (YuNet `1x3x640x640`, SFace `1x3x112x112`) och kör dem på nollor. Går det inte, byt till `ort` innan något annat skrivs.
- [ ] **Step 3: YuNet.** `detect(rgb, w, h) -> Vec<Face { rect: [f32;4], pts: [[f32;2];5], score: f32 }>` i bildens koordinater.
  - Indata: skala in hela bilden i 640×640 (nere/höger fylls med svart), BGR, 0–255, NCHW.
  - Utdata per steg `s` ∈ {8,16,32} (`cls_s`, `obj_s`, `bbox_s`, `kps_s`), cell `(r,c)`: `score = sqrt(clamp(cls,0,1)·clamp(obj,0,1))`; mitt `((c+b0)·s, (r+b1)·s)`; storlek `(exp(b2)·s, exp(b3)·s)`; punkt n `((k[2n]+c)·s, (k[2n+1]+r)·s)`.
  - Behåll `score ≥ 0.8`, NMS med IoU 0.3, hoppa över ansikten smalare än 40 px i 2560-bilden (räkna dem).
- [ ] **Step 4: Test för uppriktningen, sedan koden.** SFace kräver 112×112 riktat efter de fem punkterna; utan det blir grupperna dåliga och provet visar fel sak.

```rust
const TEMPLATE: [[f32; 2]; 5] = [[38.2946, 51.6963], [73.5318, 51.5014], [56.0252, 71.7366], [41.5493, 92.3655], [70.7299, 92.2041]];

#[test]
fn similarity_maps_rotated_scaled_landmarks_back_to_template() {
    let src = TEMPLATE.map(|[x, y]| [3.0 * (0.8 * x - 0.6 * y) + 500.0, 3.0 * (0.6 * x + 0.8 * y) + 200.0]);
    let m = similarity(&src, &TEMPLATE); // [a, b, tx, ty]: x' = a·x − b·y + tx, y' = b·x + a·y + ty
    for (p, q) in src.iter().zip(TEMPLATE) {
        let r = apply(m, *p);
        assert!((r[0] - q[0]).abs() < 0.01 && (r[1] - q[1]).abs() < 0.01);
    }
}

#[test]
fn align_outside_image_is_black() {
    let rgb = vec![255u8; 10 * 10 * 3];
    let out = align(&rgb, 10, 10, &TEMPLATE); // bilden är mindre än mallen
    assert_eq!(out.len(), 112 * 112 * 3);
    assert_eq!(&out[out.len() - 3..], &[0, 0, 0]);
}
```

  `similarity` är minsta kvadrat på centrerade punkter: `a = Σ(p·q)/Σ|p|²`, `b = Σ(px·qy − py·qx)/Σ|p|²`, `t = q̄ − R·p̄`. `align(rgb, w, h, &pts) -> Vec<u8>` samplar bilinjärt med inversen.
- [ ] **Step 5: SFace.** `embed(crop) -> [f32; 128]`: indata RGB, 0–255, NCHW; L2-normalisera utdata.
- [ ] **Step 6: Bildurval, test först.** `images(job) -> Vec<PathBuf>` går igenom jobbmappen (inte `.urval`), tar bilder men inte video, och en fil per stam i samma mapp, JPEG före RAW. Test `pairs_are_analyzed_once`: en mapp med `A.JPG`, `A.CR3`, `B.CR3`, `C.MP4` ger `A.JPG`, `B.CR3`.
- [ ] **Step 7: Gruppering och rapport.** Gå igenom ansiktena i tidsordning; lägg varje ansikte i den grupp vars medelavtryck har högst cosinuslikhet om den är ≥ tröskeln, annars ny grupp. `index.html`: grupper i storleksordning med alla utsnitt, och överst antal bilder, ansikten, för små, fel, grupper, tröskel, sekunder per bild (avkodning och analys var för sig).
- [ ] **Step 8:** `cargo test --release --manifest-path core/Cargo.toml --example faces_spike` → 3 tester PASS.
- [ ] **Step 9: Kör** på valt jobb med tröskel 0.30, 0.363 och 0.45. Öppna rapporterna och visa dem för användaren.
- [ ] **Step 10: Beslut.** Användaren avgör. Underlag för ja:
  - Grupper med fem bilder eller fler innehåller nästan bara en person (högst 1 fel av 20 utsnitt).
  - En ofta förekommande person ligger i högst tre grupper.
  - Analysen (utan avkodning) tar under 0,5 s per bild.
- [ ] **Step 11:** Skriv utfall, vald tröskel och tider i designdokumentet. Committa provet och dokumentet (inga utsnitt, rapporter eller modeller) och pusha. Ingen release.

