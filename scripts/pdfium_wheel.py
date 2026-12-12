"""Read PDFium binaries and redistribution notices from pinned pypdfium2 wheels."""

import hashlib
import io
import json
from pathlib import PurePosixPath
import sys
from urllib.request import urlopen
import zipfile


LICENSES = "pypdfium2-5.15.2.dist-info/licenses/"


def read_wheel(url, expected, library):
    with urlopen(url, timeout=60) as response:
        data = response.read()
    if hashlib.sha256(data).hexdigest() != expected:
        sys.exit(f"SHA-256 mismatch for {url}")
    with zipfile.ZipFile(io.BytesIO(data)) as wheel:
        binary = wheel.read("pypdfium2_raw/" + library)
        version = json.loads(wheel.read("pypdfium2_raw/version.json"))
        notices = {}
        for item in wheel.infolist():
            if item.is_dir() or not item.filename.startswith(LICENSES):
                continue
            path = PurePosixPath(item.filename[len(LICENSES):])
            if path.is_absolute() or ".." in path.parts or "\\" in str(path) or ":" in str(path):
                sys.exit(f"Unsafe license path: {path}")
            notices[path] = wheel.read(item)
        if not notices.get(PurePosixPath("BUILD_LICENSES/pdfium.txt")):
            sys.exit(f"Missing PDFium license in {url}")
    print(f"{url.rsplit('/', 1)[-1]} SHA-256 verified: {expected}")
    return binary, version, notices


def write_notices(output, notices):
    for name, contents in notices.items():
        dest = output / "licenses" / name
        if dest.resolve() != dest:
            sys.exit(f"Refusing redirected output path: {dest}")
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(contents)
