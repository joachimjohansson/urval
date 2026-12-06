# Bygger installationsprogrammet för Windows (NSIS) med ExifTool inbyggt.
# ExifTool ligger inte i git: det kopieras från den lokala installationen (eller $env:FU_EXIFTOOL) vid varje bygge.
# Spara som UTF-8 med BOM (Windows PowerShell 5.1).
param([string] $SetVersion = '')
$ErrorActionPreference = 'Stop'
$app = $PSScriptRoot
# Uppdateringarna signeras: nyckeln ligger i ~\.tauri och lösenordet i Windows Credential Manager (posten UrvalSigning,
# sparad med `cmdkey /generic:UrvalSigning /user:tauri /pass:...`), så att inget hemligt hamnar i en fil i projektet.
Add-Type -Namespace Urval -Name Cred -MemberDefinition @'
[DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CredRead(string target, int type, int flags, out IntPtr cred);
[DllImport("advapi32.dll")] public static extern void CredFree(IntPtr cred);
'@
function Get-StoredSecret([string] $target) {
    $ptr = [IntPtr]::Zero
    if (-not [Urval.Cred]::CredRead($target, 1, 0, [ref] $ptr)) { throw "Posten $target finns inte i Credential Manager." }
    try {
        $size = [Runtime.InteropServices.Marshal]::ReadInt32($ptr, 32) # CREDENTIALW.CredentialBlobSize (x64)
        [Runtime.InteropServices.Marshal]::PtrToStringUni([Runtime.InteropServices.Marshal]::ReadIntPtr($ptr, 40), [int]($size / 2))
    } finally { [Urval.Cred]::CredFree($ptr) }
}
# En terminal som startades innan Rust installerades har inte cargo i PATH; rustup lägger det i ~\.cargo\bin.
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
    if (-not (Test-Path (Join-Path $cargoBin 'cargo.exe'))) { throw "cargo hittades inte. Installera Rust (rustup) och öppna en ny terminal." }
    $env:Path = "$cargoBin;$env:Path"
}
$exe = if ($env:FU_EXIFTOOL) { $env:FU_EXIFTOOL } else { Join-Path $env:LOCALAPPDATA 'Programs\ExifTool\ExifTool.exe' }
if (-not (Test-Path $exe)) { throw "ExifTool hittades inte ($exe). Installera det eller sätt FU_EXIFTOOL." }
$tauri = Join-Path $app 'src-tauri'
$target = Join-Path $tauri 'target'
New-Item -ItemType Directory -Force $target | Out-Null
$lock = [IO.File]::Open((Join-Path $target 'package.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
try {
    $config = Join-Path $tauri 'tauri.conf.json'
    $originalConfig = [IO.File]::ReadAllText($config)
    $version = [version]($originalConfig | ConvertFrom-Json).version
    $next = if ($SetVersion) { $SetVersion } else { '{0}.{1}.{2}' -f $version.Major, $version.Minor, ($version.Build + 1) }
    $bundleDir = Join-Path $target 'release\bundle\nsis'
    $installerName = "Urval_${next}_*-setup.exe"
    if ((Test-Path -LiteralPath $bundleDir) -and (Get-ChildItem -LiteralPath $bundleDir -Filter $installerName -File)) {
        throw "Version $next finns redan. Kontrollera versionen i $config."
    }

    $res = Join-Path $tauri 'resources\exiftool'
    if (Test-Path -LiteralPath $res) {
        $resolved = (Resolve-Path -LiteralPath $res).ProviderPath
        if ($resolved -ine $res) { throw "Oväntad sökväg för ExifTool: $resolved" }
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
    New-Item -ItemType Directory -Force $res | Out-Null
    Copy-Item -Recurse -Force (Join-Path (Split-Path $exe) '*') $res
    "ExifTool kopierat: {0} filer" -f @(Get-ChildItem $res -Recurse -File).Count

    $keyFile = Join-Path $env:USERPROFILE '.tauri\urval.key'
    if (-not (Test-Path -LiteralPath $keyFile)) { throw "Signeringsnyckeln för uppdateringar saknas ($keyFile)." }
    $env:TAURI_SIGNING_PRIVATE_KEY = $keyFile
    $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = Get-StoredSecret 'UrvalSigning'

    $override = Join-Path $target 'package-version.json'
    [IO.File]::WriteAllText($override, (@{ version = $next } | ConvertTo-Json -Compress))
    Push-Location $app
    try {
        # Tauri skriver informationsrader till stderr; resultatet avgörs av slutkoden.
        $ErrorActionPreference = 'Continue'
        npx --no-install tauri build --bundles nsis --config src-tauri/tauri.bundle.conf.json --config $override
        if ($LASTEXITCODE -ne 0) { throw "tauri build misslyckades ($LASTEXITCODE)" }
    } finally { Pop-Location; $ErrorActionPreference = 'Stop' }

    $built = Get-ChildItem -LiteralPath $bundleDir -Filter $installerName -File
    if (!$built) { throw "Installationsfilen för version $next hittades inte." }
    if (!(Test-Path -LiteralPath ($built.FullName + '.sig'))) { throw 'Signaturfilen (.sig) för uppdateringen skapades inte.' }
    $versionLine = [regex]'"version"\s*:\s*"[^"]+"'
    [IO.File]::WriteAllText($config, $versionLine.Replace($originalConfig, ('"version": "' + $next + '"'), 1))
    $built | Select-Object FullName, @{ n = 'MB'; e = { [math]::Round($_.Length / 1MB, 1) } }
} finally {
    $lock.Dispose()
}
