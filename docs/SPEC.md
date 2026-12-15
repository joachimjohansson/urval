# Urval – specifikation och plan för första prototypen

Namn: **Urval** (beslutat 2026-11-26; tidigare arbetsnamn Fotourval, bytt även i interna namn 2026-11-27, se slutet). Ett lokalt först-verktyg för Windows, macOS och Linux som tar fotografen från flera fulla minneskort till ett sorterat, betygsatt och märkt urval, redo för leverans eller publicering. Ingen bild- eller videoredigering.

Status: utkast v0.1, 2026-11-22. Alla prestandasiffror är **mål** tills de är uppmätta enligt avsnitt 7.

---

## 0. Uttryckliga antaganden

Dessa styr planen. Säg till om något är fel, särskilt A1–A3.

| # | Antagande | Vad som ändras om det är fel |
|---|---|---|
| A1 | Appen används av dig och kanske säljs senare som **stängd källkod**. | Vid öppen källkod (GPL) kan Exiv2 och GPL-FFmpeg länkas in direkt. Det förenklar metadata och video. |
| A2 | Du fotograferar med 2–3 kamerahus, minst två från samma tillverkare, och 20–60 MP RAW. | Vilka RAW-format och förhandsvisningsstorlekar som testas först (risk R2). |
| A3 | Efter urvalet går bilderna vidare till Lightroom Classic, Capture One eller Photo Mechanic. | Konventioner för XMP: namn på sidecar-filer, strängar för färgmärkning och hur avvisning lagras. |
| A4 | Ett typiskt jobb har 1 000–8 000 bilder. Det största jobbet har 20 000. | Dimensionering av katalog, cache och rutnät. |
| A5 | Destinationen är oftast en intern NVMe- eller extern USB-SSD. En NAS är sekundär. | Prioritering av nätverksfunktioner. |
| A6 | Molnkällor är i praktiken lokalt synkade mappar (OneDrive, Dropbox, iCloud, Google Drive). Direkt API-åtkomst är sällsynt vid inläsning. | API-integration läggs i en senare etapp. |
| A7 | En användare och en dator per jobb. Ingen samtidig fleranvändarredigering. | Katalogen kan vara en lokal SQLite-databas. |

---

## 1. Konkret arbetsflöde: två kort till leverans

**Scenario:** ett bröllop. Kort A är CFexpress från huvudkameran (2 400 RAW+JPEG). Kort B är SD från reservhuset (1 100 RAW och 12 videoklipp). Huvudkamerans klocka går 47 sekunder före.

1. **Skapa jobb.** *Nytt jobb → "2026-06-14 Andersson bröllop"*. Välj destination `D:\Jobb\2026-06-14 Andersson\`. Appen visar ledigt utrymme.
2. **Sätt i båda korten.** Appen känner igen DCIM-strukturen och visar korten som källor med volymnamn, kapacitet, antal filer och kamerahus (från EXIF, inklusive serienummer).
3. **Upptäckt** (sekunder per kort). Appen listar filerna och läser huvudena med tid, kamera och orientering. Den läser också ut de inbäddade miniatyrerna. Rutnätet fylls i **slutlig tidsordning** innan något har kopierats.
4. **Granska direkt eller kopiera.** Du trycker *Importera båda*. Kopieringen går parallellt, med en läsare per kort. Varje kort har en egen statusrad: filer, MB/s, verifierade, fel. Samtidigt bläddrar du med piltangenterna. Bilderna du tittar på läses från de data som redan är kopierade, eller från kortet om de inte är kopierade än.
5. **Klockskillnad.** Du ser att huvudkamerans bilder från ringväxlingen ligger efter reservhusets. Under *Jobb → Kameror → Huvudhus* sätter du −47 s, och tidslinjen ordnas om direkt. Originalfilerna ändras inte.
6. **Kort B dras ut av misstag.** Källa B får status *Frånkopplad – 612 av 1 112 klara*. Kort A fortsätter. När kortet sätts tillbaka känner appen igen det och fortsätter där det slutade. Inget kopieras två gånger och inget skrivs över.
7. **Verifiering.** Varje fil räknas som klar först när kopian har lästs tillbaka från disk och kontrollsumman stämmer. Korten kan sedan matas ut. Appen formaterar eller raderar aldrig ett kort.
8. **Gallring, första varvet.** Helskärm. `→` nästa, `X` avvisa, `P` välj, `1–5` stjärnor, `6–9` färg. `Z` zoomar till 100 % på fokuspunkten. Ett märke visar om du ser *kamerans inbäddade JPEG (6000×4000)* eller *RAW-avkodad*.
9. **Andra varvet.** Filter: *valda + ≥ 3 stjärnor*. Du jämför liknande bilder sida vid sida och sätter betyg på flera bilder samtidigt.
10. **Metadata.** Du markerar urvalet och anger en mall med upphovsrätt, kreatör, plats, taggar och bildtext. Ändringarna sparas direkt i katalogen och skrivs i bakgrunden till XMP-sidecar-filer.
11. **Namnbyte.** Mallen är `{datum:YYYYMMDD}_{jobb}_{löpnr:4}`. Förhandsgranskningen visar alla nya namn och eventuella konflikter. RAW, JPEG och XMP följer med som en enhet. Löpnumren följer tidsordningen efter klockkorrigeringen.
12. **Leverans.** Du exporterar urvalet som JPEG, med långsida 3000 px och sRGB, till en leveransmapp.
13. **Leverans** (v2). Du väljer mottagarprofilen *Byrå* och de 12 bästa bilderna. Appen visar att två bilder saknar stad och landskod. Du rättar dem, och bilderna skickas med SFTP i bakgrunden medan du fortsätter granska. Nätet försvinner mitt i, sändningen återupptas när det kommer tillbaka och ingen bild skickas två gånger. Samtidigt laddas hela urvalet i full storlek upp till kundens Dropbox-mapp, och du kopierar delningslänken. Senare rättar du ett namn i en bildtext och skickar om bilden, märkt som omsändning.

---

## 2. Omfattning per etapp

### v1 – första användbara versionen (etapp 1–6 i byggordningen)
**Beslut 2026-11-23:** v1 är för **Windows**. macOS och Linux kommer efter v1. Det som återstår till v1 står under *Kvar till v1 (Windows)* i avsnitt 10.
- Källor: minneskort, interna och externa diskar, lokalt synkade molnmappar (med varning för platshållarfiler). Nätverksmappar som destination och enkel källa.
- Parallell import från flera kort till ett jobb, med status och fel per källa, verifierad kopiering, återupptagning och skydd mot överskrivning.
- Stabil tidsordning, klockkorrigering per kamerahus, regel för lika och saknade tidsstämplar.
- Rutnät, storbild, zoom till 100 %, tangentbordsstyrning, betyg, färg, val och avvisning, filter, sortering och massmärkning.
- RAW: inbäddad förhandsvisning och RAW-avkodning i bakgrunden. DNG, JPEG, TIFF, PNG, HEIF/HEIC och WebP.
- Metadata: visa och söka i EXIF/IPTC/XMP, skriva till XMP-sidecar, upptäcka externa ändringar och konflikter.
- Namnbyte med mall, förhandsgranskning och journalföring. RAW+JPEG+XMP hålls ihop.
- Export av urval till mapp (JPEG/original). Video: igenkänning, miniatyr och märkning.

### v2 (reviderad 2026-11-22: leverans före sociala medier)
- Videouppspelning med verifierad kodekmatris per OS och proxy vid behov (klart, steg 7).
- **Nyhetsmetadata och mottagarprofiler:** fullständiga IPTC-fält för byråer, bildtextmallar och kontroll av byråns krav före sändning (avsnitt 6.1).
- **Uppladdning med FTP, FTPS, SFTP och SCP** med kö, återförsök, återupptagning, verifiering och ingen dubbelsändning (avsnitt 6.2).
- **Live-flöde:** kameran skickar bilder trådlöst med FTP till appen under fotograferingen, och appen kan skicka valda bilder vidare automatiskt (avsnitt 6.3).
- **Molntjänster:** S3-kompatibel lagring, WebDAV och Dropbox, Google Drive, OneDrive och Box, både för leverans och som källa vid import (avsnitt 6.4).
- Sparade filter, sammanslagning av jobb, enkel import från NAS som källa.

### v3
- Galleri- och kundplattformar och överföringstjänster (PhotoShelter, SmugMug, Pixieset, Pic-Time, ShootProof, WeTransfer, MASV), efter verifiering av deras API:er (avsnitt 6.5).
- Valfri skärpebedömning (avsnitt 9).

### Att göra (inte schemalagt)
- Publicering till Instagram, Threads och Facebook via Metas officiella API:er (avsnitt 6.6). Flyttad från v2 på användarens begäran.

Ansiktsförslag (godkänt 2026-12-07) beskrivs i `docs/superpowers/specs/2026-12-07-ansiktsforslag-design.md`.

### Utanför omfattningen
Redigering av bild eller video, framkallning med reglage, fleranvändarkatalog och radering eller formatering av kort.

---

## 3. Teknikstack

### Rekommendation
| Lager | Val | Licens |
|---|---|---|
| Appskal | **Tauri 2** (Rust + systemets WebView) | MIT/Apache-2.0 |
| Kärna | **Rust**: katalog, import, schemaläggare, cache, metadata | – |
| Gränssnitt | TypeScript + Solid eller React, virtualiserat rutnät | MIT |
| Katalog | **SQLite** i WAL-läge (rusqlite) | Public domain |
| RAW | **LibRaw** (C++, via tunn FFI) för inbäddade förhandsvisningar och fullständig avkodning | LGPL-2.1 eller CDDL-1.0 |
| HEIF/HEIC | **libheif + libde265** (endast avkodning), på macOS i första hand ImageIO | LGPL-3.0 |
| JPEG/TIFF/PNG/WebP | libjpeg-turbo, libtiff, Rust-craten `image`/`zune` | BSD/MIT-liknande |
| Färghantering | lcms2 (skärmprofil och export till sRGB) | MIT |
| Metadata | **ExifTool** som separat process i `-stay_open`-läge, för läsning och skrivning av XMP | Perl Artistic/GPL, separat process |
| Video | **FFmpeg/ffprobe, LGPL-build**, som separat process för miniatyrer och probing. Uppspelning i WebView med systemets avkodare. | LGPL-2.1 |

### Motivering
- **RAW-prestanda.** Det tunga arbetet görs i Rust/C++ utanför gränssnittstråden och på flera kärnor. LibRaw har den bredaste kamerakatalogen bland bibliotek som får länkas in i stängd källkod och läser ut inbäddade JPEG utan full avkodning. Gränssnittet får färdiga JPEG-bufferter via ett eget URI-protokoll, och JPEG-avkodning i WebView är hårdvaruaccelererad.
- **Formatstöd.** LibRaw, libheif och de vanliga biblioteken täcker samma format på alla tre OS, så formatmatrisen blir nästan identisk. Undantaget är video, som beror på operativsystemets kodekar. Därför har video en egen matris.
- **Metadata.** ExifTool är referensen för hur korrekt EXIF/IPTC/XMP läses och skrivs över tillverkarnas MakerNotes. Det bevarar okänd metadata och okända namnrymder. Som separat process kraschar det inte appen och skapar inga licensproblem. Nackdelen är att det är långsammare än Exiv2 i processen, vilket mäts i R3.
- **Paketering.** Tauri ger små paket (MSI/NSIS, DMG med notarisering, AppImage/deb/rpm) med inbyggd uppdatering. LGPL-biblioteken länkas dynamiskt och skickas med, vilket uppfyller LGPL.
- **Licenser.** Inget GPL-bibliotek länkas in i appen, så stängd källkod är möjlig (A1). Patentfrågor kring HEVC/H.264 undviks genom att operativsystemets avkodare används för uppspelning.

### Alternativ som övervägts
- **Electron + samma Rust-kärna (napi).** Ger samma Chromium på alla OS, vilket löser skillnaderna mellan WebView-motorerna och ger jämnare videostöd. Kostnaden är ungefär 150 MB mer per installation och högre minnesanvändning. **Det är reservplanen om R1 eller R5 faller på Linux.** Kärnan hålls därför fristående från skalet.
- **Qt 6/C++ (QML).** Inbyggd rendering och mogen bildhantering, men långsammare att utveckla gränssnittet i och krångligare att paketera och licensiera med LGPL. Det är reservplanen om WebView-renderingen inte når målen överhuvudtaget.
- **Exiv2 i processen.** Snabbare än ExifTool men GPL. Väljs om A1 inte gäller.
- **rawler (dnglab, Rust, LGPL).** Ett intressant alternativ till LibRaw för vissa format. Det jämförs i R2.

### Avgörande antaganden som testas innan stacken låses
| # | Antagande | Test | Godkänt om |
|---|---|---|---|
| R1 | WebView klarar att byta 24 MP-förhandsvisningar snabbt på alla tre OS, även WebKitGTK på Linux | Spik-app (avsnitt 10) | Bildbyte varm cache ≤ 50 ms p95 på alla OS |
| R2 | Dina kamerors inbäddade JPEG räcker för skärpebedömning, och LibRaw läser ut dem snabbt | Mät storlek och tid per kameramodell | Inbäddad bild ≥ 90 % av sensorns långsida för huvudhusen, utläsning ≤ 15 ms |
| R3 | ExifTool med `-stay_open` är tillräckligt snabbt | Läs 5 000 filer, skriv 1 000 XMP | Läsning ≥ 300 filer/s, skrivning ≥ 50 filer/s |
| R4 | Parallell kopiering med verifiering når nära hårdvarans hastighet | Jämför med robocopy/rsync på samma kort | ≥ 90 % av referensens MB/s |
| R5 | HEIF och vanliga videoformat visas i WebView på varje OS | Formatmatris (avsnitt 5) | Dokumenterad matris, reservväg finns för varje lucka |
| R6 | Paketet med LGPL-bibliotek och ExifTool kan signeras och notariseras | Testbygge på varje OS | Installerar och startar rent på en nyinstallerad dator |

---

## 4. Arkitektur

```
 ┌──────────── Gränssnitt (WebView) ────────────┐
 │ rutnät · storbild · lupp · filter · paneler  │
 └───────▲──────────────────────────┬───────────┘
   bilder via fotourval://          │ kommandon/händelser (IPC)
 ┌───────┴──────────────────────────▼───────────┐
 │ Rust-kärna                                   │
 │  Jobbschemaläggare (prioritetsköer)          │
 │   ├─ I/O-köer: en per fysisk enhet           │
 │   └─ CPU-pool: kärnor − 1                    │
 │  Importmotor · Förhandsvisningar · Metadata  │
 │  Katalog (SQLite, WAL)  · Cache (disk + RAM) │
 └──┬───────────┬───────────┬──────────┬────────┘
  LibRaw     libheif     ExifTool    FFmpeg
  (FFI)      (FFI)       (process)   (process)
```

### 4.1 Katalog
En SQLite-fil per jobb, i jobbmappen under `.urval/`. Jobbet går då att flytta och arkivera tillsammans med bilderna. Cachen ligger i stället lokalt i appdata, aldrig i en molnsynkad mapp.

De viktigaste tabellerna:
- `source`: kort eller mapp, volym-id (serienummer/UUID + fingeravtryck av DCIM), status, senaste fel.
- `file`: källsökväg, storlek, mtime, `hash` (xxh3-128), destinationssökväg, `state`, `asset_id`.
- `asset`: en bild-enhet som grupperar RAW, JPEG och XMP med samma basnamn från samma kamera och tid. Innehåller betyg, färg, val/avvisning, taggar och `sort_key`.
- `camera`: modell + serienummer, `clock_offset_ms` för jobbet.
- `meta_field`: värden som ändrats i katalogen, med `base_value` (senast skrivet till disk) för trevägssammanslagning.
- `op_journal`: namnbyten och massoperationer med plan, steg och status, så att de kan återupptas och ångras.

### 4.2 Import – tillståndsmaskin per fil
```
discovered → queued → copying → copied → verified → committed
                 ↘ failed(orsak) ↗  (nytt försök)      ↘ conflict
