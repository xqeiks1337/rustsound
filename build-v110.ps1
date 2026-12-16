param([ValidateSet('release','dist')][string]$Profile = 'release')
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
function Invoke-CargoChecked {
    param([Parameter(Mandatory = $true)][string[]]$CargoArgs)
    & cargo @CargoArgs
    if ($LASTEXITCODE -ne 0) { throw "Cargo failed: $LASTEXITCODE" }
}
$targetDir = Join-Path $PSScriptRoot 'target'
$profileArgs = @('--profile', $Profile, '--target-dir', $targetDir, '--locked')
$oldPayload = $env:RUSTSOUND_PAYLOAD_PATH
$oldRepo = $env:RUSTSOUND_RELEASE_REPO
$oldKey = $env:RUSTSOUND_UPDATE_PUBLIC_KEY
try {
    if (Test-Path -LiteralPath 'release-config.json') {
        $config = Get-Content -LiteralPath 'release-config.json' -Raw | ConvertFrom-Json
        if ($config.repository -notmatch '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$' -or [Convert]::FromBase64String($config.public_key).Length -ne 32) { throw 'Invalid release configuration' }
        $env:RUSTSOUND_RELEASE_REPO = $config.repository
        $env:RUSTSOUND_UPDATE_PUBLIC_KEY = $config.public_key
    } else {
        Remove-Item Env:RUSTSOUND_RELEASE_REPO, Env:RUSTSOUND_UPDATE_PUBLIC_KEY -ErrorAction SilentlyContinue
        Write-Warning 'No release-config.json: local build, signed network updates disabled.'
    }
    # Never embed an outdated EXE by accidentally running workspace builds in parallel.
    Remove-Item Env:RUSTSOUND_PAYLOAD_PATH -ErrorAction SilentlyContinue
    Invoke-CargoChecked -CargoArgs @('check', '--workspace', '--all-targets', '--locked', '--target-dir', $targetDir)
    Invoke-CargoChecked -CargoArgs @('test', '--workspace', '--locked', '--target-dir', $targetDir)
    Invoke-CargoChecked -CargoArgs @('clippy', '--workspace', '--all-targets', '--locked', '--target-dir', $targetDir, '--', '-D', 'warnings')
    Invoke-CargoChecked -CargoArgs (@('build', '-p', 'rc-app') + $profileArgs)
    $exe = Join-Path $targetDir "$Profile\rustsound.exe"
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw "Missing app EXE: $exe" }
    $env:RUSTSOUND_PAYLOAD_PATH = (Resolve-Path -LiteralPath $exe).Path
    Invoke-CargoChecked -CargoArgs (@('build', '-p', 'rc-installer') + $profileArgs)
    $setup = Join-Path $targetDir "$Profile\Rustsound-Setup.exe"
    if (-not (Test-Path -LiteralPath $setup -PathType Leaf)) { throw "Missing Setup EXE: $setup" }
    $hashes = Get-FileHash -Algorithm SHA256 $exe, $setup
    $hashes | Format-List
    $hashes | ForEach-Object { "{0}  {1}" -f $_.Hash.ToLowerInvariant(), (Split-Path -Leaf $_.Path) } | Set-Content -LiteralPath (Join-Path $targetDir "$Profile\SHA256SUMS.txt") -Encoding ASCII
    Write-Host "Application: $exe"
    Write-Host "Installer: $setup"
} finally {
    $env:RUSTSOUND_RELEASE_REPO = $oldRepo
    $env:RUSTSOUND_UPDATE_PUBLIC_KEY = $oldKey
    if ($null -eq $oldPayload) { Remove-Item Env:RUSTSOUND_PAYLOAD_PATH -ErrorAction SilentlyContinue }
    else { $env:RUSTSOUND_PAYLOAD_PATH = $oldPayload }
}
