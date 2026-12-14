# Build the native Windows desktop app and stage a self-contained local folder.
[CmdletBinding()]
param(
    [ValidateSet('x64', 'arm64')][string] $Architecture = 'x64',
    [switch] $Test,
    [switch] $Offline,
    [switch] $Zip,
    [switch] $Versioned,
    [string] $Python = 'python',
    [switch] $Installer,
    [string] $GitHub,
    [string] $UpdateUrl,
    [string] $PublicKey,
    [string] $DownloadPage,
    [string] $BaseUrl,
    [string] $SigningKeyFile,
    [ValidateSet('All', 'Prepare', 'Verify')]
    [string] $SigningPhase = 'All'
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\release-common.ps1"
$root = [IO.Directory]::GetParent($PSScriptRoot).FullName
$arm = $Architecture -eq 'arm64'
$runtime = Join-Path $root "runtime\win-$Architecture"
$versionLine = Select-String -LiteralPath (Join-Path $root 'Cargo.toml') -Pattern '^version\s*=\s*"(\d+\.\d+\.\d+)"$'
if (!$versionLine) { throw 'Missing reader version in Cargo.toml.' }
$version = $versionLine.Matches[0].Groups[1].Value
$releaseDir = Join-Path $root 'dist'
if ($Versioned) {
    # Keep an existing reader session alive while staging a newer build.
    $releaseDir = Join-Path $releaseDir $version
}
$out = if ($arm) { Join-Path $releaseDir 'PDF-Reader-arm64' } else { Join-Path $releaseDir 'PDF-Reader' }
$app = [ordered]@{ id = 'org.hunlongyu.leafreader'; version = $version; name = 'PDF Reader' }

if ($arm -and ($GitHub -or $UpdateUrl -or $PublicKey -or $SigningKeyFile -or $BaseUrl -or $SigningPhase -ne 'All')) {
    throw 'Windows ARM64 is manual-download only. Use -DownloadPage without an update feed.'
}
if ($GitHub -and $UpdateUrl) { throw 'Choose GitHub or UpdateUrl, not both.' }
if (!$GitHub -and !$UpdateUrl -and ($PublicKey -or $BaseUrl)) { throw 'PublicKey and BaseUrl need an update source.' }
if ($UpdateUrl -and (!$PublicKey -or !$DownloadPage)) { throw 'UpdateUrl requires PublicKey and DownloadPage.' }
if ($SigningPhase -ne 'All' -and ($SigningKeyFile -or !$PublicKey -or !$Test -or !$Installer)) {
    throw 'Split signing requires -PublicKey -Test -Installer without a private key file.'
}
if ($SigningKeyFile) {
    if (!$PublicKey -or !($Zip -or $Installer)) {
        throw 'SigningKeyFile requires PublicKey and a packaged release (-Zip or -Installer).'
    }
    # Resolve before entering the checkout. Pass a path only to the signer.
    $key = Get-Item -LiteralPath $SigningKeyFile -ErrorAction Stop
    if ($key -isnot [IO.FileInfo] -or $key.FullName.StartsWith("$root\", [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Keep the NSH signing key in a file outside the project.'
    }
    $SigningKeyFile = $key.FullName
}
if ($PublicKey) {
    $PublicKey = $PublicKey.Trim()
    $keyBytes = [Convert]::FromBase64String($PublicKey)
    if ($keyBytes.Length -ne 32 -or [Convert]::ToBase64String($keyBytes) -cne $PublicKey) {
        throw 'PublicKey must be a base64 Ed25519 public key (32 bytes).'
    }
}
# Validate the archive location before compiling, even on an unpackaged build.
$null = Get-ReaderAssetUrl $GitHub $BaseUrl $version
if ($GitHub -and !$DownloadPage) { $DownloadPage = "https://github.com/$GitHub/releases/latest" }
if ($DownloadPage) { $DownloadPage = Get-ReaderHttpsUrl $DownloadPage 'DownloadPage' }
$config = $null
if ($GitHub -or $UpdateUrl) {
    $source = [ordered]@{} + $app
    if ($GitHub) { $source.github = $GitHub }
    else {
        $source.url = Get-ReaderHttpsUrl $UpdateUrl 'UpdateUrl'
        if (!$source.url.EndsWith('/latest.json', [StringComparison]::Ordinal)) {
            throw 'UpdateUrl must point to /latest.json.'
        }
    }
    if ($PublicKey) { $source.publicKey = $PublicKey }
    $config = $source | ConvertTo-Json -Compress
}

function Invoke-ReaderCargo {
    param([string[]] $Arguments)
    & cargo @Arguments
    if ($LASTEXITCODE -ne 0) { throw "Cargo failed with exit code $LASTEXITCODE." }
}

function Test-ReaderDistribution {
    # Verify the real Windows payload against the same parser,
    # trust key and staging code used by the installed reader.
    $previousTestRelease = $env:LEAF_TEST_RELEASE
    try {
        $env:LEAF_TEST_RELEASE = $releaseDir
        Invoke-ReaderCargo -Arguments (@('test') + $flags + @(
            '--bin', 'pdf-reader', '--', '--exact',
            'update::package::tests::signed_distribution_is_installable', '--nocapture'))
    } finally {
        $env:LEAF_TEST_RELEASE = $previousTestRelease
    }
}

$previousConfig = $env:LEAF_UPDATE_CONFIG
$previousPage = $env:LEAF_DOWNLOAD_PAGE
Push-Location -LiteralPath $root
try {
    if ($env:VSCMD_ARG_TGT_ARCH -ne $Architecture) {
        $finder = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
        $tools = if ($arm) { 'ARM64' } else { 'x86.x64' }
        $vs = & $finder -latest -prerelease -products '*' -requires "Microsoft.VisualStudio.Component.VC.Tools.$tools" -property installationPath
        if (-not $vs) { throw "Visual Studio $Architecture C++ tools were not found." }
        $vars = Join-Path $vs 'VC\Auxiliary\Build\vcvarsall.bat'
        & cmd.exe /d /c ('"' + $vars + '" ' + $Architecture + ' >nul && set') | ForEach-Object {
            if ($_ -match '^([^=]+)=(.*)$') {
                [Environment]::SetEnvironmentVariable($Matches[1], $Matches[2], 'Process')
            }
        }
        if ($LASTEXITCODE -ne 0 -or $env:VSCMD_ARG_TGT_ARCH -ne $Architecture) {
            throw "Could not load the $Architecture MSVC environment."
        }
    }
    if (!(Test-Path -LiteralPath "$runtime\pdfium.dll") -or !(Test-Path -LiteralPath "$runtime\licenses\BUILD_LICENSES\pdfium.txt")) {
        & "$PSScriptRoot\prepare-pdfium.ps1" -Python $Python -Architecture $Architecture
    }
    Assert-ReaderMachine "$runtime\pdfium.dll" $Architecture
    # option_env! reads these at compile time. Never inherit a previous build's site.
    $env:LEAF_UPDATE_CONFIG = $config
    $env:LEAF_DOWNLOAD_PAGE = if ($DownloadPage) { $DownloadPage } else { $null }
    $flags = @('--release','--locked')
    # huacnlee/cargo manages its own shared target and places final binaries
    # under the project target folder. Upstream Cargo respects --target-dir.
    if ((& cargo --version) -notmatch 'huacnlee/cargo') {
        $flags += @('--target-dir', (Join-Path $root 'target'))
    }
    if ($Offline) { $flags += '--offline' }
    if ($SigningPhase -eq 'Verify') {
        Test-ReaderDistribution
        return
    }
    if ($Test) {
        & "$PSScriptRoot\check-nsh.ps1" -Offline:$Offline -Architecture $Architecture
        & $Python -B "$PSScriptRoot\make-sample.py"
        if ($LASTEXITCODE -ne 0) { throw 'PDF fixture generation failed.' }
        Invoke-ReaderCargo -Arguments (@('test') + $flags + @('--','--include-ignored'))
    }
    Invoke-ReaderCargo -Arguments (@('build') + $flags)
    Assert-ReaderMachine "$root\target\release\pdf-reader.exe" $Architecture
    New-Item -ItemType Directory -Path "$out\nsh" -Force | Out-Null
    Copy-Item -LiteralPath "$root\target\release\pdf-reader.exe" -Destination "$out\pdf-reader.exe" -Force
    Copy-Item -LiteralPath "$runtime\pdfium.dll" -Destination $out -Force
    Copy-Item -LiteralPath "$runtime\licenses" -Destination $out -Recurse -Force
    $utf8 = [Text.UTF8Encoding]::new($false)
    $updaterPath = "$out\nsh\assets\nsh-updater.json"
    if ($config) {
        New-Item -ItemType Directory -Path "$out\nsh\assets" -Force | Out-Null
        [IO.File]::WriteAllText($updaterPath, $config, $utf8)
    } elseif (Test-Path -LiteralPath $updaterPath -PathType Leaf) {
        Remove-Item -LiteralPath $updaterPath
    }
    $app.files = @(Get-ReaderPackageFiles -WithUpdater:([bool] $config) -Architecture $Architecture)
    [IO.File]::WriteAllText("$out\nsh\app.json", ($app | ConvertTo-Json -Compress), $utf8)
    if ($Zip -or $Installer) {
        & "$PSScriptRoot\release.ps1" -PackageDir $out -OutputDir $releaseDir -Version $version `
            -GitHub $GitHub -BaseUrl $BaseUrl -Installer:$Installer -Architecture $Architecture
        if ($SigningKeyFile) {
            Invoke-ReaderCargo -Arguments (@('run') + $flags +
                @('--example', 'sign-update', '--', $releaseDir, $SigningKeyFile))
            if (!(Test-Path -LiteralPath "$releaseDir\latest.json.sig" -PathType Leaf)) {
                throw 'Missing NSH update signature.'
            }
            if ($Test) {
                Test-ReaderDistribution
            }
        } elseif ($SigningPhase -eq 'Prepare') {
            Invoke-ReaderCargo -Arguments (@('build') + $flags + @('--example', 'sign-update'))
        } elseif ($PublicKey) {
            Write-Warning 'Sign latest.json before distributing this update. Use -SigningKeyFile or the sign-update example.'
        }
        if ($Zip) {
            $platform = if ($arm) { 'windows-arm64' } else { 'windows-x86_64' }
            Copy-Item -LiteralPath "$releaseDir\PDF-Reader-$version-$platform.zip" `
                -Destination "$root\dist\PDF-Reader-win-$Architecture.zip" -Force
        }
    }
    Write-Output "Ready: $out\pdf-reader.exe"
} finally {
    $env:LEAF_UPDATE_CONFIG = $previousConfig
    $env:LEAF_DOWNLOAD_PAGE = $previousPage
    Pop-Location
}
