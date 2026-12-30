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
    [string] $SigningPhase = 'All',
    [ValidateSet('Lite', 'Pro')][string] $Edition = 'Lite'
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
$product = Get-ReaderProduct $Edition
$folder = $product.Folder
$manifest = $product.Manifest
if ($Architecture -eq "arm64") { $manifest = $manifest.Replace(".json","-arm64.json") }
$out = if ($arm) { Join-Path $releaseDir "$folder-arm64" } else { Join-Path $releaseDir $folder }
$app = [ordered]@{ id = $product.Id; version = $version; name = $product.Name }
$builtExe = Join-Path $root "target\$($product.Profile)\pdf-reader.exe"
$stagedExe = Join-Path $out $product.Exe

if ($GitHub -and $UpdateUrl) { throw 'Choose GitHub or UpdateUrl, not both.' }
if ($Edition -eq 'Pro' -and $GitHub -and !$PublicKey) { throw 'Pro GitHub updates require PublicKey.' }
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
$null = Get-ReaderAssetUrl $GitHub $BaseUrl $version -Edition $Edition -Architecture $Architecture
if ($GitHub -and !$DownloadPage) { $DownloadPage = "https://github.com/$GitHub/releases/latest" }
if ($DownloadPage) { $DownloadPage = Get-ReaderHttpsUrl $DownloadPage 'DownloadPage' }
$config = $null
if ($GitHub -or $UpdateUrl) {
    $source = [ordered]@{} + $app
    if (!$arm -and $GitHub -and $Edition -eq 'Lite') { $source.github = $GitHub }
    else {
        # NSH's github shorthand always selects Lite's latest.json.
        if ($GitHub) { $UpdateUrl = "https://github.com/$GitHub/releases/latest/download/$manifest" }
        $source.url = Get-ReaderFeedUrl $UpdateUrl -Edition $Edition -Architecture $Architecture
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
    foreach ($file in $manifest, "$manifest.sig") {
        if (!(Test-Path -LiteralPath (Join-Path $releaseDir $file) -PathType Leaf)) {
            throw "Missing $Edition update file: $file"
        }
    }
    $previousTestRelease = $env:LEAF_TEST_RELEASE
    try {
        $env:LEAF_TEST_RELEASE = $releaseDir
        $testName = 'update::package::tests::signed_distribution_is_installable'
        $testCommand = @('test') + $flags + @('--bin', 'pdf-reader', '--', '--exact', $testName, '--include-ignored')
        # A libtest filter matching zero tests still exits successfully.
        $listed = @(Invoke-ReaderCargo -Arguments ($testCommand + '--list'))
        if ($listed -cnotcontains "$($testName): test") {
            throw "Missing $Edition signed distribution test: $testName"
        }
        Invoke-ReaderCargo -Arguments ($testCommand + '--nocapture')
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
    # A separate profile also keeps the final binaries independent with shared-target Cargo.
    $flags = @('--locked') + $product.Features
    if ($Edition -eq 'Pro') { $flags += @('--profile', $product.Profile) }
    else { $flags += '--release' }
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
        & "$PSScriptRoot\check-nsh.ps1" -Offline:$Offline -Architecture $Architecture -Edition $Edition
        & $Python -B "$PSScriptRoot\make-sample.py"
        if ($LASTEXITCODE -ne 0) { throw 'PDF fixture generation failed.' }
        # The cache-swap test in both editions uses the restricted PDF.
        & $Python -B "$PSScriptRoot\make-ocr-sample.py"
        if ($LASTEXITCODE -ne 0) { throw 'Restricted PDF fixture generation failed.' }
        $testFlags = @('--', '--include-ignored')
        if ($Edition -eq 'Pro') {
            # Only these opt-in tests require a download or external OCR model files.
            $testFlags += @(
                '--skip', 'download_and_load_official_models',
                '--skip', 'mixed_document_ocr_search_previews_and_translation_source',
                '--skip', 'switching_offline_models_drops_old_geometry_and_recognizes_again'
            )
        }
        Invoke-ReaderCargo -Arguments (@('test') + $flags + $testFlags)
        Invoke-ReaderCargo -Arguments (@('test') + $flags + @('--example','sign-update'))
    }
    Invoke-ReaderCargo -Arguments (@('build', '--bin', 'pdf-reader') + $flags)
    Assert-ReaderMachine $builtExe $Architecture
    Assert-ReaderProduct $builtExe $product $version
    New-Item -ItemType Directory -Path "$out\nsh" -Force | Out-Null
    Copy-Item -LiteralPath $builtExe -Destination $stagedExe -Force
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
    $app.files = @(Get-ReaderPackageFiles -WithUpdater:([bool] $config) -Architecture $Architecture -Edition $Edition)
    [IO.File]::WriteAllText("$out\nsh\app.json", ($app | ConvertTo-Json -Compress), $utf8)
    if ($Zip -or $Installer) {
        & "$PSScriptRoot\release.ps1" -PackageDir $out -OutputDir $releaseDir -Version $version `
            -GitHub $GitHub -BaseUrl $BaseUrl -Installer:$Installer -Architecture $Architecture -Edition $Edition
        if ($SigningKeyFile) {
            Invoke-ReaderCargo -Arguments (@('run') + $flags +
                @('--example', 'sign-update', '--', $releaseDir, $SigningKeyFile))
            if (!(Test-Path -LiteralPath "$releaseDir\$manifest.sig" -PathType Leaf)) {
                throw 'Missing NSH update signature.'
            }
            if ($Test) {
                Test-ReaderDistribution
            }
        } elseif ($SigningPhase -eq 'Prepare') {
            Invoke-ReaderCargo -Arguments (@('build') + $flags + @('--example', 'sign-update'))
            Assert-ReaderMachine "$root\target\$($product.Profile)\examples\sign-update.exe" $Architecture
        } elseif ($PublicKey) {
            Write-Warning "Sign $manifest before distributing this update. Use -SigningKeyFile or the sign-update example."
        }
        if ($Zip) {
            $platform = if ($arm) { 'windows-arm64' } else { 'windows-x86_64' }
            Copy-Item -LiteralPath "$releaseDir\$folder-$version-$platform.zip" `
                -Destination "$root\dist\$folder-win-$Architecture.zip" -Force
        }
    }
    Write-Output "Ready: $stagedExe"
} finally {
    $env:LEAF_UPDATE_CONFIG = $previousConfig
    $env:LEAF_DOWNLOAD_PAGE = $previousPage
    Pop-Location
}
