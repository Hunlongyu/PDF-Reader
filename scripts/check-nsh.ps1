# Inspect the resolved Windows runtime graph, including transitive features.
[CmdletBinding()]
param(
    [switch] $Offline,
    [ValidateSet('x64', 'arm64')][string] $Architecture = 'x64',
    [ValidateSet('Lite', 'Pro')][string] $Edition = 'Lite'
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\release-common.ps1"
$root = [IO.Directory]::GetParent($PSScriptRoot).FullName
$target = if ($Architecture -eq 'arm64') { 'aarch64-pc-windows-msvc' } else { 'x86_64-pc-windows-msvc' }
$flags = @('tree', '--locked', '--manifest-path', (Join-Path $root 'Cargo.toml'),
           '--target', $target, '-e', 'normal', '--prefix', 'none',
           '--format', '{p}|{f}') + (Get-ReaderProduct $Edition).Features
if ($Offline) { $flags += '--offline' }
$tree = & cargo @flags
if ($LASTEXITCODE -ne 0) { throw "cargo tree failed with exit code $LASTEXITCODE" }
$reader = @($tree | Where-Object { $_ -match '^pdf-reader ' })
if ($reader.Count -ne 1) { throw 'Expected a single pdf-reader package.' }
$features = $reader[0].Split('|')[-1]
if (($Edition -eq 'Lite' -and $features) -or ($Edition -eq 'Pro' -and $features.Split(',') -cnotcontains 'pro')) {
    throw "Unexpected $Edition features: $features"
}

# The Pro transport must never reach the Lite dependency graph.
foreach ($dependency in 'ureq', 'native-tls') {
    $included = @($tree | Where-Object { $_.StartsWith("$dependency ") }).Count -gt 0
    if ($included -ne ($Edition -eq 'Pro')) {
        throw "Unexpected $dependency dependency for $Edition."
    }
}

# An empty list means no optional features. animation-gif is required by
# nsh-platform-windows. These four gates bypass the built-in providers.
$expected = @{
    'nsh-platform-windows' = ''
    'nsh-engine' = ''
    'nsh-base' = ''
    'nsh-macros' = ''
    'nsh-package' = ''
    'nsh-updater' = ''
    'nsh-core' = 'animation-gif,audio-gate,fs-gate,imagesize-gate,updater,woff-gate'
}
$resolved = $tree | Where-Object { $_ -match '^nsh-' } |
    ForEach-Object { $_ -replace ' \(\*\)$', '' } | Sort-Object -Unique
foreach ($row in $resolved) {
    $package, $features = $row.Split('|', 2)
    $name = $package.Split(' ')[0]
    $enabled = ($features.Split(',') | Sort-Object) -join ','
    if (!$expected.ContainsKey($name) -or $enabled -ne $expected[$name]) {
        throw "Unexpected NSH dependency or feature set: $row"
    }
    $expected.Remove($name)
    Write-Output "$package [$enabled]"
}
if ($expected.Count) { throw "Missing NSH crates: $($expected.Keys -join ', ')" }
