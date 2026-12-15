# Urval – appen (steg 3–12)

Det här är en Tauri 2-app ovanpå `../core`. Gränssnittet ligger i `ui/` och är skrivet i ren HTML, CSS och JS. Allt tungt arbete görs i kärnan.

## Bygga och köra
```powershell
cd src-tauri; cargo build --release
.\target\release\urval.exe "D:\Jobb\2026-06-14"            # öppnar jobbet i rutnätet
.\target\release\urval.exe "D:\Jobb\2026-06-14" --loupe    # direkt i storbild
```
En vanlig mapp öppnas där den ligger. Bilderna i hela mappträdet visas i samma vy, och varje mapp som innehåller bilder har sin egen `.urval` med märkning och metadata. Öppna en undermapp separat för att avgränsa vyn till den delen av trädet. Vid export från flera bildmappar behålls deras relativa mappstruktur i leveransen. Öppna en enskild bildmapp för namnbyte och Live. Jobb som importerats med `fu import` (se `core`) öppnas med sin befintliga katalog. Bygget kräver samma vcpkg-LibRaw som kärnan.

Urval startar i rutnätet för den senaste mappen. Välj **Arkiv → Importera…** eller sätt i ett minneskort med en DCIM-mapp. I dialogen väljer du en eller flera källor, jobbnamn, filnamnsmall och målmapp. Standardmallen `{jobb}-{datum:YYMMDD}-{löpnr:3}` ger till exempel `Konsert-261203-001.NEF` och behåller den ursprungliga filändelsen. När kopieringen är verifierad öppnas målmappen med alla bilder synliga.

**Verktyg → Hitta dubbletter…** söker bland bilder i hela det öppna mappträdet. Välj exakt filinnehåll, samma EXIF för tagningen med olika filstorlek eller visuell likhet. Träffarna kan visas i rutnätet för granskning. Dubblettsökningen ändrar inga original.

## Namn, ikon och startbild
Appen heter Urval. Programikonerna (U som bildtratt) ligger färdiga i `branding/programikoner/`: `Windows/Urval.ico` (16–256 px, förenklad i 16 och 24 px), `macOS/Urval.icns`, PNG och SVG-original. De är kopierade till `src-tauri/icons/`; övriga storlekar där kommer från `npx tauri icon branding/programikoner/PNG/urval-1024.png`. Ordmärket ligger i `branding/`.

Installationsguiden (på svenska) har ikonen och URVAL på marinblått i sidofältet (`src-tauri/installer/sidebar.bmp`) och ikonen i sidhuvudet (`header.bmp`), ritade i 150 % så att de är skarpa på skärmar med 150 % skalning. Startbildens ordbild (`ui/splash-urval.png`) och installationsbilderna ritas med `branding/rita-grafik.ps1`, som kräver Proxima Nova Extra Bold (Adobe Fonts) och ritar texten med WPF.

Vid start visas en startbild (`ui/splash.html`, U-ikonen och URVAL på marinblått) i ett eget fönster utan ram. Huvudfönstret visas när gränssnittet är redo (`app_ready`), och en laddningsindikator visas när en mapp öppnas.

Filnamnet visas under varje miniatyr och i zoomläget. **Markera alla** (Ctrl+A) väljer bilderna som visas efter filtrering. **Högerklick** på en bild i rutnätet (eller menytangenten / Skift+F10) öppnar en snabbmeny för de markerade bilderna: välj, avvisa, ta bort flagga, exportera, säkerhetskopiera original, sociala medier, skicka till mottagare, konvertera RAW till DNG och flytta till Papperskorgen (de markeras då som avvisade och du får bekräfta först). **Delete** och **Radera avvisade…** ber om bekräftelse och flyttar avvisade bilder från den öppna mappen och dess undermappar till Papperskorgen i Windows, med tillhörande RAW/JPEG och sidofiler.

## Installationsprogram (Windows)
```powershell
.\package.ps1
```
Vid ett lyckat bygge höjer skriptet patchnumret i `src-tauri/tauri.conf.json`. Startbilden och installationsfilen använder samma versionsnummer.

Skriptet kopierar ExifTool från den lokala installationen (eller `FU_EXIFTOOL`) till `src-tauri/resources/exiftool`, som inte versionshanteras. Sedan bygger det ett NSIS-installationsprogram med `tauri.bundle.conf.json` och lägger det i `src-tauri/target/release/bundle/nsis/`. Installationen sker per användare och behöver inte administratörsrättigheter. ExifTool följer med (med sina licenser), och appen pekar `FU_EXIFTOOL` på den inbyggda kopian vid start. Installationsprogrammet är inte kodsignerat, så Windows SmartScreen varnar vid första körningen.

