# Lägger ut en byggd version på GitHub Releases så att installerade Urval hittar den (Verktyg > Sök efter uppdatering).
# Kör efter package.ps1:  .\release.ps1 -Notes "Vad som är nytt"   (version tas ur tauri.conf.json; -WhatIf visar bara)
# Skapar releasen v<version> med installationsprogrammet, dess signatur och latest.json, som Tauris uppdaterare läser.
# Spara som UTF-8 med BOM (Windows PowerShell 5.1).
[CmdletBinding(SupportsShouldProcess)]
param([string] $Notes = '')
$ErrorActionPreference = 'Stop'
$repo = 'joachimjohansson/urval'
$tauri = Join-Path $PSScriptRoot 'src-tauri'
$version = (Get-Content -Raw -Encoding UTF8 (Join-Path $tauri 'tauri.conf.json') | ConvertFrom-Json).version
$bundle = Join-Path $tauri 'target\release\bundle\nsis'
$name = "Urval_${version}_x64-setup.exe"
$exe = Join-Path $bundle $name
$sig = "$exe.sig"
foreach ($f in $exe, $sig) { if (-not (Test-Path -LiteralPath $f)) { throw "$f saknas. Kör package.ps1 först." } }
$json = [ordered]@{
    version   = $version
    notes     = $Notes
    pub_date  = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    platforms = [ordered]@{ 'windows-x86_64' = [ordered]@{ signature = (Get-Content -Raw -Encoding UTF8 $sig).Trim(); url = "https://github.com/$repo/releases/download/v$version/$name" } }
} | ConvertTo-Json -Depth 5
# Det egna bygget med utseendeläget (package.ps1 -Editor) får aldrig publiceras.
$app = Join-Path $tauri 'target\release\urval.exe'
if ([Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($app)).Contains('URVAL-EDITOR-BUILD')) {
    throw "$app innehåller utseendeläget och får inte publiceras."
}
$latest = Join-Path $bundle 'latest.json'
[IO.File]::WriteAllText($latest, $json, (New-Object Text.UTF8Encoding $false))
if ($PSCmdlet.ShouldProcess("$repo v$version", 'skapa release med installationsprogram, signatur och latest.json')) {
    gh release create "v$version" $exe $sig $latest --repo $repo --title "Urval $version" --notes $(if ($Notes) { $Notes } else { "Urval $version" })
    if ($LASTEXITCODE -ne 0) { throw "gh release create misslyckades ($LASTEXITCODE)" }
}
