# Inspect the resolved Windows runtime graph, including transitive features.
[CmdletBinding()]
param([switch] $Offline)
$ErrorActionPreference = 'Stop'
$root = [IO.Directory]::GetParent($PSScriptRoot).FullName
$flags = @('tree', '--locked', '--manifest-path', (Join-Path $root 'Cargo.toml'),
           '--target', 'x86_64-pc-windows-msvc', '-e', 'normal', '--prefix', 'none',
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