```
- **Upptäckt.** Appen listar filerna och läser huvudena (tid, kamera, serienummer, bildnummer) från källan. Sorteringsnyckeln är därmed känd innan kopieringen börjar.
- **Genomkopiering.** Varje fil läses en gång från kortet in i en buffert. Samma buffert skrivs till `namn.ext.urval-part`, används för att räkna kontrollsumman och för att läsa ut den inbäddade förhandsvisningen. Korten slipper på så sätt extra läsningar.
- **Verifiering.** Filen synkas till disk (fsync), läses tillbaka **förbi operativsystemets cache** (`FILE_FLAG_NO_BUFFERING` på Windows, `F_NOCACHE` på macOS, `posix_fadvise(DONTNEED)`/`O_DIRECT` på Linux) och kontrollsumman jämförs. Den delvisa filen byter sedan namn atomärt till det slutliga namnet, och tillståndet sparas i samma transaktion.
- **Ingen överskrivning.** Destinationsfilen öppnas med `create_new` (O_EXCL). En befintlig fil med samma kontrollsumma betyder *redan importerad* och hoppas över. En befintlig fil med annan kontrollsumma betyder *konflikt*: filen får ett nytt namn med suffix och användaren ser det. Destinationssökvägar har en unik begränsning i katalogen.
- **Återupptagning.** Vid start eller när ett kort sätts i igen matchas filerna på volym-id + relativ sökväg + storlek + mtime, och kontrollsumman bekräftar. Filer i `copying` återställs till `queued` och delvisa filer tas bort. Filer i `committed` rörs inte. Nya filer på samma kort läggs till som `discovered`.
- **Fel per källa.** När ett kort dras ut pausas bara den källan, och övriga källor fortsätter. Vid full disk (ENOSPC) pausas alla källor mot den disken och tillståndet sparas. Appen kontrollerar dessutom ledigt utrymme innan importen börjar. Läsfel på enskilda filer gör om läsningen 3 gånger, markeras sedan `failed` med orsak och stoppar aldrig resten av importen.

### 4.3 Stabil tidsordning
`sort_key` = (korrigerad tid, delsekunder, kamerans serienummer, kamerans bildnummer, originalfilnamn, file_id)

- **Korrigerad tid** = `DateTimeOriginal` + `SubSecTimeOriginal`, omräknad med `OffsetTimeOriginal` om den finns, plus kamerans `clock_offset_ms` i jobbet.
- **Lika tid** (till exempel en serie i 20 bilder/s utan delsekunder): kamerans bildnummer och sedan filnamnet bestämmer ordningen. Det ger samma ordning varje gång.
- **Saknad tid:** i tur och ordning `CreateDate` → QuickTime `CreationDate` (video) → filens mtime på källan. Bilden märks *uppskattad tid* och kan filtreras fram.
- **Saknad tidszon:** alla kameror utan offset antas ligga i samma lokala tidszon. Det kan ändras per kamera.
- Ordningen beror bara på metadata, aldrig på i vilken ordning kopieringen blir klar. Gränssnittet håller fokus på det aktuella `asset_id`, inte på positionen, så att bilden du tittar på står kvar när nya bilder läggs in.
- Klockkorrigering och ändrad sortering räknar om `sort_key` i en enda transaktion och ändrar inga filer.

### 4.4 Namnbyte och löpnummer
- Importen behåller originalnamnen, i undermappar per källa om det behövs för att undvika krockar. **Namnbytet är ett separat, uttryckligt steg.** Löpnummer bestäms därför först när alla källor är klara, utifrån den valda ordningen. Parallell import och återupptagning kan inte flytta dem.
- Startar du ett namnbyte medan en import fortfarande pågår varnar appen och erbjuder att vänta.
- Förhandsgranskningen visar alla nya namn, krockar (med befintliga filer och inom planen), ogiltiga tecken och för långa sökvägar på Windows.
- Körningen skrivs först som en plan i `op_journal`. Varje steg (RAW, JPEG, XMP för samma asset) journalförs. Krockar inom planen löses med tillfälliga namn i två faser. Efter en krasch fortsätter eller rullas planen tillbaka. Ångra = journalen baklänges.

### 4.5 Förhandsvisningar
| Nivå | Källa | Användning |
|---|---|---|
| T | Miniatyr i EXIF (160–320 px) eller nedskalad L1 | Rutnät |
| L1s | L1f nedskalad till skärmens storlek | Storbild (helbildsvy). Mätt: p95 32 ms mot 72–80 ms i full storlek |
| L1f | Inbäddad JPEG i RAW-filen, eller själva bilden för JPEG/HEIF | 100 % om den är i full upplösning |
| L2 | LibRaw-avkodning (sRGB, 8 bit) | 100 % när L1 är mindre än 90 % av sensorns långsida |

- Märket i 100 %-vyn visar alltid källan: *Kamerans JPEG 6000×4000*, *RAW-avkodad* eller *Inbäddad 1616×1080 – avkodar RAW…*. När avkodningen är klar byts bilden utan att vyn hoppar.
- Diskcachen ligger i appdata, med nyckel = filens kontrollsumma, LRU-rensning och ett tak (standard 20 GB). RAM-cachen håller avkodade bilder för den aktuella bilden ±N.

### 4.6 Schemaläggare och prioriteter
| Prio | Uppgift |
|---|---|
| P0 | Bilden som visas nu (L1, sedan L2 vid zoom) |
| P1 | Närmaste bilderna i bläddringsriktningen (+3/−1) |
| P2 | Synliga miniatyrer |
| P3 | Kopiering och verifiering |
| P4 | Förhandsvisningar i bakgrunden |
| P5 | Skrivning av XMP |
| P6 | Skärpeanalys (v3) |

- Varje fysisk enhet har en egen I/O-kö, så att kortläsare läser sekventiellt. CPU-poolen använder kärnor − 1.
- Uppgifter delas upp i små bitar och kan avbrytas. När du bläddrar vidare avbryts P0/P1-uppgifter för bilder du har lämnat.
- En P0-läsning från en källa där en import pågår går före i den enhetens kö, men en filkopiering som redan har börjat avbryts inte.

### 4.7 Metadata: lagring, skrivning och konflikter
- **Katalogen är sanningen** under arbetet. Ändringar syns direkt och skrivs till disk i bakgrunden, samlade och med fördröjning.
- **Standard:** XMP-sidecar för RAW (`IMG_0001.xmp`, Adobe-konventionen). `IMG_0001.CR3.xmp` (darktable) läses också. **Original ändras aldrig som standard.** Metadata bäddas bara in i exporterade kopior. Att bädda in i original-JPEG/TIFF/DNG går att välja per jobb, och appen säkerhetskopierar då filen först.
- **Bevarande:** ExifTool skriver bara de fält som ändrats och behåller övrig XMP, okända namnrymder och verktygsspecifika block.
- **Mappning** (verifieras mot A3): stjärnor → `xmp:Rating`, avvisad → `xmp:Rating = -1` (Lightroom), färg → `xmp:Label` med strängar som går att konfigurera, taggar → `dc:subject` + `lr:hierarchicalSubject`, bildtext → `dc:description`, upphovsrätt → `dc:rights` + `photoshop:Credit`/IPTC Core. Valt (pick) finns inte i XMP-standarden. Det lagras i katalogen och kan om du vill mappas till en etikett.
- **Externa ändringar:** appen sparar mtime, storlek och kontrollsumma för varje sidecar vid senaste skrivningen. En filbevakare och en kontroll vid åtkomst upptäcker ändringar. Sammanslagningen sker per fält i tre vägar (bas = senast skrivet, vår = katalogen, deras = filen). Fält som bara ändrats på ett ställe slås ihop automatiskt. När samma fält ändrats på båda ställena blir det en **konflikt** som du löser, och inget skrivs över under tiden.

### 4.8 Källor
| Källa | v1 | Kommentar |
|---|---|---|
| Minneskort (SD, CFexpress, CFast, XQD) | Ja | Känns igen som borttagbar volym med DCIM |
| Interna och externa diskar | Ja | Valfri mapp |
| Lokalt synkade molnmappar | Ja | Platshållarfiler upptäcks (OneDrive/iCloud "endast online"). Appen varnar för att läsningen laddar ner filen och laddar aldrig ner tyst. |
| Nätverksmappar (SMB/NFS) | Destination: ja. Källa: grundläggande | Lägre parallellitet, längre tidsgränser |
| Molntjänsters API:er | v3 | Bara om det behövs. Separat adapter per tjänst. |

---

## 5. Formatmatris

Ska publiceras som verifierad tabell per OS. Kolumner: **igenkänning · miniatyr · högupplöst visning · metadata läs · metadata skriv**. Planerad motor (ursprunglig plan; den uppmätta tabellen nedan visar vad som faktiskt används):

| Format | Igenkänning | Miniatyr / högupplöst | Metadata läs | Metadata skriv |
|---|---|---|---|---|
| RAW (CR2, CR3, NEF, NRW, ARW, RAF, ORF, RW2, PEF, SRW, 3FR, IIQ, X3F …) | Filändelse + magiska byte | LibRaw (inbäddad / avkodad) | ExifTool | XMP-sidecar |
| DNG | Ja | LibRaw | ExifTool | Sidecar (inbäddning valbar) |
| JPEG | Ja | libjpeg-turbo / WebView | ExifTool | Sidecar (inbäddning valbar) |
| TIFF | Ja | libtiff | ExifTool | Sidecar (inbäddning valbar) |
| PNG | Ja | image-crate | ExifTool | Sidecar |
| HEIF/HEIC | Ja | libheif (Win/Linux), ImageIO (macOS) | ExifTool | Sidecar |
| WebP | Ja | libwebp | ExifTool | Sidecar |
| AVIF, JPEG XL | Ja | libavif/libjxl (v2) | ExifTool | Sidecar |
| Video: MP4/MOV (H.264, HEVC), MXF, AVI, MTS | Ja | ffmpeg-miniatyr; uppspelning: se nedan | ExifTool/ffprobe | XMP-sidecar |

**Uppmätt på Windows 11, bilder** (2026-11-26, `cargo run --release --example format_matrix -- <provfiler>`, rapport i `app/reports/format-matrix-windows.json`). Varje provfil körs i ett eget jobb genom import, miniatyr, full upplösning, metadata (ExifTool och tid), märkning (betyg i sidecar och, för JPEG/HEIC/TIFF/DNG, i filen) och JPEG-export i 1024 px. Motorn som faktiskt används: LibRaw för RAW och DNG, libjpeg-turbo för JPEG, FFmpeg för HEIC, TIFF, PNG, WebP, AVIF och JPEG XL, ExifTool för metadata.

| Format (provfil) | Import | Miniatyr | Full upplösning | Metadata läs | Metadata skriv | JPEG-export | Läge |
|---|---|---|---|---|---|---|---|
| CR2, Canon 6D | ok | ok | inbäddad 5472×3648 | ok, tid ur filen | sidecar | ok | **verifierad** |
| CR2, Canon 1Ds Mark II | ok | ok | RAW-avkodad 3335×5010 | ok, tid ur filen | sidecar | ok (RAW-avkodad) | **verifierad** |
| RAF, Fuji X100S (X-Trans) | ok | ok | RAW-avkodad 4934×3296 | ok, tid ur filen | sidecar | ok | **verifierad** |
| DNG, iPhone X | ok | ok | inbäddad 3024×4032 | ok, tid ur filen | sidecar + inbäddad | ok | **verifierad** |
| DNG, Lightroom (Fuji) | ok | ok | RAW-avkodad 4936×3296 | ok, tid ur filen | sidecar + inbäddad | ok | **verifierad** |
| HEIC, iPhone X | ok | ok | 3088×2320 | ok, tid ur filen | sidecar + inbäddad | ok | **verifierad** |
| JPEG | ok | ok | 1600×1200 | ok, tid ur filen | sidecar + inbäddad | ok | **verifierad** |
| TIFF 8 och 16 bit | ok | ok | 1600×1200 | ok | sidecar + inbäddad | ok | **verifierad** |
| PNG | ok | ok | 1600×1200 | ok | sidecar | ok | **verifierad** |
| WebP | ok | ok | 1600×1200 | ok | sidecar | ok | **verifierad** |
| AVIF | ok | ok | 1600×1200 | ok | sidecar | ok | **verifierad** |
| JPEG XL | ok | ok | 1600×1200 | ok | sidecar | ok | **verifierad** |
| CR3, Canon EOS R5 | ok | ok | inbäddad 8192×5464 | ok, tid ur filen | sidecar | ok | **verifierad** |
| CR3 C-RAW, Canon EOS M6 Mark II | ok | ok | inbäddad 6960×4640 | ok, tid ur filen | sidecar | ok | **verifierad** |
| NEF, Nikon D850 (12 bit förlustfri) | ok | ok | inbäddad 8256×5504 | ok, tid ur filen | sidecar | ok | **verifierad** |
| NEF, Nikon Z 7 (12 bit komprimerad) | ok | ok | inbäddad 8256×5504 | ok, tid ur filen | sidecar | ok | **verifierad** |
| ARW, Sony A7R V och RX1R III | ok | ok | inbäddad 9504×6336 | ok, tid ur filen | sidecar | ok | **verifierad** |
| ORF, Olympus E-M1 II och PEN-F | ok | ok | RAW-avkodad 5240×3912; PEN-F högupplöst 10388×7796 | ok, tid ur filen | sidecar | ok | **verifierad** |
| ORI, Olympus E-M1 II högupplöst | ok | ok | RAW-avkodad 5240×3912 | ok, tid ur filen | sidecar | ok | **verifierad** (efter att ORI lagts till som RAW) |
| 3FR, Hasselblad X2D 100C | ok | ok | RAW-avkodad 11664×8750 | ok, tid ur filen | sidecar | ok | **verifierad** |
| DNG, Leica M10, M10-R, Q2, SL2 | ok | ok | inbäddad, full storlek | ok, tid ur filen | sidecar + inbäddad | ok | **verifierad** |
| DNG, Leica X2 | ok | ok | RAW-avkodad 4944×3272 | ok, tid ur filen | sidecar + inbäddad | ok (RAW-avkodad) | **verifierad** |
| RW2, Panasonic S1R II högupplöst (177 MP) | ok | ok | inbäddad 1920×1280; LibRaw 0.22.3 kan inte avkoda filen (läsfel −100009) | ok, tid ur filen | sidecar | ok i 1024 px | **reservväg** (inbäddad bild; ingen äkta 100 %, ingen skärpebedömning) |
| NRW, PEF, SRW, IIQ, X3F, RWL | – | – | – | – | – | – | **ej provad** (inga provfiler) |

Andra omgången (2026-11-26) kördes på 16 filer från raw.pixls.us som du lade i Testbilder (`app/reports/format-matrix-windows-2.json`). Två fel hittades och rättades: ORI kändes inte igen (nu RAW, samma format som ORF, och RAW-listan finns på ett ställe i kärnan), och när LibRaw inte kan avkoda en fil visar 100 % nu den inbäddade bilden i stället för ett fel.
**Äkta 100 % (2026-11-26):** 100 % RAW-avkodas nu när den inbäddade bilden är under 90 % av sensorns långsida (avsnitt 4.5) eller under 3000 px; sensorns storlek kommer från LibRaw i samma anrop som den inbäddade bilden. Skärpebedömningen behåller 3000 px-regeln (`preview::render_for_analysis`), så att t.ex. Hasselblads 100 MP inte avkodas i bakgrunden för varje bild. Avkodningstid för hela bilden: Olympus E-M1 II 1,7 s, PEN-F högupplöst 80 MP 4,7 s, Hasselblad X2D 100 MP 5,0 s; den görs i förväg när man stannar på bilden. Medan avkodningen pågår visas förhandsvisningen direkt i 100 %-storlek (`preview::decoded_long_edge` ger storleken) och byts när den skarpa bilden är klar. Kamerans färger läggs direkt på LibRaws bildpunkter (en JPEG-kodning i stället för tre) och färgtabellen på alla kärnor: Hasselblad 12,5 s → 9 s.

Provfilerna för HEIC, CR2, RAF och DNG är kopior av dina egna; JPEG, TIFF, PNG, WebP, AVIF och JPEG XL är skapade med FFmpeg och saknar kamera-EXIF (därför används filens tid). Varje cell gäller en fil per format och kamera, inte hela formatet. Fler kameror behövs för kriterium 12 fullt ut (avsnitt 7.2: raw.pixls.us). macOS och Linux är inte mätta.

**Video verifieras med container och kodek var för sig, per OS.** Förväntat läge innan mätning: H.264/MP4 spelas på alla tre. HEVC på Windows kräver systemets HEVC-tillägg, och på Linux beror det på GStreamer-plugins. ProRes och XAVC-varianter är osäkra. Reservvägen är en proxyfil i H.264 som skapas med ffmpeg i bakgrunden.

**Uppmätt på Windows 11 / WebView2** (2026-11-22, `app/bench/video-matrix.ps1`). Mätmetod: avkodad bildruta och uppspelningstid som går framåt i appen. "Proxy" = kärnans H.264-kopia, provad på samma sätt.

| Container | H.264 | H.264 10-bit | HEVC | HEVC 10-bit | AV1 | VP9 | MPEG-4 Part 2 | MPEG-2 | ProRes | MJPEG |
|---|---|---|---|---|---|---|---|---|---|---|
| MP4 | direkt (även med AAC) | direkt | direkt | direkt | direkt | direkt | proxy | – | – | – |
| MOV | direkt | – | direkt | – | – | – | – | – | proxy | proxy |
| MKV | direkt | – | direkt | – | – | – | – | – | – | – |
| WebM | – | – | – | – | direkt | direkt | – | – | – | – |
| MTS / M2TS (AVCHD) | proxy | – | proxy | – | – | – | – | proxy | – | – |
| AVI | – | – | – | – | – | – | proxy | – | – | proxy |
| MXF | – | – | – | – | – | – | – | proxy | – | – |

12 av 22 kombinationer spelas direkt. Alla 10 övriga spelas via proxy (felet var alltid `MEDIA_ERR_SRC_NOT_SUPPORTED`). "–" = inte provad. HEVC spelas direkt därför att den här datorn har HEVC-avkodning i hårdvara och Windows. Utan det tar proxyn över automatiskt. macOS (WKWebView) och Linux (WebKitGTK) är inte mätta.

Varje cell i matrisen fylls av ett automatiskt test på ett testbibliotek med minst en fil per kameramodell och format (avsnitt 7.2). En cell är *verifierad* först när testet går igenom på det OS:et.

---

## 6. Leverans och uppladdning (v2)

Professionella fotografer levererar i huvudsak på tre sätt: till en **byrå eller redaktion** (oftast FTP eller SFTP med strikta IPTC-krav), till en **kund** (molnmapp, galleri eller överföringstjänst) och till **eget arkiv eller samarbetspartner** (moln, NAS, server). Allt bygger på exporten från steg 6. Det som tillkommer är mottagarens krav, överföringen och en kö som klarar dåliga nät.

### 6.1 Nyhetsmetadata och mottagarprofiler
**Fakta, kontrollerade 2026-11-22:**
- **AP** publicerar inga tekniska krav för frilansare; FTP-adress och fältkrav ges av fotoredaktionen per uppdrag. AP:s publicerade principer säger däremot att en rättad bildtext skickas om som en **tydligt märkt omsändning**, att bildtexten ska förklara omständigheterna (t.ex. att någon poserar), och att endast minimala justeringar är tillåtna ([AP: Telling the Story](https://www.ap.org/about/news-values-and-principles/telling-the-story/)).
- **Getty** kräver vid inskick med FTP fälten Credit, Source, Byline, Byline Title, Create Date, Headline, Category (A, I, E eller S), Supplemental Categories (koder på tre bokstäver), Caption enligt formeln *DATELINE – MONTH (D): vem gör vad, när, var. (Photo by Namn/Getty Images)*, Copyright utan ©-tecken, City utan förkortning, State med två bokstäver, Country med landskod på tre bokstäver, samt valfritt Personality. Endast JPEG med minst 3000 px långsida, inga RAW ([PhotoShelter: Submit Content to Getty Images](https://support.photoshelterbrands.com/hc/en-us/articles/41274060306327-Submit-Content-to-Getty-Images)).
- **IPTC** definierar fälten och var de lagras i både IIM och XMP ([IPTC Photo Metadata User Guide](https://www.iptc.org/std/photometadata/documentation/userguide/)).

**Funktioner:**
- **Fler fält i katalogen**, skrivna till XMP och vid leverans även till IIM:
  - rubrik (Headline)
  - stad, region/delstat, land och landskod, platsdetalj (Sublocation)
  - Credit, Source, yrkestitel (Byline Title), Date Created
  - specialinstruktioner, sändningsreferens (Transmission Reference), objektnamn/slug
  - kategori och tilläggskategorier
  - personer i bild
- **Bildtextmallar med variabler** som fylls i per bild, till exempel `{stad}, {land} – {datum:MMMM D}: {bildtext} ({credit})`, plus ett "stationärt block" som stämplas på hela urvalet (som Photo Mechanics IPTC-mall).
- **Mottagarprofil** per byrå eller kund:
  - obligatoriska fält och deras format (t.ex. landskod på 3 bokstäver, kategori A/I/E/S, inget ©)
  - filformat, minsta och största långsida, kvalitet, färgrymd
  - filnamnsregler (t.ex. bara ASCII och inga mellanslag)
  - om RAW får skickas
- **Kontroll före sändning:** varje bild som bryter mot profilen visas med orsak, och inget skickas förrän det är rättat eller uttryckligen godkänt.
- **Förinställningar:** *Getty* enligt ovan, och *Nyhetsbyrå (AP-stil)* som generisk utgångspunkt som du justerar efter uppdragets instruktioner.
- **Omsändning med rättad bildtext:** samma bild skickas igen med en tydlig märkning i bildtexten eller i specialinstruktionerna, och den tidigare sändningen syns i historiken.

### 6.2 Uppladdning: FTP, FTPS, SFTP och SCP
- **Protokoll:**
  - FTP och FTPS (explicit TLS, med kontroll av certifikatet), aktivt och passivt läge
  - SFTP och SCP över SSH, med nyckel, SSH-agent eller lösenord
  - värdnyckeln kontrolleras mot en lista över kända värdar och bekräftas av dig första gången
- **Kontouppgifter** lagras i operativsystemets nyckelring (Windows Credential Manager, macOS Keychain, Secret Service), aldrig i katalogen eller i loggar.
- **Destination per profil:** värd, port, katalogmall (t.ex. `/inkommande/{jobb}/`), filnamnsmall och om filen ska laddas upp under ett tillfälligt namn och sedan döpas om. Många byråers FTP-servrar tar in en fil så fort den dyker upp, och vissa tillåter varken namnbyte eller radering. Inställningen styrs därför per profil, med tillfälligt namn som standard där servern tillåter det.
- **Kö i katalogen:** varje sändning är en tillståndsmaskin (`queued → sending → sent`, eller `failed` med orsak). Kön överlever krasch och omstart, och sändningar återupptas där det går (FTP `REST`, SFTP med offset).
- **Verifiering:** storleken kontrolleras efteråt, och kontrollsumma används där servern stöder det.
- **Ingen dubbelsändning:** en bild skickas inte igen till samma mottagare om den redan är skickad, utom vid uttrycklig omsändning.
- **Nätet:** återförsök med ökande väntan, och en gräns för samtidiga överföringar per mottagare. Låg prioritet i schemaläggaren gör att granskningen inte blir långsam medan sändningen pågår.
- **I appen:** status per bild (köad, skickas, skickad, fel) och en historik över vad som skickats vart och när.
- **Kandidatbibliotek, avgörs i en spik:** `russh` och `russh-sftp` (ren Rust, ingen C-kod) för SFTP/SCP, och `suppaftp` med rustls för FTP/FTPS. Testas mot lokala servrar i testerna.

### 6.3 Live-flöde under fotografering
- Moderna kameror från Canon, Nikon och Sony kan skicka bilder trådlöst med FTP. Appen får en **inbyggd FTP-mottagare** som tar emot bilderna från kameran rakt in i jobbet, med samma verifiering, katalog och förhandsvisningar som importen.
- **Automatisk vidaresändning:** bilder som du väljer (P) eller betygsätter över en gräns skickas till en mottagarprofil så fort de har bildtext. Den stationära IPTC-mallen stämplas på vid mottagandet.
- Vilka kameramodeller och inställningar som fungerar ska provas mot riktiga kameror. Det är inte verifierat.

### 6.4 Molntjänster
- **S3-kompatibel lagring** (AWS S3, Backblaze B2, Cloudflare R2, Wasabi) med nyckel och hemlighet i nyckelringen.
- **WebDAV** (t.ex. Nextcloud och ownCloud).
- **Dropbox, Google Drive, OneDrive/SharePoint och Box** via deras officiella API:er med OAuth. Behörigheter och kvoter verifieras mot respektive dokumentation när steget börjar.
- **Samma mekanism åt båda håll:** leverans av ett urval (samma kö och verifiering som i 6.2) och import från molnet som källa (tidigare planerat till v3). Lokalt synkade molnmappar fungerar redan via export till mappen.
- **Delningslänk:** där tjänsten stöder det kan en länk till den levererade mappen kopieras och skickas till kunden.

### 6.5 Galleri- och kundplattformar och överföringstjänster (v3)
- **Kandidater:** PhotoShelter (tar också emot via FTP), SmugMug, Pixieset, Pic-Time, ShootProof, WeTransfer och MASV.
- **Prioritering:** tjänster som tar emot via FTP eller WebDAV fungerar redan genom 6.2 och 6.4. Egna integrationer görs bara där det finns ett officiellt API och ett tydligt behov.
- Varje kandidats API, villkor och kostnad verifieras innan den byggs.

### 6.6 Sociala medier (att göra)

- **Integration per plattform** bakom ett gemensamt gränssnitt: `capabilities()` (medietyper, max antal i karusell, bildförhållanden, bildtext/alt-text, max storlek), `prepare(media) → renditions`, `publish(post, idempotency_key)`, `status(post)`. Gränssnittet visar bara de funktioner som `capabilities()` anger.
- **Plattformarna:** Instagram (Graph API, kräver professionellt konto), Threads (Threads API), Facebook (sidor, inte privata profiler). Kontokrav, behörigheter, medieformat, karusellgränser, alt-text och dagliga tak **verifieras mot Metas aktuella officiella dokumentation när etappen börjar**. De ändras ofta och tas inte med som fakta här. För eget bruk räcker troligen en Meta-app i utvecklingsläge med ditt konto som testare. Granskning av appen behövs först om andra ska använda den.
- **Ingen dubbelpublicering:** publiceringen är en tillståndsmaskin i katalogen (`draft → uploading → container_created → published`). Container- eller medie-id sparas så fort det kommer tillbaka. Före ett nytt försök frågar appen plattformen om status och tittar på de senaste inläggen. Ett nytt försök publicerar aldrig en ny container om den förra kan ha publicerats. Osäkra fall visas för dig.
- **Kontouppgifter:** OAuth-token lagras i operativsystemets nyckelring (Windows Credential Manager, macOS Keychain, Secret Service), aldrig i katalogen eller i loggar.
- **Manuell väg:** *Exportera för plattform*. Plattformens storlekar och format skrivs till en mapp, med en textfil som innehåller bildtext och alt-text.

---

## 7. Prestandamål och testplan

### 7.1 Mål (ej uppmätta)
Referensdator Windows: se 7.3. "p95" = 95:e percentilen över minst 500 mätningar.

| Mätpunkt | Varm cache | Kall cache |
|---|---|---|
| Tid till första bild: kortet isatt → första miniatyren i rutnätet | ≤ 1,5 s | ≤ 3 s |
| Bildbyte i storbild (tangent → bild på skärmen), ingen import | ≤ 50 ms p95 | ≤ 250 ms p95 |
| Bildbyte medan 2 kort importeras | ≤ 100 ms p95 | ≤ 400 ms p95 |
| Zoom till 100 %, inbäddad bild i full upplösning | ≤ 80 ms p95 | ≤ 200 ms p95 |
| Zoom till 100 %, RAW-avkodning behövs (45 MP) | Förhandsvisning direkt, avkodad ≤ 1,5 s | ≤ 2,5 s |
| Massbetyg på 1 000 bilder | Gränssnittet ≤ 150 ms, katalogen ≤ 1 s | – |
| XMP-skrivning i bakgrunden | ≥ 50 filer/s | – |
| Rullning i rutnät med 10 000 bilder | 60 fps, ≤ 2 % tappade bildrutor | – |
| Samtidig import, 2 kort till NVMe | ≥ 90 % av summan av kortens hastighet enligt referenskopiering | – |
| Appstart med jobb på 10 000 bilder | ≤ 2 s | ≤ 4 s |
| Minne, jobb på 10 000 bilder | ≤ 2 GB | – |

### 7.2 Bildmaterial
- **Standardjobb** med checksummefil och versionshantering:
  - 3 000 RAW från dina huvudhus (2 hus av samma modell).
  - 1 000 RAW+JPEG från ett tredje hus.
  - 200 HEIC från telefon.
  - 50 videoklipp (H.264, HEVC, 4K).
- **Täckningsbibliotek:** minst en fil per kameramodell från raw.pixls.us (CC0), plus DNG, TIFF 16 bit, PNG, WebP, AVIF och varianter av HEIC. Det används för formatmatrisen.
- **Kantfall:**
  - En serie på 20 bilder/s utan delsekunder.
  - Saknade tider och fel klocka.
  - Samma filnamn från två kort.
  - Trasiga och avkortade filer.
  - Filer på 0 byte och filer över 200 MB.
  - Sökvägar med å/ä/ö och emoji, och sökvägar över 260 tecken.
  - Befintliga XMP-filer från Lightroom och Capture One.
- **Virtuella kort:** testerna monterar korten som disk-avbilder (VHDX på Windows med `Mount-DiskImage`, DMG via `hdiutil` på macOS, loop-enhet på Linux). Att dra ut ett kort simuleras genom att avbilden avmonteras mitt i en import. Det gör testet med *utdraget kort* reproducerbart.

### 7.3 Testmaskiner
| OS | Maskin | Roll |
|---|---|---|
| Windows 11 | Din dator (specifikation antecknas) | Referens |
| Windows 11 | Mellanklass-laptop, 16 GB RAM, NVMe | Golv |
| macOS | Apple Silicon M1 med 16 GB (golv), plus nyare M-maskin om sådan finns | Referens Mac |
| Linux | Ubuntu 24.04 LTS på samma hårdvara som referensdatorn (dual boot), testas under både Wayland och X11 | Referens Linux |

Kortläsare: UHS-II SD och CFexpress typ B på USB 3.2 10 Gbit/s. Destinationer: intern NVMe, extern USB-SSD, HDD och NAS via SMB på 1 GbE.

### 7.4 Metod
- **Kall cache:** omstart av datorn (Windows), eller `sudo purge` (macOS), eller `echo 3 > /proc/sys/vm/drop_caches` (Linux), plus tömd app-cache. **Varm cache:** samma körning upprepas direkt.
- **Mätning:** appen loggar tidsstämplar från tangenttryckning till `requestAnimationFrame` efter att bilden har avkodats (`img.decode()`) och skriver dem som JSON. Varje release valideras dessutom stickprovsvis med en mobilkamera i 240 bilder/s mot skärmen.
- **Körning:** ett testskript (`bench/`) som monterar virtuella kort, startar appen i testläge, spelar upp tangentsekvenser, avmonterar kort enligt schema och sammanställer p50/p95/p99. Det körs på varje referensmaskin före varje release, och resultaten checkas in.
- **Referenskopiering:** robocopy `/J` (Windows), `rsync` (macOS/Linux) och `fio` för rå bandbredd.

---

## 8. Acceptanskriterier (v1)

1. Import av två virtuella kort till samma jobb parallellt, där det ena avmonteras vid 50 % och monteras igen: alla filer på plats, kontrollsummorna stämmer mot källan och ingen fil har kopierats två gånger (verifieras med loggen och checksummefilen).
2. Döda appens process (kill -9 / Aktivitetshanteraren) vid tio slumpmässiga tidpunkter under importen och starta om: importen fortsätter, inga `.urval-part`-filer blir kvar och ingen fil är markerad klar utan att vara verifierad.
3. Full disk: importen pausas med ett tydligt meddelande. Ingen delvis fil räknas som klar. Importen fortsätter när utrymme frigjorts.
4. En befintlig fil med samma namn och annat innehåll i destinationen skrivs aldrig över (testat med 100 krockar).
5. Rutnätets ordning är identisk efter tre importer med olika ordning mellan korten och efter en återupptagen import.
6. En ändrad klockkorrigering ordnar om tidslinjen utan att något original ändras (kontrollsummor före och efter).
7. Namnbyte på 5 000 assets med RAW+JPEG+XMP: förhandsgranskningen visar alla konflikter. En krasch mitt i körningen leder antingen till fullständig plan eller fullständig återställning. Ångra återställer alla namn.
8. Betyg, färg och taggar skrivna av appen läses korrekt av de program som anges i A3 (manuell kontroll av 20 filer, automatisk kontroll med ExifTool av alla).
9. En sidecar som ändrats utanför appen upptäcks. Fält som inte krockar slås ihop och fält som krockar visas som konflikt.
10. Original-RAW har samma kontrollsumma före och efter en full arbetsdag i appen.
11. 100 %-vyn visar alltid källan (inbäddad eller RAW-avkodad) och upplösningen.
12. Formatmatrisen är publicerad och varje cell märkt *verifierad*, *ej stöd* eller *reservväg*, med testresultat per OS.
13. Alla prestandamål i 7.1 är uppmätta på referensmaskinerna. De mål som inte nås är dokumenterade med orsak och åtgärd.

---

## 9. Skärpebedömning (v3, valfri)

- Den körs som P6 i bakgrunden och bara när du har slagit på den.
- Analysen görs på L1/L2 i flera skalor: Laplace-varians och gradientenergi per ruta, med autofokuspunkten från MakerNotes när den finns. Bedömningen gäller den **skarpaste regionen**, inte medelvärdet. Det tar höjd för kort skärpedjup, eftersom en bild med skarpa ögon och oskarp bakgrund är skarp.
- Avsiktlig rörelseoskärpa: riktad oskärpa i en del av bilden med skarp motivregion flaggas inte. Långa slutartider (enligt EXIF) sänker flaggans säkerhet.
- Resultatet är en **flagga att granska** med säkerhetsnivå och en markering av den skarpaste regionen. Den kan filtreras fram men raderar, avvisar eller betygsätter aldrig något.
- Den utvärderas mot ditt eget handbetygsatta material: andelen falska flaggor på bilder du valt ska vara ≤ 5 %.

---

## 10. Byggordning och första utvecklingssteget

### Prioriterad byggordning
0. **Teknikspik (1–2 veckor):** R1, R2, R3 och R4. Stacken låses först efter den.
1. **Katalog och importmotor som kommandoradsverktyg:** tillståndsmaskin, verifiering, återupptagning, virtuella kort och krasch-tester (kriterium 1–5). Inget gränssnitt i det här steget.
2. **Förhandsvisningar och schemaläggare:** T, L1 och L2, cache och prioriteter.
3. **Granskningsgränssnitt:** rutnät, storbild, lupp, tangentbord, betyg och filter. Prestandamätningar körs i CI.
4. **Metadata:** visning, sökning, XMP-skrivning, konflikthantering, klockkorrigering.
5. **Namnbyte** med journal och ångra.
6. **Export och paketering** för alla tre OS. **→ v1**
7. Video med kodekmatris och proxyfiler. *(klart)*

**Reviderat 2026-11-22:** leverans och uppladdning går före sociala medier, som flyttas till att göra.

8. **Nyhetsmetadata och mottagarprofiler** (6.1): IPTC-fälten i katalogen, bildtextmallar och stationär mall, profiler med kontroll före sändning, förinställningar för Getty och nyhetsbyrå (AP-stil), omsändning med rättad bildtext. *Klart, se status steg 8.*
9. **Uppladdning med FTP, FTPS, SFTP och SCP** (6.2): spik för biblioteken, kö i katalogen, nyckelring, verifiering, återupptagning, ingen dubbelsändning och historik. Tester mot lokala FTP- och SFTP-servrar. *Klart, se status steg 9.*
10. **Live-flöde** (6.3): inbyggd FTP-mottagare för kameran och automatisk vidaresändning av valda bilder. Provas mot riktiga kameror. *Byggt, se status steg 10; inte provat mot riktiga kameror än.*
11. **Molntjänster** (6.4): S3-kompatibel lagring och WebDAV först, sedan Dropbox, Google Drive, OneDrive och Box. Både leverans och import. **→ v2** *S3, WebDAV, Google Drive, Dropbox, Box och OneDrive byggda, se status steg 11.*
12. Galleri- och kundplattformar och överföringstjänster efter verifiering (6.5). Skärpebedömning (9). **→ v3** *Plattformarna är kontrollerade och skärpebedömningen byggd, se status steg 12; ingen plattform är byggd än.*

**Kvar till v1 (Windows), genomgånget 2026-11-23** mot omfattningen i avsnitt 2 och kriterierna i avsnitt 8:
- **Byggsteg:**
  - **A. Format:** förhandsvisning och JPEG-export för HEIC/HEIF, TIFF, PNG och WebP. *Byggt 2026-11-26 via FFmpeg; formatmatrisen står under D.*
  - **B. RAW-avkodning i bakgrunden (L2)** för 100 % och skärpebedömning när den inbäddade bilden är för liten. *Första delen byggd 2026-11-25. 2026-11-26: full upplösning görs i förväg för bilden man står på, och DNG med förhandsvisning i full storlek behöver ingen avkodning. Cropbox återstår.*
  - **C. RAW+JPEG som en bild** i rutnätet, märkning och filter. *Byggt 2026-11-26.*
  - **D. Det mindre:**
    - sortering *(byggd 2026-11-26)*
    - varning för platshållarfiler i molnsynkade mappar *(byggd 2026-11-26, Windows)*
    - formatmatris för bilder (kriterium 12) *(Windows, 28 provfiler från 22 kameror verifierade 2026-11-26, en med reservväg; NRW, PEF, SRW, IIQ, X3F, RWL och macOS/Linux återstår)*
    - mätning av alla mål i 7.1 på referensdatorn (kriterium 13) *(2026-12-03: 10 av 11 mätta. Klarar inte: direkt RAW-zoom för stora filer och bildbyte med tom cache (p95 326 ms mot 250), båda med orsak och åtgärd i tabellen. Kvar och kräver ett riktigt kort: tid till första bild från ett isatt kort och import mot robocopy)*
- **Kontroller som kräver dig:**
  - import från riktiga kortläsare *(2026-11-26: import från ett kort i appen fungerade utan problem enligt dig; två kortläsare samtidigt är inte provat)*
  - XMP i Lightroom, Capture One eller Photo Mechanic (kriterium 8, A3). *2026-11-26: betygen följer med till Lightroom Classic (kontrollerat av dig); färg, avvisning och text är inte kontrollerade.*
  - live-flödet med din kamera
  - skärpebedömningen på ett gallrat jobb
- **Beslut som är dina:**
  - licens (A1)
  - kameror (A2)
  - nästa program (A3)
  - ~~appens namn och ikon~~ *Urval, ikon med U som bildtratt (2026-11-26)*
  - kodsignering av installationsprogrammet

**Att göra (inte schemalagt):**
- macOS och Linux (efter v1): paket, mätningar och formatmatris per OS.
- Publicering till Instagram, Threads och Facebook (6.6).
- Lösa trådar från v1:
  - kodsignering av installationsprogrammet
  - mätningar med riktiga kortläsare (macOS och Linux efter v1)
  - en LGPL-build av FFmpeg i installationsprogrammet
  - tiden i AVCHD/MTS-klipp

### Första utvecklingssteget: spik R1 + R2
En minimal Tauri-app, `spike-viewer`, som:
1. öppnar en mapp med RAW-filer från dina kameror,
2. läser ut inbäddade JPEG med LibRaw (vcpkg, tunn `bindgen`-FFI) i en Rust-trådpool,
3. levererar dem till WebView via ett eget protokoll, `fotourval://preview/{id}`,
4. bläddrar med `←/→` och förladdar ±3 bilder,
5. visar ett mätlager med tid från tangent till bild (p50/p95), bildens storlek och utläsningstid per fil, och exporterar till JSON.

