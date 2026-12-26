# Run from Windows PowerShell or pwsh after producing the portable and setup packages.
[CmdletBinding()]
param([string]$ReleaseDirectory = (Join-Path $PSScriptRoot '..\dist\rustsound-1.2.2'))
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath $ReleaseDirectory).Path
$files = @('rustsound.exe','Rustsound-Setup.exe','Rustsound-Portable.zip')
$manifest = Get-Content -LiteralPath (Join-Path $root 'SHA256SUMS.txt')
foreach ($name in $files) {
    $path = Join-Path $root $name
    $sum = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
    if ($manifest -notcontains "$sum  $name") { throw "Checksum mismatch for $name" }
}
Add-Type -AssemblyName System.IO.Compression.FileSystem
$archive = [System.IO.Compression.ZipFile]::OpenRead((Join-Path $root 'Rustsound-Portable.zip'))
$sha = [System.Security.Cryptography.SHA256]::Create()
try {
    if ($archive.Entries.Count -ne 2 -or $null -eq $archive.GetEntry('portable.flag') -or $null -eq $archive.GetEntry('rustsound.exe')) {
        throw 'Portable archive must contain only rustsound.exe and portable.flag'
    }
    $stream = $archive.GetEntry('rustsound.exe').Open()
    try {
        $hash = [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-','')
    } finally { $stream.Dispose() }
    if ($hash -ne (Get-FileHash -LiteralPath (Join-Path $root 'rustsound.exe')).Hash) {
        throw 'Portable executable differs from standalone executable'
    }
} finally {
    $sha.Dispose()
    $archive.Dispose()
}
Write-Output 'Checksums, archive structure and executable match.'
