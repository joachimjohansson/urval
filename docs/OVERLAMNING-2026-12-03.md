# Överlämning 2026-12-03 (Claude → ChatGPT)

Vad Claude gjorde i Urval den 3 december 2026, efter ChatGPTs arbetskopior i `Documents\Codex\2026-11-27\ti\work\`. Allt nedan ligger i `main` på `joachimjohansson/urval` (lokalt `C:\dev\urval`). Läs också `docs/SPEC.md`, särskilt *Kvar till v1 (Windows)* i avsnitt 10 och *Mätningar mot 7.1*.

## Läget

- **Version:** 0.1.11. Installationsprogrammen 0.1.8–0.1.11 ligger i `C:\Users\joach\Documents\Codex\2026-11-27\ti\outputs`, bredvid 0.1.0–0.1.7.
- **Tester:** kärnan 131 gröna (`cd core; cargo test --release`), appen 3 gröna (`cd app\src-tauri; cargo test --release`).
- **v1 gäller Windows.** Det som återstår står sist i den här filen.

## Commits i ordning

| Commit | Vad |
|---|---|
| `08e3137` | **0.1.7.** ChatGPTs ändringar från `urval-import`, `urval-recycle` och `urval-social` (importdialog med namn vid kopiering, Papperskorgen i Windows, sociala snabbval i exporten, sRGB och speglade EXIF-orienteringar), granskade och testade av Claude och sedan committade. |
| `fd14dc1` | **Hitta dubbletter** under *Verktyg*, från ChatGPTs `urval-dups` (som aldrig hade förts in i projektet). Plus ett nytt test, `core/tests/duplicates.rs`, med riktiga JPEG-filer för alla tre sökmetoderna. **Startbilden** stängs nu efter cirka 1 s i stället för 15 s. |
| `88f4a3a` | 0.1.8 |
| `a9349d5` | **Snabbmeny för markerade bilder** (högerklick i rutnätet). **Laddningsbesked** medan en stor mapp öppnas. |
| `57ff47a` | 0.1.9 |
| `45c09a6` | **Steg D:** mätningar mot SPEC 7.1 utan riktiga tangenttryck, och **snabbare mappöppning** (1,1 s → 0,09 s för 10 000 bilder). |
| `9be8280` | 0.1.10 |
| `bbfd6a3` | **I i rutnätet** växlar information på miniatyrerna, som i Lightroom. |
| (denna) | 0.1.11 och den här överlämningen. |

## Detaljer per ändring

### Dubblettsökning (från `urval-dups`)
- `core/src/duplicates.rs` (sökningen), `app/src-tauri/src/duplicate_search.rs` (kommandona `find_duplicates`, `cancel_duplicates`), dialogen `#duplicates-dialog` i `app/ui`.
- Filerna kopierades rakt från `urval-dups`: ChatGPTs ändringar rörde bara dubblettsökningen och passade på `main` utan konflikter.
- **Fälla:** `Copy-Item` behåller filernas gamla tidsstämplar, och cargo bygger då inte om. Sätt `LastWriteTime` till nu på kopierade filer innan du bygger.
- Arbetskopian `urval-dups` behövs inte längre.

### Startbilden
- `app_ready` i `app/src-tauri/src/main.rs` var ett synkront Tauri-kommando. Det körs på huvudtråden, och där fick `close()` på startbildens fönster ingen verkan, så reserven efter 15 s stängde den. Kommandot är nu `async`.
- Uppmätt: startbilden borta efter cirka 1 s, med och utan mapp.

### Laddningsbesked
- `status()` i `app/ui/app.js`: medan `jobOpening` är sant och inga bilder visas står *Öppnar mappen… Mappar med många bilder och undermappar kan ta en stund.* Tidigare visades *Den öppnade mappen innehåller inga bilder* eller välkomstsidan, vilket användaren tyckte var förvirrande.
- Provat på användarens `OneDrive\Bilder\Privata bilder\2013` (1 354 bilder i 199 mappar). Mappen fungerar; den tog cirka 20 s att öppna före mappöppningsfixen nedan.

### Snabbmeny för markerade bilder
- Högerklick på en bild i rutnätet, eller menytangenten / Skift+F10. Ett `popover`-element (`#ctx` i `index.html`), koden under *snabbmeny för markerade bilder* i `app.js`.
- Högerklick på en markerad bild behåller markeringen (`mousedown` med `button === 2`).
- Menyn använder befintliga dialoger, som redan arbetar med markeringen (`targets()`):
  - välj, avvisa, ta bort flagga
  - Exportera… och Säkerhetskopiera original… (exporten med Originalfiler)
  - Sociala medier… och Skicka till mottagare…
  - Konvertera RAW till DNG…
  - Flytta till Papperskorgen…: markerar som avvisade och öppnar papperskorgsdialogen, som nu är funktionen `openTrash(ids, fråga)`.