Det körs först på Windows och sedan på Mac och Linux innan steg 1 börjar. Resultatet avgör om stacken låses eller om vi går över till reservplanen Electron eller Qt.

### Spikresultat 2026-11-22 (Windows, 60 Hz, 245 RAW, `spike-windows-1795306870.json`)
- **R2, utläsning:** godkänd för alla kameror. LibRaw tar 1,4–3,1 ms p95, medan läsningen av filen tar 11–39 ms. Det är disken som sätter gränsen.
- **R2, storlek:** godkänd för Canon 6D CR2 (5472×3648, 98 %) och iPhone-DNG (100 %). **Ej godkänd** för Fuji X100S RAF (1920×1280, 39 %), Canon 1Ds Mark II CR2 (1536×1024, 30 %) och DNG-filer som Lightroom skapat, till exempel sammanslagningar på 60–285 MB (1024×683). För dem är RAW-avkodning (L2) nödvändig för 100 %-vyn, och den vägen är inte mätt än.
- **L2, RAW-avkodning** (`reports/decode-*.txt`, Ryzen 5 PRO 6650U, 6 kärnor, filen redan i minnet). Tid från öppning till RGB per bild:

  | Grupp | AHD | AHD + OpenMP | Linjär + OpenMP |
  |---|---|---|---|
  | Canon 6D CR2, 20 MP | 4,4 s | 2,4 s | 1,8 s |
  | Canon 1Ds II CR2, 17 MP | 3,7 s | 2,1 s | 1,6 s |
  | Fuji X100S RAF, 16 MP (X-Trans) | 13,3 s | 5,8 s | 0,8 s |
  | iPhone DNG, 12 MP | 3,0 s | 1,6 s | 1,2 s |

  Uppackningen av CR2 tar ensam 0,6–0,85 s, på en tråd. I bakgrunden med 11 trådar hinns 0,52 bilder/s med AHD. **Målet ≤ 1,5 s för 45 MP nås inte** med LibRaw på CPU. Uppskattningsvis 5 s med AHD och 4 s med linjär på den här datorn. Bygg alltid LibRaw med `openmp` och `dng-lossy`. Utan `dng-lossy` avvisas DNG-filer från Lightroom Mobile.
  Följder att pröva härnäst: (1) avkoda bara det inzoomade området med LibRaws `cropbox`, (2) skapa L2 i förväg i bakgrunden, men bara för kameror med liten inbäddad bild och med de närmaste bilderna först, (3) jämföra med rawler eller en egen demosaicing på GPU. Målet i 7.1 behöver formuleras om när (1) är mätt.
