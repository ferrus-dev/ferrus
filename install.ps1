[CmdletBinding()]
param(
    [ValidateSet("all", "ferrus", "nano", "desktop")]
    [string]$Components = $(if ($env:FERRUS_INSTALL_COMPONENTS) { $env:FERRUS_INSTALL_COMPONENTS } else { "all" }),
    [switch]$Help
)

$ErrorActionPreference = "Stop"

if ($Help) {
    Write-Host @"
Usage: install.ps1 [-Components all|ferrus|nano|desktop] [-Help]

Components default to FERRUS_INSTALL_COMPONENTS, or all when unset.
  all      Install ferrus and ferrus-nano when available (default).
  ferrus   Install only ferrus; retain any existing ferrus-nano.
  nano     Install only ferrus-nano; fail if unavailable; retain existing ferrus.
  desktop  Install only the desktop application.

The first three download the same release archive. Selecting ferrus does not
disable the Nano support compiled into the ferrus binary. The desktop
application is not part of all. It has an archive of its own, brings the
ferrus that it needs, and leaves installed binaries as they are.
"@
    return
}

# Parameter validation does not validate a default supplied by the environment.
if ($Components -notin @("all", "ferrus", "nano", "desktop")) {
    throw "invalid components: $Components (expected all, ferrus, nano, or desktop)"
}

$Binaries = switch ($Components) {
    "all"    { "ferrus"; "ferrus-nano" }
    "ferrus" { "ferrus" }
    "nano"   { "ferrus-nano" }
}

$Repo = if ($env:FERRUS_INSTALL_REPO) { $env:FERRUS_INSTALL_REPO } else { "ferrus-dev/ferrus" }
$Version = if ($env:FERRUS_INSTALL_VERSION) { $env:FERRUS_INSTALL_VERSION } else { "latest" }
$Target = ""
$Archive = ""
$ChecksumFile = ""
$ReleaseUrl = ""
$ChecksumUrl = ""
$InstallDir = ""
$TempDir = ""
$HasChecksum = $false

function Get-Target {
    $arch = $env:PROCESSOR_ARCHITECTURE
    $archWow64 = $env:PROCESSOR_ARCHITEW6432

    if ($archWow64) {
        $arch = $archWow64
    }

    if (-not $arch) {
        try {
            $arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
        } catch {
            $arch = $null
        }
    }

    if (-not $arch) {
        throw "failed to detect Windows architecture"
    }

    switch ($arch.ToUpperInvariant()) {
        "AMD64" { return "x86_64-pc-windows-msvc" }
        "X64"   { return "x86_64-pc-windows-msvc" }
        "ARM64" { throw "unsupported Windows architecture: ARM64. Supported target: x86_64" }
        default { throw "unsupported Windows architecture: $arch. Supported target: x86_64" }
    }
}

function Resolve-Urls {
    if ($Version -eq "latest") {
        "https://github.com/$Repo/releases/latest/download/$Archive"
        "https://github.com/$Repo/releases/latest/download/$ChecksumFile"
    } else {
        "https://github.com/$Repo/releases/download/$Version/$Archive"
        "https://github.com/$Repo/releases/download/$Version/$ChecksumFile"
    }
}

function Get-InstallDir {
    if ($env:FERRUS_INSTALL_DIR) {
        return $env:FERRUS_INSTALL_DIR
    }

    if ($Components -eq "desktop") {
        if (-not $env:LOCALAPPDATA) {
            throw "LOCALAPPDATA is not set"
        }
        return (Join-Path $env:LOCALAPPDATA "Programs")
    }

    if ($env:LOCALAPPDATA) {
        return (Join-Path $env:LOCALAPPDATA "ferrus\bin")
    }

    return (Join-Path $HOME ".local\bin")
}

