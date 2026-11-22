# fotourval-core

Kärnan i Fotourval: katalog, import, förhandsvisningar, metadata, namnbyte och export (steg 1, 2, 4, 5 och 6 i [docs/SPEC.md](../docs/SPEC.md)). Gränssnittet finns i `../app`.

## Kommandon
```powershell
cargo build --release
.\target\release\fu.exe import D:\Jobb\2026-06-14 E:\ F:\    # två kort parallellt, en tråd per källa
.\target\release\fu.exe status D:\Jobb\2026-06-14
.\target\release\fu.exe list D:\Jobb\2026-06-14              # tidslinjen; " ~" = uppskattad tid (mtime)
.\target\release\fu.exe cameras D:\Jobb\2026-06-14
.\target\release\fu.exe offset D:\Jobb\2026-06-14 3 -47000   # kamera 3 går 47 s före
.\target\release\fu.exe verify D:\Jobb\2026-06-14            # läs om allt förbi cachen och jämför
.\target\release\fu.exe previews D:\Jobb\2026-06-14          # miniatyrer (P2) och skärmbilder (P4) för hela jobbet
.\target\release\fu.exe preview D:\Jobb\2026-06-14 IMG_0001.CR2 full   # sökväg till en förhandsvisning (P0)
.\target\release\fu.exe mark D:\Jobb\2026-06-14 IMG_0001.CR2 rating=4 color=red "caption=Brud och brudgum"
.\target\release\fu.exe xmp D:\Jobb\2026-06-14                # skriv till XMP och hämta in andra programs ändringar
.\target\release\fu.exe conflicts D:\Jobb\2026-06-14
.\target\release\fu.exe resolve D:\Jobb\2026-06-14 IMG_0001.CR2 rating theirs
.\target\release\fu.exe meta D:\Jobb\2026-06-14 IMG_0001.CR2  # all EXIF/IPTC/XMP
.\target\release\fu.exe rename D:\Jobb\2026-06-14 "{datum}_{jobb}_{löpnr:4}"         # förhandsgranska
.\target\release\fu.exe rename D:\Jobb\2026-06-14 "{datum}_{jobb}_{löpnr:4}" --run   # genomför
.\target\release\fu.exe rename D:\Jobb\2026-06-14 --undo      # ångra senaste (--resume / --rollback efter avbrott)
.\target\release\fu.exe export D:\Jobb\2026-06-14 E:\Leverans --picks --size 2048 --run   # valda som JPEG 2048 px
.\target\release\fu.exe export D:\Jobb\2026-06-14 E:\Original --min-rating 3 --original --run
.\target\release\fu.exe video D:\Jobb\2026-06-14 00001.MTS --proxy   # längd, kodek; skapa uppspelningskopia
```

## Video (steg 7, `src/video.rs`, testat i `tests/video.rs`)
- `ffprobe` och `ffmpeg` körs som separata processer (`FU_FFMPEG` eller PATH). Vid distribution ska det vara en LGPL-build.
- **Import:** längd, kodek, upplösning, rotation och kamera. Tiden tas från `com.apple.quicktime.creationdate` (med offset) eller `creation_time`. Tider i UTC räknas om till datorns lokala väggklocka, så att klippen hamnar rätt bland bilderna. Utan tid används filens ändringstid, märkt som uppskattad.
- **Förhandsvisning:** en bildruta 10 % in i klippet (högst 5 s), rättvänd. Den används för miniatyr, skärmbild och affisch.
- **Proxy** (`fu video <jobb> <fil> --proxy`, `video::ensure_proxy`): H.264/AAC i MP4, långsida högst 1920, med `faststart`. Den skapas med libx264 om ffmpeg har den, annars med Windows egen kodare `h264_mf`, som fungerar i en LGPL-build. Proxyn cachas efter innehåll i `cache/proxies`.
- **Export:** video hoppas över vid JPEG-export, med en notering. Vid originalexport kopieras klippen orörda.

