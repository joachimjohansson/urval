# R3: mäter ExifTool i -stay_open-läge, som appen skulle köra det (processer som tar kommandon via stdin).
# Läser RAW-filerna i $Dir, men skriver bara XMP-sidecars i en temporär mapp. Originalen ändras aldrig.
# Spara som UTF-8 med BOM: Windows PowerShell 5.1 läser annars filen som ANSI.
param(
    [Parameter(Mandatory)] [string] $Dir,
    [int] $Passes = 4,
    [int] $Batch = 50,
    [int] $Workers = 4
)
$ErrorActionPreference = 'Stop'
$exe = (Get-Command exiftool -ErrorAction SilentlyContinue).Source
if (-not $exe) { $exe = "$env:LOCALAPPDATA\Programs\ExifTool\ExifTool.exe" }
$raw = @(Get-ChildItem -LiteralPath $Dir -File | Where-Object { $_.Extension -match '^\.(cr2|cr3|nef|arw|raf|orf|rw2|dng|pef|srw)$' } | Sort-Object Name)
$tmp = Join-Path $env:TEMP "fotourval-r3-$PID"
New-Item -ItemType Directory $tmp | Out-Null
$before = $raw | ForEach-Object { "$($_.FullName)|$($_.Length)|$($_.LastWriteTimeUtc.Ticks)" }
$utf8 = New-Object Text.UTF8Encoding $false

function Start-Et {
    $psi = New-Object System.Diagnostics.ProcessStartInfo $exe, '-stay_open True -@ -'
    $psi.UseShellExecute = $false; $psi.CreateNoWindow = $true
    $psi.RedirectStandardInput = $true; $psi.RedirectStandardOutput = $true; $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = [Text.Encoding]::UTF8
    $p = [Diagnostics.Process]::Start($psi)
    [pscustomobject]@{ P = $p; Err = $p.StandardError.ReadToEndAsync() }   # stderr töms hela tiden så att röret aldrig blockerar
}
function Send-Et($et, [string[]] $a) {
    $bytes = $utf8.GetBytes(((@('-charset', 'filename=utf8') + $a + '-execute') -join "`n") + "`n")
    $s = $et.P.StandardInput.BaseStream; $s.Write($bytes, 0, $bytes.Length); $s.Flush()
}
function Receive-Et($et) {
    $out = New-Object Collections.Generic.List[string]
    while (($line = $et.P.StandardOutput.ReadLine()) -ne '{ready}') {
        if ($null -eq $line) { throw 'ExifTool avslutades oväntat' }
        $out.Add($line)
    }
    , $out
}
function Invoke-Et($et, [string[]] $a) { Send-Et $et $a; Receive-Et $et }
function Stop-Et($et) {
    $b = $utf8.GetBytes("-stay_open`nFalse`n"); $s = $et.P.StandardInput.BaseStream; $s.Write($b, 0, $b.Length); $s.Flush()
    $null = $et.P.WaitForExit(5000)
    $e = $et.Err.Result.Trim(); if ($e) { "ExifTool stderr: " + (($e -split "`n" | Select-Object -First 3) -join ' | ') }
}
function Get-Batches($items, [int] $size) { for ($i = 0; $i -lt $items.Count; $i += $size) { , @($items[$i..([math]::Min($i + $size, $items.Count) - 1)]) } }
function Measure-Rate([string] $label, [int] $n, [scriptblock] $work) {
    $sw = [Diagnostics.Stopwatch]::StartNew(); $script:result = & $work; $sw.Stop()
    "{0,-60} {1,5} filer {2,7:N2} s {3,8:N0} filer/s" -f $label, $n, $sw.Elapsed.TotalSeconds, ($n / $sw.Elapsed.TotalSeconds)
}
function ConvertFrom-EtJson($lines) {
    # Varje anrop ger en egen JSON-array; slå ihop dem och packa upp (PS 5.1 lämnar annars arrayen som ett objekt).
    $text = (($lines | ForEach-Object { $_ -join "`n" }) -join "`n") -replace '\]\s*\[', ','
    ($text | ConvertFrom-Json) | ForEach-Object { $_ }
}

$sw = [Diagnostics.Stopwatch]::StartNew(); $et = Start-Et; $ver = (Invoke-Et $et @('-ver'))[0]
"ExifTool $ver, uppstart {0:N0} ms, {1} RAW-filer, {2} filer per anrop" -f $sw.Elapsed.TotalMilliseconds, $raw.Count, $Batch

$import = '-j', '-n', '-fast', '-DateTimeOriginal', '-SubSecTimeOriginal', '-OffsetTimeOriginal', '-Make', '-Model',
    '-SerialNumber', '-FileNumber', '-Orientation', '-ImageWidth', '-ImageHeight', '-Rating'