## Tangenter
Standardinställningar. Hjälp visar de kortkommandon som gäller just nu.

| Tangent | Gör |
|---|---|
| ← → (↑ ↓ i rutnätet) | bläddra; med Shift utökas markeringen |
| Mellanslag eller Ctrl+R / Esc | storbild / tillbaka till rutnätet (även **◀ Rutnät** eller dubbelklick i storbilden). Vid 100 % går Esc först ur zoomläget. I storbilden går ← → runt |
| Z | 100 % (för RAW som avkodas visas förhandsvisningen direkt i 100 %-storlek och byts när den skarpa bilden är klar; flytta bilden genom att klicka och dra eller skrolla; bläddring med ← → stannar inzoomad på samma ställe i nästa bild, räknat som andel av bilden): kamerans inbäddade bild i full storlek, eller RAW-avkodad när den inbäddade är under 3000 px (Fuji, äldre Canon, cirka 2 s). Märket visar källa och upplösning |
| 1–5, 0 | betyg, nollställ |
| Ctrl+1–5 | röd, gul, grön, blå, lila (samma färg igen tar bort den) |
| T / X | växla flaggan vald eller avvisad (även knapparna **Välj** och **Avvisa**) |
| Ctrl+A, Ctrl-klick, Shift-klick | flerval i rutnätet; märkning gäller alla markerade |
| I i rutnätet | information på miniatyrerna, som i Lightroom: filnamn → filnamn och detaljer (datum och tid, kamera, filtyper och filstorlek) → ingen; valet sparas |
| I i storbild, Skift+I | metadatapanelen: bildtext, nyckelord, kreatör, upphovsrätt och de fällbara nyhetsfälten (gäller alla markerade; ett värde med `{ }` är en mall per bild), konflikter och all EXIF/IPTC/XMP med filter |
| Ctrl+F | sök i namn, kamera, bildtext, nyckelord och kreatör |
| Skift+F2 | visa bara de markerade bilderna |
| F2 | byt namn: mall, förhandsgranskning av alla nya namn och problem, Ctrl+Enter kör, *Ångra senaste namnbyte* |
| Ctrl+I eller Ctrl+Skift+I | öppna importdialogen |
| Ctrl+E eller Ctrl+Skift+E | exportera markerade, den aktiva bilden i storbild eller alla som visas. Välj JPEG i vald storlek eller originalfiler. *Mottagare* väljer en profil (t.ex. Getty) som sätter format och storlek och kontrollerar varje bild före leverans |
| F9 | spara mätrapport (Event Timing) i `reports/` |

**Filterraden** under verktygsraden visar bara bilder som matchar och ändrar inga bilder: flagga (vald, utan flagga, avvisad), betyg (≥, = eller ≤ ett antal stjärnor; samma stjärna igen tar bort filtret), färg (fem färger och *ingen färg*), typ (bilder, video) och skärpa (oskarp?, skarp). Flera val i samma grupp betyder något av dem; inget valt betyder alla. *Filter av* tar bort alla filter och sökningen. *Sortera* ordnar efter tid, namn, betyg eller kamera. **Välj mapp…** öppnar Utforskarens mappdialog; fältet går också att klistra in en sökväg i. Filer som bara finns i molnet (OneDrive) laddas inte ner; appen säger hur många som inte visas. RAW+JPEG visas som en bild (kamerans JPEG), och märkning och text gäller båda filerna. Filtret tillämpas när det ändras, inte när en bild märks, så en bild man just avvisat försvinner inte under markören. Visar filtret inga bilder står det så, med knappen *Visa alla bilder*.

## Video
Video spelas i storbilden via Tauris asset-protokoll, som stöder `Range` och därmed spolning. Bara jobbmappen och proxymappen är tillåtna. Om WebView inte kan spela klippet skapas en H.264-proxy automatiskt, och märket säger det: *Uppspelningskopia (H.264) · originalet är mpeg2video*. Mellanslag startar och pausar. Rutnätet visar ▶ och längden.

`bench/video-matrix.ps1` mäter vilka kombinationer av container och kodek som spelas direkt i appens WebView. Skriptet skapar 22 testklipp med ffmpeg, spelar dem i appen (`--video-matrix`) och provar proxyn för de klipp som misslyckas. Resultatet hamnar i `reports/video-matrix-<os>.json`, och tabellen för Windows finns i `docs/SPEC.md`.

