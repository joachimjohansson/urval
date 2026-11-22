# spike-viewer – Fotourval spik R1/R2

Minimal Tauri 2-app som mäter två antaganden ur [docs/SPEC.md](../docs/SPEC.md) innan stacken låses:

- **R1** – hur snabbt WebView byter mellan stora förhandsvisningar.
- **R2** – hur stora kamerans inbäddade JPEG är och hur snabbt LibRaw läser ut dem.

## Bygga (Windows)
Kräver Rust, VS Build Tools (C++) och vcpkg med `VCPKG_ROOT` satt.

```powershell
& $env:VCPKG_ROOT\vcpkg.exe install "libraw[openmp,dng-lossy]:x64-windows-static-md"
cd src-tauri; cargo build --release
```

## Köra
```powershell
.\src-tauri\target\release\spike-viewer.exe "D:\Foto\mapp-med-raw"
```
Bläddra med ← →. Knapparna kör R2-analysen, ett automatiskt mätvarv (500 byten) och sparar en JSON-rapport i `reports/`.
Med `--bench` efter mappen körs allt automatiskt och appen stänger sig.

Mappen måste ligga lokalt. Molnfiler som bara finns online laddas annars ner.

## RAW-avkodning (L2)
```powershell
.\src-tauri\target\release\decode_bench.exe "D:\Foto\mapp-med-raw" 3
```
Mäter full avkodning, cropbox och upprepad områdesavkodning per kamera och format.

## Kända begränsningar (spik, inte produkt)
- Bara Windows-bygget är uppsatt. macOS och Linux behöver en egen vcpkg-triplet i `build.rs`.
- Bildorienteringen tillämpas inte. Inbäddade bitmap-miniatyrer stöds inte.
- En tråd per bildbegäran och en enkel FIFO-cache. Schemaläggare med prioritet kommer i steg 2.
- Dubbel `requestAnimationFrame` underskattar tiden i WebView2. Använd `event_timing` från riktiga tangenttryck för R1.
