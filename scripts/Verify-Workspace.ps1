$ErrorActionPreference = 'Stop'
Set-Location (Split-Path -Parent $PSScriptRoot)

function Invoke-CheckedCargo([string[]]$Arguments) {
    & cargo @Arguments
    if ($LASTEXITCODE -ne 0) { throw "Cargo failed: $($Arguments -join ' ')" }
}

Write-Host "[1/5] Workspace check (egui-ui)..."
Invoke-CheckedCargo @('check', '--workspace', '--all-targets', '--locked')

Write-Host "[2/5] Workspace tests..."
Invoke-CheckedCargo @('test', '--workspace', '--locked')

Write-Host "[3/5] Strict Clippy (egui-ui)..."
Invoke-CheckedCargo @('clippy', '--workspace', '--all-targets', '--locked', '--', '-D', 'warnings')

Write-Host "[4/5] Installer strict Clippy..."
Invoke-CheckedCargo @('clippy', '-p', 'rc-installer', '--all-targets', '--locked', '--', '-D', 'warnings')

Write-Host "[5/5] OAuth broker Python unit tests..."
& python -m unittest discover -s oauth-broker -v
if ($LASTEXITCODE -ne 0) { throw "OAuth broker unit tests failed" }

Write-Host "All verification gates passed."
