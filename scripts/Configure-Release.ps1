param(
    [Parameter(Mandatory=$true)][string]$Repository,
    [string]$KeyPath = (Join-Path $env:USERPROFILE '.rustsound-release-keys\release.pk8')
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Set-Location $root
if ($Repository -notmatch '^[A-Za-z0-9_.-]{1,100}/[A-Za-z0-9_.-]{1,100}$' -or ($Repository.Split('/') | Where-Object { $_ -in '.', '..' })) { throw 'Invalid owner/repo' }
$config = Join-Path $root 'release-config.json'
if (Test-Path -LiteralPath $config) { throw 'Existing release-config.json will not be overwritten.' }
$key = [IO.Path]::GetFullPath($KeyPath)
if ($key.StartsWith($root.TrimEnd('\') + '\', [StringComparison]::OrdinalIgnoreCase)) { throw 'The private key must be outside the project.' }
$keyDir = Split-Path -Parent $key
if (-not (Test-Path -LiteralPath $keyDir)) {
    New-Item -ItemType Directory -Path $keyDir | Out-Null
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    & icacls.exe $keyDir /inheritance:r /grant:r "*${sid}:(OI)(CI)F" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Cannot restrict key directory ACL.' }
}
# Do not change ACL of an existing directory: its owner must secure it first.
if ((Get-Item -LiteralPath $keyDir).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Key directory must not be a reparse point.' }
if (Test-Path -LiteralPath $key) {
    if ((Get-Item -LiteralPath $key).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Key must not be a reparse point.' }
    $public = & cargo run --quiet --locked -p rc-core --bin release-sign -- public-key $key
} else {
    $public = & cargo run --quiet --locked -p rc-core --bin release-sign -- keygen $key
}
if ($LASTEXITCODE -ne 0) { throw 'release-sign failed' }
$public = ($public -join '').Trim()
if ([Convert]::FromBase64String($public).Length -ne 32) { throw 'Invalid public key' }
$json = @{ repository = $Repository; public_key = $public } | ConvertTo-Json
# CreateNew prevents a concurrent configuration from being overwritten.
$stream = [IO.File]::Open($config, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
try {
    $bytes = [Text.UTF8Encoding]::new($false).GetBytes($json + "`n")
    $stream.Write($bytes, 0, $bytes.Length)
    $stream.Flush($true)
} finally { $stream.Dispose() }
Write-Host "Configured $Repository. Keep $key private and backed up."