## Metadata och XMP
- En tråd synkar XMP var 2:a sekund (`xmp::sync` i core). JPEG, HEIC, TIFF och DNG får dessutom märkningen inbäddad i själva filen (bilddatan rörs inte), eftersom Lightroom Classic inte läser sidecars för dem. Övriga RAW-filer ändras aldrig. Statusraden visar *XMP: sparat*, *n väntar*, *n konflikter* eller *fel*. Klick på statusen går till första bilden med konflikt.
- Ändringar från andra program hämtas in och syns i appen inom några sekunder. När samma fält ändrats på båda sidor visas en gul konfliktruta i panelen med **Behåll Urvals** och **Ta filens**, och bilden märks *⚠ konflikt* i rutnätet.
- **Kameror** i verktygsraden: klockkorrigering per kamerahus i sekunder. Den ändrar bara ordningen i jobbet, aldrig filerna.

## Mottagarprofiler
Profilerna ligger som JSON-filer i `%APPDATA%\se.urval.app\profiles`. Getty och Nyhetsbyrå (AP-stil) skrivs dit första gången exportdialogen öppnas. En kopia av en fil med nytt `name` blir en ny profil. Fälten beskrivs i `core/src/profile.rs`. Fasta värden, bildtextformeln och en rättelse gäller bara de levererade kopiorna, aldrig katalogen. Fel i kontrollen (röda) stoppar exporten och varningar (gula) visas bara.

Vid export till **Mapp på datorn** kan **Snabbinställning för sociala medier** välja exempelvis Facebook, Instagram eller X. Dialogen visar vilka kopior som beskärs centrerat och vilken filgräns som gäller. Urval sänker JPEG-kvaliteten vid behov för att hålla varje bild under gränsen. Kopiorna exporteras utan bildmetadata och kan få vattenmärke. För placeringar med fasta mått förstoras mindre bilder vid behov. Mått, gränser och källor finns i `core/src/social.rs`.

## Sändning till server
- **Mottagare** (knappen i exportdialogen eller i *Sändning*): FTP, FTPS, SFTP, SCP, S3 (AWS, R2, B2, Wasabi) eller WebDAV (Nextcloud, ownCloud) med server, katalog (får vara en mall, t.ex. `/inkommande/{jobb}`) och standardprofil. Fälten följer protokollet; för S3 anges adress, bucket, region och åtkomstnyckel. Lösenordet eller den hemliga nyckeln sparas i Windows Autentiseringshanteraren.
- **Google Drive:** välj protokollet Google Drive, ange klientfilen som du laddat ner från Google Cloud Console (OAuth-klient av typen Desktop app, behörigheten `drive.file`) och tryck *Logga in hos Google…*. Inloggningen sker i webbläsaren och sparas i nyckelringen. I *Sändning* ger *Delningslänk…* en länk till mappen som alla med länken kan se.
- **Dropbox och Box:** välj protokollet, ange appnyckeln (Dropbox) eller klient-id och klienthemlighet (Box) och tryck *Logga in hos …*. Omdirigeringen `http://localhost:53682/callback` ska vara registrerad i appen hos tjänsten. Delningslänken fungerar som för Drive.
- **OneDrive:** registrera en app i Microsoft Entra (Appregistreringar → Ny registrering, kontotyp *personliga konton och organisationskonton*, plattformen *Mobil- och skrivbordsprogram* med omdirigeringen `http://localhost:53682/callback`, API-behörigheten Microsoft Graph *Files.ReadWrite*). Välj protokollet OneDrive, ange appens program-id (Application ID) och tryck *Logga in hos Microsoft…*. Ingen klienthemlighet behövs.
- **Skicka:** välj mottagaren under *Leverera till* i exportdialogen (Ctrl+E som standard). Filerna förbereds med profilen och läggs i kön, och appen skickar dem i bakgrunden så länge jobbet är öppet. Bilder som redan skickats dit hoppas över, utom med *Skicka igen*.
- **Sändning** i statusraden visar kön och historiken: status per bild, fel och nästa försök. *Försök igen nu* prövar direkt. En ny SSH-server visar sitt fingeravtryck, och inget skickas förrän du har valt *Lita på servern*.
- **Prova lokalt:** `cargo run --example ftpserver -- 2121 C:\temp\ftp` i `core/` startar en FTP-server som tar emot alla användare.

## Live från kameran
- **Verktyg → Live**. Ange port, användare och lösenord (lösenordet sparas i nyckelringen) och tryck *Starta*. Dialogen visar datorns adress att skriva in i kamerans FTP-inställning, med passivt läge.
- Bilderna kommer in i jobbet med samma verifiering som från ett kort och syns i rutnätet inom några sekunder. En avbruten överföring tas inte in; kameran skickar om den.
- **Stämpel:** fotograf, upphovsrätt, credit, stad, land och bildtext fylls i på varje mottagen bild om fälten är tomma.
- **Vidaresänd:** valda bilder (och/eller ett minsta betyg) med bildtext köas automatiskt till en mottagare. Om mottagarprofilen saknar uppgifter väntar bilden, och statusraden visar hur många som väntar.
- Windows frågar om brandväggen första gången appen tar emot.

