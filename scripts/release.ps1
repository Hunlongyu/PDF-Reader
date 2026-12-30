# Package a staged Windows build. Nothing here installs or publishes the app.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $PackageDir,
    [Parameter(Mandatory)][string] $OutputDir,
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string] $Version,
    [ValidateSet('x64', 'arm64')][string] $Architecture = 'x64',
    [string] $GitHub,
    [string] $BaseUrl,
    [switch] $Installer,
    [ValidateSet('Lite', 'Pro')][string] $Edition = 'Lite'
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\release-common.ps1"
$staged = Get-Item -LiteralPath $PackageDir
if (!$staged.PSIsContainer -or !$staged.Parent -or $staged.Attributes -band [IO.FileAttributes]::ReparsePoint) {
    throw 'PackageDir must be a dedicated local directory.'
}
$package = $staged.FullName.TrimEnd('\')
$product = Get-ReaderProduct $Edition
$appId = $product.Id
$folder = $product.Folder
$manifestName = $product.Manifest
if ($Architecture -eq "arm64") { $manifestName = $manifestName.Replace(".json","-arm64.json") }
$pro = $Edition -eq 'Pro'
$arm = $Architecture -eq 'arm64'
$platform = if ($arm) { 'windows-arm64' } else { 'windows-x86_64' }
$zipName = "$folder-$Version-$platform.zip"
$setupBase = if ($arm) { "$folder-$Version-$platform-setup" } else { "$folder-$Version-setup" }
$setupName = "$setupBase.exe"

$assetUrl = Get-ReaderAssetUrl $GitHub $BaseUrl $Version -Edition $Edition -Architecture $Architecture

if ($Installer) {
    $compiler = Get-Command ISCC.exe -CommandType Application -ErrorAction SilentlyContinue |
        Select-Object -First 1 -ExpandProperty Source
    if (!$compiler) {
        $compiler = @(
            "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
            "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
        ) | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
    }
    if (!$compiler) { throw 'Install Inno Setup 6 to build the Windows installer.' }
}

# A reused staging folder must not silently publish personal files or stale assets.
$withUpdater = Test-Path -LiteralPath "$package\nsh\assets\nsh-updater.json" -PathType Leaf
if ($pro -and !$withUpdater -and ($GitHub -or $BaseUrl)) {
    throw 'Pro updates require a signed feed configuration.'
}
$exe = Join-Path $package $product.Exe
Assert-ReaderMachine $exe $Architecture
Assert-ReaderProduct $exe $product $Version
Assert-ReaderMachine "$package\pdfium.dll" $Architecture
$expected = @(Get-ReaderPackageFiles -WithUpdater:$withUpdater -Architecture $Architecture -Edition $Edition)
$metadata = @('nsh/app.json')
if ($withUpdater) { $metadata += 'nsh/assets/nsh-updater.json' }
$files = @(Get-ChildItem -LiteralPath $package -Recurse -Force | ForEach-Object {
    if ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Unexpected link: $($_.FullName)" }
    if (!$_.PSIsContainer) { $_.FullName.Substring($package.Length + 1).Replace('\', '/') }
})
$mismatch = Compare-Object -ReferenceObject $expected -DifferenceObject $files -CaseSensitive
if ($mismatch) { throw "Unexpected or missing release files: $($mismatch.InputObject -join ', ')" }
foreach ($file in $metadata) {
    $info = Get-Content -LiteralPath (Join-Path $package $file) -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($info.id -cne $appId -or $info.version -cne $Version -or $info.name -cne $product.Name) {
        throw "Mismatched $file for $appId $Version."
    }
    if ($file -eq 'nsh/app.json' -and (Compare-Object $expected @($info.files) -CaseSensitive)) {
        throw 'nsh/app.json does not describe the packaged files.'
    }
    if ($file -eq 'nsh/assets/nsh-updater.json') {
        if ($info.url) {
            $url = Get-ReaderFeedUrl $info.url -Edition $Edition -Architecture $Architecture
            if (!$info.publicKey -or $info.github -or
                ($GitHub -and $url -cne "https://github.com/$GitHub/releases/latest/download/$manifestName")) {
                throw "Mismatched signed feed for $Edition."
            }
        } elseif ($pro -or !$info.github -or ($GitHub -and $info.github -cne $GitHub)) {
            throw "Unexpected GitHub update source for $Edition."
        }
    }
}

$output = New-Item -Path $OutputDir -ItemType Directory -Force
if (!$output.Parent) { throw 'OutputDir must be a dedicated directory.' }
$out = $output.FullName.TrimEnd('\')
if ($out -eq $package -or $out.StartsWith("$package\", [StringComparison]::OrdinalIgnoreCase)) {
    throw 'OutputDir must be outside PackageDir.'
}
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$zipPath = Join-Path $out $zipName
$temp = Join-Path $out ([IO.Path]::GetRandomFileName())
try {
    $zip = [IO.Compression.ZipFile]::Open($temp, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($relative in ($files | Sort-Object)) {
            [void] [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $zip, (Join-Path $package $relative), "$folder/$relative")
        }
    } finally {
        $zip.Dispose()
    }
    if ($Installer) {
        $defines = @(
            "/DReaderId=$appId", "/DReaderName=$($product.Name)", "/DReaderExe=$($product.Exe)",
            "/DReaderKey=$($product.RegistryKey)", "/DSetupBase=$setupBase"
        )
        if ($pro) { $defines += '/DProBuild' }
        if ($arm) { $defines += '/DArm64Build' }
        & $compiler '/Q' @defines "/DPackageDir=$package" "/DReaderVersion=$Version" "/O$out" "$PSScriptRoot\PDF-Reader.iss"
        if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath (Join-Path $out $setupName) -PathType Leaf)) {
            throw "Inno Setup failed with exit code $LASTEXITCODE."
        }
        Write-Output "Installer: $out\$setupName"
    }
    if ($arm -and !$withUpdater) {
        # Both manual ARM64 builds may share this directory with signed x64 builds.
        Move-Item -LiteralPath $temp -Destination $zipPath -Force
        Write-Output "Portable: $zipPath"
        return
    }
    $target = if ($arm) { "windows-aarch64" } else { $platform }
    $manifest = [ordered]@{
        id = $appId
        version = $Version
        platforms = @{ $target = [ordered]@{
            url = $assetUrl
            sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $temp).Hash.ToLowerInvariant()
            size = (Get-Item -LiteralPath $temp).Length
        } }
    }
    Move-Item -LiteralPath $temp -Destination $zipPath -Force
    # A signature from an older build is invalid, even at the same version.
    $previousSignature = Join-Path $out "$manifestName.sig"
    if (Test-Path -LiteralPath $previousSignature -PathType Leaf) {
        Remove-Item -LiteralPath $previousSignature
    }
    [IO.File]::WriteAllText((Join-Path $out $manifestName), ($manifest | ConvertTo-Json -Depth 5),
        [Text.UTF8Encoding]::new($false))
    Write-Output "Update: $zipPath and $out\$manifestName"
} finally {
    if (Test-Path -LiteralPath $temp -PathType Leaf) { Remove-Item -LiteralPath $temp }
}
