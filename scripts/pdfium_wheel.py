"""Read PDFium binaries and redistribution notices from pinned pypdfium2 wheels."""

import hashlib
from http.client import IncompleteRead
import io
import json
from pathlib import PurePosixPath
import sys
import time
from urllib.error import HTTPError, URLError
from urllib.request import urlopen
import zipfile


LICENSES = "pypdfium2-5.15.2.dist-info/licenses/"


def download_wheel(url):
    # Hosted runners can lose DNS or the connection during a wheel download.
    for delay in (2, 5, 10, None):
        try:
            with urlopen(url, timeout=60) as response:
                return response.read()
        except (URLError, ConnectionError, TimeoutError, IncompleteRead) as exc:
            if isinstance(exc, HTTPError) and exc.code < 500 and exc.code not in (408, 429):
                raise
            if delay is None:
                raise
            print(f"PDFium download failed ({exc}), retrying in {delay}s", file=sys.stderr)
            time.sleep(delay)


def read_wheel(url, expected, library):
    data = download_wheel(url)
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
