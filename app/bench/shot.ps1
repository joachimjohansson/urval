# Startar appen, skickar en följd av tangenter och tar en skärmbild av appens fönster efter varje steg.
# Rör inte tangentbord eller mus medan skriptet kör. Bilderna hamnar i $Out.
param(
    [Parameter(Mandatory)] [string] $Job,
    [Parameter(Mandatory)] [string] $Out,
    # Varje steg: "namn=tangenter" (SendKeys-syntax), t.ex. "storbild={ENTER}"
    [string[]] $Steps = @('rutnat=', 'storbild={ENTER}', 'zoom=z', 'markerad=z3{6}p', 'rutnat-marker={ESC}')
)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Win {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
}
'@
[Win]::SetProcessDPIAware() | Out-Null
New-Item -ItemType Directory -Force $Out | Out-Null
$exe = Join-Path (Split-Path $PSScriptRoot) 'src-tauri\target\release\fotourval.exe'
$p = Start-Process $exe -ArgumentList "`"$Job`"" -PassThru
for ($i = 0; $i -lt 50 -and $p.MainWindowHandle -eq 0; $i++) { Start-Sleep -Milliseconds 200; $p.Refresh() }
Start-Sleep -Seconds 3
$h = $p.MainWindowHandle
foreach ($s in $Steps) {
    $name, $keys = $s -split '=', 2
    [Win]::SetForegroundWindow($h) | Out-Null
    Start-Sleep -Milliseconds 300
    # "namn=!kommando" kör ett PowerShell-kommando i stället för tangenter (t.ex. vänta eller ändra en fil utifrån).
    if ($keys -and $keys.StartsWith('!')) { Invoke-Expression $keys.Substring(1) }
    elseif ($keys) { [System.Windows.Forms.SendKeys]::SendWait($keys) }
    Start-Sleep -Milliseconds 1500
    $r = New-Object Win+RECT
    [Win]::GetWindowRect($h, [ref]$r) | Out-Null
    $bmp = New-Object Drawing.Bitmap ($r.R - $r.L), ($r.B - $r.T)
    $g = [Drawing.Graphics]::FromImage($bmp)
    # PrintWindow ritar bara appens eget fönster (PW_RENDERFULLCONTENT för WebView2), aldrig andra fönster ovanpå.
    $hdc = $g.GetHdc(); [Win]::PrintWindow($h, $hdc, 2) | Out-Null; $g.ReleaseHdc($hdc)
    $f = Join-Path $Out "$name.png"
    $bmp.Save($f, [Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
    $f
}
$p.Kill()