- **L2 med cropbox** (`reports/decode-cropbox.txt`, AHD + OpenMP, centrerat område):

  | Grupp | Full bild | 1920×1200 | 960×600 | 1920×1200, redan uppackad |
  |---|---|---|---|---|
  | Canon 6D CR2 | 2,4 s | 1,0 s | 0,9 s | **0,35 s** |
  | Canon 1Ds II CR2 | 2,1 s | 0,9 s | 0,8 s | **0,36 s** |
  | iPhone DNG | 1,6 s | 0,76 s | 0,59 s | **0,36 s** |
  | Fuji X100S RAF | 5,8 s | 1,5 s | 0,59 s | **1,3 s** |

  Med cropbox tar avkodningen av ett område bara 26–53 % av tiden för hela bilden. Öppning och uppackning (0,4–0,95 s, på en tråd) är kvar som golv. Samma handtag kan avkoda nya områden utan att packa upp igen, vilket mättes med två olika områden ur ett handtag.
  **Följd för arkitekturen:** schemaläggaren packar upp den aktuella bilden och de närmaste bilderna i förväg (P1), men bara för kameror med liten inbäddad bild. Den uppackade rådatan behåller den i RAM: cirka 2 byte per pixel, alltså cirka 40 MB för 20 MP och cirka 90 MB för 45 MP. Vid zoom avkodas bara det synliga området, och vid panorering avkodas nya områden ur samma handtag. Nytt mål i 7.1 att verifiera: **zoom till RAW-avkodad 100 % ≤ 0,5 s för Bayer-sensorer, ≤ 1,5 s för X-Trans, med inbäddad bild som visas direkt.** Det som är kvar: X-Trans med färre pass, plus tiden för att koda om till visningsformat och skicka till WebView.
- **R1, bildbyte i WebView2** (`spike-windows-1795308760.json`, manuell bläddring, 690 byten, 245 bilder, 60 Hz, ingen import igång). Webbläsarens Event Timing mäter från tangent till nästa ritade bildruta:
  - **78 % av bytena hinns inom en bildruta (< 16 ms).** p50 ≤ 16 ms, p90 48 ms, **p95 48 ms**, p99 80 ms. 4,1 % tar mer än 50 ms.
  - Målet *≤ 50 ms p95 utan import* nås därmed precis på Windows. JS-hanteraren tar högst 1,5 ms, så det är inte vår kod som tar tid.
  - **Verifierat med skriptade tangenttryck** (`bench/keys.ps1`, SendKeys, 240 byten framåt, varje bild ny, körningarna växelvis full/skärm/full/skärm):

    | Läge | p50 | p90 | p95 | p99 | max | > 50 ms |
    |---|---|---|---|---|---|---|
    | full (hela inbäddade JPEG:en i `<img>`) | 48–56 | 72 | **72–80** | 88 | 120 ms | 39–58 % |
    | skärm (nedskalad till fönstret i förväg, canvas) | 16 | 32 | **32** | 48–64 | 72 ms | 0,8–1,7 % |

    Den manuella mätningen ovan (p95 48 ms) var för optimistisk. Där bläddrade du fram och tillbaka och fick därmed bilder som grafikkortet redan hade fått. När varje bild är ny klarar **läget full inte målet**, medan **läget skärm klarar det med marginal**. Följd: L1 delas upp i **L1s** (skärmstorlek, används i helbildsvyn) och **L1f** (full upplösning, bara vid zoom). I spiken skalar webbläsaren ner bilden. I produkten görs det i kärnan (libjpeg-turbo med DCT-skalning) och cachas på disk, så att kall cache också går fort.
  - **Under pågående import** (`--import-load`, skärmläge, körningarna växelvis utan/med import). Två trådar läser var sin halva av mappen, skriver, synkar till disk, läser tillbaka, jämför kontrollsumma och raderar kopian. Det sker på samma NVMe som bilderna och i samma process som gränssnittet:

    | | p50 | p90 | p95 | p99 | max | > 50 ms | Import |
    |---|---|---|---|---|---|---|---|
    | utan import | 16 | 32 | **32** | 40–48 | 48 ms | 0 % | – |
    | med import | 16 | 48 | **56–64** | 80–88 | 104–432 ms | 6,6–9,5 % | 139–140 MB/s, 0 fel |

    Spår för toppen, inte utrett: enligt Event Timing gick 412,7 av 432 ms åt i själva tangenthanteraren (`processingEnd − processingStart`). Det är alltså synkront arbete eller skräpinsamling på huvudtråden, inte rendering eller import-I/O.
    Målet *≤ 100 ms p95 under import* nås. Det finns dock en enstaka topp på 432 ms som måste förklaras innan v1 och som ska få ett eget acceptanskriterium, till exempel *max ≤ 250 ms*. Begränsningar: källan är en NVMe och inte ett kort, testfilerna låg delvis i OS-cachen, och tillbakaläsningen gick via OS-cachen. Testet behöver göras om med riktiga kortläsare och med tillbakaläsning förbi cachen.
  - Bilder som inte var förladdade: bara 1 mätning per körning (128–333 ms). Event Timing fångar inte de bytena, eftersom bilden ritas efter nästa bildruta. De behöver en egen mätning med avstängd förladdning.
  - Dubbel rAF ger fel värden i WebView2 (p50 5 ms) och används inte för R1.
  - **Inte testat:** macOS (WKWebView) och Linux (WebKitGTK).
- **R3, ExifTool** (`bench/exiftool.ps1`, `reports/exiftool-r3.txt`, ExifTool 13.64 i `-stay_open`-läge, 245 RAW-filer med varm OS-cache):

  | Operation | 1 process | 4 processer | 8 processer | Mål |
  |---|---|---|---|---|
  | Läsa importfält (tid, delsekunder, offset, kamera, serienummer, bildnummer, orientering) med `-fast` | 46–50 filer/s | 115–121 | 131–172 | ≥ 300 → **ej godkänd** |
  | Läsa alla taggar (`-G -j`) för metadatapanelen | 28–29 filer/s | – | – | – |
  | Skapa XMP-sidecar från grunden, 5 fält | 346–360 filer/s | – | – | ≥ 50 → godkänd |
  | Uppdatera sidecar, massändring | 151–160 filer/s | – | – | ≥ 50 → godkänd |
  | Uppdatera sidecar, ett anrop per fil | 117–126 filer/s | 178–200 | 182 | ≥ 50 → godkänd |

  - **Bevarande:** 245 av 245 sidecars hade rätt slutvärde och kvar de främmande fälten (`dc:Subject` med å/ä/ö, `photoshop:Credit`). 0 RAW-filer ändrades (storlek och mtime före och efter).
  - **Följd för arkitekturen:** ExifTool behålls för **skrivning av XMP** och för **metadatapanelen**, som läses vid behov för den bild som visas. Importfälten läses i stället **i Rust-kärnan** i samma läsning som förhandsvisningen. Antingen via LibRaw, som redan öppnar filen på 1,4–3 ms, eller via en EXIF-läsare i Rust. Det är en ny spik: kontrollera att den täcker delsekunder, tidszon och serienummer för alla format.
  - **Serienummer saknas** för 54 av 245 filer (bland annat Fuji X100S och vissa DNG). Sorteringsnyckeln och identifieringen av kamerahus måste ha en reservväg (till exempel `InternalSerialNumber` eller märke + modell + användarens namn på kameran).
  - Mätt med varm OS-cache på NVMe. Läsning från kort blir långsammare.
- **R4, verifierad parallell kopiering** (`bench/r4.ps1`, `src/bin/import_bench.rs`, `reports/r4-import.txt`, 6,59 GB och 247 filer, 2 trådar som "kort", källa och destination på **samma** NVMe eftersom datorn bara har en disk, två varv växelvis):

  | Metod | Varv 1 | Varv 2 |
  |---|---|---|
  | robocopy (en tråd, ingen fsync) | 165 MB/s | 229 MB/s |
  | robocopy /MT:2 | 180 MB/s | 196 MB/s |
  | robocopy /J (ocachad, ingen fsync) | 167 MB/s | 166 MB/s |
  | vår, utan verifiering (fsync per fil) | 159 MB/s | 194 MB/s |
  | vår, verifiering via OS-cachen | 158 MB/s | 159 MB/s |
  | **vår, verifiering förbi cachen (`FILE_FLAG_NO_BUFFERING`)** | **147 MB/s** | **174 MB/s** |

  - Den fullständiga varianten (fsync, tillbakaläsning förbi cachen, kontrollsumma och skydd mot överskrivning) når **76–82 %** av bästa robocopy i samma varv, och 88–105 % av `robocopy /J`. **Målet ≥ 90 % nås inte säkert.** Spridningen mellan varven är stor (robocopy 165–229 MB/s). Disken, termisk strypning eller Defenders realtidsskanning av nya filer gör siffrorna osäkra, och testet behöver göras om med kort och separat destination.
  - **Fsync tar 70–84 % av trådtiden.** Robocopy synkar aldrig, så dess "klart" betyder inte att datan ligger säkert på disken.
  - **Pipeline prövad** (`pipelined`, `reports/r4-import-pipeline.txt`): en kopieringstråd och en verifieringstråd per kort, med en kö på 2 filer. Resultatet var 157–177 MB/s mot 172–175 MB/s utan pipeline, alltså **ingen förbättring**. Samtliga metoder, robocopy inräknad, hamnar på 157–221 MB/s. Flaskhalsen är diskens skrivhastighet när källa och destination delar samma NVMe, och fsync är bara väntan på att disken ska ta emot datan. Den fulla verifieringen når 79–82 % av bästa robocopy och 87–88 % av `robocopy /J` i samma varv. Pipelinen behålls som kandidat för fallet med **separata enheter** (kortläsning och skrivning till SSD kan då överlappa). Det är där den måste mätas innan den väljs eller avfärdas. Den här datorns NVMe skriver bara cirka 200 MB/s utan avbrott (troligen Defender eller BitLocker), vilket gör den olämplig som referensmaskin för R4.
  - **Säkerhet, verifierat:** 247 av 247 filer, 0 fel. En andra körning mot samma destination vägrar med *os error 183* utan att skriva över något och lämnar inga `.part`-filer. **Viktigt fynd:** `std::fs::rename` skriver över målfilen på Windows (`MOVEFILE_REPLACE_EXISTING`). Slutnamnet sätts därför med hårdlänk följd av radering, eftersom hårdlänken misslyckas om namnet finns. På FAT32/exFAT-destinationer, som saknar hårdlänkar, behövs en annan lösning (till exempel `MoveFileExW` utan ersättningsflagga).

### Status steg 1 – katalog och importmotor (2026-11-22, `core/`)
- Kommandot `fu` med `import`, `status`, `list`, `cameras`, `offset` och `verify`. Katalogen är SQLite (WAL, `synchronous=FULL`) och varje fil har ett tillstånd i en tillståndsmaskin. Det finns en tråd per källa. Kopieringen följer R4: xxh3-128, fsync, tillbakaläsning förbi cachen och hårdlänk. Fotograferingstiden läses med EXIF i Rust (R3).
- **Acceptanskriterier 1–6 är testade automatiskt** (`tests/import.rs`, 9 tester, gröna 4 gånger i följd): två kort parallellt, krasch vid fem olika steg och två tidpunkter (10 fall), aldrig överskrivning, idempotent omimport, ordning oberoende av importordning, utdraget kort, full disk och klockkorrigering utan att filerna ändras. Utdraget kort och full disk är **simulerade** med felinjektion.
- Riktiga data: 245 RAW och 2 HEIC (6,6 GB) importerades på 47,6 s från en källa, och `verify` hittade 0 avvikelser.
- **Luckor upptäckta med riktiga data:** alla 52 RAF fick uppskattad tid (kamadak-exif läser inte RAF/CR3). Canon 1Ds Mark II blev två kamerahus, eftersom CR2 har serienumret i MakerNotes och inte i `BodySerialNumber`. **Åtgärdat:** LibRaw fyller nu i tid och serienummer för RAW-filer när EXIF saknar dem (`core/src/rawmeta.c`), och kamerans identitet är okänslig för versaler. Med samma 247 filer blev det 0 uppskattade tider (mot 52), och RAF-tiderna stämmer på sekunden med ExifTool. Resultatet blev fyra kamerahus, ett per fysisk kamera: 1Ds Mark II med 9 filer och Fuji X100S med 53 (RAF och DNG). Kvar: LibRaw ger bara hela sekunder för RAF/CR3, och JPEG från Fuji saknar serienummer tills RAW+JPEG grupperas.
- Fynd under bygget: parallell upptäckt gav `database is locked`, eftersom en vanlig transaktion som uppgraderas till skrivning får SQLITE_BUSY direkt i WAL-läge. Lösningen blev att läsa metadata utan lås och sedan skriva i en kort `BEGIN IMMEDIATE`.

### Status steg 2 – förhandsvisningar och schemaläggare (2026-11-22, `core`)
- Nivåerna T (320 px), S (2560 px) och F (inbäddad i full storlek), enligt uppdelningen i L1s/L1f som R1 visade behövs. För RAW används den inbäddade JPEG:en via LibRaw. Nedskalningen görs med libjpeg-turbos DCT-skalning plus bilinjär skalning, och rotationen följer EXIF eller LibRaws `flip`. Diskcachen adresseras efter innehållet och rensar de äldst använda först. Schemaläggaren har P0–P6, en uppgift per nyckel, höjning av prioritet, avbrott av köade uppgifter, sekventiell läsning per enhet och kärnor − 1 trådar.
- **Tester:** 20 gröna. Nytt: storlek per nivå, rotationsriktning kontrollerad på pixelnivå, cacheträff även när källan är borta, prioritetsordning, avbrott, att läsningar inte överlappar per enhet, att en uppgift som får panik inte stoppar schemaläggaren, och rensning av cachen.
- **Mätt på 247 riktiga bilder** (Ryzen 5 PRO 6650U, 11 trådar): T och S för alla tog **6,7 s med kall cache (37 bilder/s)** och 0,1 s med varm cache. Cachen blev 73 MB. En enskild P0-förfrågan med tom cache: S för Canon 6D CR2 tar **166 ms** (inom målet ≤ 250 ms för kall cache), RAF 30 ms och iPhone-DNG 245 ms. F tar 5–7 ms när ingen rotation behövs, men 216 ms för en stående iPhone-DNG som måste roteras och kodas om. Stående RAW-bilder visas rättvända.
- **Luckor:** HEIC/TIFF/PNG/WebP har ingen förhandsvisning (2 HEIC i testmappen gav fel som väntat). L2 (RAW-avkodning med cropbox och uppackning i förväg) är inte flyttad från spiken. Speglade orienteringar behandlas som 1. Bara byggt för Windows.

### Status steg 3 – granskningsgränssnitt (2026-11-22, `app/`)
- Tauri-appen ovanpå core har:
  - virtualiserat rutnät (T, P2)
  - storbild (S: P0 för aktuell bild, P1 för tre bilder framåt och en bakåt; köade P0/P1 avbryts vid bildbyte)
  - 100 % (F) med märke för källa och upplösning
  - tangentbord för betyg, färg och flagga
  - flerval med massmärkning
  - filter för betyg, flagga och färg

  Märkningen sparas i katalogen (nya kolumner `rating`, `color`, `flag` med migrering).
- Ändringar i kärnan: varje begäran av en förhandsvisning besvaras exakt en gång, även när den delas mellan flera väntande eller avbryts (annars skulle bildprotokollet tappa svar). `set_marks` validerar betyg, färg och flagga. Core har 22 gröna tester.
- **R1 mot riktiga appen** (`bench/keys.ps1`, 240 riktiga piltryck, 150 ms mellanrum, 247 bilder): **p95 32 ms med kall cache och 40 ms med varm** (p50 24 ms, max 56–72 ms). Målet ≤ 50 ms nås. Med kall cache hinner förladdningen skapa S-bilderna innan man kommer fram till dem.
- Kontrollerat visuellt med skärmbilder av appens fönster (`bench/shot.ps1`, PrintWindow): rutnätet, storbilden med stående bilder rättvända, 100 % med märket *Kamerans inbäddade JPEG 1024×1536*, och märkning som finns kvar efter omstart.
- **Luckor:** ingen L2 (för Fuji och äldre Canon är 100 % för litet för skärpebedömning, vilket märket säger), zoomen följer inte fokuspunkten, ingen XMP (steg 4), RAW+JPEG visas som två bilder, bildbyte under import är inte mätt i appen, och bara Windows är testat.

### Status steg 4 – metadata och XMP (2026-11-22, `core/` och `app/`)
- **Kärnan:**
  - ExifTool körs som långlivad process. Fel knyts till rätt kommando via `-echo4`.
  - Katalogen har fått bildtext, nyckelord, kreatör och upphovsrätt samt XMP-tillstånd per fil (`seen` och `base`) och konflikter.
  - `xmp::sync` skriver ändrade bilder och hämtar in andra programs ändringar med trevägssammanslagning per fält.
  - Kommandon: `fu mark`, `fu xmp`, `fu conflicts`, `fu resolve` och `fu meta`.
- **Beslut:**
  - Sidecar heter `IMG.xmp` för RAW och `IMG.JPG.xmp` för andra format.
  - Avvisad skrivs som `xmp:Rating = -1`.
  - Vald (pick) finns bara i katalogen.
  - En okänd etikett (t.ex. "Select") behålls i filen.
  - Originalen ändras aldrig.
- **Kriterium 8–10 är testade automatiskt** (`tests/xmp.rs`, 7 tester, ExifTool som "annat program"):
  - värdena kan läsas av andra verktyg
  - original-JPEG har samma kontrollsumma efteråt
  - avvisad fungerar åt båda hållen
  - en ändring i ett annat fält slås ihop och främmande taggar överlever
  - samma fält ändrat på båda sidor blir konflikt, och filen skrivs inte över, inte heller vid nästa synk, medan fält utan konflikt ändå skrivs
  - konflikter kan lösas åt båda hållen
  - en befintlig sidecar tas in
  - en fil som bara har rörts räknas inte som ändrad

  Core har nu **31 gröna tester**.
- **Appen:**
  - XMP-synk i bakgrunden var 2:a sekund med status i statusraden.
  - Metadatapanelen (`I`) har massändring av text, konfliktrutor med två val och all EXIF/IPTC/XMP med filter.
  - Sökning (Ctrl+F) och dialogen **Kameror** för klockkorrigering.