## DNG
- **Till DNG** i verktygsraden öppnar en dialog som visar hur många RAW-filer och hur stora de är. **Konvertera** startar, förloppet visar fil för fil och hur mycket som sparats (eller om filerna blev större), och **Stoppa** avbryter efter filen som håller på. Konverteringen gäller RAW-filerna för markerade bilder (eller alla som visas), med Adobe DNG Converter, förlustfritt och med förhandsvisning i full storlek. Varje DNG-fil kontrolleras mot originalet innan den används, märkningen följer med, och originalen flyttas till `RAW-original` i jobbet. Inga original tas bort.
- Kräver Adobe DNG Converter: `winget install --id Adobe.DNGConverter`.

## Ansiktsförslag
Appen föreslår namn på personer i bilderna. Funktionen är avstängd tills du svarar ja på frågan i appen, och den är avsedd för egna privata bilder. Stäng av den för kunduppdrag.
- Ansikten hittas med YuNet och känns igen med AuraFace. Avtrycken är biometriska uppgifter och sparas bara på den här datorn, utanför jobbmappen och utanför bildfilerna. **Glöm personen** tar bort en persons avtryck, och att stänga av funktionen raderar mappens avtryck.
- Inget namn skrivs i en bild förrän du namnger en grupp.
- Modellerna ligger inte i git. `package.ps1` kopierar dem från `URVAL_FACE_MODELS` (annars `C:\dev\urval-modeller`) och kontrollerar deras SHA-256. Licenstexten för AuraFace (Apache 2.0) följer med.
- Utan modellerna går appen att bygga och köra, men ansiktsförslagen visar ett fel. `cargo test` hoppar över modelltesterna när `URVAL_FACE_MODELS` saknas.

## Skärpebedömning
- **Skärpa** i statusraden slår på bedömningen för jobbet. Bilderna bedöms i bakgrunden med lägsta prioritet, så att bläddringen aldrig blir långsammare, och statusraden visar hur många som är kvar och hur många som är att granska.
- Filtret **Skärpa → Att granska** visar flaggade bilder. Rutnätet märker dem *oskarp?*, och storbilden visar en streckad ruta runt den skarpaste regionen med säkerhet och förklaring.
- Bedömningen ändrar aldrig betyg, val eller avvisning. Kort skärpedjup och panorering med skarpt motiv flaggas inte; en lång slutartid sänker säkerheten.
- `fu sharpness <jobb> --on --run` bedömer från kommandoraden och visar hur stor andel av dina valda bilder som flaggades.

## Skärmbildstester
`bench/shot.ps1 -Job <jobb> -Out <mapp> -Click "live-open,wait:1500,live-toggle" -Steps @('bild=!Start-Sleep 3')` låter appen själv trycka på knappar (efter id) och tar skärmbilder utan riktiga mus- eller tangenttryck. Tangentsteg skickas bara när appen har fokus.

## Hur bilderna levereras
Bilderna hämtas via protokollet `fu://` (på Windows `http://fu.localhost`) som `/t|s|f/<id>?p=<prioritet>`. Rutnätet använder T med P2 och storbilden S med P0 för aktuell bild och P1 för tre bilder framåt och en bakåt. Vid varje bildbyte avbryter `focus` köade P0/P1 för bilder man har lämnat, och varje avbruten begäran får ett svar, så att inga bilder blir hängande.

## Mätning
- `bench/keys.ps1 -Job <jobb> -Cache <mapp>` skickar 240 riktiga piltryck i storbild och sparar p50/p95/p99. En tom cache-mapp ger kall cache.
- `bench/shot.ps1 -Job <jobb> -Out <mapp>` tar skärmbilder av bara appens fönster efter en följd av tangenter.

## Kända luckor
- RAW-avkodad 100 % får kamerans färger (looken i den inbäddade bilden: bildstil, filmsimulering, Lightroom-justeringar i DNG), men inte dess brusreducering. JPEG-exporten från RAW får samma färger. Kryssrutan **Kamerans färger för RAW** slår av det för både 100 % och export och ger den neutrala tolkningen. RAW-avkodningen (L2) avkodar hela bilden. Den startar när man stannar på bilden, så efter cirka 2 s visas 100 % direkt; zoomar man genast får man vänta lika länge. DNG med förhandsvisning i full storlek behöver ingen avkodning. Kamerans bildstil (t.ex. svartvit filmsimulering) följer inte med i den avkodade bilden.
- Zoomen centrerar och följer inte fokuspunkten. Panorering sker med rullningslisterna.
- Dialogen för kameror och klockkorrigering är inte kontrollerad visuellt; klockkorrigeringen i sig är testad i core.
