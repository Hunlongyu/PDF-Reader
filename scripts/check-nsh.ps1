# Inspect the resolved Windows runtime graph, including transitive features.
[CmdletBinding()]
param(
    [switch] $Offline,
    [ValidateSet('x64', 'arm64')][string] $Architecture = 'x64'
)
$ErrorActionPreference = 'Stop'
$root = [IO.Directory]::GetParent($PSScriptRoot).FullName
$target = if ($Architecture -eq 'arm64') { 'aarch64-pc-windows-msvc' } else { 'x86_64-pc-windows-msvc' }
$flags = @('tree', '--locked', '--manifest-path', (Join-Path $root 'Cargo.toml'),
           '--target', $target, '-e', 'normal', '--prefix', 'none',
           '--format', '{p}|{f}')
if ($Offline) { $flags += '--offline' }
$tree = & cargo @flags
if ($LASTEXITCODE -ne 0) { throw "cargo tree failed with exit code $LASTEXITCODE" }

# An empty list means no optional features. animation-gif is required by
# nsh-platform-windows 0.9.0. These four gates bypass the built-in providers.
$expected = @{
    'nsh-platform-windows' = ''
    'nsh-engine' = ''
    'nsh-base' = ''
    'nsh-macros' = ''
    'nsh-updater' = ''
    'nsh-core' = 'animation-gif,audio-gate,fs-gate,imagesize-gate,woff-gate'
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
