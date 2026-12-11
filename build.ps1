$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$cargoPath = (Get-Command cargo -ErrorAction SilentlyContinue).Source
if (-not $cargoPath) {
    $userCargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
    if (Test-Path -LiteralPath $userCargo) { $cargoPath = $userCargo }
}
$localToolchain = Join-Path $PSScriptRoot 'target\local-toolchain'
$localCargo = Join-Path $localToolchain 'cargo\bin\cargo.exe'
$originalPath = $env:PATH
$originalCargoHome = $env:CARGO_HOME
$originalRustupHome = $env:RUSTUP_HOME
$originalEncodedRustflags = $env:CARGO_ENCODED_RUSTFLAGS
try {
    if (-not $cargoPath -and (Test-Path -LiteralPath $localCargo)) {
        $cargoPath = $localCargo
        $env:CARGO_HOME = Join-Path $localToolchain 'cargo'
        $env:RUSTUP_HOME = Join-Path $localToolchain 'rustup'
        $nativeLibraries = Join-Path $localToolchain 'native'
        if (Test-Path -LiteralPath (Join-Path $nativeLibraries 'libwinsqlite3.a')) {
            $rustflags = @()
            if ($originalEncodedRustflags) {
                $rustflags = @($originalEncodedRustflags -split [char]31)
            } elseif ($env:RUSTFLAGS) {
                $rustflags = @($env:RUSTFLAGS.Trim() -split '\s+')
            }
            $env:CARGO_ENCODED_RUSTFLAGS = ($rustflags + "-Lnative=$nativeLibraries") -join [char]31
        }
    }
    if (-not $cargoPath) {
        throw 'Rust was not found. Install Rust and the Windows build tools listed in README.md.'
    }
    $env:PATH = (Split-Path -Parent $cargoPath) + ';' + $env:PATH
    & $cargoPath build --release --locked
    if ($LASTEXITCODE -ne 0) { throw 'Rust build failed' }
} finally {
    $env:PATH = $originalPath
    $env:CARGO_HOME = $originalCargoHome
    $env:RUSTUP_HOME = $originalRustupHome
    $env:CARGO_ENCODED_RUSTFLAGS = $originalEncodedRustflags
}
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'target\release\muisland.exe') -Destination (Join-Path $PSScriptRoot 'Muisland.exe') -Force
Start-Process -FilePath (Join-Path $PSScriptRoot 'Muisland.exe')
