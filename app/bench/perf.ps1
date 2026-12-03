# Mätningar mot SPEC 7.1 utan riktiga tangenttryck: appen startas med --bench och sköter rullning och bildbyte själv.
# Exempel:
#   .\bench\perf.ps1 -Job D:\Jobb\jobb-10000 -Measure grid
#   .\bench\perf.ps1 -Job C:\dev\fotourval\testjobb -Measure loupe
#   .\bench\perf.ps1 -Job C:\dev\fotourval\testjobb -Measure loupe -ImportFrom E:\,F:\ -ImportTo D:\Jobb\importtest
# Cachen är tom vid varje körning (en ny FU_CACHE_DIR). Med -ImportFrom körs `fu import` från källorna under mätningen.
param(
    [Parameter(Mandatory)] [string] $Job,
    [string[]] $Measure = @('grid', 'loupe'),
    [string[]] $ImportFrom = @(),
    [string] $ImportTo = '',
    # Behåll cachen mellan körningar (varm cache); annars är den tom vid varje körning.
    [switch] $WarmCache
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$exe = Join-Path $root 'src-tauri\target\release\urval.exe'
$fu = Join-Path (Split-Path $root) 'core\target\release\fu.exe'
$reports = Join-Path $root 'reports'
# Bara en Urval åt gången: en ny instans lämnar annars över till den som redan kör och avslutas.
Get-Process urval -ErrorAction SilentlyContinue | Stop-Process -Force
$env:FU_CACHE_DIR = Join-Path ([IO.Path]::GetTempPath()) $(if ($WarmCache) { 'urval-bench-cache-warm' } else { "urval-bench-cache-" + [guid]::NewGuid() })
$before = @(Get-ChildItem $reports -Filter 'r1-*.json' -ErrorAction SilentlyContinue | ForEach-Object FullName)
$import = $null
if ($ImportFrom.Count) {
    if (-not $ImportTo) { throw 'Ange -ImportTo när -ImportFrom används.' }
    $import = Start-Process $fu -ArgumentList (@('import', "`"$ImportTo`"") + ($ImportFrom | ForEach-Object { "`"$_`"" })) -PassThru -WindowStyle Hidden
}
$start = [DateTimeOffset]::Now.ToUnixTimeMilliseconds()
$p = Start-Process $exe -ArgumentList (@("`"$Job`"", '--bench') + $Measure) -PassThru
if (-not $p.WaitForExit(15 * 60 * 1000)) { $p.Kill(); throw 'Mätningen tog mer än 15 minuter.' }
$importStillRunning = $import -and -not $import.HasExited
if ($import) { $import.WaitForExit() }
if (-not $WarmCache) { Remove-Item $env:FU_CACHE_DIR -Recurse -Force -ErrorAction SilentlyContinue }
$file = Get-ChildItem $reports -Filter 'r1-*.json' | Where-Object { $before -notcontains $_.FullName } | Sort-Object LastWriteTime | Select-Object -Last 1
if (-not $file) { throw 'Appen sparade ingen rapport.' }
$r = Get-Content $file.FullName -Raw -Encoding UTF8 | ConvertFrom-Json
"Rapport: $($file.FullName)"
"Bilder i jobbet: $($r.photos)"
if ($r.gridDrawnMs -ne $null) { "Från start till första miniatyren: {0:N0} ms" -f ($r.timeOrigin + $r.gridDrawnMs - $start) }
if ($r.scroll) { "Rullning: {0} bildrutor, {1} tappade ({2} %), p95 {3} ms, max {4} ms" -f $r.scroll.frames, $r.scroll.dropped, $r.scroll.droppedPct, $r.scroll.p95, $r.scroll.max }
foreach ($l in $r.loupe) { "Bildbyte i storbild ({0}): n={1}, p50 {2} ms, p95 {3} ms, max {4} ms, uteblivna {5}" -f $l.pass, $l.n, $l.p50, $l.p95, $l.max, $l.missed }
if ($ImportFrom.Count) { "Importen pågick {0}" -f $(if ($importStillRunning) { 'under hela mätningen' } else { 'bara under en del av mätningen (den blev klar först)' }) }