function Download-File {
    param(
        [string]$Url,
        [string]$Output,
        [string]$Label,
        [string]$AssetName,
        [bool]$AllowMissing = $false
    )

    try {
        $requestParams = @{
            Uri     = $Url
            OutFile = $Output
        }

        if ($PSVersionTable.PSEdition -ne "Core") {
            $requestParams.UseBasicParsing = $true
        }

        Invoke-WebRequest @requestParams
        return $true
    } catch {
        $statusCode = $null
        if ($_.Exception.Response -and $_.Exception.Response.StatusCode) {
            $statusCode = [int]$_.Exception.Response.StatusCode
        }

        if ($statusCode -eq 404 -and $AllowMissing) {
            return $false
        }

        if ($statusCode -eq 404) {
            throw "$Label was not found: $Url`nhint: the requested release may not include asset $AssetName for version $Version"
        }

        if ($statusCode) {
            throw "failed to download $Label from $Url (HTTP $statusCode)"
        }

        throw "failed to download $Label from $Url"
    }
}

function Download-Archive {
    Download-File -Url $ReleaseUrl -Output (Join-Path $TempDir $Archive) -Label "release archive" -AssetName $Archive | Out-Null
}

function Download-Checksum {
    $checksumPath = Join-Path $TempDir $ChecksumFile
    if (Download-File -Url $ChecksumUrl -Output $checksumPath -Label "checksum file" -AssetName $ChecksumFile -AllowMissing $true) {
        return $true
    }

    if ($Version -eq "latest") {
        throw "checksum file was not found: $ChecksumUrl`nhint: the latest release is expected to publish asset $ChecksumFile"
    }

    Write-Warning "checksum file $ChecksumFile is not available for $Version; proceeding without checksum verification for this pinned install"
    return $false
}

