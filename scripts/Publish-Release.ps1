param(
    [Parameter(Mandatory=$true)][string]$Notes,
    [string]$SourceArchive,
    [string]$KeyPath = (Join-Path $env:USERPROFILE '.rustsound-release-keys\release.pk8'),
    [ValidateSet('release','dist')][string]$Profile = 'release',
    [switch]$DistributionApproved
)
$ErrorActionPreference = 'Stop'
if (-not $DistributionApproved) { throw 'Explicit distribution approval is required.' }
$Notes = (Resolve-Path -LiteralPath $Notes).Path
if ($SourceArchive) { $SourceArchive = (Resolve-Path -LiteralPath $SourceArchive).Path }
$KeyPath = (Resolve-Path -LiteralPath $KeyPath).Path
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Set-Location $root
if ($KeyPath.StartsWith($root.TrimEnd('\') + '\', [StringComparison]::OrdinalIgnoreCase)) { throw 'Private key must be outside project.' }
$config = Get-Content -LiteralPath 'release-config.json' -Raw | ConvertFrom-Json
if ($config.repository -notmatch '^[A-Za-z0-9_.-]{1,100}/[A-Za-z0-9_.-]{1,100}$' -or [Convert]::FromBase64String($config.public_key).Length -ne 32) { throw 'Invalid release configuration' }
$manifest = Get-Content -LiteralPath 'Cargo.toml' -Raw
$version = [regex]::Match($manifest, '(?m)^version\s*=\s*"([^"\r\n]+)"').Groups[1].Value
if ($version -notmatch '^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(-[0-9A-Za-z.-]+)?$') { throw 'Unsupported release version' }
if ($manifest -match 'GPL-3\.0' -and -not $SourceArchive) { throw 'GPL release requires a corresponding source archive.' }
if ($SourceArchive -and ([IO.Path]::GetExtension($SourceArchive) -ne '.zip' -or (Get-Item -LiteralPath $SourceArchive).Length -eq 0)) { throw 'Provide a nonempty corresponding-source ZIP.' }
& (Join-Path $root 'build-v020.ps1') -Profile $Profile
$setup = Join-Path $root "target\$Profile\Rustsound-Setup.exe"
$app = Join-Path $root "target\$Profile\rustsound.exe"
$out = Join-Path $root "target\$Profile\latest.json"
& cargo run --quiet --locked -p rc-core --bin release-sign -- sign $KeyPath $config.repository $config.public_key $setup $out $Notes
if ($LASTEXITCODE -ne 0) { throw 'Manifest signing failed' }
$hash = Join-Path $root "target\$Profile\SHA256SUMS.txt"
$assets = @($setup, $app, $out)
if ($SourceArchive) { $assets += $SourceArchive }
$names = $assets | ForEach-Object { Split-Path -Leaf $_ }
if (@($names | Select-Object -Unique).Count -ne $assets.Count -or 'SHA256SUMS.txt' -in $names) { throw 'Conflicting asset names' }
$lines = $assets | ForEach-Object { '{0}  {1}' -f (Get-FileHash -LiteralPath $_ -Algorithm SHA256).Hash.ToLowerInvariant(), (Split-Path -Leaf $_) }
[IO.File]::WriteAllLines($hash, [string[]]$lines, [Text.UTF8Encoding]::new($false))
$assets += $hash
$ghArgs = @('release','create',"v$version",'--repo',$config.repository,'--draft','--title',"Rustsound $version",'--notes-file',$Notes)
if ($version.Contains('-')) { $ghArgs += '--prerelease' }
$ghArgs += $assets
& gh @ghArgs
if ($LASTEXITCODE -ne 0) { throw 'GitHub draft creation failed; inspect existing drafts before retrying.' }
Write-Host 'Draft created; verify assets and license compliance before publishing manually.'
