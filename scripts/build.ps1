#Requires -Version 7.0
[CmdletBinding()]
param([switch]$Offline)

$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $PSScriptRoot
$rustup = Join-Path $project '.artifacts\rustup'
$cargo = Join-Path $project '.artifacts\cargo'
$localCargo = Join-Path $cargo 'bin\cargo.exe'
$targetDir = Join-Path $project '.artifacts\rust-target'
$previous = @{
    RUSTUP_HOME = $env:RUSTUP_HOME
    CARGO_HOME = $env:CARGO_HOME
    CARGO_TARGET_DIR = $env:CARGO_TARGET_DIR
    MXC_TELEMETRY_COMPONENT_PATH = $env:MXC_TELEMETRY_COMPONENT_PATH
}

Push-Location -LiteralPath $project
try {
    $cargoExe = 'cargo.exe'
    if (Test-Path -LiteralPath $localCargo) {
        $env:RUSTUP_HOME = $rustup
        $env:CARGO_HOME = $cargo
        $cargoExe = $localCargo
    }
    $env:CARGO_TARGET_DIR = $targetDir
    $env:MXC_TELEMETRY_COMPONENT_PATH = ''

    $cargoArgs = @('build', '--locked', '--bins')
    if ($Offline) { $cargoArgs += '--offline' }
    & $cargoExe @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw "Cargo build failed with exit code $LASTEXITCODE." }

    $dist = Join-Path $project 'dist'
    New-Item -Path $dist -ItemType Directory -Force | Out-Null
    foreach ($name in 'mxcshell.exe', 'artifact-worker.exe') {
        Copy-Item -LiteralPath (Join-Path $targetDir "debug\$name") -Destination $dist -Force
    }
    Get-Item -LiteralPath (Join-Path $dist 'mxcshell.exe'), (Join-Path $dist 'artifact-worker.exe')
}
finally {
    foreach ($entry in $previous.GetEnumerator()) {
        [Environment]::SetEnvironmentVariable($entry.Key, $entry.Value, 'Process')
    }
    Pop-Location
}
