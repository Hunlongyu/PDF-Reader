# Copy the PDFium binary and notices from an installed Windows wheel, offline.
# Usage: .\scripts\prepare-pdfium.ps1 [-Python C:\path\to\python.exe]
[CmdletBinding()]
param(
    [string] $Python = 'python',
    [string] $WheelDir,
    [ValidateSet('x64', 'arm64')][string] $Architecture = 'x64'
)

$ErrorActionPreference = 'Stop'
$root = [System.IO.Directory]::GetParent($PSScriptRoot).FullName

# Use the selected interpreter's package metadata without loading the DLL.
# Keep this code ASCII and single-quoted for Windows PowerShell 5.1's argv rules.
$prepare = @'
import base64
import hashlib
from importlib.metadata import distribution, PackageNotFoundError
import json
from pathlib import Path
import struct
import sys
import tempfile

if len(sys.argv) == 4:
    # CI can use an emulated x64 Python to create the test fixture while
    # staging the separate, native ARM64 wheel without importing its DLL.
    sys.path.insert(0, sys.argv[3])
try:
    package = distribution('pypdfium2')
except PackageNotFoundError:
    sys.exit('pypdfium2 is not installed in the selected Python environment.')

arch = sys.argv[2]
wheel, machine = {'x64': ('win_amd64', 0x8664), 'arm64': ('win_arm64', 0xaa64)}[arch]
if sys.platform != 'win32' or '-' + wheel not in (package.read_text('WHEEL') or ''):
    sys.exit('Expected an installed ' + wheel + ' pypdfium2 wheel.')

records = {str(item): item for item in package.files or []}

def verified(key):
    item = records.get(key)
    if not item or not item.hash or item.hash.mode != 'sha256':
        sys.exit('Missing SHA256 wheel record for ' + key)
    data = item.locate().read_bytes()
    actual = base64.urlsafe_b64encode(hashlib.sha256(data).digest()).decode().rstrip('=')
    if actual != item.hash.value:
        sys.exit('Installed file differs from wheel RECORD: ' + key)
    return data

binary = verified('pypdfium2_raw/pdfium.dll')
pe = struct.unpack_from('<I', binary, 0x3c)[0]
if binary[:2] != b'MZ' or binary[pe:pe+6] != b'PE\x00\x00' + struct.pack('<H', machine):
    sys.exit('Expected a ' + arch + ' PE binary.')
info = json.loads(verified('pypdfium2_raw/version.json'))
version = '.'.join(str(info[part]) for part in ('major', 'minor', 'build', 'patch'))
files = {}
for key, item in records.items():
    if len(item.parts) >= 3 and item.parts[0].endswith('.dist-info') and item.parts[1] == 'licenses':
        files[Path(*item.parts[1:])] = verified(key)
if not any(name.name.lower() == 'pdfium.txt' for name in files):
    sys.exit('Missing PDFium license in the installed wheel.')
notices = len(files)
files[Path('pdfium.dll')] = binary

root = Path(sys.argv[1]).resolve(strict=True)
target = root / 'runtime' / ('win-' + arch)
for name, data in files.items():
    if name.anchor or '..' in name.parts or any(':' in part for part in name.parts):
        sys.exit('Unexpected output name.')
    out = target / name
    if out.resolve() != out:
        sys.exit('Refusing a redirected output path: ' + str(out))
    out.parent.mkdir(parents=True, exist_ok=True)
    if out.is_file() and out.read_bytes() == data:
        continue
    with tempfile.NamedTemporaryFile(dir=out.parent, delete=False) as tmp:
        tmp.write(data)
    staged = Path(tmp.name)
    try:
        staged.replace(out)
    finally:
        staged.unlink(missing_ok=True)

print('pypdfium2', package.version, '| PDFium', version, '|', info.get('origin'))
print('PDFium build flags:', info.get('flags'))
print('DLL:', target / 'pdfium.dll')
print('SHA256:', hashlib.sha256(binary).hexdigest())
print('License files:', notices, 'in', target / 'licenses')
'@

$arguments = @($root, $Architecture)
if ($WheelDir) { $arguments += (Resolve-Path -LiteralPath $WheelDir).Path }
& $Python -I -B -c $prepare @arguments
if ($LASTEXITCODE -ne 0) {
    throw "PDFium preparation failed (exit $LASTEXITCODE)."
}