$paths = @($raw.FullName)
for ($k = 1; $k -le $Passes; $k++) {
    Measure-Rate "Läsning, importfält, varv $k" $paths.Count { foreach ($b in Get-Batches $paths $Batch) { Invoke-Et $et ($import + $b) } }
}
$got = @(ConvertFrom-EtJson $script:result)
Measure-Rate 'Läsning, alla taggar (-G -j), metadatapanel' $paths.Count { foreach ($b in Get-Batches $paths $Batch) { Invoke-Et $et (@('-j', '-G') + $b) } }

# Skapa sidecars från grunden med de fält appen skriver, plus två främmande fält som ska överleva senare ändringar.
$xmp = @($raw | ForEach-Object { Join-Path $tmp ($_.BaseName + '.xmp') })
Measure-Rate 'Skapa XMP-sidecar från grunden (5 fält)' $xmp.Count {
    foreach ($b in Get-Batches $xmp $Batch) {
        Invoke-Et $et (@('-XMP-xmp:Rating=3', '-XMP-xmp:Label=Red', '-XMP-dc:Creator=Fotourval test',
            '-XMP-dc:Subject=bröllop', '-XMP-photoshop:Credit=Annat program') + $b)
    }
}
Measure-Rate 'Uppdatera sidecar, massändring (samma betyg, 1 process)' $xmp.Count {
    foreach ($b in Get-Batches $xmp $Batch) { Invoke-Et $et (@('-overwrite_original', '-XMP-xmp:Rating=4') + $b) }
}
Measure-Rate 'Uppdatera sidecar, ett anrop per fil (olika värden, 1 process)' $xmp.Count {
    for ($i = 0; $i -lt $xmp.Count; $i++) { Invoke-Et $et @('-overwrite_original', "-XMP-xmp:Rating=$($i % 5 + 1)", '-XMP-xmp:Label=Green', $xmp[$i]) }
}

# Samma per-fil-ändring fördelad på flera processer: skicka en fil till varje process, läs sedan alla svar.
$pool = @(1..$Workers | ForEach-Object { Start-Et })
$null = $pool | ForEach-Object { Invoke-Et $_ @('-ver') }
Measure-Rate "Uppdatera sidecar, ett anrop per fil, $Workers processer" $xmp.Count {
    for ($i = 0; $i -lt $xmp.Count; $i += $Workers) {
        $n = [math]::Min($Workers, $xmp.Count - $i)
        for ($w = 0; $w -lt $n; $w++) { Send-Et $pool[$w] @('-overwrite_original', "-XMP-xmp:Rating=$(($i + $w) % 5 + 1)", '-XMP-xmp:Label=Blue', $xmp[$i + $w]) }
        for ($w = 0; $w -lt $n; $w++) { $null = Receive-Et $pool[$w] }
    }
}
foreach ($size in 10, 25) {
    Measure-Rate "Läsning, importfält, $Workers processer, $size filer per anrop" $paths.Count {
        $bs = @(Get-Batches $paths $size)
        for ($i = 0; $i -lt $bs.Count; $i += $Workers) {
            $n = [math]::Min($Workers, $bs.Count - $i)
            for ($w = 0; $w -lt $n; $w++) { Send-Et $pool[$w] ($import + $bs[$i + $w]) }
            for ($w = 0; $w -lt $n; $w++) { $null = Receive-Et $pool[$w] }
        }
    }
}
# Första kommandot per process ger ett ofarligt fel på stderr: .NET skriver en BOM först på stdin.
$pool | ForEach-Object { Stop-Et $_ }

# Kontroll: sista ändringen gäller och de främmande fälten finns kvar.
$check = @(ConvertFrom-EtJson (Invoke-Et $et (@('-j', '-XMP-xmp:Rating', '-XMP-xmp:Label', '-XMP-dc:Subject', '-XMP-photoshop:Credit', '-XMP-dc:Creator') + $xmp)))
$bad = @(for ($i = 0; $i -lt $check.Count; $i++) {
    $c = $check[$i]
    if ($c.Rating -ne ($i % 5 + 1) -or $c.Label -ne 'Blue' -or $c.Subject -ne 'bröllop' -or $c.Credit -ne 'Annat program' -or $c.Creator -ne 'Fotourval test') { $c }
})
"Lästa poster: $($got.Count) av $($raw.Count), med fotograferingstid: $(@($got | Where-Object DateTimeOriginal).Count), med serienummer: $(@($got | Where-Object SerialNumber).Count)"
"Sidecars: $($check.Count) av $($xmp.Count), med fel värden eller tappade fält: $($bad.Count)"
$bad | Select-Object -First 3 | ForEach-Object { "  fel: " + ($_ | ConvertTo-Json -Compress) }

Stop-Et $et
$after = $raw | ForEach-Object { $f = Get-Item -LiteralPath $_.FullName; "$($f.FullName)|$($f.Length)|$($f.LastWriteTimeUtc.Ticks)" }
"RAW-filer ändrade: $(@(Compare-Object $before $after).Count)"
Remove-Item -Recurse -Force $tmp
