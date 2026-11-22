# R1 mot riktiga appen: startar i storbild, skickar riktiga piltangenttryck (Event Timing räknar dem), F9 sparar rapporten.
# -Cache styr förhandsvisningscachen (tom mapp = kall cache). Rör inte tangentbord eller mus medan skriptet kör.
param(
    [Parameter(Mandatory)] [string] $Job,
    [Parameter(Mandatory)] [string] $Cache,
    [int] $Steps = 240,
    [int] $PauseMs = 150
)
Add-Type -AssemblyName System.Windows.Forms
$root = Split-Path $PSScriptRoot
$exe = Join-Path $root 'src-tauri\target\release\fotourval.exe'
$reports = Join-Path $root 'reports'
New-Item -ItemType Directory -Force $reports | Out-Null
$before = @(Get-ChildItem $reports -Filter 'r1-*.json').Count
$env:FU_CACHE_DIR = $Cache
$p = Start-Process $exe -ArgumentList "`"$Job`"", '--loupe' -PassThru
Start-Sleep -Seconds 4
$shell = New-Object -ComObject WScript.Shell
if (-not $shell.AppActivate($p.Id)) { $p.Kill(); throw 'Kunde inte ge fönstret fokus' }
Start-Sleep -Milliseconds 500
for ($k = 0; $k -lt $Steps; $k++) {
    [System.Windows.Forms.SendKeys]::SendWait('{RIGHT}')
    Start-Sleep -Milliseconds $PauseMs
}
[System.Windows.Forms.SendKeys]::SendWait('{F9}')
$deadline = (Get-Date).AddSeconds(20)
while (@(Get-ChildItem $reports -Filter 'r1-*.json').Count -le $before -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 300 }
Start-Sleep -Milliseconds 500
$p.Kill()
$f = Get-ChildItem $reports -Filter 'r1-*.json' | Sort-Object LastWriteTime | Select-Object -Last 1
if (@(Get-ChildItem $reports -Filter 'r1-*.json').Count -le $before) { throw 'Ingen rapport sparades' }
$r = Get-Content $f.FullName -Raw | ConvertFrom-Json
"{0}: {1} piltryck, p50 {2} p95 {3} p99 {4} max {5} ms" -f $f.Name, $r.arrow_keys, $r.p50, $r.p95, $r.p99, $r.max
