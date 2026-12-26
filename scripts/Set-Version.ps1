param([Parameter(Mandatory=$true)][string]$Version)
$ErrorActionPreference = 'Stop'
if ($Version -notmatch '^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(-[0-9A-Za-z.-]+)?$') { throw 'Invalid version' }
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Set-Location $root
$manifest = Join-Path $root 'Cargo.toml'
$lock = Join-Path $root 'Cargo.lock'
$m = [IO.File]::ReadAllText($manifest)
$l = [IO.File]::ReadAllText($lock)
$rx = [regex]'(?m)^version\s*=\s*"([^"\r\n]+)"'
$old = $rx.Match($m).Groups[1].Value
if (-not $old) { throw 'Workspace version not found' }
$local = [regex]'(?m)(^name = "rc-(?:app|audio|core|installer|net|ui|ui-core)"\r?\nversion = ")([^"\r\n]+)(")'
$localMatches = $local.Matches($l)
if ($localMatches.Count -ne 7 -or @($localMatches | Where-Object { $_.Groups[2].Value -ne $old }).Count -ne 0) { throw 'Local lockfile versions are inconsistent' }
$newM = $rx.Replace($m, ('version = "' + $Version + '"'), 1)
$newL = $local.Replace($l, { param($match) $match.Groups[1].Value + $Version + $match.Groups[3].Value })
$utf8 = [Text.UTF8Encoding]::new($false)
try {
    [IO.File]::WriteAllText($manifest, $newM, $utf8)
    [IO.File]::WriteAllText($lock, $newL, $utf8)
    & cargo metadata --locked --no-deps --format-version 1 | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Cargo metadata failed' }
} catch {
    [IO.File]::WriteAllText($manifest, $m, $utf8)
    [IO.File]::WriteAllText($lock, $l, $utf8)
    throw
}
Write-Host "Changed $old to $Version. Review README, release notes and What's New; rebuild and test."
