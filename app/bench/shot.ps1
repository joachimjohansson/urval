# Startar appen, skickar en följd av tangenter och tar en skärmbild av appens fönster efter varje steg.
# Rör inte tangentbord eller mus medan skriptet kör. Bilderna hamnar i $Out.
param(
    [Parameter(Mandatory)] [string] $Job,
    [Parameter(Mandatory)] [string] $Out,
    # Varje steg: "namn=tangenter" (SendKeys-syntax), t.ex. "storbild={ENTER}"
    [string[]] $Steps = @('rutnat=', 'storbild={ENTER}', 'zoom=z', 'markerad=z3{6}p', 'rutnat-marker={ESC}'),
    # Knappar som appen själv trycker på efter start (`--click`), t.ex. "live-open,wait:2000,live-toggle".
    # Kräver ingen riktig inmatning; kombinera med steg som bara väntar ("namn=!Start-Sleep 3").
    [string] $Click = '',
    # Starta direkt i storbild (`--loupe`).
    [switch] $Loupe
)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Win {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  // Processens största synliga fönster: huvudfönstret, inte startbilden.
  public static IntPtr Largest(int pid) {
    IntPtr best = IntPtr.Zero; long area = 0;
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); RECT r;
      if (p == pid && IsWindowVisible(h) && GetWindowRect(h, out r)) { long a = (long)(r.R - r.L) * (r.B - r.T); if (a > area) { area = a; best = h; } }
      return true; }, IntPtr.Zero);
    return best;
  }
}
'@
[Win]::SetProcessDPIAware() | Out-Null
New-Item -ItemType Directory -Force $Out | Out-Null
$exe = Join-Path (Split-Path $PSScriptRoot) 'src-tauri\target\release\urval.exe'
$argv = @("`"$Job`"") + $(if ($Click) { @('--click', $Click) } else { @() }) + $(if ($Loupe) { @('--loupe') } else { @() })
$p = Start-Process $exe -ArgumentList $argv -PassThru
for ($i = 0; $i -lt 50 -and $p.MainWindowHandle -eq 0; $i++) { Start-Sleep -Milliseconds 200; $p.Refresh() }
Start-Sleep -Seconds 3
# Först visas startbilden; huvudfönstret blir processens huvudfönster när startbilden stängts.
$h = [Win]::Largest($p.Id)
foreach ($s in $Steps) {
    $name, $keys = $s -split '=', 2
    [Win]::SetForegroundWindow($h) | Out-Null
    Start-Sleep -Milliseconds 300
    # "namn=!kommando" kör ett PowerShell-kommando i stället för tangenter (t.ex. vänta eller ändra en fil utifrån).
    if ($keys -and $keys.StartsWith('!')) { Invoke-Expression $keys.Substring(1) }
    elseif ($keys) {
        # Tangenter går till det fönster som har fokus; skicka dem bara om det verkligen är appen.
        if ([Win]::GetForegroundWindow() -ne $h) { Write-Warning "appen har inte fokus; tangenterna för steget $name skickas inte"; continue }
        [System.Windows.Forms.SendKeys]::SendWait($keys)
    }
    Start-Sleep -Milliseconds 1500
    # Startbilden kan finnas kvar längre än väntan ovan; ta huvudfönstret som det är nu.
    $w = [Win]::Largest($p.Id); if ($w -ne [IntPtr]::Zero) { $h = $w }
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