- **Kontrollerat i riktiga appen** med testjobbet:
  - Märkning skrevs till sidecar (*XMP: sparat*).
  - Ett annat programs betyg hämtades in och syntes inom några sekunder.
  - En riktig konflikt (katalogen 4, filen 1) visades med konfliktruta, *⚠ konflikt* och *XMP: 1 konflikt*, och filen stod kvar på 1.
  - Sökningen "6D" gav 182 av 247.

  Dialogen för kameror är inte kontrollerad visuellt.
- **Luckor:**
  - Ändringar upptäcks genom avsökning, inte filbevakning (för tiotusentals bilder behövs notify).
  - Radbrytningar i bildtext blir mellanslag.
  - Lightroom läser inte `IMG.JPG.xmp`, så inbäddning i exporterade kopior återstår.
  - XMP mot Lightroom Classic: betygen följer med (2026-11-26). Färgetiketter, avvisning (betyg −1) och text är inte kontrollerade, och inte heller Capture One eller Photo Mechanic (A3).

### Status steg 5 – namnbyte (2026-11-22, `core/` och `app/`)
- **Kärnan (`rename.rs`):**
  - Mall med `{datum}`, `{tid}`, `{jobb}`, `{kamera}`, `{original}` och `{löpnr}`, med valfritt format.
  - Löpnumren följer jobbets ordning efter klockkorrigering, och bild-enheter (RAW+JPEG) delar nummer. XMP-sidecars följer med.
  - Planen kontrolleras före körning: krockar (utan hänsyn till versaler), förbjudna tecken, reserverade namn, sökvägar över 259 tecken och oavslutad import.
  - Körningen journalförs i två faser via unika tillfälliga namn med `MoveFileExW` utan ersättning. Fasen sparas i journalen, och efter en krasch avgör den tillsammans med namnen på disken var varje fil ligger. Efter krasch går det att slutföra eller rulla tillbaka, och det senaste namnbytet kan ångras.
  - XMP-synken pausas av en låsfil medan namnbytet pågår.
- **Fynd under bygget:** den första återhämtningen avgjorde läget bara utifrån vilka namn som fanns. I en namnkedja (`IMG_0002 → IMG_0001` medan `IMG_0001 → IMG_0000`) är `IMG_0001` då tvetydigt efter en krasch i fas 2, och fel fil kunde ha flyttats. Lösningen är att journalen sparar fasen. Testet kontrollerar innehållet per namn.
- **Kriterium 7 är testat automatiskt** (`tests/rename.rs`, 6 tester):
  - ordning, par och sidecars, med kontrollsumma per namn
  - fyra typer av problem som stoppar körningen utan att något ändras
  - krasch i fas 1, i fas 2 och före katalogen i en namnkedja, både återupptagen och tillbakarullad (10 fall), där varje fils innehåll hamnar under rätt namn och `fu verify` är grönt
  - ångra och ångra ångringen
  - byte av bara versaler
  - vägran under oavslutad import

  Core har nu **39 gröna tester**.
- **Appen:** dialogen **Byt namn** (F2) med mall, startnummer, förhandsgranskning av alla nya namn och problem, Ctrl+Enter för att köra, och *Ångra senaste namnbyte*. Efter ett avbrott visas en ruta med **Slutför** och **Rulla tillbaka**. Efter körningen läses bilderna och förhandsvisningarnas sökvägar om.
- **Kontrollerat med riktiga data** (en kopia av testjobbet med hårdlänkar): appen bytte namn på 247 bilder och 1 XMP-fil (248 flyttar) med `{datum}_{jobb}_{löpnr:4}`, och `fu verify` gav 0 avvikelser. Ångra återställde alla 248 namn med 0 avvikelser, och originaljobbet var orört. Skärmbilderna visade tre fel som är rättade: rutan om avbrutet namnbyte syntes alltid (`hidden` togs över av `display: flex`), Esc stängde inte dialogen, och verktygsraden var för trång.
- **Luckor:**
  - Bara filer direkt i jobbmappen.
  - På macOS/Linux används hårdlänk + radering i stället för atomär `RENAME_NOREPLACE`.
  - Dialogens knapp *Ångra* är inte klickad i appen (ångra är testat via `fu`).

### Status steg 6 – export och paketering (2026-11-22) → v1 för Windows
- **Export (`core/src/export.rs`, `fu export`, appens dialog Ctrl+E):**
  - **Urval:** valda, lägsta betyg, ej avvisade, färg, eller exakta id:n från appen (det som visas eller är markerat).
  - **JPEG:** en fil per bild-enhet, i sRGB, rättvänd med orientering 1, EXIF från originalet och textfälten som IPTC (UTF-8) och XMP. Det löser också att Lightroom inte läser `IMG.JPG.xmp`.
  - **RAW:** kamerans inbäddade bild om den räcker. Annars LibRaw med kamerans vitbalans, och vid nedskalning först halvstorleksläget.
  - **Original:** verifierade kopior, text inbäddad i JPEG/TIFF/DNG, RAW med XMP.
  - Inget skrivs över, och export till jobbmappen stoppas.
- **Import och namnbyte** sätter nu slutnamnet med `MoveFileExW` utan ersättning i stället för hårdlänk, så att det fungerar på FAT32/exFAT (kort och USB-minnen).
- **Kriterium "export" är testat automatiskt** (`tests/export.rs`, 4 tester):
  - storlek, rotation och text som IPTC och XMP med å/ä/ö
  - originalen orörda
  - ingen överskrivning och ingen export till jobbmappen
  - filter

  Core har nu **43 gröna tester**.
- **Riktiga RAW-filer:** av 5 filer (6D CR2, Fuji RAF, stående 1Ds II, iPhone-DNG och Lightroom-DNG) avkodades 3 eftersom den inbäddade bilden var för liten. Full storlek ger sensorns upplösning (Fuji 4934×3296 i stället för 1920), stående bilder är rättvända och EXIF följer med. Färger och vitbalans är kontrollerade visuellt: rimliga, men plattare än kamerans JPEG eftersom kamerans bildstil inte används. **Halvstorleksläget:** 20 Fuji RAF till 2048 px tog 5,6 s, mot cirka 0,5 bilder/s i full avkodning, utan synliga artefakter.
- **Appen:** dialogen visar *53 bilder, 53 filer* och förlopp (*Exporterar 22 av 53*). Ett avbrott mitt i exporten lämnade inga `.part`-filer. Layoutfel i dialogen är rättade.
- **Paketering:** `app/package.ps1` bygger `Fotourval_0.1.0_x64-setup.exe` (NSIS, 11,9 MB, per användare) med ExifTool och dess licenser inbyggda. Kontrollerat med tyst installation i en testmapp: appen startar, ExifTool körs från installationen (inte från den lokala installationen), och avinstallationen tar bort allt.
- **Luckor:**
  - Installationsprogrammet är inte kodsignerat (SmartScreen varnar).
  - macOS- och Linux-paket kräver de plattformarna eller CI, och spikens R1 är inte mätt där.
  - HEIC/TIFF/PNG kan inte exporteras som JPEG än.
  - Ingen export av kamerans bildstil från RAW.
  - Appens ikon är en platshållare.
  - Produktnamnet är fortfarande arbetsnamnet *Fotourval*.

### Status steg 7 – video (2026-11-22, `core/` och `app/`)
- **Kärnan (`video.rs`):**
  - `ffprobe` ger längd, kodek, upplösning, rotation, kamera och tid. UTC räknas om till lokal väggklocka med Windows faktiska sommartidsavvikelse.
  - `ffmpeg` ger en rättvänd bildruta för miniatyr och skärmbild.
  - H.264-proxy med libx264, eller `h264_mf` i en LGPL-build, cachad efter innehåll.
  - Katalogen har fått `duration_ms` och `codec`. Export hoppar över video som JPEG och kopierar den orörd som original.
  - Kommandot `fu video`.
- **Testat** (`tests/video.rs`, 3 tester, plus enhetstest för tidsomräkning): tid och längd, miniatyr för liggande och stående klipp, proxyn är H.264/MP4 och återanvänds, och export. Core har nu **47 gröna tester**.
- **Appen:**
  - Uppspelning i storbilden via asset-protokollet (Range och spolning, bara jobbmappen och proxymappen tillåtna).
  - Automatisk proxy när uppspelningen misslyckas.
  - Mellanslag för att spela och pausa.
  - ▶ och längd i rutnätet.
  - Läget `--video-matrix`.
- **Kontrollerat i appen:** H.264 spelas direkt. MTS/MPEG-2 misslyckas, och proxyn skapas och spelas med märket *Uppspelningskopia (H.264) · originalet är mpeg2video*. Två fel från skärmbilderna är rättade: märket låg över videons kontroller, och tomma fält syntes i statusraden. **Kodekmatrisen** för Windows finns i avsnitt 5.
- **Luckor:**
  - Tiden i AVCHD/MTS ligger i MDPM-data som ffprobe inte visar, så MTS-klipp får uppskattad tid.
  - Omräkningen från UTC använder dagens sommartid, inte inspelningsdagens.
  - Video får ingen metadata inbäddad vid export.
  - Installationsprogrammet har ingen FFmpeg än (en LGPL-build ska följa med).
  - Testjobbet har inga riktiga videoklipp, så allt är provat med syntetiska klipp.

### Status steg 8 – nyhetsmetadata och mottagarprofiler (2026-11-22, `core/` och `app/`)
- **Fältregistret (`fields.rs`):**
  - Ett register med alla 19 textfält: kolumn, svensk etikett, mallvariabel, XMP-tagg, IIM-taggar, IIM:s längdgräns och om fältet är en lista.
  - De 15 nya fälten är rubrik, titel/slug, stad, platsdetalj, region, land, landskod, Credit, Source, fotografens titel, specialinstruktioner, sändningsreferens, kategori, tilläggskategorier och personer i bild.
  - Katalogen, XMP-synken (trevägssammanslagning som förut), exporten och appens panel läser alla samma register, så ett nytt fält läggs till på ett ställe.
  - Regionfältet heter `province` i katalogen, eftersom `state` redan är filens importtillstånd. Felet hittades av testerna och skyddas nu av en kontroll i `migrate`.
- **Mallar:**
  - Ett värde med `{ }` fylls i per bild när det sätts, så det fungerar som en stämpel för hela urvalet. Exempel: `{STAD}, {land} – {datum:MMMM D}`.
  - Variablerna är fältens namn samt `{plats}`, `{datum:…}` (engelska månader, AP-förkortningar med `MMM`), `{ap_datum}`, `{tid}`, `{fil}`, `{kamera}` och `{rättelse}`. Versaler ger ett versalt värde.
  - Okända variabler ger fel i stället för tom text.
- **Mottagarprofiler (`profile.rs`):**
  - JSON-filer i `%APPDATA%\se.urval.app\profiles` (eller `FU_PROFILES`).
  - En profil anger format, största och minsta långsida, kvalitet, ASCII-filnamn, obligatoriska fält, regler (`one_of`, `shape` som `AAA`, `forbid`, `each` för listor, fel eller varning), fasta värden (får vara mallar), bildtextformel och rättelseformler.
  - **Förinställningar:**
    - *Getty Images (redaktionellt)*: formeln *STAD, PLATS - Month D: … (Photo by Namn/Getty Images)*, Credit och Source är "Getty Images", kategori A/E/S/I, landskod med tre versaler, ©-tecken ger varning, och långsidan ska vara minst 3000 px.
    - *Nyhetsbyrå (AP-stil)*: datumrad med veckodag, *(AP Photo/Namn)* och rättelse som *CORRECTS … -*.
    - Båda är utgångspunkter, inte mottagarnas officiella specifikationer.
- **Kontroll och leverans:**
  - Varje bild kontrolleras mot profilen och mot IIM:s längdgränser. IIM-gränserna ger bara varningar, eftersom XMP bär hela texten.
  - Ett fel stoppar leveransen innan något skrivs.
  - Fasta värden, formel och rättelse gäller bara kopiorna. Katalogen ändras inte.
  - Leveransen skriver alla fält som XMP och IIM, med IPTC DateCreated/TimeCreated och XMP DateCreated från den korrigerade tagningstiden.
  - En för liten bild ger fel för den filen.
- **CLI:** `fu mark … <fält>=<värde eller mall>`, `fu export … --profile <namn> [--correct <text>]` och `fu profiles`.
- **Testat:** `tests/news.rs` (3 tester) och enhetstester i `fields.rs` och `profile.rs`:
  - synk åt båda hållen för nyhetsfält
  - listor och mallar
  - Getty-leverans som stoppas och sedan går igenom, med alla IPTC- och XMP-taggar kontrollerade
  - ASCII-namn
  - rättelse
  - minsta storlek
  - Core har nu **55 gröna tester**.
- **Appen:**
  - Den fällbara sektionen *Nyhetsfält (IPTC)* i metadatapanelen byggs från registret och gäller alla markerade bilder.
  - I exportdialogen finns *Mottagare* (profilen sätter format, storlek och kvalitet), *Rättelse vid omsändning* och en kontrollista med fel i rött och varningar i gult.
  - Kontrollerat med skärmbilder på ett syntetiskt jobb.
- **Luckor:**
  - Ett fel kan inte godkännas uttryckligen; det måste rättas.
  - Ingen leveranshistorik, så den tidigare sändningen syns inte. Den kommer med uppladdningskön i steg 9.
  - Profilen styr inte färgrymd (JPEG är alltid sRGB) och kan inte förbjuda RAW vid originalexport.
  - Inga filnamnsmallar per profil, bara ASCII-tvätt.
  - ExifTool sätter datorns nuvarande tidszon på IPTC TimeCreated, så en sommarbild som levereras på vintern får +01:00.
  - Profilerna redigeras som JSON-filer; appen har ingen profilredigerare.

### Status steg 9 – uppladdning med FTP, FTPS, SFTP och SCP (2026-11-22, `core/` och `app/`)
- **Bibliotek:**
  - `suppaftp` (synkront, rustls med ring) för FTP och FTPS med explicit TLS.
  - `russh` och `russh-sftp` (ren Rust) för SFTP och SCP.
  - `keyring` för Windows Autentiseringshanteraren, macOS Keychain och Secret Service.
  - Spiken blev själva bygget: testerna kör riktiga servrar (libunftp, och russh som server) i testprocessen.
- **Mottagare (`dest.rs`):**
  - JSON-filer i `%APPDATA%\se.urval.app\destinations` med protokoll, server, port, användare, katalogmall, tillfälligt namn, aktivt FTP-läge, SSH-nyckel, eget rotcertifikat för FTPS, standardprofil och antal samtidiga överföringar.
  - Lösenord och nyckellösenord ligger bara i nyckelringen.
  - Kända värdnycklar (`SHA256:…`) ligger i `known_hosts` bredvid.
- **Överföring (`transfer.rs`):**
  - Samma fem operationer för alla protokoll: storlek, skapa kataloger, skriv från offset, döp om och ta bort.
  - FTPS kontrollerar certifikatet mot systemets rotcertifikat, plus ett eget rotcertifikat om ett är angivet.
  - SSH stoppar vid en okänd eller ändrad värdnyckel och visar fingeravtrycket för bekräftelse.
  - Fel klassas som *nytt försök* (nätet) eller *stopp* (lösenord, värdnyckel, certifikat, åtkomst nekad).
- **Kön (`queue.rs`, tabellen `send`):**
  - En sändning förbereds som en export, med mottagarprofil, till en utkorg i `%LOCALAPPDATA%\se.urval.app\outbox`. Varje fil blir en rad: `queued → sending → sent`, eller `failed`.
  - **Tillfälligt namn:** filen laddas upp som `namn.part`, storleken kontrolleras och sedan döps den om.
  - **Återupptagning:** en avbruten fil fortsätter där servern är (FTP med APPE, SFTP med offset).
  - **Inga dubbletter eller överskrivningar:** en bild som redan är skickad till mottagaren hoppas över, och en befintlig fil på servern skrivs aldrig över utan *omsändning*.
  - **Nya försök:** nätfel prövas igen efter 5 s, 10 s, 20 s och så vidare, upp till 10 min och högst 10 försök.
  - **Stopp:** ett stoppande fel gäller hela mottagarens kö tills du har rättat och valt *försök igen*.
  - **Utkorgen** töms när filerna är skickade.
- **CLI:** `fu dest` (add, password, trust, remove), `fu send` och `fu queue [--run] [--retry]`.
- **Testat** (`tests/upload.rs`, 7 tester, plus enhetstester):
  - FTP med tillfälligt namn, utan dubbelsändning och med omsändning
  - en befintlig fil på servern lämnas orörd
  - FTPS stoppas utan rätt rotcertifikat och fungerar med det
  - nätfel ger nytt försök, och en krasch mitt i återupptas
  - SFTP kräver bekräftad värdnyckel, och en avbruten fil fortsätter (servern tar bara emot resten)
  - fel lösenord stoppar utan nya försök
  - SCP
  - Core har nu **64 gröna tester**.
- **Appen:**
  - *Leverera till* i exportdialogen (mapp eller mottagare), med omsändning och antal som redan är skickade.
  - *Sändning* i statusraden. Den öppnar kön och historiken med status per bild, fel, tid för nästa försök, *Försök igen nu* och bekräftelse av värdnyckel.
  - Dialogen *Mottagare* för att lägga till och ändra mottagare. Lösenordet går direkt till nyckelringen.
  - Kötråden skickar i bakgrunden så länge jobbet är öppet.
  - **Kontrollerat i appen** mot en lokal FTP-server (`cargo run --example ftpserver`): sändning, nätfel med nya försök i historiken, omsändning och dialogen för mottagare.
  - Nyckelringen är provad mot Windows Autentiseringshanteraren och städad efteråt.
- **Rättat under kontrollen:** PowerShell sätter ett osynligt BOM först i text som skickas via röret, så `fu dest password` hade sparat det som en del av lösenordet.
- **Luckor:**
  - Ingen SSH-agent (Pageant eller OpenSSH-agenten); nyckelfil och lösenord fungerar.
  - Ingen kontrollsumma efter sändning, bara storlek. Få FTP-servrar stöder det.
  - SCP kan inte döpa om, fortsätta eller kontrollera storlek, så filen skrivs direkt och verifieras bara av protokollets kvittens.
  - Kön förutsätter att bara appen eller `fu` kör den åt gången för samma jobb.
  - Uppladdningen går utanför schemaläggaren. Läsningen av filer från utkorgen konkurrerar inte med förhandsvisningarna eftersom utkorgen normalt ligger på en annan disk, men det är inte mätt.
  - Inte provat mot en riktig byråserver eller över ett långsamt nät.
  - Statusen per bild syns i dialogen men inte som märke i rutnätet.

### Status steg 10 – live-flöde från kameran (2026-11-22, `core/` och `app/`)
- **Mottagaren (`live.rs`):**
  - En FTP-server (libunftp) på alla nätverkskort, standardport 2121 och passiva portar 50100–50199.
  - Användare och lösenord krävs. Lösenordet ligger i nyckelringen och är gemensamt för alla jobb.
  - Inställningarna (port, användare, stämpel, vidaresändning) ligger per jobb i `.urval/live/live.json`.
