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
$tauri = Join-Path $app 'src-tauri'
$target = Join-Path $tauri 'target'
New-Item -ItemType Directory -Force $target | Out-Null
$lock = [IO.File]::Open((Join-Path $target 'package.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
try {
    $config = Join-Path $tauri 'tauri.conf.json'
    $originalConfig = [IO.File]::ReadAllText($config)
    $version = [version]($originalConfig | ConvertFrom-Json).version
    $next = '{0}.{1}.{2}' -f $version.Major, $version.Minor, ($version.Build + 1)
    $bundleDir = Join-Path $target 'release\bundle\nsis'
    $installerName = "Urval_${next}_*-setup.exe"
    if ((Test-Path -LiteralPath $bundleDir) -and (Get-ChildItem -LiteralPath $bundleDir -Filter $installerName -File)) {
        throw "Version $next finns redan. Kontrollera versionen i $config."
    }

    $res = Join-Path $tauri 'resources\exiftool'
    if (Test-Path -LiteralPath $res) {
        $resolved = (Resolve-Path -LiteralPath $res).ProviderPath
        if ($resolved -ine $res) { throw "Oväntad sökväg för ExifTool: $resolved" }
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
    New-Item -ItemType Directory -Force $res | Out-Null
    Copy-Item -Recurse -Force (Join-Path (Split-Path $exe) '*') $res
    "ExifTool kopierat: {0} filer" -f @(Get-ChildItem $res -Recurse -File).Count

    $override = Join-Path $target 'package-version.json'
    [IO.File]::WriteAllText($override, (@{ version = $next } | ConvertTo-Json -Compress))
    Push-Location $app
    try {
        # Tauri skriver informationsrader till stderr; resultatet avgörs av slutkoden.
        $ErrorActionPreference = 'Continue'
        npx --no-install tauri build --bundles nsis --config src-tauri/tauri.bundle.conf.json --config $override
        if ($LASTEXITCODE -ne 0) { throw "tauri build misslyckades ($LASTEXITCODE)" }
    } finally { Pop-Location; $ErrorActionPreference = 'Stop' }

    $built = Get-ChildItem -LiteralPath $bundleDir -Filter $installerName -File
    if (!$built) { throw "Installationsfilen för version $next hittades inte." }
    $versionLine = [regex]'"version"\s*:\s*"[^"]+"'
    [IO.File]::WriteAllText($config, $versionLine.Replace($originalConfig, ('"version": "' + $next + '"'), 1))
    $built | Select-Object FullName, @{ n = 'MB'; e = { [math]::Round($_.Length / 1MB, 1) } }
} finally {
    $lock.Dispose()
}