- **Inte provat:** *Flytta till Papperskorgen* från menyn, eftersom det flyttar riktiga filer.

### Steg D: mätningar och snabbare mappöppning
- **Mätläge i appen:** `--bench grid|loupe` (`runBench` i `app.js`) mäter tiden till första ritade miniatyren, rullning (40 px per bildruta i 4 s) och bildbyte i storbild (240 byten, 150 ms mellanrum, från tangenthändelsen tills den nya bilden är avkodad och ritad; två varv, tom cache och samma bilder igen). Det sparar rapporten i `app/reports/` och avslutar.
- **Skript:** `app/bench/perf.ps1 -Job <mapp> -Measure grid|loupe [-WarmCache] [-ImportFrom a,b -ImportTo c]`.
- **Resultat** (tabellen i SPEC, *Mätningar mot 7.1*):

  | Mätning | Resultat |
  |---|---|
  | Appstart med 10 000 bilder, varm cache | 1,5–1,9 s, **klarar** |
  | Rullning | 0 % tappade bildrutor, **klarar** |
  | Bildbyte, samma bilder igen | p95 18 ms, **klarar** |
  | Bildbyte, tom cache | p95 326 ms, **klarar inte** (mål 250) |
  | Under import från två källor | p95 203 ms med tom cache, 25 ms med samma bilder igen, **klarar** med reservation |

- **Fixen i `core/src/import.rs`:**
  - `adopt_scope` skrev om `state` för alla rader vid varje öppning; nu bara de som ändras.
  - Den anropade `fs::metadata` per fil; nu används mapplistningens uppgifter: `browse` returnerar `(PathBuf, Metadata)`.
  - Att öppna mappen gick från 1,1 s till 0,09 s för 10 000 bilder.
- **Kvar i D (kräver ett riktigt kort):** tid till första bild från ett isatt kort, import mot robocopy med källa och mål på olika enheter, kall start efter omstart, bildbyte med riktiga tangenttryck (`bench/keys.ps1`).

### Information på miniatyrerna (I)
- **I i rutnätet** växlar:
  - 1 = filnamn (som förut, standard)
  - 2 = filnamn och detaljer: två rader över miniatyrens nederkant med datum och tid och kamera, sedan filtyper och filstorlek
  - 0 = ingen information

  Valet sparas i `localStorage` (`grid-info`). Metadatapanelen öppnas med **Skift+I** i rutnätet och med **I** i storbilden.
- `query::Photo` och `PhotoDto` har fått `size` (byte för filen som visas).
- **Inte med:** pixelmått och exponering, eftersom de inte finns i katalogen. Att läsa dem vid mappöppning skulle göra den långsammare igen.

### Verktyg
- `app/bench/shot.ps1` tar processens **största synliga fönster** (huvudfönstret, inte startbilden) och har `-Loupe`.

## Konventioner som gäller
- **Commits:** `git -c user.name=Fotourval -c user.email=noreply@localhost commit`. Användaren godkänner varje commit och push.
- **Installationsprogram:** `app\package.ps1` höjer versionen i `tauri.conf.json` och bygger `Urval_<version>_x64-setup.exe`. Kopiera den till `C:\Users\joach\Documents\Codex\2026-11-27\ti\outputs` och skriv aldrig över en befintlig. Versionsändringen committas separat.
- **En Urval åt gången:** en andra instans lämnar över till den första och avslutas. Stäng `urval.exe` innan mätningar och skärmbilder.
- **Kör inte två cargo-byggen samtidigt.**
- **Användarens bilder är privata:** beskriv aldrig motiven.

## Kvar till v1 (Windows)
1. **Bildbyte med tom cache:** skapa skärmbilderna (S) i bakgrunden direkt när en mapp öppnas, så att målet ≤ 250 ms nås.
2. **Steg B, cropbox:** RAW-avkodning av bara det som syns vid 100 %, för stora filer (målet ≤ 1,5 s nås inte för 45 MP och uppåt).
3. **Kräver användaren:**
   - två kortläsare samtidigt
   - färg, avvisning och text i Lightroom (betygen fungerar)
   - live med kameran
   - skärpebedömningen på ett gallrat jobb
   - visuella dubbletter på en bildserie
   - Box och OneDrive mot riktiga konton (Box kräver ett utvecklarkonto)
4. **Användarens beslut:** licens (A1) och kodsignering.
