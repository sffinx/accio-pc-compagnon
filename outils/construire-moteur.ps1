# Compilation locale du moteur Punktfunk épinglé, identique à la recette GitHub.
[CmdletBinding()]
param(
    [string] $Travail = (Join-Path $env:LOCALAPPDATA 'AccioPC-dev/compilation-native'),
    [string] $Destination = (Join-Path (Split-Path $PSScriptRoot -Parent) 'target/engine')
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$depot = Split-Path $PSScriptRoot -Parent
$source = Join-Path $Travail 'source'
$cible = Join-Path $Travail 'target'
& python (Join-Path $depot 'moteur-natif/prepare.py') $source
$ancienTarget = $env:CARGO_TARGET_DIR
$anciensFlags = $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
try {
    $env:CARGO_TARGET_DIR = $cible
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = '-C target-feature=+crt-static'
    $manifest = Join-Path $source 'Cargo.toml'
    & cargo +1.96.0 build --manifest-path $manifest --locked --release --target x86_64-pc-windows-msvc -p punktfunk-host --no-default-features --features nvenc,qsv --bin punktfunk-host
    & cargo +1.96.0 build --manifest-path $manifest --locked --release --target x86_64-pc-windows-msvc -p punktfunk-capture-worker
    if (Test-Path -LiteralPath (Join-Path $Destination 'accio-pc-moteur.exe')) {
        throw 'La destination contient un ancien moteur. Choisir un dossier vide pour le paquet natif.'
    }
    New-Item -ItemType Directory -Force -Path $Destination | Out-Null
    foreach ($nom in @('punktfunk-host.exe','punktfunk-capture-worker.exe')) {
        Copy-Item -LiteralPath (Join-Path $cible "x86_64-pc-windows-msvc/release/$nom") -Destination $Destination
    }
    Write-Output "Moteur natif compilé : $Destination"
} finally {
    $env:CARGO_TARGET_DIR = $ancienTarget
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $anciensFlags
}