- **Från kameran in i jobbet:**
  - Kameran laddar upp till `.urval/live/inkommande`.
  - Först när servern rapporterar att en överföring är klar (STOR eller ett namnbyte från ett tillfälligt namn) flyttas filen till `klar`. En JPEG flyttas bara om den slutar med EOI.
  - Därifrån tas filerna in med samma verifierade import som från ett minneskort (kontrollsumma, katalog, tidsordning, dubbletter). Det som tagits in tas sedan bort ur `klar`.
  - En avbruten överföring blir aldrig en bild i jobbet. Kameran skickar om filen, och samma bild två gånger blir en dubblett.
- **Stämpel:** valda fält, som fotograf, upphovsrätt, credit, stad, land och bildtext, fylls i på varje mottagen bild om de är tomma. Mallar går bra, t.ex. `{datum:YYYY}`.
- **Vidaresändning:**
  - Bilder som tagits emot live och uppfyller regeln köas till en mottagare i kön från steg 9. Regeln kan vara bara valda, ett minsta betyg och att bildtext krävs.
  - Bilder som mottagarprofilen inte godkänner än väntar tills uppgifterna är ifyllda.
  - Varje bild skickas bara en gång.
  - Bara live-mottagna bilder räknas, så att jobbets äldre val inte skickas när regeln slås på.
- **CLI:** `fu live <jobb> [--port] [--user] [--stamp fält=mall]… [--forward <mottagare> …] [--save]`, som även skickar kön. `fu live <jobb> --password` sparar lösenordet.
- **Testat** (`tests/live.rs`, 3 tester, plus enhetstest för EOI-kontrollen), med en FTP-klient som spelar kamera:
  - STOR och uppladdning under tillfälligt namn som sedan döps om
  - en avbruten JPEG tas inte in, och den hela omsändningen gör det
  - samma bild igen blir en dubblett
  - stämpeln med mall
  - fel lösenord och fel användare nekas
  - vidaresändning bara av vald bild med bildtext, till en riktig FTP-server
  - Core har nu **68 gröna tester**.
- **Appen:**
  - Knappen *Live* öppnar en dialog med serverns adress för kameran, port, användare, lösenord, stämpel och regel för vidaresändning, samt *Starta* och *Stoppa*.
  - Statusraden visar *Live: n mottagna · n vidaresända · n väntar på uppgifter*.
  - Nya bilder dyker upp i rutnätet med förhandsvisning medan man arbetar, och markören står kvar.
  - Mottagningen stoppas när ett annat jobb öppnas.
  - Kontrollerat med skärmbilder: Python `ftplib` spelade kamera, och bilderna syntes i rutnätet inom några sekunder.
- **Rättat under kontrollen:**
  - Kryssrutorna i dialogen låg i kolumn.
  - Fel i knappar som körs asynkront syntes ingenstans. Nu visas de som en notis.
- **Testverktyg:** `bench/shot.ps1 -Click id,wait:ms,id` låter appen själv trycka på knappar. Skriptet skickar inte längre tangenter om appen saknar fokus, eftersom de då hamnar i fel fönster; det hände under kontrollen, men utan skada.
- **Luckor:**
  - Inte provat mot riktiga kameror (Canon, Nikon, Sony). Kamerornas FTP-inställningar, tillfälliga namn och omsändningar är antaganden från deras dokumenterade beteende.
  - Bara FTP, inte FTPS. Kameror som kräver FTPS eller SFTP stöds inte än.
  - Ofullständiga RAW-filer kan inte upptäckas som JPEG kan; där litar mottagaren på att servern rapporterar en klar överföring.
  - Windows brandvägg frågar första gången, och det har inte provats från en annan enhet i nätet.
  - Två filer med olika namn men samma innehåll blir två bilder, precis som vid kortimport.

### Status steg 11 – molntjänster, första delen: S3 och WebDAV (2026-11-22, `core/` och `app/`)
- **Mottagartyperna `s3` och `webdav`** (`transfer.rs`) använder samma kö, verifiering, återförsök och regel mot dubbelsändning som FTP och SFTP i steg 9.
  - **S3:** adress, bucket, region och åtkomstnyckel, med den hemliga nyckeln i nyckelringen. Förfrågningarna signeras med SigV4 (rusty-s3) och skickas med ureq över rustls och systemets certifikat. AWS-adresser använder bucketen i värdnamnet, andra (R2, B2, Wasabi, MinIO) sökvägsformen. Inget tillfälligt namn behövs, eftersom ett S3-objekt syns först när det är helt.
  - **WebDAV:** hela adressen till mappen, användare och lösenord (Basic över HTTPS; för Nextcloud ett applösenord). Kataloger skapas med MKCOL. Med tillfälligt namn laddas filen upp som `.part` och döps om med MOVE.
  - Fel nyckel, fel lösenord eller en bucket som saknas upptäcks redan vid anslutningen och stoppar kön utan nya försök. Nätfel, 429 och 5xx prövas igen med ökande väntan.
- **Import från molnet** (`fetch.rs`): `fu import <jobb> --from <mottagare>[:/<mapp>]` listar mappen rekursivt (S3 ListObjectsV2, WebDAV PROPFIND med Depth 1 per katalog), hämtar nya bilder och videor till `.urval/moln/<mottagare>/filer` och kontrollerar storleken. Sedan går de genom samma verifierade import som ett kort.
  - Det som har importerats tas bort ur mellanlagringen och skrivs i `hamtade.txt`, så att nästa hämtning bara tar nya filer.
  - Namn från servern som skulle hamna utanför mellanlagringen (`..`, enhetsbokstäver) hämtas inte.
  - Mappar plattas till precis som från ett kort.
- **Testat** (`tests/cloud.rs`, 6 tester, plus enhetstest för XML-läsningen och skyddet mot `..`), mot riktiga servrar i testprocessen (s3s-fs och dav-server):
  - leverans med tillfälligt namn, inga kvarlämnade `.part`, ingen dubbelsändning och omsändning som ersätter filen
  - fel lösenord och fel hemlig nyckel stoppar, och en okänd bucket nekas
  - import från både S3 och WebDAV hämtar bara bilder, bit för bit, och andra gången bara den nya filen
  - Core har nu **76 gröna tester**.
- **Appen:** mottagardialogen har S3 och WebDAV. Fälten och deras namn följer protokollet (adress, bucket, region, åtkomstnyckel och hemlig nyckel för S3), och fält som inte gäller döljs. Kontrollerat med skärmbild.
- **Luckor:**
  - Inte provat mot AWS, R2, B2, Wasabi eller en riktig Nextcloud, bara mot lokala testservrar.
  - S3 skickar hela filen i en förfrågan: ingen fortsättning efter avbrott och en gräns på 5 GB per fil, tills multipart byggs.
  - Ingen delningslänk än. S3 kan bara ge länkar per fil (förhandssignerade, högst 7 dagar), och Nextclouds delning kräver dess eget API.
  - Import från molnet finns bara i CLI, liksom vanlig import. Hela listan hämtas varje gång; för stora buckets kan det ta tid.
  - **OneDrive** byggd 2026-11-26, se *Status steg 11 – OneDrive*.

### Status steg 11 – Google Drive (2026-11-22, `core/` och `app/`)
- **Kontrollerat mot Googles dokumentation 2026-11-22:** skrivbordsappar loggar in med omdirigering till `http://127.0.0.1:<port>` och PKCE (S256); klienthemligheten är valfri för skrivbordsklienter men skickas med. Uppladdningen är Drives återupptagbara: `POST …/upload/drive/v3/files?uploadType=resumable` ger en sessionsadress, `PUT` skickar filen, och efter ett avbrott ger `Content-Range: bytes */<storlek>` svaret 308 med hur mycket som kommit fram. Sessionen gäller en vecka; 4xx betyder börja om och 5xx fortsätt.
- **Din Google-app:** projekt i Google Cloud Console med Drive API, en OAuth-klient av typen *Desktop app* och behörigheten `drive.file` (icke-känslig, kräver ingen granskning). Urval ser bara filer och mappar som Urval självt skapat.
- **Inloggning** (`gdrive.rs`): klientfilen från Google läses en gång. Webbläsaren öppnas, svaret tas emot på 127.0.0.1 och kontrolleras mot `state`, och koden byts mot en refresh-token. Klient-id, klienthemlighet och refresh-token sparas tillsammans i nyckelringen; klientfilen behövs inte efteråt. En återkallad eller utgången inloggning stoppar kön med *logga in igen*.
- **Leverans:** mottagartypen `gdrive` med en mapp i Min enhet som mall, t.ex. `Leveranser/{jobb}`. Mapparna skapas vid behov. Samma kö, verifiering av storlek, ingen dubbelsändning och omsändning som ersätter filen, så att Drive inte får två filer med samma namn. En uppladdning som avbryts fortsätter där Drive slutade, upp till fem gånger inom samma sändning.
- **Delningslänk:** i *Sändning* får varje Drive-mapp som jobbet skickat till knappen *Delningslänk…*. Efter en bekräftelse blir mappen läsbar för alla med länken, och länken kopieras. I CLI: `fu dest link <mottagare> <mapp>`.
- **CLI:** `fu dest google <namn> <client_secret.json> [--dir <mall>] [--profile <profil>]` loggar in och sparar mottagaren.
- **Testat** (`tests/gdrive.rs`, 3 tester, plus enhetstester för PKCE och citering), mot en lokal server som svarar som Googles OAuth- och Drive-API (`FU_GOOGLE_BASE`):
  - inloggning med PKCE, där ett svar med fel `state` avvisas
  - leverans av tre bilder där en uppladdning avbryts mitt i (503) och fortsätter från rätt byte
  - ingen dubbelsändning, omsändning utan dubbletter, delningslänk och fel för en mapp som inte finns
  - återkallad inloggning och saknad inloggning stoppar utan nya försök
  - klientfil av fel typ (webbklient) avvisas
  - Core har nu **81 gröna tester**.
- **Provat mot riktiga Google Drive:** inloggning i webbläsaren med ditt konto, fem testbilder till `Urval-test/jobb` i din Drive, och en andra sändning som hoppade över alla fem. Ingen delningslänk skapades mot den riktiga Driven.
- **Appen:** mottagardialogen har Google Drive med fältet för klientfilen och knappen *Logga in hos Google…*, och visar om mottagaren är inloggad. Kontrollerat med skärmbilder.
- **Luckor:**
  - Appen är i läget *Testing* hos Google tills du publicerar den; då gäller inloggningen bara sju dagar.
  - Import från Drive saknas. Den kräver bredare läsbehörighet, som Google klassar som begränsad och granskar.
  - Uppladdningssessionen sparas inte i kön, så ett nytt försök från kön börjar om filen.
  - Delningslänken går inte att ta tillbaka i Urval; det görs i Drive.

### Status steg 11 – Dropbox och Box (2026-11-22, `core/` och `app/`)
- **Kontrollerat mot dokumentationen 2026-11-22:**
  - Dropbox: PKCE utan klienthemlighet, `token_access_type=offline` ger en refresh-token, och omdirigeringen måste vara registrerad exakt.
  - Box: refresh-token gäller en gång och i 60 dagar; varje förnyelse ger en ny. Omdirigering över http är tillåten för localhost och 127.0.0.1, till valfri port.
- **Gemensam inloggning** (`oauth.rs`): Google, Dropbox och Box använder samma kod för webbläsaren, `state` och PKCE. Dropbox och Box tar emot svaret på den fasta adressen `http://localhost:53682/callback`, som ska vara registrerad i appen hos tjänsten.
- **Dropbox** (`dropbox.rs`): appnyckeln och refresh-token sparas i nyckelringen.
  - Filer upp till 8 MB skickas i ett anrop och större i en uppladdningssession. Svarar Dropbox att en bit redan har kommit fram (`incorrect_offset`), fortsätter sändningen från den byte Dropbox anger.
  - Mappar skapas av Dropbox. Argumenten i rubriken skrivs med `\uXXXX` för tecken utanför ASCII, så att å, ä och ö fungerar.
  - Import från Dropbox (`fu import <jobb> --from Dropbox:/<mapp>`) och delningslänk (en befintlig länk återanvänds).
  - Behörigheter som appen behöver: `files.metadata.read`, `files.content.read`, `files.content.write`, `sharing.read` och `sharing.write`.
- **Box** (`boxcom.rs`): klient-id, klienthemlighet och refresh-token sparas i nyckelringen.
  - Förnyelsen sker under ett lås, med den senast sparade token, och den nya sparas innan den används. Två samtidiga sändningar kan därför inte förbruka samma engångstoken. Åtkomsttoken återanvänds tills den nästan gått ut.
  - Uppladdning i ett anrop (multipart) upp till 50 MB. Mappar letas upp och skapas från roten.
  - Import från Box, och delningslänk med åtkomst för alla med länken.
- **Delningslänk** för alla tre tjänsterna via `transfer::share_link`, i appen under *Sändning* och i CLI med `fu dest link`.
- **CLI:** `fu dest dropbox <namn> <appnyckel>` och `fu dest box <namn> <klient-id>` (klienthemligheten läses från stdin).
- **Appen:** mottagardialogen har Dropbox och Box, med fältens namn efter tjänsten och knappen *Logga in hos …*. För Box behålls klienthemligheten vid en ny inloggning om fältet lämnas tomt.
- **Testat** (`tests/dropbox_box.rs`, 2 tester, plus enhetstest för rubrikens ASCII), mot lokala servrar som svarar som Dropbox och Box:
  - inloggning där ett svar med fel `state` avvisas
  - Dropbox: leverans, ingen dubbelsändning, omsändning, en fil på 20 MB med ett förlorat svar mitt i och ett namn med å, ä och ö, sidbläddring vid listning, import, delningslänk två gånger och återkallad inloggning
  - Box: tre bilder med två samtidiga sändningar ger en förnyelse och ingen nekad token, den nya token är sparad, omsändning, sidbläddring, import med omdirigerad nedladdning, avvisning av fil över 50 MB och utgången inloggning
  - Testets Box-inloggning tas bort ur nyckelringen även om testet misslyckas. Core har nu **84 gröna tester**.
- **Provat mot riktiga Dropbox:** inloggning med ditt konto, fem testbilder till `Urval-test/jobb`, en andra sändning som hoppade över alla fem, och import tillbaka (5 av 5, verifierade). Första försöket visade att behörigheten `files.metadata.read` saknades i appen; felet stoppade kön med Dropbox förklaring.
- **Box är inte provat mot riktiga Box än.** Utvecklarkonsolen sparade inte omdirigeringen (*Some changes on the Configuration Page could not be saved*), även med 127.0.0.1. Enligt Box forum beror det på att appen skapats med ett vanligt Box-konto; konsolen sparar bara inställningar från ett utvecklarkonto.
- **Luckor:**
  - Box: filer över 50 MB (t.ex. video) kräver uppladdning i delar med SHA-1 per del, som inte är byggd.
  - Uppladdningssessionerna sparas inte i kön, så ett nytt försök från kön börjar om filen.
  - Porten 53682 måste vara ledig vid inloggning.