## Export (steg 6, `src/export.rs`, testat i `tests/export.rs`)
- **Urval:** `--picks`, `--min-rating`, `--not-rejected` och `--color` kombineras. Appen skickar i stället de id:n som visas eller är markerade.
- **JPEG** (`--size`, standard full storlek, och `--quality`, standard 90): en fil per bild-enhet (RAW+JPEG blir kamerans JPEG), sRGB och rättvänd med orienteringen satt till 1. EXIF kopieras från originalet, och bildtext, nyckelord, kreatör och upphovsrätt skrivs som IPTC (UTF-8) och XMP.
- **RAW:** kamerans inbäddade bild används om den är minst så stor som efterfrågas (vid full storlek minst 3000 px). Annars avkodas RAW-filen med LibRaw (kamerans vitbalans, sRGB). Vid nedskalad export provas först halvstorleksläget (ingen demosaicing): 20 Fuji RAF till 2048 px tog 5,6 s mot cirka 40 s i full avkodning. Avkodningen är en neutral tolkning, inte kamerans bildstil.
- **Original** (`--original`): kopior verifieras som vid import. JPEG/TIFF/DNG-kopior får texten inbäddad. RAW får jobbets sidecar kopierad, och katalogens betyg, färg och text skrivs in i den.
- **Säkert:** inget skrivs över (planen stoppar om ett namn redan finns i leveransmappen), export till jobbmappen stoppas, och filerna skrivs via `.part` och en flytt utan ersättning, som också fungerar på FAT32/exFAT. Originalen i jobbet ändras aldrig.

## Namnbyte (steg 5, `src/rename.rs`, testat i `tests/rename.rs`)
- **Mall:** text och `{datum[:YYYYMMDD]}`, `{tid[:hhmmss]}`, `{jobb}`, `{kamera}`, `{original}` och `{löpnr[:4]}`. Värden från metadata rensas från tecken som inte är tillåtna i filnamn.
- **Löpnumren följer jobbets ordning** (tid efter klockkorrigering), inte importordningen. En bild-enhet (samma kamera, tid och originalnamn, t.ex. RAW+JPEG) får ett gemensamt nummer, och XMP-filerna följer med (`IMG.xmp` → `nytt.xmp`, `IMG.JPG.xmp` → `nytt.JPG.xmp`).
- **Inget körs om planen har problem:** krockar inom planen eller med befintliga filer (utan hänsyn till versaler), förbjudna tecken, reserverade namn i Windows, sökvägar över 259 tecken, eller en import som inte är klar.
- **Journal och två faser:** varje fil flyttas först till ett unikt tillfälligt namn och sedan till sitt nya namn. Varje flytt vägrar att skriva över något (`MoveFileExW` utan ersättningsflagga). Journalen sparar fasen, och det gör läget entydigt också i namnkedjor (`IMG_0002 → IMG_0001` medan `IMG_0001 → IMG_0000`). Efter en krasch slutför `--resume` och `--rollback` rullar tillbaka, båda utifrån var filerna faktiskt ligger. XMP-synken pausas medan låsfilen `.fotourval/rename.lock` finns.
- **Testat:** ordning, par och sidecars, att problem stoppar körningen, krasch i båda faserna och före katalogen (återupptaget och tillbakarullat, med innehållet kontrollerat per namn), ångra och ångra ångringen, byte av bara versaler, och att namnbytet vägrar köra under en oavslutad import.

## XMP (steg 4, `src/xmp.rs`, testat i `tests/xmp.rs`)
- Katalogen är sanningen medan man arbetar. `xmp::sync` skriver ändrade bilder till sidecars med ExifTool (`-stay_open`) och hämtar in sidecars som ändrats av andra program.
- **Sidecar:** `IMG_0001.xmp` för RAW (Adobes konvention) och `IMG_0001.JPG.xmp` för andra format, så att RAW och JPEG aldrig delar fil. Originalen ändras aldrig.
- **Fält:** betyg `xmp:Rating` (avvisad = `-1`), färg `xmp:Label` (Lightroom: Red, Yellow, Green, Blue, Purple), bildtext `dc:description`, nyckelord `dc:subject`, kreatör `dc:creator` och upphovsrätt `dc:rights`. Vald (pick) finns inte i XMP-standarden och ligger bara i katalogen.
- **Sammanslagning per fält i tre vägar** mot basen (det senast överenskomna värdet). Ändrar bara det andra programmet ett fält tas ändringen in, och ändrar bara vi det skrivs det. Har båda ändrat samma fält blir det en konflikt (`xmp_conflict`), och då skrivs ingenting över förrän användaren har valt. Katalogen sparar både `seen` (det filen innehöll) och `base`, så att en olöst konflikt aldrig kan "lösas" tyst vid nästa synk.
- Befintliga sidecars, till exempel från Lightroom, tas in första gången. Främmande taggar och okända etiketter som "Select" lämnas orörda. En fil som bara har rörts (samma innehåll) räknas inte som ändrad.
- ExifTool hittas via `FU_EXIFTOOL`, PATH eller `%LOCALAPPDATA%\Programs\ExifTool`. Testerna hoppas över om ExifTool saknas.

