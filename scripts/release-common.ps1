# Lite keeps all names used by existing installations and the signed update feed.
function Get-ReaderProduct {
    param([ValidateSet('Lite', 'Pro')][string] $Edition = 'Lite')
    if ($Edition -eq 'Pro') {
        return [pscustomobject]@{
            Id = 'org.hunlongyu.leafreader.pro'; Name = 'PDF Reader Pro'
            Exe = 'pdf-reader-pro.exe'; Folder = 'PDF-Reader-Pro'; RegistryKey = 'PDFReaderPro'
            Manifest = 'latest-pro.json'
            Profile = 'release-pro'; Features = @('--no-default-features', '--features', 'pro')
        }
    }
    [pscustomobject]@{
        Id = 'org.hunlongyu.leafreader'; Name = 'PDF Reader'
        Exe = 'pdf-reader.exe'; Folder = 'PDF-Reader'; RegistryKey = 'PDFReader'
        Manifest = 'latest.json'
        Profile = 'release'; Features = @('--no-default-features')
    }
}

# Verify the actual compiled edition even when a staging directory is reused.
function Assert-ReaderProduct {
    param([string] $Path, $Product, [string] $Version)
    $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($Path)
    if ($info.ProductName -cne $Product.Name -or $info.OriginalFilename -cne $Product.Exe) {
        throw "Expected $($Product.Name) executable: $Path"
    }
    if ($Version -and $info.ProductVersion -cne $Version) {
        throw "Expected $($Product.Name) $Version, found $($info.ProductVersion): $Path"
    }
}

# Never inventory a user's install for packaging.
function Get-ReaderPackageFiles {
    param([switch] $WithUpdater, [ValidateSet('x64', 'arm64')][string] $Architecture = 'x64',
          [ValidateSet('Lite', 'Pro')][string] $Edition = 'Lite')
    $runtime = Join-Path (Split-Path $PSScriptRoot) "runtime\win-$Architecture"
    $files = @((Get-ReaderProduct $Edition).Exe, 'pdfium.dll', 'nsh/app.json')
    if ($WithUpdater) { $files += 'nsh/assets/nsh-updater.json' }
    $files += Get-ChildItem -LiteralPath "$runtime\licenses" -File -Recurse | ForEach-Object {
        $_.FullName.Substring($runtime.Length + 1).Replace('\', '/')
    }
    if ($files -notcontains 'licenses/BUILD_LICENSES/pdfium.txt') { throw 'Missing PDFium licenses.' }
    $files | Sort-Object
}

function Assert-ReaderMachine {
    param([string] $Path, [ValidateSet('x64', 'arm64')][string] $Architecture)
    $expected = if ($Architecture -eq 'arm64') { 0xaa64 } else { 0x8664 }
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d) { throw "Invalid Windows executable: $Path" }
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne $expected) {
            throw "Expected $Architecture binary: $Path"
        }
    } finally {
        $reader.Dispose()
    }
}

function Get-ReaderHttpsUrl {
    param([string] $Value, [string] $ParameterName)
    $uri = [Uri] $Value
    if (!$uri.IsAbsoluteUri -or $uri.Scheme -ne 'https' -or !$uri.Host -or
        !$uri.IsWellFormedOriginalString() -or $uri.UserInfo -or $uri.Query -or $uri.Fragment) {
        throw "$ParameterName must be HTTPS without credentials, query or fragment."
    }
    $uri.AbsoluteUri
}

function Get-ReaderAssetUrl {
    param([string] $GitHub, [string] $BaseUrl, [string] $Version,
          [ValidateSet('Lite', 'Pro')][string] $Edition = 'Lite', [ValidateSet('x64','arm64')] $Architecture = 'x64')
    if ($GitHub -and $GitHub -notmatch '^[a-zA-Z0-9][a-zA-Z0-9-]*/(?!\.{1,2}$)[a-zA-Z0-9_.-]+$') {
        throw 'GitHub must be owner/repo.'
    }
    $cpu = if ($Architecture -eq "arm64") { "arm64" } else { "x86_64" }
    $zipName = "$((Get-ReaderProduct $Edition).Folder)-$Version-windows-$cpu.zip"
    if ($BaseUrl) {
        return (Get-ReaderHttpsUrl $BaseUrl 'BaseUrl').TrimEnd('/') + '/' + $zipName
    }
    # Pin the download to the checked version, even if latest changes.
    if ($GitHub) { return "https://github.com/$GitHub/releases/download/v$Version/$zipName" }
    $zipName
}

function Get-ReaderFeedUrl {
    param([string] $UpdateUrl, [ValidateSet('Lite', 'Pro')][string] $Edition = 'Lite', [ValidateSet('x64','arm64')] $Architecture = 'x64')
    $manifest = (Get-ReaderProduct $Edition).Manifest
    if ($Architecture -eq "arm64") { $manifest = $manifest.Replace(".json","-arm64.json") }
    $url = Get-ReaderHttpsUrl $UpdateUrl 'UpdateUrl'
    if (!$url.EndsWith("/$manifest", [StringComparison]::Ordinal)) {
        throw "UpdateUrl must point to /$manifest for $Edition."
    }
    $url
}
