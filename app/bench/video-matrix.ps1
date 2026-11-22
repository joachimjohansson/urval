# Kodekmatris för video (SPEC 5): container och kodek prövas var för sig, med riktig uppspelning i appens WebView.
# 1. ffmpeg skapar testklipp i varje kombination.  2. Appen spelar varje klipp (avkodad bildruta + tiden går).
# 3. För klipp som inte spelas gör kärnan en proxy (fu video --proxy), som provas på samma sätt.
# Spara som UTF-8 med BOM (Windows PowerShell 5.1).
param([string] $Work = (Join-Path $env:TEMP 'fu-video-matrix'))
# ffmpeg och SVT-AV1 skriver information till stderr; fel avgörs av slutkoden och av uttryckliga throw.
$ErrorActionPreference = 'Continue'
$root = Split-Path $PSScriptRoot
$app = Join-Path $root 'src-tauri\target\release\fotourval.exe'
$fu = Join-Path (Split-Path $root) 'core\target\release\fu.exe'
$reports = Join-Path $root 'reports'
if (Test-Path $Work) { Remove-Item -Recurse -Force $Work }
$clips = Join-Path $Work 'kort'
New-Item -ItemType Directory -Force $clips, $reports | Out-Null

$src = @('-f', 'lavfi', '-i', 'testsrc2=duration=2:size=640x360:rate=25')
$aud = @('-f', 'lavfi', '-i', 'sine=frequency=440:duration=2')
$cases = [ordered]@{
    'mp4_h264.mp4'          = @('-c:v', 'libx264', '-pix_fmt', 'yuv420p')
    'mp4_h264_aac.mp4'      = @('AUD', '-c:v', 'libx264', '-pix_fmt', 'yuv420p', '-c:a', 'aac', '-shortest')
    'mp4_h264_10bit.mp4'    = @('-c:v', 'libx264', '-pix_fmt', 'yuv420p10le')
    'mp4_hevc.mp4'          = @('-c:v', 'libx265', '-pix_fmt', 'yuv420p', '-tag:v', 'hvc1')
    'mp4_hevc_10bit.mp4'    = @('-c:v', 'libx265', '-pix_fmt', 'yuv420p10le', '-tag:v', 'hvc1')
    'mp4_av1.mp4'           = @('-c:v', 'libsvtav1', '-pix_fmt', 'yuv420p')
    'mp4_vp9.mp4'           = @('-c:v', 'libvpx-vp9', '-pix_fmt', 'yuv420p')
    'mp4_mpeg4.mp4'         = @('-c:v', 'mpeg4')
    'mov_h264.mov'          = @('-c:v', 'libx264', '-pix_fmt', 'yuv420p')
    'mov_hevc.mov'          = @('-c:v', 'libx265', '-pix_fmt', 'yuv420p', '-tag:v', 'hvc1')
    'mov_prores.mov'        = @('-c:v', 'prores_ks', '-profile:v', '2')
    'mov_mjpeg.mov'         = @('-c:v', 'mjpeg', '-pix_fmt', 'yuvj420p')
    'mts_h264.mts'          = @('-c:v', 'libx264', '-pix_fmt', 'yuv420p', '-f', 'mpegts')
    'mts_mpeg2.mts'         = @('-c:v', 'mpeg2video', '-f', 'mpegts')
    'm2ts_hevc.m2ts'        = @('-c:v', 'libx265', '-pix_fmt', 'yuv420p', '-f', 'mpegts')
    'mkv_h264.mkv'          = @('-c:v', 'libx264', '-pix_fmt', 'yuv420p')
    'mkv_hevc.mkv'          = @('-c:v', 'libx265', '-pix_fmt', 'yuv420p')
    'webm_vp9.webm'         = @('-c:v', 'libvpx-vp9', '-pix_fmt', 'yuv420p')
    'webm_av1.webm'         = @('-c:v', 'libsvtav1', '-pix_fmt', 'yuv420p')
    'avi_mjpeg.avi'         = @('-c:v', 'mjpeg', '-pix_fmt', 'yuvj420p')
    'avi_mpeg4.avi'         = @('-c:v', 'mpeg4')
    'mxf_mpeg2.mxf'         = @('-c:v', 'mpeg2video', '-b:v', '10M', '-f', 'mxf')
}
foreach ($name in $cases.Keys) {
    $a = $cases[$name]
    $inputs = if ($a[0] -eq 'AUD') { $src + $aud } else { $src }
    $codec = @($a | Where-Object { $_ -ne 'AUD' })
    $null = & ffmpeg -v error -y @inputs @codec (Join-Path $clips $name) 2>&1
    if ($LASTEXITCODE -ne 0) { "kunde inte skapa $name"; Remove-Item (Join-Path $clips $name) -ErrorAction SilentlyContinue }
}
"testklipp: $(@(Get-ChildItem $clips -File).Count)"

function Invoke-Matrix([string] $dir) {
    $before = @(Get-ChildItem $reports -Filter 'r1-*.json').Count
    $p = Start-Process $app -ArgumentList '--video-matrix', "`"$dir`"" -PassThru
    if (-not $p.WaitForExit(300000)) { $p.Kill(); throw 'matrisen tog för lång tid' }
    if (@(Get-ChildItem $reports -Filter 'r1-*.json').Count -le $before) { throw 'ingen rapport' }
    $f = Get-ChildItem $reports -Filter 'r1-*.json' | Sort-Object LastWriteTime | Select-Object -Last 1
    $r = Get-Content $f.FullName -Raw -Encoding UTF8 | ConvertFrom-Json
    Rename-Item $f.FullName ($f.Name -replace '^r1-', 'video-')
    $r.results
}

$direct = Invoke-Matrix $clips
$failed = @($direct | Where-Object { -not $_.ok })

# Proxyer via kärnan för det som inte spelades.
$job = Join-Path $Work 'jobb'
$env:FU_CACHE_DIR = Join-Path $Work 'cache'
$null = & $fu import $job $clips
$proxyOf = @{}
foreach ($f in $failed) {
    $o = & $fu video $job $f.file --proxy 2>&1
    $line = $o | Where-Object { "$_" -like 'proxy: *' } | Select-Object -First 1
    if ($line) { $proxyOf[[IO.Path]::GetFileName(("$line" -replace '^proxy: ', '' -replace ' \(.*$', ''))] = $f.file } else { "proxy misslyckades för $($f.file): $o" }
}
$viaProxy = @{}
if ($proxyOf.Count) {
    foreach ($r in Invoke-Matrix (Join-Path $env:FU_CACHE_DIR 'proxies')) { $viaProxy[$proxyOf[$r.file]] = $r.ok }
}

$table = foreach ($r in $direct) {
    [pscustomobject]@{
        Klipp      = $r.file
        Direkt     = if ($r.ok) { 'ja' } else { 'nej' }
        Proxy      = if ($r.ok) { '–' } elseif ($viaProxy.ContainsKey($r.file)) { if ($viaProxy[$r.file]) { 'ja' } else { 'nej' } } else { 'saknas' }
        Anledning  = if ($r.ok) { '' } else { $r.why }
    }
}
$table | Format-Table -AutoSize | Out-String -Width 160
$table | ConvertTo-Json | Set-Content -Encoding utf8 (Join-Path $reports 'video-matrix-windows.json')
Remove-Item -Recurse -Force $Work
