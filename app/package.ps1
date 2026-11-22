# Bygger installationsprogrammet för Windows (NSIS) med ExifTool inbyggt.
# ExifTool ligger inte i git: det kopieras från den lokala installationen (eller $env:FU_EXIFTOOL) vid varje bygge.
# Spara som UTF-8 med BOM (Windows PowerShell 5.1).
$ErrorActionPreference = 'Stop'
$app = $PSScriptRoot
# En terminal som startades innan Rust installerades har inte cargo i PATH; rustup lägger det i ~\.cargo\bin.
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
    if (-not (Test-Path (Join-Path $cargoBin 'cargo.exe'))) { throw "cargo hittades inte. Installera Rust (rustup) och öppna en ny terminal." }
    $env:Path = "$cargoBin;$env:Path"
}
$exe = if ($env:FU_EXIFTOOL) { $env:FU_EXIFTOOL } else { Join-Path $env:LOCALAPPDATA 'Programs\ExifTool\ExifTool.exe' }
if (-not (Test-Path $exe)) { throw "ExifTool hittades inte ($exe). Installera det eller sätt FU_EXIFTOOL." }
$res = Join-Path $app 'src-tauri\resources\exiftool'
if (Test-Path $res) { Remove-Item -Recurse -Force $res }
New-Item -ItemType Directory -Force $res | Out-Null
Copy-Item -Recurse -Force (Join-Path (Split-Path $exe) '*') $res
"ExifTool kopierat: {0} filer" -f @(Get-ChildItem $res -Recurse -File).Count
Push-Location $app
try {
    # tauri skriver informationsrader till stderr; resultatet avgörs av slutkoden, inte av stderr.
    $ErrorActionPreference = 'Continue'
    npx tauri build --bundles nsis --config src-tauri/tauri.bundle.conf.json
    if ($LASTEXITCODE -ne 0) { throw "tauri build misslyckades ($LASTEXITCODE)" }
} finally { Pop-Location; $ErrorActionPreference = 'Stop' }
Get-ChildItem (Join-Path $app 'src-tauri\target\release\bundle\nsis') -Filter '*.exe' | Select-Object FullName, @{ n = 'MB'; e = { [math]::Round($_.Length / 1MB, 1) } }