## Förhandsvisningar och schemaläggare (steg 2)
- Nivåerna är **T** (långsida 320 px), **S** (skärmstorlek, standard 2560 px) och **F** (kamerans inbäddade JPEG i full storlek). Helbildsvyn ska använda S, eftersom spikens R1 visade att F är för stor att byta på under 50 ms.
- För RAW används den inbäddade JPEG:en via LibRaw, för JPEG själva filen. Nedskalningen görs med libjpeg-turbos DCT-skalning (1/2–1/8) och sedan bilinjärt. Bilden roteras enligt EXIF eller LibRaws `flip`.
- Cachen ligger i `%LOCALAPPDATA%\Fotourval\cache` (eller `FU_CACHE_DIR`), adresserad efter filens kontrollsumma. Taket är 20 GB, och de äldst använda filerna rensas först.
- Schemaläggaren har prioriteterna P0–P6, en uppgift per nyckel och höjning av prioritet, och köade uppgifter kan avbrytas (`Previews::focus` avbryter P0/P1 för bilder man har bläddrat förbi). Läsningar från samma enhet sker en i taget, och CPU-poolen har kärnor − 1 trådar.
Katalogen är en SQLite-fil i `<jobb>\.fotourval\catalog.db`. `import` avslutas med kod 0 när allt är klart och kod 2 när någon källa är frånkopplad, pausad eller har fel. Kör samma kommando igen för att fortsätta.

## Garantier, testade i `tests/import.rs`
- Varje fil går `queued → copying → committed`. Den räknas som klar först när den har synkats till disk, lästs tillbaka förbi OS-cachen och kontrollsumman (xxh3-128) stämmer.
- En befintlig fil skrivs aldrig över. Ett nytt namn får suffix (`IMG_0001-1.JPG`). En identisk fil som redan finns kopieras inte igen.
- Appen kan krascha var som helst (testat efter kopiering, fsync, verifiering, hårdlänk och katalogändring). En ny körning ger ett komplett jobb utan dubbletter eller `.part`-filer.
- Ett utdraget kort stoppar bara det kortet. Vid full disk pausas importen utan halva filer.
- Ordningen beror bara på metadata, inte på i vilken ordning kopieringen blev klar. Klockkorrigering ändrar aldrig filerna.

Felinjektion för testerna: `FU_CRASH=<n>:<copied|synced|verified|linked|committed>`, `FU_FAIL_SOURCE=<del av sökväg>:<n>`, `FU_DISK_FULL_AFTER=<n>`.

## Metadata
EXIF läses först med `kamadak-exif`, som ger delsekunder och samma märkessträngar oavsett format. För RAW-filer fyller LibRaw (`src/rawmeta.c`) i det som saknas: tid för RAF och CR3, och serienummer från tillverkarens MakerNotes (Canon CR2, Fuji). Kamerans identitet är okänslig för versaler, eftersom `FUJIFILM` i EXIF och `Fujifilm` i LibRaw är samma kamera. Bygget kräver LibRaw från vcpkg, se `build.rs`.

## Kända luckor
- HEIF/HEIC, TIFF, PNG och WebP har ingen förhandsvisning än (libheif m.fl. är inte inkopplade).
- RAW-avkodning (L2: cropbox och uppackning i förväg för zoom) är inte flyttad från spiken än.
- Speglade EXIF-orienteringar (2, 4, 5, 7) behandlas som 1.
- LibRaw ger bara hela sekunder. Bilder i serie från RAF/CR3 med samma sekund sorteras på filnamn.
- JPEG från kameror som bara har serienumret i MakerNotes (Fuji) saknar serienummer. RAW+JPEG från samma kamerahus kan då bli två kameror tills paren grupperas (asset-steget).
- Läsning förbi cachen och ledigt utrymme är bara implementerat för Windows. Slutnamnet sätts på Windows med `MoveFileExW` utan ersättning (fungerar på FAT32/exFAT), på macOS och Linux tills vidare med hårdlänk.
- Utdragna kort och full disk är simulerade. Ett test med riktiga kort och VHDX-avbilder återstår.
- XMP: radbrytningar i bildtext blir mellanslag (ExifTool tar emot argument radvis). Lightroom läser inte `IMG.JPG.xmp` för JPEG (där bäddar Lightroom in i stället); inbäddning i exporterade kopior kommer i exportsteget. Ändringar upptäcks genom avsökning av storlek och mtime, inte med filbevakning.
