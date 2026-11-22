# fotourval-core

Katalog och importmotor för Fotourval. Det här är steg 1 i byggordningen i `spike-viewer/docs/SPEC.md`, och det finns inget gränssnitt än.

## Kommandon
```powershell
cargo build --release
.\target\release\fu.exe import D:\Jobb\2026-06-14 E:\ F:\    # två kort parallellt, en tråd per källa
.\target\release\fu.exe status D:\Jobb\2026-06-14
.\target\release\fu.exe list D:\Jobb\2026-06-14              # tidslinjen; " ~" = uppskattad tid (mtime)
.\target\release\fu.exe cameras D:\Jobb\2026-06-14
.\target\release\fu.exe offset D:\Jobb\2026-06-14 3 -47000   # kamera 3 går 47 s före
.\target\release\fu.exe verify D:\Jobb\2026-06-14            # läs om allt förbi cachen och jämför
```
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
- LibRaw ger bara hela sekunder. Bilder i serie från RAF/CR3 med samma sekund sorteras på filnamn.
- JPEG från kameror som bara har serienumret i MakerNotes (Fuji) saknar serienummer. RAW+JPEG från samma kamerahus kan då bli två kameror tills paren grupperas (asset-steget).
- Läsning förbi cachen och ledigt utrymme är bara implementerat för Windows. Slutnamnet sätts med hårdlänk, vilket saknas på FAT32/exFAT.
- Utdragna kort och full disk är simulerade. Ett test med riktiga kort och VHDX-avbilder återstår.
