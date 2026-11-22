# Reproducerbar R1-mätning med riktiga tangenttryck (SendKeys -> SendInput), så att Event Timing räknar dem.
# Rör inte tangentbord eller mus medan skriptet kör: tangenterna går till fönstret som har fokus.
param(
    [Parameter(Mandatory)] [string] $Dir,
    [ValidateSet('full', 'screen')] [string] $Mode = 'full',
    [int] $Steps = 300,
    [int] $PauseMs = 150,
    [switch] $ImportLoad
)
Add-Type -AssemblyName System.Windows.Forms
$root = Split-Path $PSScriptRoot
$exe = Join-Path $root 'src-tauri\target\release\spike-viewer.exe'
$reports = Join-Path $root 'reports'
$before = @(Get-ChildItem $reports -Filter 'spike-*.json' -ErrorAction SilentlyContinue).Count

$a = @("`"$Dir`"", "--mode=$Mode") + @(if ($ImportLoad) { '--import-load' })
$p = Start-Process $exe -ArgumentList $a -PassThru
Start-Sleep -Seconds 4
$shell = New-Object -ComObject WScript.Shell
if (-not $shell.AppActivate($p.Id)) { $p.Kill(); throw 'Kunde inte ge fönstret fokus' }
Start-Sleep -Milliseconds 500

for ($k = 0; $k -lt $Steps; $k++) {
    [System.Windows.Forms.SendKeys]::SendWait('{RIGHT}')
    Start-Sleep -Milliseconds $PauseMs
}
[System.Windows.Forms.SendKeys]::SendWait('s')

$deadline = (Get-Date).AddSeconds(20)
while (@(Get-ChildItem $reports -Filter 'spike-*.json').Count -le $before -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 300 }
Start-Sleep -Milliseconds 500
$p.Kill()
$p.WaitForExit()
Remove-Item -Recurse -Force (Join-Path $env:TEMP "fotourval-importlast-$($p.Id)") -ErrorAction SilentlyContinue
$f = Get-ChildItem $reports -Filter 'spike-*.json' | Sort-Object LastWriteTime | Select-Object -Last 1
if (@(Get-ChildItem $reports -Filter 'spike-*.json').Count -le $before) { throw 'Ingen rapport sparades' }
$f.FullName
