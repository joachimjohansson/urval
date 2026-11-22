# Fotourval – granskningsappen (steg 3)

Det här är en Tauri 2-app ovanpå `../core`. Gränssnittet ligger i `ui/` och är skrivet i ren HTML, CSS och JS. Allt tungt arbete görs i kärnan.

## Bygga och köra
```powershell
cd src-tauri; cargo build --release
.\target\release\fotourval.exe "D:\Jobb\2026-06-14"            # öppnar jobbet i rutnätet
.\target\release\fotourval.exe "D:\Jobb\2026-06-14" --loupe    # direkt i storbild
```
Jobbet måste vara importerat först med `fu import` (se `core`). Det kräver samma vcpkg-LibRaw som kärnan.

## Tangenter
| Tangent | Gör |
|---|---|
| ← → (↑ ↓ i rutnätet) | bläddra; med Shift utökas markeringen |
| Enter / Esc / G | storbild / tillbaka / rutnät |
| Z | 100 % (kamerans inbäddade bild i full storlek, märket visar källa och upplösning) |
| 1–5, 0 | betyg, nollställ |
| 6–9 | röd, gul, grön, blå (samma färg igen tar bort den) |
| P / X / U | välj / avvisa / ta bort flagga |
| Ctrl+A, Ctrl-klick, Shift-klick | flerval i rutnätet; märkning gäller alla markerade |
| F9 | spara mätrapport (Event Timing) i `reports/` |

Filtret tillämpas när det ändras, inte när en bild märks, så en bild man just avvisat försvinner inte under markören.

## Hur bilderna levereras
Bilderna hämtas via protokollet `fu://` (på Windows `http://fu.localhost`) som `/t|s|f/<id>?p=<prioritet>`. Rutnätet använder T med P2 och storbilden S med P0 för aktuell bild och P1 för tre bilder framåt och en bakåt. Vid varje bildbyte avbryter `focus` köade P0/P1 för bilder man har lämnat, och varje avbruten begäran får ett svar, så att inga bilder blir hängande.

## Mätning
- `bench/keys.ps1 -Job <jobb> -Cache <mapp>` skickar 240 riktiga piltryck i storbild och sparar p50/p95/p99. En tom cache-mapp ger kall cache.
- `bench/shot.ps1 -Job <jobb> -Out <mapp>` tar skärmbilder av bara appens fönster efter en följd av tangenter.

## Kända luckor
- RAW-avkodning (L2) saknas. 100 % visar kamerans inbäddade bild, vilket för Fuji och äldre Canon är för litet för att bedöma skärpan. Märket säger det.
- Zoomen centrerar och följer inte fokuspunkten. Panorering sker med rullningslisterna.
- Betyg och märkning sparas bara i katalogen. XMP kommer i steg 4.
- RAW+JPEG visas som två bilder tills paren grupperas.
