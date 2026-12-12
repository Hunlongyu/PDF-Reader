# Package a staged Windows build. Nothing here installs or publishes the app.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $PackageDir,
    [Parameter(Mandatory)][string] $OutputDir,
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string] $Version,
    [string] $GitHub,
    [string] $BaseUrl,
    [switch] $Installer
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\release-common.ps1"
$staged = Get-Item -LiteralPath $PackageDir
if (!$staged.PSIsContainer -or !$staged.Parent -or $staged.Attributes -band [IO.FileAttributes]::ReparsePoint) {
    throw 'PackageDir must be a dedicated local directory.'
}
$package = $staged.FullName.TrimEnd('\')
$appId = 'org.hunlongyu.leafreader'
$platform = 'windows-x86_64'
$zipName = "PDF-Reader-$Version-$platform.zip"
$setupName = "PDF-Reader-$Version-setup.exe"

$assetUrl = Get-ReaderAssetUrl $GitHub $BaseUrl $Version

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
$expected = @(Get-ReaderPackageFiles -WithUpdater:$withUpdater)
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
    if ($info.id -cne $appId -or $info.version -cne $Version -or $info.name -cne 'PDF Reader') {
        throw "Mismatched $file for $appId $Version."
    }
    if ($file -eq 'nsh/app.json' -and (Compare-Object $expected @($info.files) -CaseSensitive)) {
        throw 'nsh/app.json does not describe the packaged files.'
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
                $zip, (Join-Path $package $relative), "PDF-Reader/$relative")
        }
    } finally {
        $zip.Dispose()
    }
    if ($Installer) {
        & $compiler '/Q' "/DPackageDir=$package" "/DReaderVersion=$Version" "/O$out" "$PSScriptRoot\PDF-Reader.iss"
        if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath (Join-Path $out $setupName) -PathType Leaf)) {
            throw "Inno Setup failed with exit code $LASTEXITCODE."
        }
        Write-Output "Installer: $out\$setupName"
    }
    $manifest = [ordered]@{
        id = $appId
        version = $Version
        platforms = @{ $platform = [ordered]@{
            url = $assetUrl
            sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $temp).Hash.ToLowerInvariant()
            size = (Get-Item -LiteralPath $temp).Length
        } }
    }
    Move-Item -LiteralPath $temp -Destination $zipPath -Force
    # A signature from an older build is invalid, even at the same version.
    $previousSignature = Join-Path $out 'latest.json.sig'
    if (Test-Path -LiteralPath $previousSignature -PathType Leaf) {
        Remove-Item -LiteralPath $previousSignature
    }
    [IO.File]::WriteAllText((Join-Path $out 'latest.json'), ($manifest | ConvertTo-Json -Depth 5),
        [Text.UTF8Encoding]::new($false))
    Write-Output "Update: $zipPath and $out\latest.json"
} finally {
    if (Test-Path -LiteralPath $temp -PathType Leaf) { Remove-Item -LiteralPath $temp }
}
