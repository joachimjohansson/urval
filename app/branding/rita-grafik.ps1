# Ritar startbildens ordbild och installationsguidens bilder ur programikonen, med ordet URVAL i Proxima Nova Extra Bold
# (installerat via Adobe Fonts). Ordet ritas med WPF, som väljer typsnitt efter vikt och stil; GDI+ valde den kursiva
# varianten. Kör: powershell -File rita-grafik.ps1
# Installationsbilderna ritas i 150 % (skärmens skalning här), annars förstorar Windows dem och de blir suddiga.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing, PresentationCore, WindowsBase
$app = Split-Path $PSScriptRoot
$icon = [Drawing.Image]::FromFile((Join-Path $PSScriptRoot 'programikoner\PNG\urval-1024.png'))
$navy = [Drawing.Color]::FromArgb(0x20, 0x2F, 0x52)
$cream = [Drawing.Color]::FromArgb(0xF5, 0xF3, 0xEE)

# Ordet som bild: benvitt på genomskinligt, beskuret till bokstäverna.
function Render-Word($text) {
    $tf = New-Object Windows.Media.Typeface (New-Object Windows.Media.FontFamily 'Proxima Nova'), ([Windows.FontStyles]::Normal), ([Windows.FontWeights]::ExtraBold), ([Windows.FontStretches]::Normal)
    $gt = $null
    if (-not $tf.TryGetGlyphTypeface([ref]$gt) -or $gt.Weight -ne [Windows.FontWeights]::ExtraBold -or $gt.Style -ne [Windows.FontStyles]::Normal) { throw 'Proxima Nova Extra Bold (upprätt) är inte installerat' }
    $brush = New-Object Windows.Media.SolidColorBrush ([Windows.Media.Color]::FromRgb(0xF5, 0xF3, 0xEE))
    $ft = New-Object Windows.Media.FormattedText $text, ([Globalization.CultureInfo]::InvariantCulture), ([Windows.FlowDirection]::LeftToRight), $tf, 400.0, $brush, 1.0
    $dv = New-Object Windows.Media.DrawingVisual
    $dc = $dv.RenderOpen(); $dc.DrawText($ft, (New-Object Windows.Point 40, 40)); $dc.Close()
    $rtb = New-Object Windows.Media.Imaging.RenderTargetBitmap ([int]$ft.Width + 80), ([int]$ft.Height + 80), 96, 96, ([Windows.Media.PixelFormats]::Pbgra32)
    $rtb.Render($dv)
    $enc = New-Object Windows.Media.Imaging.PngBitmapEncoder; $enc.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($rtb))
    $ms = New-Object IO.MemoryStream; $enc.Save($ms); $ms.Position = 0
    $bmp = New-Object Drawing.Bitmap $ms
    # Beskär till bokstäverna (första och sista raden och kolumnen med färg).
    $minX = $bmp.Width; $minY = $bmp.Height; $maxX = 0; $maxY = 0
    for ($y = 0; $y -lt $bmp.Height; $y += 2) { for ($x = 0; $x -lt $bmp.Width; $x += 2) { if ($bmp.GetPixel($x, $y).A -gt 8) { if ($x -lt $minX) { $minX = $x }; if ($x -gt $maxX) { $maxX = $x }; if ($y -lt $minY) { $minY = $y }; if ($y -gt $maxY) { $maxY = $y } } } }
    $r = New-Object Drawing.Rectangle ([Math]::Max(0, $minX - 2)), ([Math]::Max(0, $minY - 2)), ([Math]::Min($bmp.Width - $minX, $maxX - $minX + 5)), ([Math]::Min($bmp.Height - $minY, $maxY - $minY + 5))
    return $bmp.Clone($r, $bmp.PixelFormat)
}
function New-Canvas($w, $h, $bg) {
    $bmp = New-Object Drawing.Bitmap $w, $h, ([Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'; $g.InterpolationMode = 'HighQualityBicubic'; $g.PixelOffsetMode = 'HighQuality'; $g.CompositingQuality = 'HighQuality'
    $g.Clear($bg)
    return $bmp, $g
}
# Ordbilden centrerad kring cx med överkanten på y och bredden w.
function Draw-Word($g, $word, $cx, $y, $w) {
    $h = $w * $word.Height / $word.Width
    $g.DrawImage($word, [single]($cx - $w / 2), [single]$y, [single]$w, [single]$h)
}
function Save-Bmp24($bmp, $path) {
    $out = New-Object Drawing.Bitmap $bmp.Width, $bmp.Height, ([Drawing.Imaging.PixelFormat]::Format24bppRgb)
    $g = [Drawing.Graphics]::FromImage($out); $g.DrawImage($bmp, 0, 0, $bmp.Width, $bmp.Height); $g.Dispose()
    $out.Save($path, [Drawing.Imaging.ImageFormat]::Bmp)
}

$word = Render-Word 'URVAL'
# Startbildens ordbild (visas cirka 220 px bred, ritad mycket större för skarpa skärmar).
$word.Save((Join-Path $app 'ui\splash-urval.png'), [Drawing.Imaging.ImageFormat]::Png)

# Installationsguidens sidofält: 164×314 i 100 %, här 246×471 (150 %).
$bmp, $g = New-Canvas 246 471 $navy
$g.DrawImage($icon, 43, 96, 160, 160)
Draw-Word $g $word 123 300 150
Save-Bmp24 $bmp (Join-Path $app 'src-tauri\installer\sidebar.bmp')

# Sidhuvudet: 150×57 i 100 %, här 225×86, vitt med ikonen till vänster (bilden ligger i fönstrets vänsterkant,
# framför rubriken).
$bmp, $g = New-Canvas 225 86 ([Drawing.Color]::White)
$g.DrawImage($icon, 12, 7, 72, 72)
Save-Bmp24 $bmp (Join-Path $app 'src-tauri\installer\header.bmp')
'klart: ordbild {0}×{1}' -f $word.Width, $word.Height
