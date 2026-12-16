param(
    [string]$DistDir = "dist",
    [string]$Profile = "release"
)
$ErrorActionPreference = "Stop"

$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $root

$cargoToml = Get-Content -LiteralPath "Cargo.toml" -Raw
$version = [regex]::Match($cargoToml, '(?m)^version\s*=\s*"([^"\r\n]+)"').Groups[1].Value
if ([string]::IsNullOrWhiteSpace($version)) {
    throw "Could not parse workspace version from Cargo.toml"
}

$commit = "workspace-snapshot"
if (Get-Command git -ErrorAction SilentlyContinue) {
    try {
        $rev = (& git rev-parse --short HEAD 2>$null)
        if ($LASTEXITCODE -eq 0 -and -not [string]::IsNullOrWhiteSpace($rev)) {
            $commit = $rev.Trim()
        }
    } catch {}
}

$outDir = Join-Path $root $DistDir
New-Item -ItemType Directory -Force -Path $outDir | Out-Null

$specs = @(
    @{ Name = "rustsound.exe"; Features = @("egui-ui", "local-asr"); Role = "Primary egui/wgpu desktop app" },
    @{ Name = "rustsound-gpui.exe"; Features = @("gpui-ui", "local-asr"); Role = "GPUI 0.3.0 D3D11/DirectComposition desktop app" },
    @{ Name = "Rustsound-Setup.exe"; Features = @("installer"); Role = "Windows standalone installer" }
)

$artifacts = @()
$shaLines = @()

foreach ($spec in $specs) {
    $path = Join-Path $outDir $spec.Name
    if (Test-Path -LiteralPath $path) {
        $item = Get-Item -LiteralPath $path
        $sha = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
        $artifacts += [ordered]@{
            file = $spec.Name
            role = $spec.Role
            features = $spec.Features
            size_bytes = $item.Length
            size_mb = [Math]::Round($item.Length / 1MB, 2)
            sha256 = $sha
        }
        $shaLines += "$sha  $($spec.Name)"
    }
}

$manifestObj = [ordered]@{
    product = "Rustsound"
    version = $version
    source_commit = $commit
    build_profile = $Profile
    built_at_utc = [DateTime]::UtcNow.ToString("yyyy-MM-ddTHH:mm:ssZ")
    target = "x86_64-pc-windows-msvc"
    artifacts = $artifacts
}

$manifestPath = Join-Path $outDir "release-manifest.json"
$manifestJson = $manifestObj | ConvertTo-Json -Depth 6
[IO.File]::WriteAllText($manifestPath, $manifestJson, [Text.UTF8Encoding]::new($false))

$sumsPath = Join-Path $outDir "SHA256SUMS.txt"
[IO.File]::WriteAllLines($sumsPath, [string[]]$shaLines, [Text.UTF8Encoding]::new($false))

Write-Host "Release manifest written: $manifestPath ($($artifacts.Count) artifacts)"
Write-Host "SHA-256 sums written:     $sumsPath"
