# Bygger installationsprogrammet för Windows (NSIS) med ExifTool inbyggt.
# ExifTool ligger inte i git: det kopieras från den lokala installationen (eller $env:FU_EXIFTOOL) vid varje bygge.
# Spara som UTF-8 med BOM (Windows PowerShell 5.1).
# Ansiktsförslagens modeller (YuNet, AuraFace) kopieras från $env:URVAL_FACE_MODELS (annars C:\dev\urval-modeller) och följer med.
# -Editor lägger till utseendeläget (editor.js): ett eget verktyg, egen mapp, aldrig publicerat (release.ps1 vägrar det).
param([string] $SetVersion = '', [switch] $Editor)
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
    $out = $target
    if ($Editor) { $out = Join-Path $tauri 'target-editor' }
    $bundleDir = Join-Path $out 'release\bundle\nsis'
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

    $extra = @()
    $source = if ($env:URVAL_FACE_MODELS) { $env:URVAL_FACE_MODELS } else { 'C:\dev\urval-modeller' }
    $models = Join-Path $tauri 'resources\faces'
    New-Item -ItemType Directory -Force $models | Out-Null
    # Bara dagens modeller ska följa med; en tidigare modell kan ligga kvar sedan förra paketeringen.
    Get-ChildItem -LiteralPath $models -File | Remove-Item
    # Apache 2.0 (AuraFace) och MIT (YuNet) kräver att licenstexten följer med modellen.
    foreach ($l in 'AuraFace-LICENSE.txt', 'YuNet-LICENSE.txt') {
        $license = Join-Path $source $l
        if (-not (Test-Path -LiteralPath $license)) { throw "Licensen saknas: $license" }
        Copy-Item -LiteralPath $license $models
    }
    foreach ($m in @(
        @('face_detection_yunet_2023mar.onnx', '8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4'),
        @('glintr100.onnx', 'a7933ea5330113b01c9b60351d8f4c33003f145d8470ac5f0e52ee2effe25c60'))) {
        $file = Join-Path $source $m[0]
        if (-not (Test-Path -LiteralPath $file)) { throw "Modellen saknas: $file" }
        if ((Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash -ne $m[1]) { throw "Fel innehåll i $file." }
        Copy-Item -LiteralPath $file $models -Force
        }
    if ($Editor) { $extra = @('--features', 'editor') }

    $keyFile = Join-Path $env:USERPROFILE '.tauri\urval.key'
    if (-not (Test-Path -LiteralPath $keyFile)) { throw "Signeringsnyckeln för uppdateringar saknas ($keyFile)." }
    $env:TAURI_SIGNING_PRIVATE_KEY = $keyFile
    $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = Get-StoredSecret 'UrvalSigning'

    $override = Join-Path $target 'package-version.json'
    [IO.File]::WriteAllText($override, (@{ version = $next } | ConvertTo-Json -Compress))
    Push-Location $app
    $oldTarget = $env:CARGO_TARGET_DIR
    if ($Editor) { $env:CARGO_TARGET_DIR = $out }
    try {
        # Tauri skriver informationsrader till stderr; resultatet avgörs av slutkoden.
        $ErrorActionPreference = 'Continue'
        npx --no-install tauri build --bundles nsis --config src-tauri/tauri.bundle.conf.json --config $override @extra
        if ($LASTEXITCODE -ne 0) { throw "tauri build misslyckades ($LASTEXITCODE)" }
    } finally { Pop-Location; $env:CARGO_TARGET_DIR = $oldTarget; $ErrorActionPreference = 'Stop' }

    $built = Get-ChildItem -LiteralPath $bundleDir -Filter $installerName -File
    if (!$built) { throw "Installationsfilen för version $next hittades inte." }
    if ($Editor) {
        $own = Join-Path $bundleDir "Urval_${next}_x64-editor-setup.exe"
        Move-Item -LiteralPath $built.FullName $own -Force
        $built = Get-Item -LiteralPath $own
    } elseif (!(Test-Path -LiteralPath ($built.FullName + '.sig'))) { throw 'Signaturfilen (.sig) för uppdateringen skapades inte.' }
    $versionLine = [regex]'"version"\s*:\s*"[^"]+"'
    [IO.File]::WriteAllText($config, $versionLine.Replace($originalConfig, ('"version": "' + $next + '"'), 1))
    $built | Select-Object FullName, @{ n = 'MB'; e = { [math]::Round($_.Length / 1MB, 1) } }
} finally {
    $lock.Dispose()
}