function Verify-Checksum {
    if (-not $HasChecksum) {
        return
    }

    $checksum = (Get-Content (Join-Path $TempDir $ChecksumFile) | Select-Object -First 1).Split(" ", [System.StringSplitOptions]::RemoveEmptyEntries)[0]
    if (-not $checksum) {
        throw "checksum file is empty or malformed: $ChecksumFile"
    }

    $actualChecksum = (Get-FileHash (Join-Path $TempDir $Archive) -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($checksum.ToLowerInvariant() -ne $actualChecksum) {
        throw "checksum verification failed for $Archive`nexpected: $checksum`nactual:   $actualChecksum"
    }
}

function Verify-ArchiveLayout {
    Expand-Archive -Path (Join-Path $TempDir $Archive) -DestinationPath $TempDir -Force
    # Validate every selected binary before changing an existing installation.
    foreach ($binary in $Binaries) {
        $expectedEntry = "ferrus-$Target/$binary.exe"
        if (Test-Path (Join-Path $TempDir $expectedEntry) -PathType Leaf) {
            $binary
        } else {
            # Older releases contain only ferrus.
            if ($Components -eq "all" -and $binary -eq "ferrus-nano") {
                Write-Warning "this release does not include ferrus-nano; installing only ferrus"
                if (Test-Path (Join-Path $InstallDir "ferrus-nano.exe")) {
                    Write-Warning "existing $(Join-Path $InstallDir 'ferrus-nano.exe') was retained and may be incompatible. Remove it or install a release that includes Nano."
                }
            } else {
                throw "archive does not contain expected binary entry: $expectedEntry"
            }
        }
    }
}

function Install-Binaries {
    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    if ($Components -ne "nano") {
        New-Item -ItemType Directory -Force -Path (Join-Path $HOME ".ferrus\projects") | Out-Null
    }
    foreach ($binary in $Binaries) {
        $destination = Join-Path $InstallDir "$binary.exe"
        if (Test-Path $destination) {
            Write-Warning "overwriting existing installation at $destination"
        }
        Copy-Item (Join-Path $TempDir "ferrus-$Target/$binary.exe") $destination -Force
    }
}

function Print-Success {
    foreach ($binary in $Binaries) {
        $destination = Join-Path $InstallDir "$binary.exe"
        $installedVersion = ""
        try {
            $installedVersion = (& $destination --version 2>$null)
        } catch {
            $installedVersion = ""
        }
        Write-Host "installed $binary to $destination"
        if ($installedVersion) {
            Write-Host "version: $installedVersion"
        } else {
            Write-Warning "failed to determine installed $binary version"
        }
    }

    $pathEntries = $env:PATH -split ';'
    if ($pathEntries -notcontains $InstallDir) {
        Write-Warning "$InstallDir is not on PATH"
        Write-Warning "add this to your PowerShell profile:"
        Write-Warning "  `$env:PATH = `"$InstallDir;`$env:PATH`""
    }
}

# The window and its ferrus have to be of one version, so a running one is not replaced.
function Assert-AppIsClosed {
    foreach ($program in $AppPrograms) {
        $path = Join-Path $App $program
        if (-not (Test-Path $path -PathType Leaf)) {
            continue
        }

        try {
            # Windows lets nobody write to a program that runs.
            [System.IO.File]::Open($path, "Open", "ReadWrite", "None").Dispose()
        } catch [System.IO.IOException] {
            throw "$App is open. Quit it, and run this again."
        }
    }
}

function Install-App {
    Expand-Archive -Path (Join-Path $TempDir $Archive) -DestinationPath $TempDir -Force
    $package = "ferrus-desktop-$Target"
    foreach ($program in $AppPrograms) {
        if (-not (Test-Path (Join-Path $TempDir "$package/$program") -PathType Leaf)) {
            throw "archive does not contain expected entry: $package/$program"
        }
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    # Copy it next to its place first, so that a failure leaves the installed one alone.
    $stage = Join-Path $InstallDir (".ferrus-install-" + [System.Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Path $stage | Out-Null
    $previous = Join-Path $stage "previous"
    try {
        Copy-Item (Join-Path $TempDir $package) (Join-Path $stage "Ferrus") -Recurse
        Assert-AppIsClosed
        if (Test-Path $App) {
            Write-Warning "overwriting existing installation at $App"
            Move-Item $App $previous
        }
        Move-Item (Join-Path $stage "Ferrus") $App
    } finally {
        if ((Test-Path $previous) -and -not (Test-Path $App)) {
            Move-Item $previous $App
        }
        Remove-Item -Recurse -Force $stage
    }
}

function Add-ToStartMenu {
    if (-not $env:APPDATA) {
        return
    }

    try {
        $menu = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
        New-Item -ItemType Directory -Force -Path $menu | Out-Null
        $shell = New-Object -ComObject WScript.Shell
        $shortcut = $shell.CreateShortcut((Join-Path $menu "Ferrus.lnk"))
        $shortcut.TargetPath = Join-Path $App "ferrus-desktop.exe"
        $shortcut.WorkingDirectory = $HOME
        $shortcut.Description = "Work on a project with coding agents"
        $shortcut.Save()
    } catch {
        # The application is installed all the same.
        Write-Warning "there is no entry in the Start menu: $($_.Exception.Message)"
    }
}

function Print-AppSuccess {
    Write-Host "installed Ferrus to $App"
    $installedVersion = ""
    try {
        $installedVersion = (& (Join-Path $App "ferrus.exe") --version 2>$null)
    } catch {
        $installedVersion = ""
    }
    if ($installedVersion) {
        Write-Host "version: $installedVersion"
    } else {
        Write-Warning "failed to determine the installed version"
    }
    Write-Host "open Ferrus from the Start menu, or run: $(Join-Path $App 'ferrus-desktop.exe')"
}

$Target = Get-Target
$Archive = if ($Components -eq "desktop") { "ferrus-desktop-$Target.zip" } else { "ferrus-$Target.zip" }
$ChecksumFile = "$Archive.sha256"
# A shortcut needs the whole path.
$InstallDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath((Get-InstallDir))
$App = Join-Path $InstallDir "Ferrus"
$AppPrograms = "ferrus-desktop.exe", "ferrus.exe"
if ($Components -eq "desktop") {
    Assert-AppIsClosed
}

$ReleaseUrl, $ChecksumUrl = Resolve-Urls

Write-Host "installing ferrus components: $Components ($Version) for $Target"
Write-Host "download: $ReleaseUrl"

$TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("ferrus-install-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $TempDir | Out-Null

try {
    Download-Archive
    $HasChecksum = Download-Checksum
    Verify-Checksum
    if ($Components -eq "desktop") {
        Install-App
        # The application updates itself beside its place, where the menu is not to look for it.
        if ($env:FERRUS_INSTALL_MENU -ne "0") {
            Add-ToStartMenu
        }
        Print-AppSuccess
    } else {
        $Binaries = @(Verify-ArchiveLayout)
        Install-Binaries
        Print-Success
    }
} finally {
    if (Test-Path $TempDir) {
        Remove-Item -Recurse -Force $TempDir
    }
}
