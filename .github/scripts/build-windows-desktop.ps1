# Build, package, and verify the desktop application. Keep these identical to install.ps1 and the asset upload paths.
$ErrorActionPreference = "Stop"

$name = "ferrus-desktop-x86_64-pc-windows-msvc"
$archive = "$name.zip"
& desktop/bundle-windows.ps1
New-Item -ItemType Directory -Force -Path dist | Out-Null
Compress-Archive -Path "desktop/target/$name" -DestinationPath "dist/$archive" -Force
$hash = (Get-FileHash "dist/$archive" -Algorithm SHA256).Hash.ToLowerInvariant()
Set-Content -Path "dist/$archive.sha256" -Value "$hash  $archive"

# Install what was packaged, the way a user does.
$packages = Join-Path $PWD "dist"
$smoke = Join-Path ([System.IO.Path]::GetTempPath()) ("ferrus-smoke-" + [System.Guid]::NewGuid().ToString("N"))
function Invoke-WebRequest {
    param($Uri, $OutFile, [switch]$UseBasicParsing)
    $asset = ([Uri]$Uri).Segments[-1]
    Copy-Item (Join-Path $packages $asset) $OutFile
}
$env:FERRUS_INSTALL_DIR = Join-Path $smoke "apps"
$env:APPDATA = Join-Path $smoke "roaming"
& ./install.ps1 -Components desktop

$app = Join-Path $smoke "apps/Ferrus"
foreach ($file in "LICENSE", "NOTICE") {
    if (-not (Test-Path (Join-Path $app $file) -PathType Leaf)) { throw "$file is missing" }
}
if (-not (Test-Path (Join-Path $env:APPDATA "Microsoft/Windows/Start Menu/Programs/Ferrus.lnk"))) {
    throw "there is no entry in the Start menu"
}
foreach ($program in "ferrus-desktop.exe", "ferrus.exe") {
    $bytes = [System.IO.File]::ReadAllBytes((Join-Path $app $program))
    if ([System.Text.Encoding]::ASCII.GetString($bytes) -match "(?i)vcruntime140\.dll") {
        throw "$program needs the Visual C++ Redistributable"
    }
}

# The window starts this one for each project.
$env:USERPROFILE = Join-Path $smoke "home"
New-Item -ItemType Directory -Force -Path $env:USERPROFILE | Out-Null
$ferrus = Join-Path $app "ferrus.exe"
& $ferrus --version
if ($LASTEXITCODE -ne 0) { throw "ferrus does not run" }
& $ferrus bridge --help | Out-Null
if ($LASTEXITCODE -ne 0) { throw "ferrus has no bridge" }

$window = Start-Process (Join-Path $app "ferrus-desktop.exe") -PassThru
# Without this, the exit code of a process that has ended is not known.
$null = $window.Handle
try {
    $deadline = (Get-Date).AddSeconds(60)
    while ($true) {
        $window.Refresh()
        if ($window.HasExited) { throw "the application ended with $($window.ExitCode)" }
        if ($window.MainWindowTitle -eq "Ferrus") { break }
        if ((Get-Date) -gt $deadline) { throw "no window came" }
        Start-Sleep -Seconds 1
    }
    Write-Host "the window is open"
} finally {
    if (-not $window.HasExited) {
        $window.Kill()
        $window.WaitForExit()
    }
}
Remove-Item -Recurse -Force $smoke -ErrorAction SilentlyContinue
