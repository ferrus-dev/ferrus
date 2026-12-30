# Build desktop\target\ferrus-desktop-TARGET: the window, and the ferrus it starts for each project.
$ErrorActionPreference = "Stop"

$target = "x86_64-pc-windows-msvc"
$name = "ferrus-desktop-$target"
$flags = $env:RUSTFLAGS
Push-Location $PSScriptRoot
try {
    # With the C runtime in them, so that nobody has to install the Visual C++ Redistributable first.
    $env:RUSTFLAGS = "$flags -C target-feature=+crt-static".Trim()
    cargo build --locked --release --target $target --target-dir target
    if ($LASTEXITCODE -ne 0) { throw "the window was not built" }
    cargo build --locked --profile dist --features bridge --bin ferrus --target $target `
        --manifest-path ../Cargo.toml --target-dir ../target
    if ($LASTEXITCODE -ne 0) { throw "ferrus was not built" }

    $bundle = Join-Path "target" $name
    if (Test-Path $bundle) { Remove-Item -Recurse -Force $bundle }
    New-Item -ItemType Directory -Force -Path $bundle | Out-Null
    Copy-Item "target/$target/release/ferrus-desktop.exe", "../target/$target/dist/ferrus.exe" $bundle
    Copy-Item "../LICENSE", "../NOTICE" $bundle
    Write-Host "built $(Resolve-Path $bundle)"
} finally {
    $env:RUSTFLAGS = $flags
    Pop-Location
}
