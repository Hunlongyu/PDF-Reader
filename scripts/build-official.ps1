# Official Windows packages use a pinned NSH signing identity. The private
# key is never embedded in the binary or copied into the staging directory.
# Keep the original external key path across the product rename.
[CmdletBinding()]
param(
    [switch] $Offline,
    [ValidateSet('x64', 'arm64')][string] $Architecture = 'x64',
    [ValidateSet('All', 'Prepare', 'Verify')]
    [string] $Phase = 'All',
    [string] $Python = 'python',
    [string] $SigningKeyFile = (Join-Path $env:USERPROFILE '.glyphly\signing\windows.secret'),
    [ValidateSet('Lite', 'Pro')][string] $Edition = 'Lite'
)
$ErrorActionPreference = 'Stop'
$release = @{ Architecture = $Architecture; Python = $Python; Edition = $Edition }
if ($Architecture -eq 'arm64') {
    if ($Phase -ne 'All' -or $PSBoundParameters.ContainsKey('SigningKeyFile')) {
        throw 'Windows ARM64 is distributed as a manual download.'
    }
    $release.DownloadPage = 'https://github.com/Hunlongyu/PDF-Reader/releases/latest'
} else {
    $release.GitHub = 'Hunlongyu/PDF-Reader'
    $release.PublicKey = (Get-Content -LiteralPath "$PSScriptRoot\..\assets\windows-update.pub" -Raw).Trim()
    $release.SigningKeyFile = if ($Phase -eq 'All') { $SigningKeyFile } else { $null }
    $release.SigningPhase = $Phase
}
# Strip private workspace / Cargo registry paths from Rust panic locations.
$original = $env:CARGO_ENCODED_RUSTFLAGS
$root = Split-Path $PSScriptRoot
$flags = @(
    "--remap-path-prefix=$env:USERPROFILE=/build/home"
    "--remap-path-prefix=$root=/build/pdf-reader"
)
if ($original) { $flags = @($original) + $flags }
try {
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
    & "$PSScriptRoot\build.ps1" @release -Versioned -Test -Zip -Installer -Offline:$Offline
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $original
}