### Status steg 12 – galleriplattformar och skärpebedömning (2026-11-23, `core/` och `app/`)
- **Galleri- och kundplattformar (6.5), kontrollerade 2026-11-23.** Ingen är byggd: varje tjänst med API kräver ett konto eller en nyckel från dig, och SPEC säger att de byggs bara vid tydligt behov.

  | Tjänst | Officiellt API | Vad som krävs | Bedömning |
  |---|---|---|---|
  | PhotoShelter | Tar emot via FTP | Ingenting nytt | Fungerar redan genom steg 9 |
  | SmugMug | Ja, API v2 med uppladdning ([dokumentation](https://api.smugmug.com/api/v2/doc/reference/upload.html)) | API-nyckel, som alla prenumeranter kan skapa; OAuth 1.0a | Går att bygga |
  | ShootProof | Ja, nytt API med OAuth 2.0 ([dokumentation](https://developer.shootproof.com/)) | Registrerad app hos ShootProof | Går att bygga |
  | MASV | Ja, API med nycklar per team ([dokumentation](https://developer.masv.io/api/getting-started/)) | MASV-konto och API-nyckel; betalt per GB | Går att bygga |
  | Pixieset | Nej, inget publikt API eller utvecklarprogram | – | Går inte |
  | Pic-Time | Nej, bara egen uppladdare och Lightroom-tillägg | – | Går inte |
  | WeTransfer | Nej, det publika API:et lades ner 2022 | – | Går inte |

- **Skärpebedömning (avsnitt 9)** i `sharp.rs`:
  - Kamerans inbäddade bild i full storlek, roterad som den visas, skalas till ungefär 3000 px långsida, så att tröskeln betyder samma sak för alla kameror. Den delas i 16 rutor längs långsidan.
  - För varje ruta och riktning (x och y) jämförs fin detalj (varians av andraderivatan på halv upplösning) med grov kontrast (gradientenergi på kvarts upplösning). Kvoten beror på kantbredden, inte på kontrasten. Brusnivån skattas ur de slätaste rutorna och dras av, så att brusiga men oskarpa bilder inte ser skarpa ut.
  - Bedömningen gäller den **skarpaste rutan**, räknad efter sin sämsta riktning. Kort skärpedjup och panorering med skarpt motiv flaggas inte, men skakning åt ett håll gör det. Visar rutorna med struktur åt båda hållen att en riktning genomgående är oskarpare, räknas inte rutor som saknar den riktningen. Annars skulle kanter parallellt med rörelsen få en skakad bild att se skarp ut.
  - Tröskeln 0,55 är kalibrerad på syntetiska motiv med tre brusnivåer: oskärpa σ ≤ 1 px flaggas aldrig och σ ≥ 2 px alltid, vid arbetsstorleken. Säkerheten (låg, medel, hög) följer avståndet till tröskeln och sänks ett steg vid slutartid 1/15 s eller längre (EXIF). Bilder under 2000 px långsida och bilder nästan utan kontrast bedöms inte.
  - Resultatet sparas i katalogen (tabellen `sharpness`, med version) och är bara en flagga att granska: betyg, val och avvisning ändras aldrig.
- **I bakgrunden:** bedömningen är avstängd tills du slår på den per jobb. Den körs som P6, lägst prioritet i schemaläggaren, så att bläddring och förhandsvisningar alltid går först, och fortsätter när jobbet öppnas nästa gång.
- **Appen:**
  - *Skärpa* i statusraden slår på och av och visar *n kvar · n att granska*.
  - Filtret *Skärpa* har lägena *Att granska* och *Inte flaggade*.
  - Rutnätet märker *oskarp?*, och storbilden visar en streckad ruta runt den skarpaste regionen samt säkerhet och förklaring.
  - Verktygsraden radbryts när fönstret är för smalt; med det nya filtret hamnade annars *Live* och *Metadata* utanför.
- **CLI:** `fu sharpness <jobb> [--on|--off] [--run] [--all]` listar flaggade bilder och utvärderar mot dina val: andelen flaggade bland valda och bilder med minst tre stjärnor (målet är högst 5 %) och bland avvisade.
- **Testat** (enhetstester i `sharp.rs`):
  - skarp och oskarp vid tre brusnivåer, och skarp bild med låg kontrast
  - kort skärpedjup med regionen på rätt ställe
  - panorering med skarpt motiv, skakning i sidled och i höjdled, och skarpa vågräta linjer som inte flaggas
  - lång slutartid som sänker säkerheten, bilder utan kontrast och för små bilder
  - samma bedömning vid dubbel upplösning
  - hela vägen genom katalogen: import, bedömning, inget görs om, resultatet per bild, märkningen orörd och utvärderingen mot val
  - Core har nu **93 gröna tester**.
- **Tid:** 0,25 s per bild på 24 MP (6000×4000 JPEG, läsning och avkodning inräknade) på en kärna, alltså ungefär fyra minuter för 1 000 bilder i bakgrunden.
- **Kontrollerat i appen** med JPEG-filer från ffmpeg (skarpa och oskarpa med σ 3, 5 och 6): bedömningen kördes i bakgrunden när jobbet öppnades och märkte de tre oskarpa (σ 3 med medelsäkerhet). Rutan och förklaringen syns i storbilden. Kontrollerat med skärmbilder.
- **Luckor:**
  - **Första utvärderingen mot riktiga bilder (2026-11-25, 247 bilder, 14 valda eller ≥ 3 stjärnor):** 180 bedömda, 10 flaggade. 1 av 14 valda flaggades (7 %): `Privat-240921-184.cr2`, låg säkerhet, 0,538 mot tröskeln 0,55, och bilden är skarp enligt dig. Underlaget är för litet för att flytta tröskeln; utvärdera igen med fler valda och avvisade bilder. 67 kunde inte bedömas (52 RAF, 13 CR2/DNG med för liten inbäddad bild, 2 HEIC), vilket stärker behovet av L2.
  - **Inte utvärderat mot ett större material.** Tröskeln är kalibrerad på syntetiska motiv. Kamerans egen uppskärpning av den inbäddade bilden höjer värdena, och verklig objektivmjukhet kan skilja sig. Kör `fu sharpness <jobb> --on --run` på ett jobb du redan gallrat; andelen flaggade bland dina val visar om tröskeln behöver justeras.
  - Autofokuspunkten från MakerNotes används inte än. Den skulle kunna säga att fokus hamnat bakom motivet, men bedömningen bygger bara på den skarpaste regionen.
  - Små inbäddade bilder (äldre Canon, Fuji) bedöms inte, eftersom RAW-avkodning (L2) saknas.
  - Video bedöms inte.

### Öppna en mapp utan import (2026-11-25, `core/` och `app/`)
- Appen öppnar vilken mapp som helst. En mapp utan katalog registreras där den ligger (`import::adopt`): ingen kopia och ingen verifiering, `dest_rel` är sökvägen i mappen och katalogen hamnar i `.urval` i mappen.
- Varje öppning går igenom mappen igen: nya filer läggs till, ändrade får ny storlek och tid (märkningen behålls), borttagna blir `missing` och kommer tillbaka om de dyker upp igen.
- Ingen kontrollsumma räknas vid öppningen, så att den inte läser alla bilder. Förhandsvisningarnas cachenyckel blir id, storlek och tid i stället, och `fu verify` hoppar över de här filerna.
- En mapp som redan är ett importerat jobb lämnas orörd. XMP-filer i mappen räknas som sidecars, inte som egna bilder.
- I storbilden går bläddringen runt (sista → första). **◀ Rutnät** i verktygsraden eller dubbelklick på bilden går tillbaka till rutnätet.
- **Testat:** `tests/import.rs` (2 nya tester): filerna används på plats, ny, ändrad, borttagen och återkommen fil, märkningen kvar, och att ett importerat jobb inte registreras om.
- **Luckor:** ingen mappväljare (mappen skrivs in i fältet eller anges vid start). Namnbyte (F2) i en sådan mapp byter namn på originalfilerna.

### RAW-avkodning (L2), första delen (2026-11-25, `core/` och `app/`)
- Nivån *full* (100 % och skärpebedömning) avkodar RAW-filen med LibRaw när kamerans inbäddade bild har kortare långsida än 3000 px, samma regel som exporten. Övriga RAW-filer och alla nivåer under *full* använder den inbäddade bilden som förut.
- Förhandsvisningen avkodar X-Trans (Fuji) med ett pass i stället för tre (LibRaw `user_qual` 2), cirka 3× snabbare. Exporten avkodar som förut med full kvalitet.
- Den avkodade bilden får en JPEG-kommentar (`RAW_MARK`), och märket i appen säger *100 % · RAW-avkodad*. Cachenyckeln för *full* är ny (`f2`) och skärpebedömningen har version 2, så äldre resultat räknas om.
- **Mätt** på referensdatorn, hela bilden, från fil till JPEG: Fuji X100S RAF 1,7–1,8 s (5,4 s första gången, kall disk), Canon 1Ds Mark II CR2 1,5 s. Canon 6D CR2 har stor inbäddad bild och avkodas inte (0,1 s).
- **Testat:** enhetstest för märket. Avkodningen är kontrollerad på riktiga filer (vändning, storlek, utseende); testerna har inga RAW-filer.
- **Skärpebedömning med L2 på Testbilder** (247 bilder): 245 bedömda (före: 180), bara 2 HEIC kvar. 12 flaggade, 1 av 15 valda (samma falsklarm som förut).
- **Fuji är inte kalibrerat för L2.** RAF-bilderna får median 1,38 mot 0,87 för CR2, och `Privat-240921-058.raf`, som är tydligt rörelseoskarp i 100 %, får 0,63 och flaggas inte. Ett eller tre X-Trans-pass ger samma värde (0,630 mot 0,630), så det är analysen och inte avkodningen. Troligen räknas X-Trans-strukturen och bruset i en RAW-avkodad bild utan kantutjämningsfilter och brusreducering som fin detalj. Behöver kalibreras mot handbedömda Fuji-bilder (avvisade oskarpa) innan flaggorna för Fuji går att lita på.
- **Luckor:**
  - Kamerans bildstil följer inte med. En svartvit filmsimulering i Fuji visas i färg i 100 %, medan rutnät och storbild visar den inbäddade svartvita bilden.
  - Hela bilden avkodas vid zoom (cirka 2 s). Cropbox och uppackning i förväg (R2) behövs för målet ≤ 0,5 s.
  - LibRaw läser filen utanför enhetens lås i schemaläggaren.

### Fler bildformat (2026-11-26, `core/`)
- HEIC/HEIF, TIFF, PNG, WebP, AVIF och JPEG XL avkodas med **FFmpeg**, som appen redan använder för video, i stället för libheif (LGPL) och fler bibliotek. Inget nytt beroende, och licensfrågan A1 påverkas inte, eftersom FFmpeg körs som eget program.
- FFmpeg vänder själv bilden enligt filens orientering (HEIF `irot`, TIFF Orientation), så förhandsvisningen sätter orientering 1. Kontrollerat med iPhone X HEIC (Rotate 180) och TIFF med orientering 6.
- Förhandsvisning (alla nivåer), skärpebedömning och JPEG-export använder samma väg. Exporten tar kamerans JPEG om den finns, annars RAW-filen, annars den här stillbilden. EXIF från originalet (kamera, tid) följer med och orienteringen blir *normal*.
- **Mätt:** iPhone X HEIC 3088×2320 cirka 0,3 s per nivå (en FFmpeg-process per bild).
- **Testat:** `tests/previews.rs` skapar PNG, 16-bitars TIFF, WebP och TIFF med orientering 6 med ffmpeg och kontrollerar storlek och vändning; en trasig HEIC ger fel i stället för krasch. Dina två HEIC-filer är kontrollerade i förhandsvisning, export (full och 2048 px) och skärpebedömning.
- **Luckor:**
  - Genomskinlighet (PNG, WebP) plattas till utan bakgrundsval.
  - En process per bild: ett rutnät med tusentals HEIC blir långsamt första gången. libheif eller WIC om det behövs.
  - Formatmatrisen med verifierade celler per format (kriterium 12) är inte gjord; AVIF och JPEG XL är inte provade.

### RAW+JPEG som en bild (2026-11-26, `core/` och `app/`)
- **En regel för bild-enheter** (`query::units`): samma originalstam, samma sekund och samma kameramodell. Rutnätet, märkningen, texten, exporten och namnbytet använder den. Tidigare hade exporten och namnbytet var sin regel med kamerans id, vilket delade Fuji-par, eftersom Fujis JPEG saknar serienummer och hamnar på ett eget kamerahus.
- Rutnätet visar en bild per enhet: kamerans JPEG om den finns, annars RAW-filen. Statusraden säger t.ex. *DSCF0001.JPG + DNG*, och 100 % säger *Kamerans JPEG*.
- Betyg, färg, flagga och text sätts på alla filer i enheten, så att RAW-filens XMP får samma märkning. Export av valda bilder tar med hela enheten (originalexporten får båda filerna; JPEG-exporten tar kamerans JPEG som förut).
- XMP-filer visas inte som bilder i rutnätet, inte heller i importerade jobb.
- **Testat:** `tests/rename.rs`, Fuji-par där JPEG saknar serienummer: en bild i listan, märkningen på båda och original-exporten med båda filerna. Befintliga tester för namnbyte (par delar nummer) och export är gröna med den nya regeln.
- **Luckor:** sekunden kan i sällsynta fall skilja mellan RAW och JPEG (avrundning över en sekundgräns), och då blir det två bilder. Skärpebedömningen körs på båda filerna men visar den synliga.

### Märkning inbäddad i JPEG, HEIC, TIFF och DNG (2026-11-26, `core/`)
- **Beslut (ditt):** JPEG, HEIC, TIFF och DNG får märkningen inbäddad i själva filen, utöver sidecarn, eftersom Lightroom Classic inte läser sidecars för de formaten. Det ändrar originalfilerna i en mapp som öppnats utan import. Övriga RAW-format ändras aldrig.
- Samma fält som i sidecarn (betyg, etikett, text) skrivs med ExifTool när synken skriver sidecarn. ExifTool skriver via en temporär fil och rör inte bilddatan. Katalogen får filens nya storlek, tid och, för importerade filer, kontrollsumma, så att `verify` och nästa öppning av mappen inte ser filen som ändrad utifrån.
- **Testat:** `tests/xmp.rs` läser fälten direkt ur JPEG- och TIFF-filen, jämför pixlarna (JPEG) och ExifTools `ImageDataHash` (TIFF) före och efter, kontrollerar att omärkta bilder är orörda och att `verify` är grön. Kontrollerat på kopior av dina filer: iPhone-HEIC (pixlarna identiska), iPhone-DNG och Lightroom-DNG (`ImageDataHash` identisk, LibRaw avkodar dem som förut).
- **Luckor:**
  - Bara åt ena hållet: ändringar som Lightroom bäddar in i en JPEG hämtas inte in (sidecars hämtas in som förut).
  - Märkning som redan var synkad innan ändringen bäddas in först när bilden märks igen.
  - Förhandsvisningen räknas om efter varje ändring av en inbäddad fil, eftersom cachenyckeln följer filens innehåll.

### Konvertering till DNG (2026-11-26, `core/` och `app/`)
- **Varför:** mindre filer. Mätt på kopior av dina filer (förlustfri DNG med förhandsvisning i full storlek): Fuji X100S RAF 54–67 % av originalet, Canon 6D CR2 84–87 %, Canon 1Ds Mark II CR2 102 %. Sex filer gick från 157 MB till 111 MB.
- **Verktyg:** Adobe DNG Converter 19.0 (gratis, stängd källkod, installerad med winget), körs som eget program som FFmpeg och ExifTool. `FU_DNG_CONVERTER` pekar på en annan plats.
- **Flöde per fil** (`core/src/dng.rs`): XMP-synken körs först, eftersom konverteraren läser sidecarn och då tar med märkningen. Sedan konverteras filen (`-c -p2`) till en tillfällig mapp och kontrolleras mot originalet: bildstorlek (DNG:s `DefaultCropSize` mot originalets bildstorlek), kameramodell och tid enligt ExifTool, och att LibRaw kan öppna den. Därefter läggs DNG-filen där originalet låg, katalogens rad pekar om till den (samma id, så märkning och bedömning finns kvar), och originalet flyttas till `RAW-original/` i jobbet. Ingenting skrivs över och inga original tas bort.
- 100 % blir snabbare: förhandsvisningen i full storlek gör att L2-avkodningen inte behövs (8 ms mot cirka 2 s för Fuji).
- **Appen:** *Till DNG* öppnar en dialog med antal RAW-filer och total storlek, **Konvertera** och **Stoppa** (avbryter efter filen som håller på; resten lämnas orörda), förlopp fil för fil och sparat utrymme. Jobbet öppnas på nytt efteråt. Provat i appen på kopior: stopp efter 2 av 6, och Fuji + Canon 6D 55 → 38 MB. **Canon CR3 blev större** (107 → 124 MB för R5 och M6 II), eftersom CR3 redan är komprimerat och förhandsvisningen i full storlek tar plats; dialogen säger då *Blev större*. **CLI:** `fu dng <jobb> [filnamn]...`.
- **Testat:** `tests/dng.rs` mot en riktig RAW-fil (`FU_TEST_RAW`), i en mapp som öppnats utan import: märkningen ligger i DNG-filen och i katalogen, originalet ligger orört i `RAW-original`, nästa öppning hittar inget nytt och en andra körning gör inget. Kontrollerat i appen på kopior av två RAF och i CLI på kopior av tre RAF och tre CR2 (`verify` grön).
- **Luckor:**
  - Kamerans bildstil följer inte med i förhandsvisningen (Fujis filmsimuleringar blir Adobes tolkning), och tillverkarnas egna program kan inte läsa DNG.
  - Ingen journal: avbryts konverteringen mellan stegen ligger båda filerna kvar, och filen rapporteras som *finns redan* nästa gång och måste redas ut för hand.
  - XMP-synken i appen kan köra samtidigt som konverteringen.
  - Bara Windows-sökvägen till konverteraren.

### Snabbare 100 % för RAW (2026-11-26, `core/`)
- När man står på en RAW-bild i storbilden köas full upplösning (P1) direkt efter skärmbilden. Den avbryts om man bläddrar vidare innan den börjat. Efter cirka 2 s på en Fuji- eller äldre Canon-bild ligger 100 % i cachen och zoomen visas direkt. För RAW med stor inbäddad bild är det bara en kopia.
- Konverterade DNG-filer (förhandsvisning i full storlek) behöver ingen avkodning alls: 100 % på 8 ms.
- **Testat:** `tests/previews.rs` med en riktig RAW-fil (`FU_TEST_RAW`): efter `focus` ligger full upplösning i cachen.
- **Luckor:** zoomar man direkt efter bildbytet väntar man fortfarande på hela avkodningen. En avkodning som redan har börjat körs klart även om man bläddrar vidare och tar då en tråd i 1–2 s. Cropbox (avkoda bara det synliga området) är inte byggt; målet ≤ 0,5 s direkt vid zoom nås inte för ej konverterade filer.

### Sortering och molnfiler (2026-11-26, `core/` och `app/`)
- **Sortering** i verktygsraden: tid (standard), tid med nyast först, namn (siffror i rätt ordning, IMG_2 före IMG_10), betyg högst först och kamera. Lika värden står i tidsordning. Som filtret tillämpas sorteringen när den ändras, inte när en bild märks. *Visa alla bilder* behåller sorteringen.
- **Filer som bara finns i molnet** (OneDrive "endast online"; attributen Offline, Recall on open och Recall on data access) laddas aldrig ner i tysthet. Bara katalogpostens attribut läses. Öppningen av en mapp registrerar dem inte och appen säger hur många som inte visas. Importen hoppar över dem och skriver *N filer finns bara i molnet …* vid källan; nästa import tar med dem när de finns lokalt.
- **Testat:** `tests/import.rs` med attributet Offline (`attrib +O`): öppningen och importen hoppar över filen och importen rapporterar den. Sorteringen är provad i gränssnittet med en låtsad kärna.
- **Luckor:** bara Windows; iCloud på macOS känns inte igen. En fil som redan fanns i katalogen och sedan blir molnfil döljs (`missing`) tills den finns lokalt igen.

### Namn och ikon (2026-11-26, `app/`)
- Appen heter **Urval** i fönstertiteln, produktnamnet och installationsprogrammet. Interna namn byttes 2026-11-27 (se *Namnbytet i koden* i slutet).
- **Ikonen** var först V-märket på en marinblå ruta; den är ersatt av U-ikonen (se *Ny ikon* nedan). Ordmärkets SVG:er ligger kvar i `app/branding/`.
- **Provat ner till 16 px** på ljust och mörkt aktivitetsfält: V:et utan ruta fungerar bara mot ena bakgrunden (det ljusa försvinner mot ljust, det marinblå mot mörkt), och en ljus ruta flyter ihop med ljust aktivitetsfält; den marinblå rutan syns mot båda. Vid 16 och 24 px blir de små bildrutorna bruna fläckar, så `icon.ico` har en förenklad version (V och en ruta i tratten) i 16 och 24 px och hela märket från 32 px.
- **Lucka:** vid 32 px är de små rutorna fortfarande grova.
- **Ny ikon (2026-11-26):** U som bildtratt, med dina färdiga filer i `app/branding/programikoner/` (Windows-ICO 16–256 px med förenklad version i 16 och 24 px, macOS-ICNS, PNG, SVG). Ersätter V-ikonen ovan.
- **Startbild:** ett eget fönster utan ram med ordmärket på marinblått och en laddningsstapel. Huvudfönstret är dolt tills mappen är öppnad och visas ändå efter 15 s. Båda fönstren har bakgrundsfärg från början, så att ingen vit ruta syns innan sidan ritats. Uppmätt: marinblått efter 1,1 s, ordmärket efter 2,6 s, appen med 10 000 bilder efter 2,75 s.

### Mappväljare och filterrad (2026-11-26, `app/`)
- **Välj mapp…** öppnar Windows mappdialog (Tauris dialogtillägg, `tauri-plugin-dialog`, behörigheten `dialog:allow-open`), med den öppna mappen som start. Fältet för sökväg finns kvar.
- **Filterraden** ersätter rullistorna: flagga (vald, utan flagga, avvisad), betyg med ≥, = eller ≤ och fem stjärnor, färg (fem och *ingen*), typ (bilder, video) och skärpa (oskarp?, skarp), samt *Filter av*. Inget valt i en grupp = alla; flera val = något av dem.
- **Provat:** filterlogiken i gränssnittet med en låtsad kärna (varje grupp och kombination, ≥/=/≤, *Filter av*), och mappdialogen i den riktiga appen.
- **Zoom vid bläddring:** inzoomat (Z) stannar inzoomat när man bläddrar, med samma punkt i mitten räknat som andel av bilden, så att det fungerar mellan liggande och stående bilder. Den förra bilden ligger kvar tills nästa är laddad. Provat med låtsade bilder 4000×3000 och 3000×4500.

### Mätningar mot 7.1 (2026-11-26, Windows, samma dator som spiken)
Gjorda utan tangentbord och kortläsare: `cargo run --release --example bench -- <arbetsmapp> <raw med stor inbäddad bild> <raw som avkodas>` (jobb med 10 000 JPEG 160×120 öppnat utan import), appens start och minne med samma jobb, och import mot robocopy.

| Mätpunkt | Mål | Uppmätt | Läge |
|---|---|---|---|
| Massbetyg på 1 000 bilder, katalogen | ≤ 1 s | p95 31 ms | **klarar** |
| XMP-skrivning i bakgrunden | ≥ 50 filer/s | 112 filer/s (sidecar och inbäddat i JPEG). Först 34 filer/s; nu skrivs filer med samma ändring i ett ExifTool-anrop (100 åt gången), katalogen i en transaktion, och från 200 filer fördelas skrivningen på fyra ExifTool-processer. ExifTool tar själv cirka 8 ms per sidecar och 18 ms per JPEG här (realtidsskyddet på) | **klarar** |
| Zoom till 100 %, inbäddad bild i full storlek (Nikon D850, 8256×5504) | ≤ 80 ms p95 | p95 7 ms (utan cache, filen i OS-cachen) | **klarar** |
| Zoom till 100 %, RAW-avkodning | ≤ 1,5 s (45 MP) | Fuji X100S 16 MP: 1,55 s. Ingen 45 MP-provfil behöver avkodning: D850, R5, A7R V och X2D har stor inbäddad bild | **förhandsvisning direkt** (sedan 2026-11-26: skärmbilden visas i 100 %-storlek på rätt ställe och byts mot den avkodade när den är klar; att man drar under tiden behålls). Avkodningen når inte ≤ 1,5 s för stora filer: Hasselblad 100 MP 5–8 s plus cirka 2 s för kamerans färger; förberedd i bakgrunden när man stannar på bilden |
| Appstart med jobb på 10 000 bilder | ≤ 2 s varm, ≤ 4 s kall | **2026-12-03:** från start av programmet till första ritade miniatyren 1,5–1,9 s med varm cache (`bench/perf.ps1 -WarmCache`), 2,3–2,8 s med tom förhandsvisningscache. Först 2,35–2,7 s varm: att öppna mappen skrev om tillståndet för alla 10 000 bilder och frågade efter storlek och tid fil för fil (1,1 s); nu skrivs bara ändrade rader och mapplistningens uppgifter används (0,09 s). Kall start efter omstart är inte mätt; första starten efter ett nytt bygge tog 15 s (Windows kontrollerar den nya programfilen) | **klarar varm**; kall efter omstart återstår |
| Rullning i rutnät med 10 000 bilder | 60 fps, ≤ 2 % tappade | **2026-12-03:** 240 bildrutor på 4 s med 40 px per bildruta, 0 tappade (över 25 ms), p95 17 ms, två körningar (`bench/perf.ps1 -Measure grid`) | **klarar** |
| Bildbyte i storbild, ingen import | ≤ 50 ms p95 varm, ≤ 250 ms kall | **2026-12-03**, 247 riktiga RAW/HEIC, 240 byten med 150 ms mellanrum, mätt från tangenthändelsen till att den nya bilden är avkodad och ritad: samma bilder igen p95 18 ms (max 61); tom cache p95 326 ms (p50 10, max 1,5 s). Strängare än spikens Event Timing (som mäter till nästa bildruta) och utan OS:ets tangentfördröjning | **klarar varm; kall klarar inte**. Orsak: med tom cache hinner förladdningen inte skapa skärmbilden för långsamma filer (DNG, RAW som avkodas) på 150 ms. Åtgärd: efter import och öppning skapas skärmbilderna redan i bakgrunden, så tom cache gäller bara första minuterna; mät med riktiga tangenter (`bench/keys.ps1`) när datorn inte används |
| Bildbyte medan 2 kort importeras | ≤ 100 ms p95 varm, ≤ 400 ms kall | **2026-12-03**, samma mätning under import från två källmappar på samma SSD (hårda länkar till de 247 testbilderna, 6,1 GB): tom cache p95 203 ms, samma bilder igen p95 25 ms. Importen blev klar innan mätningen, så bara första delen gick under import; enstaka toppar på 6,4 s (tom cache) och 1,4 s (varm) | **klarar**, med reservation: riktiga kort och toppar under import behöver provas |
| Minne, jobb på 10 000 bilder | ≤ 2 GB | 280–296 MB för appen och dess WebView2-processer | **klarar** |
| Import mot referenskopiering | ≥ 90 % av robocopy `/J` | 81–88 MB/s mot robocopy 113–195 MB/s (42–78 %), en källa och mål på samma SSD, 1,2 GB | **osäkert**; behöver kort och separat destination |

**Mätt utan tangentbord (2026-12-03):** `app/bench/perf.ps1` startar appen med `--bench grid|loupe`; appen rullar och byter bild själv, sparar rapporten i `app/reports/` och avslutar. Cachen är tom vid varje körning, eller delad mellan körningar med `-WarmCache`, och `-ImportFrom`/`-ImportTo` kör `fu import` under tiden.

**Kvar att mäta (kräver dig):** tid till första bild från ett isatt kort, import från två riktiga kort mot robocopy (källa och mål på olika enheter), kall start efter omstart och bildbyte med riktiga tangenttryck (`app/bench/keys.ps1` skickar riktiga tangenttryck och får inte köras medan datorn används).

### Kamerans färger i RAW-avkodad 100 % (2026-11-26, `core/src/look.rs`)
- LibRaw ger en neutral tolkning utan kameraprofil, tonkurva eller filmsimulering, så 100 % såg platt ut jämfört med förhandsvisningen. Tillverkarnas profiler finns inte att få, men varje RAW-fil har looken i sin inbäddade bild (kamerans JPEG, eller Lightroms tolkning i en DNG därifrån).
- 100 % räknar därför fram en 3D-LUT (17³) från den avkodade bilden nedskalad till den inbäddade bildens storlek (cirka 256 px) och lägger den på hela den avkodade bilden med trilinjär interpolation. Bildpunkter vid kanter räknas inte (en liten förskjutning mellan bilderna gav annars mörka prickar runt lampor), och tabellen jämnas ut lätt. Har bilderna olika format (annan beskärning) används den neutrala tolkningen.
- Följer med: tonkurva, mättnad, vitbalans, svartvita filmsimuleringar och Lightroom-justeringar i en DNG. Följer inte med: brusreducering och skärpning, så 100 % visar filens eget brus.
- **Kryssrutan *Kamerans färger i 100 %*** (sedan 2026-11-26 under Inställningar > RAW; på från början, sparas mellan körningar) slår av matchningen och visar LibRaws neutrala tolkning; märket säger *kamerans färger* eller *neutrala färger*. De två varianterna har egna cachenycklar, och inställningen läses när bilden begärs, så att nyckel och innehåll hör ihop. Provat i appen åt båda hållen.
- Skärpebedömningen använder den neutrala tolkningen som förut.
- **JPEG-export från RAW (2026-11-26)** får också kamerans färger när kryssrutan (nu *Kamerans färger för RAW*) är ibockad: avkodningen sker utan JPEG emellan, färgtabellen läggs på och bilden skalas ner (medelvärde över rutor) innan den kodas en gång. *Full storlek* betyder nu full upplösning: den inbäddade bilden används bara om den är minst 90 % av sensorns långsida, som i 100 %. Tidigare gav Olympus 3200 px (sensorn 5240), PEN-F 3200 (10388) och Hasselblad 3888 (11664). Provat: fem RAW-filer i full storlek på 20 s, Fuji svartvit och Canon med kvällsljuset som i förhandsvisningen.
- **Testat:** enhetstester i `look.rs` (inlärd S-kurva och mättnad på 1000×750 från 200×150 med medelfel under 3 av 255, svartvit förebild ger svartvitt, annat format lämnas orört). Jämfört på din Lightroom-DNG, Fuji med svartvit filmsimulering och Canon 1Ds II. Tar 0,4–0,8 s extra ovanpå avkodningen.

### Status steg 11 – OneDrive (2026-11-26, `core/` och `app/`)
- **Microsoft Graph** (`core/src/onedrive.rs`) som mottagare och källa, med samma `Remote`-gränssnitt som de andra molntjänsterna. Filer adresseras med sökväg (`/me/drive/root:/a/b:`), där varje del procentkodas (mellanslag, å, #, : …). En uppladdning skapar mapparna; `?@microsoft.graph.conflictBehavior=fail` gör att en befintlig fil aldrig skrivs över (omsändning tar bort först, som för Box). Nedladdningen följer Graphs omdirigering. Delningslänken är en länk för alla (`createLink`, `view`, `anonymous`).
- **Inloggning** i webbläsaren med PKCE och appens program-id, utan klienthemlighet (skrivbordsapp), mot `login.microsoftonline.com/common`, behörigheten `Files.ReadWrite offline_access`. Microsoft byter refresh-token vid varje förnyelse; den nya sparas i nyckelringen innan den används, under ett lås, så att samtidiga sändningar inte förnyar med samma token.
- **Kräver dig:** en appregistrering i Microsoft Entra (se `app/README.md`). Urval är inte provat mot Microsofts riktiga tjänst.
- **Testat:** `tests/onedrive.rs` mot en lokal server som svarar som Graph och inloggningen: PKCE, leverans av tre bilder genom kön med en förnyelse som sparas, omsändning som ersätter, delningslänk, import med sidbläddring (`@odata.nextLink`), en mapp med mellanslag, å och #, och en utgången inloggning.
- **Luckor:** filer över 250 MB (video) kräver en uppladdningssession, som inte är byggd; SharePoint-bibliotek är inte med.

**Projektets placering:** det privata GitHub-repot **Urval** med `core/`, `app/` och `spike/`, lokalt i `C:\dev\urval`, utanför OneDrive. Rusts `target`-mappar och katalogens WAL-filer fungerar dåligt med molnsynk.

---

### Status ansiktsförslag (2026-12-07, `core/` och `app/`)

- Ingår i det enda bygget (Cargo-flaggan `faces` är påslagen som standard) och är avstängd tills användaren svarar ja på frågan i appen. Modellerna följer med installationsprogrammet (`app/package.ps1` kopierar dem från `URVAL_FACE_MODELS`). Utseendeläget (`editor.js`) är ett eget verktyg bakom flaggan `editor` (`package.ps1 -Editor`) och publiceras aldrig.
- Avtrycksmodellen byttes 2026-12-09 från SFace till AuraFace (`glintr100.onnx`, Apache 2.0, 249 MB; detektorn är kvar YuNet). Mätt på ett eget material med några tusen namngivna ansikten: vid samma felandel känner AuraFace igen 6–7 procentenheter fler ur minnet. Med de valda gränserna, jämfört med förut: ungefär lika många igenkända ur minnet (71 %), fel förslag 3,6 % mot 6,3 %, fel ansikten i onamngivna grupper 8 % mot 26 %, utan grupp 19 % mot 17 %. Nya gränser: säker ≥ 13,4 (avtryckets längd), samma person 0,35, osäkert ansikte 0,44. Gamla avtryck räknas om ur de sparade utsnitten, så namnen behålls; de jämförs aldrig med nya. Övriga InsightFace-modeller används inte: deras licens tillåter bara forskning.
- Hittar och grupperar ansikten inom ett jobb; bekräftade namn skrivs i `PersonInImage`. Avtrycken ligger utanför jobbmappen.
- Igenkänning mellan mappar och automatisk analys byggda 2026-12-08, med Glöm person. Kvar: ansiktsrutor i XMP. Design: `docs/superpowers/specs/2026-12-07-ansiktsforslag-design.md`.

### Status bildregistret, etapp 1 (2026-12-08, `core/` och `app/`)

- En egen SQLite i `%USERPROFILE%\Urval-register` (`FU_REGISTER`) med metadatan från katalog, XMP-filer och inbäddat. Bildmapparna läses bara. Överskrivna värden sparas i en historik.
- Öppnade mappar läggs till av sig själva; fler kan pekas ut med undermappar. Verktyg → Bildregistret.
- Molnkopia i en vald synkmapp: daterad databas per dator (30 sparas), textfil med en JSON-rad per bild och inställningarna. Skrivs när något ändrats, högst var tionde minut, och vid start. Återställning ersätter registret (det gamla läggs åt sidan).
- Kvar: etapp 2 (förhandsvisningar, sökvy, länkar till originalen) och etapp 3 (ansiktsdata). Design: `docs/superpowers/specs/2026-12-07-bildregister-design.md`.

## 11. Öppna frågor som påverkar prioriteringen

1. **Licens (A1):** Ska appen kunna distribueras med stängd källkod, eller räcker privat bruk eller öppen källkod? Det avgör ExifTool eller Exiv2 och vilken FFmpeg-build som används.
2. **Kameror (A2):** Vilka kamerahus och vilka RAW-format använder du? Det avgör testmaterialet till spik R2.
3. **Nästa program (A3):** Vilket program öppnar urvalet efteråt? Det avgör XMP-konventionerna.

### Inställningar, teman och hjälp (2026-11-26)
- **Inställningar** (knapp längst till höger) samlar det som tidigare låg i verktygsraden: *Utseende* (Mörkt, Ljust i Windows 11:s ljusgrå, eller Följ Windows via `prefers-color-scheme`; titelraden följer med via `setTheme`), *RAW* (Kamerans färger för RAW) och *DNG* (förhandsvisning i full storlek `-p2` eller mellanstor `-p1`, förlustfri eller förlustig `-lossy`; `dng::Options`). Valen sparas i webbvyns localStorage. Alla färger är CSS-variabler i `style.css`.
- **Verktygsraden** har tre grupper: mapp (fält + Välj mapp; knappen Öppna togs bort, Enter öppnar), märkning (Välj, Avvisa) och verktyg till höger. Sök och Sortera ligger i filterraden, och filterikonerna är SVG.
- **Kom igång** visas där rutnätet är när ingen mapp med bilder är öppen (tre steg). **Hjälpen** (F1, ?, eller tangentraden i statusfältet) visar samma steg och alla kortkommandon.

### Namnbytet i koden (2026-11-27)
- Kärnan heter `urval-core` (`urval_core`), appen `urval.exe` och app-id `se.urval.app`. Jobbets katalogmapp heter `.urval`, programmets mappar `%APPDATA%\se.urval.app` (profiler, mottagare) och `%LOCALAPPDATA%\se.urval.app` (cache, utkorg, webbvyns data), och nyckelringen `Urval`. Mapparna kan inte heta `Urval`, eftersom installationen ligger i `%LOCALAPPDATA%\Urval`.
- **Flytt från Fotourval** (`core/src/legacy.rs`): `db::open` flyttar ett jobbs `.fotourval` till `.urval`. Appen flyttar vid start `Fotourval` och `se.fotourval.app` under `%APPDATA%` och `%LOCALAPPDATA%` till `se.urval.app`, innan webbvyn skapas. En hemlighet som bara finns under `Fotourval` i nyckelringen flyttas första gången den läses. Allt flyttas bara när det nya saknas; det som inte kan flyttas ligger kvar. Kommandot `fu` flyttar inte programmets mappar, så att en äldre installation inte tappar sina data av ett test.
- Den gamla installationen (app-id `se.fotourval.app`) är ett eget program för Windows och avinstalleras för hand en gång.

### Funktioner från Photo Mechanic (2026-11-27)
Jämförelsen med Photo Mechanic 6 (camerabits.com, funktionssidan och listan över kortkommandon för Windows) gav nio tillägg. E-post, webbgallerier, utskrivna kontaktark och bränning till skiva är medvetet utelämnade.
- **Kortkommandon som Photo Mechanic** (`app/ui/app.js`, `ACTIONS`): mellanslag eller Ctrl+R storbild, Esc tillbaka, T välj (tagg) av/på, +/- välj/ta bort i rutnätet och zooma i storbilden, Alt+1–5 och 1–5 betyg, Alt+0/0 tar bort, Ctrl+1–5 färg (röd, gul, grön, blå, lila), Ctrl+0 tar bort färgen, Z eller * 100 %, I metadata, M/Enter/Ctrl+M byt namn, U/Ctrl+U/Ctrl+Alt+X exportera och skicka, Ctrl+O öppna, Ctrl+F sök, Ctrl+Shift+F sök och ersätt, Ctrl+A/Ctrl+D/Ctrl+Shift+O markera alla/inga/invertera, Ctrl+T markera valda, Ctrl+Shift+1–5 markera färg, Alt+Shift+1–5/6/0 markera betyg, W/D lägg till/ta bort ur markeringen, F1–F4 visa alla/markerade/valda/ej valda, F5 läs om, F helskärm, Ctrl+Alt+G live, Ctrl+Alt+C kodersättningar, Ctrl+, inställningar. Urvals egna: X avvisa av/på, ? hjälp. U betyder nu exportera (som i Photo Mechanic), inte "ta bort flagga"; T och X växlar. Siffror läses från tangentens plats, så Alt+Shift+1 fungerar på svenskt tangentbord.
- **Egna kortkommandon**: i hjälpen (?) har varje åtgärd en Ändra-knapp; nästa tangent blir den nya, och används den redan i samma läge tas den bort där. *Som Photo Mechanic* återställer. Sparas i webbvyns localStorage (`keys`).
- **Jämför två bilder** (2-up): V ovanför varandra, H bredvid varandra, O en bild, Tab byter aktiv bild (pilarna och märkningen gäller den), G eller / byter plats. Storbild med två markerade bilder i rutnätet jämför dem direkt. shortcut: ingen 100 % och ingen länkad zoom i jämförelsen.
- **Kodersättningar** (`core/src/codes.rs`): `\kod\` byts mot kodens text när ett fält sparas (också i Live-stämpeln). Listan ligger i `%APPDATA%\se.urval.app\kodersättningar.txt`, en kod per rad med tabb eller `=`; Photo Mechanics kodfiler läses in som de är (UTF-16, UTF-8 eller Latin-1). Okända koder lämnas orörda. shortcut: bara första textkolumnen (inte `\kod#2\`).
- **Fler variabler i mallar**: `{iso}`, `{bländare}` (f/2.8), `{slutartid}` (1/500), `{brännvidd}` (70 mm), `{objektiv}` och `{serienummer}`. Exponeringen läses ur EXIF när en mall använder den, för RAF och CR3 ur LibRaw (`meta::shooting`, `rawmeta.c`).
- **Sök och ersätt** (`query::replace_text`): i alla textfält eller ett, på markerade eller visade bilder, med eller utan hänsyn till versaler; ändrade bilder synkas till XMP.
- **Andra kopia vid import** (`import::mirror`, `fu import … --backup <mapp>`): efter importen kopieras varje importerad fil till samma plats under säkerhetskopians mapp, verifierad mot importens kontrollsumma. Kan köras om; det som redan finns hoppas över och ingenting skrivs över. Appen har ingen importdialog än, så det här finns bara i kommandot `fu`.
- **Vattenmärke** (`core/src/watermark.rs`): en PNG läggs i ett hörn eller i mitten, med bredd i procent av bilden och täckning, på JPEG från export och sändning när *Vattenmärke* är ibockat i exportdialogen, i en mottagarprofil (`"watermark": true`) eller med `--watermark` i `fu export`. Inställningen ligger i `%APPDATA%\se.urval.app\vattenmärke.json`. PNG läses med `png`-craten (nytt beroende, ren Rust).
- **GPS från spårlogg** (`core/src/geo.rs`, knappen GPS… i metadatapanelen): GPX-punkter (UTC) matchas mot tagningstiden med kamerans tidszon och klockkorrigering; mellan två punkter som ligger högst den valda gränsen isär interpoleras positionen, annars används närmaste punkt inom gränsen. Positionen sparas i fälten `gps_lat`/`gps_lon` (XMP-exif:GPSLatitude/Longitude). Ortnamn (stad, region, land, landskod) hämtas från OpenStreetMap (Nominatim, högst ett anrop i sekunden, ett per kilometer) och fyller bara tomma fält. shortcut: positionen skrivs bara som XMP, inte som EXIF-GPS, vid leverans.
- **AI-träning (IPTC PLUS Data Mining)**: fältet `data_mining` med Photo Mechanics och IPTC:s värden (t.ex. *Förbjuden för AI-träning* = `DMI-PROHIBITED-AIMLTRAINING`), valbart i metadatapanelen och i mallar som `{datautvinning}`.
