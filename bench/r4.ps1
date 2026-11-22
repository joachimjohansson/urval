# R4: jämför vår verifierade importkopiering med robocopy på samma filer och samma disk.
# Destinationen är en temporär mapp som raderas efter varje körning. Källan läses bara.
# Spara som UTF-8 med BOM (Windows PowerShell 5.1).
param(
    [Parameter(Mandatory)] [string] $Src,
    [int] $Rounds = 2,
    [int] $Cards = 2
)
$ErrorActionPreference = 'Stop'
$bench = Join-Path (Split-Path $PSScriptRoot) 'src-tauri\target\release\import_bench.exe'
$dst = Join-Path $env:TEMP "fotourval-r4-$PID"
$bytes = (Get-ChildItem -LiteralPath $Src -File | Measure-Object Length -Sum).Sum
$need = $bytes * 1.1
if ((Get-PSDrive (Split-Path $env:TEMP -Qualifier).TrimEnd(':')).Free -lt $need) { throw 'För lite ledigt utrymme för en körning' }
"Källa: {0:N2} GB, {1} filer, {2} kort (trådar) i vår import" -f ($bytes / 1e9), @(Get-ChildItem -LiteralPath $Src -File).Count, $Cards

function Measure-Robocopy([string] $label, [string[]] $extra) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $null = & robocopy $Src $dst /NJH /NJS /NFL /NDL /NP /R:0 /W:0 @extra
    $code = $LASTEXITCODE; $sw.Stop()
    "{0,-22} {1,6:N1} s {2,6:N0} MB/s  (robocopy-kod {3})" -f $label, $sw.Elapsed.TotalSeconds, ($bytes / 1e6 / $sw.Elapsed.TotalSeconds), $code
    Remove-Item -Recurse -Force $dst
}

for ($r = 1; $r -le $Rounds; $r++) {
    "--- varv $r"
    Measure-Robocopy 'robocopy' @()
    Measure-Robocopy 'robocopy /MT:2' @('/MT:2')
    Measure-Robocopy 'robocopy /J (ocachad)' @('/J')
    foreach ($m in 'none', 'cached', 'unbuffered', 'pipelined') {
        & $bench $Src $dst $m $Cards
        Remove-Item -Recurse -Force $dst
    }
}
