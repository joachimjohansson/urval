# Urval

Ett lokalt först-verktyg för fotografer. Det tar flera fulla minneskort till ett sorterat, betygsatt och märkt urval, redo för leverans eller publicering. Det är byggt för Windows, macOS och Linux. Bild- och videoredigering ingår inte.

Specifikation, mätresultat och byggordning finns i [docs/SPEC.md](docs/SPEC.md).

## Innehåll
| Mapp | Vad | Status |
|---|---|---|
| [`core/`](core) | Kärnan i Rust: katalog (SQLite), verifierad import från flera kort, metadata och XMP, förhandsvisningar, namnbyte, export, video, nyhetsfält, mottagarprofiler, uppladdning (FTP, FTPS, SFTP, SCP, S3, WebDAV, Google Drive, Dropbox, Box), import från S3, WebDAV, Dropbox och Box, live-mottagning från kameran och skärpebedömning. Kommandot `fu`. | Steg 1–12 |
| [`app/`](app) | Granskningsappen (Tauri 2): rutnät, storbild, 100 %, märkning, metadata och nyhetsfält, namnbyte, export och sändning med mottagarprofil, live från kameran, skärpebedömning och video. | Steg 3–12 |
| [`spike/`](spike) | Teknikspiken som mätte R1–R4 innan stacken låstes. Den sparas som referens och för mätningarna. | Klar |

## Bygga (Windows)
Bygget kräver Rust, Visual Studio Build Tools (C++), CMake, Ninja och vcpkg med `VCPKG_ROOT` satt.
```powershell
& $env:VCPKG_ROOT\vcpkg.exe install "libraw[openmp,dng-lossy]:x64-windows-static-md"
cd core; cargo test --release; cd ..
cd app; npm install; cd src-tauri; cargo build --release
```

## Snabbstart
```powershell
.\core\target\release\fu.exe import D:\Jobb\2026-06-14 E:\ F:\      # importera två kort, verifierat
.\app\src-tauri\target\release\fotourval.exe D:\Jobb\2026-06-14      # granska
```
