# Builds a new diagnostic package directory, never existing dist files.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$OutputDirectory)
$ErrorActionPreference = 'Stop'
if (Test-Path -LiteralPath $OutputDirectory) {
    throw 'Choose a new, empty output directory path; existing data is not overwritten.'
}

$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$output = (New-Item -ItemType Directory -Path $OutputDirectory).FullName
$portableStage = Join-Path $output 'portable'
New-Item -ItemType Directory -Path $portableStage | Out-Null
$payloadBackup = $env:RUSTSOUND_PAYLOAD_PATH
$previousFlags = $env:CARGO_ENCODED_RUSTFLAGS
$previousTarget = $env:CARGO_TARGET_DIR
Push-Location -LiteralPath $root
try {
    # Use an isolated target and reproducible path aliases; never replace the developer's last EXE.
    $env:CARGO_TARGET_DIR = Join-Path $root 'target/windows-audit-direct'
    $env:CARGO_ENCODED_RUSTFLAGS = @('-C','target-feature=+crt-static',
        "--remap-path-prefix=$root=/src/rustsound",
        "--remap-path-prefix=$env:USERPROFILE=/build/user") -join [char]31
    $metadata = & cargo metadata --format-version 1 --no-deps --locked
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
    $target = ($metadata | Out-String | ConvertFrom-Json).target_directory
    if (-not $target) { throw 'Cargo target directory is missing' }

    $triple = 'x86_64-pc-windows-msvc'
    # Do not embed any environment supplied credential; audit packages run unconfigured.
    foreach ($name in @('RUSTSOUND_SC_CLIENT_ID','RUSTSOUND_OAUTH_BROKER','RUSTSOUND_OAUTH_REDIRECT')) {
        if ([Environment]::GetEnvironmentVariable($name)) { throw "Unset $name before an audit build" }
    }
    $hostLine = (& rustc -vV | Select-String '^host: ').Line
    $buildArgs = @('build','--release','--offline','--locked','-j','3')
    $release = Join-Path $target 'release'
    if ($hostLine -ne "host: $triple") {
        $buildArgs += @('--target',$triple)
        $release = Join-Path $target "$triple/release"
    }
    & cargo @buildArgs -p rc-app
    if ($LASTEXITCODE -ne 0) { throw 'Portable build failed' }
    $app = Join-Path $release 'rustsound.exe'
    Copy-Item -LiteralPath $app -Destination (Join-Path $output 'rustsound.exe')
    $env:RUSTSOUND_PAYLOAD_PATH = Join-Path $output 'rustsound.exe'
    & cargo @buildArgs -p rc-installer
    if ($LASTEXITCODE -ne 0) { throw 'Setup build failed' }
    Copy-Item -LiteralPath (Join-Path $release 'Rustsound-Setup.exe') -Destination $output

    Copy-Item -LiteralPath $env:RUSTSOUND_PAYLOAD_PATH -Destination $portableStage
    New-Item -ItemType File -Path (Join-Path $portableStage 'portable.flag') | Out-Null
    $zip = Join-Path $output 'Rustsound-Portable.zip'
    Compress-Archive -LiteralPath (Join-Path $portableStage 'rustsound.exe'), (Join-Path $portableStage 'portable.flag') -DestinationPath $zip

    $names = @('rustsound.exe', 'Rustsound-Setup.exe', 'Rustsound-Portable.zip')
    $artifacts = foreach ($name in $names) {
        $path = Join-Path $output $name
        [ordered]@{
            file = $name
            bytes = (Get-Item -LiteralPath $path).Length
            sha256 = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
        }
    }
    $artifacts | ForEach-Object { "$($_.sha256)  $($_.file)" } |
        Set-Content -LiteralPath (Join-Path $output 'SHA256SUMS.txt') -Encoding ascii

    $commit = $null
    $dirty = $null
    if (Get-Command git -ErrorAction SilentlyContinue) {
        if (Test-Path -LiteralPath (Join-Path $root '.git')) {
            $head = & git rev-parse --verify HEAD
            if ($LASTEXITCODE -eq 0) {
                $commit = [string]$head
                $dirty = [bool](& git status --porcelain)
            }
        }
    }
    $rustc = & rustc --version
    if ($LASTEXITCODE -ne 0) { throw 'rustc --version failed' }
    $cargo = & cargo --version
    if ($LASTEXITCODE -ne 0) { throw 'cargo --version failed' }
    [ordered]@{
        source_commit = $commit
        source_dirty = $dirty
        target = $triple
        profile = 'release'
        cargo_lock_sha256 = (Get-FileHash -LiteralPath 'Cargo.lock' -Algorithm SHA256).Hash
        rustc = [string]$rustc
        cargo = [string]$cargo
        artifacts = $artifacts
    } | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $output 'release-manifest.json') -Encoding utf8
    $tree = & cargo tree --locked --target $triple -p rc-app -p rc-installer -e normal,build
    if ($LASTEXITCODE -ne 0) { throw 'cargo tree failed' }
    $tree = $tree | ForEach-Object { $_ -replace [regex]::Escape($root), '.' }
    $tree | Set-Content -LiteralPath (Join-Path $output 'dependencies.txt') -Encoding utf8
    & (Join-Path $PSScriptRoot 'Test-WindowsPackage.ps1') -ReleaseDirectory $output
    & python (Join-Path $PSScriptRoot 'verify-windows-audit.py') $output $target
    if ($LASTEXITCODE -ne 0) { throw 'Binary structure, privacy or Setup payload verification failed' }
} finally {
    $env:RUSTSOUND_PAYLOAD_PATH = $payloadBackup
    $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags
    $env:CARGO_TARGET_DIR = $previousTarget
    Pop-Location
}
