# fotourval-core

Katalog och importmotor för Fotourval. Det här är steg 1 i byggordningen i [docs/SPEC.md](../docs/SPEC.md), och det finns inget gränssnitt än.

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
```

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
- Läsning förbi cachen och ledigt utrymme är bara implementerat för Windows. Slutnamnet sätts med hårdlänk, vilket saknas på FAT32/exFAT.
- Utdragna kort och full disk är simulerade. Ett test med riktiga kort och VHDX-avbilder återstår.
