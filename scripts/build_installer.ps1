param(
    [switch]$Dist
)
$ErrorActionPreference = "Stop"

$profile = if ($Dist) { "dist" } else { "release" }
[string[]]$profileArgs = if ($Dist) { "--profile", "dist" } else { "--release" }

New-Item -ItemType Directory -Force -Path "dist" | Out-Null

Write-Host "[1/3] Building rustsound.exe (egui-ui, profile=$profile)..."
& cargo build $profileArgs -p rc-app --locked
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$payload = Resolve-Path "target\$profile\rustsound.exe"
Copy-Item $payload.Path "dist\rustsound.exe" -Force

$env:RUSTSOUND_PAYLOAD_PATH = (Resolve-Path "dist\rustsound.exe").Path
Write-Host "[2/3] Packing Rustsound-Setup.exe (profile=$profile)..."
& cargo build $profileArgs -p rc-installer --locked
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Copy-Item "target\$profile\Rustsound-Setup.exe" "dist\Rustsound-Setup.exe" -Force

$hash = (Get-FileHash "dist\Rustsound-Setup.exe" -Algorithm SHA256).Hash.ToLower()
"$hash  Rustsound-Setup.exe" | Set-Content "dist\Rustsound-Setup.exe.sha256" -Encoding ASCII

Write-Host "[3/3] Writing release-manifest.json and SHA256SUMS.txt..."
& (Join-Path $PSScriptRoot "Write-ReleaseManifest.ps1") -DistDir "dist" -Profile $profile
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$appMb = [Math]::Round((Get-Item "dist\rustsound.exe").Length / 1MB, 2)
$setupMb = [Math]::Round((Get-Item "dist\Rustsound-Setup.exe").Length / 1MB, 2)
Write-Host "Done: dist\Rustsound-Setup.exe ($setupMb MB, egui app $appMb MB)"
Write-Host "SHA-256 (installer): $hash"
