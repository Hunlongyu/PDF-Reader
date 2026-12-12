"""Build a universal PDFium dylib from pinned macOS wheels without installing them."""

import argparse
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import struct
import subprocess
import sys
import tempfile
from urllib.request import urlopen
import zipfile


OUTPUT = Path(__file__).resolve().parents[1] / "runtime" / "macos"
LIBRARY = "libpdfium.dylib"
LICENSES = "pypdfium2-5.15.2.dist-info/licenses/"
# PyPI release files, SHA-256 and Mach-O cpu_type_t.
WHEELS = {
    "arm64": (
        "https://files.pythonhosted.org/packages/e7/bb/bf88a781a53c905022b25b2d1fb742c908f86b8076403471f626cc41a508/"
        "pypdfium2-5.15.2-py3-none-macosx_13_0_arm64.whl",
        "e71fe832e94421ac3c28d6a6ed4a9e61f22417089652d339f391c4ffc2a44c35",
        0x0100000C,
    ),
    "x86_64": (
        "https://files.pythonhosted.org/packages/09/de/9e7eda3ee1c00228d72f7fc53a370d76eed51fe5fea25debc428ac684e35/"
        "pypdfium2-5.15.2-py3-none-macosx_13_0_x86_64.whl",
        "7f296a298074d76fb7c3d1ecb80d7097a96778bf0ad9c5c48a0170e56e2c6821",
        0x01000007,
    ),
}


def read_wheel(arch):
    url, expected, cpu = WHEELS[arch]
    with urlopen(url, timeout=60) as response:
        data = response.read()
    if hashlib.sha256(data).hexdigest() != expected:
        sys.exit(f"SHA-256 mismatch for {arch} PDFium wheel")
    with zipfile.ZipFile(io.BytesIO(data)) as wheel:
        binary = wheel.read("pypdfium2_raw/" + LIBRARY)
        # MH_MAGIC_64, CPU type, CPU subtype (ignored), MH_DYLIB.
        if struct.unpack_from("<II4xI", binary) != (0xFEEDFACF, cpu, 6):
            sys.exit(f"Expected a 64-bit {arch} Mach-O dynamic library")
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
            sys.exit(f"Missing PDFium license in {arch} wheel")
    print(f"{arch} SHA-256 verified: {expected}")
    return binary, version, notices


def prepare(check_only):
    if not check_only and sys.platform != "darwin":
        sys.exit("Building the universal dylib requires macOS. Use --check-only to verify the inputs.")
    arm, version, notices = read_wheel("arm64")
    intel, other_version, other_notices = read_wheel("x86_64")
    if version != other_version or notices != other_notices:
        sys.exit("PDFium builds or license files differ between the two architectures")
    number = ".".join(str(version[k]) for k in ("major", "minor", "build", "patch"))
    print(f"PDFium {number}, {len(notices)} matching license files")
    if check_only:
        return

    if OUTPUT.resolve() != OUTPUT:
        sys.exit(f"Refusing redirected output path: {OUTPUT}")
    OUTPUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=OUTPUT) as tmp:
        stage = Path(tmp)
        (stage / "arm64.dylib").write_bytes(arm)
        (stage / "x86_64.dylib").write_bytes(intel)
        subprocess.run(
            ["lipo", "-create", "arm64.dylib", "x86_64.dylib", "-output", LIBRARY],
            cwd=stage,
            check=True,
        )
        subprocess.run(["lipo", LIBRARY, "-verify_arch", *WHEELS], cwd=stage, check=True)
        for name, contents in notices.items():
            dest = OUTPUT / "licenses" / name
            if dest.resolve() != dest:
                sys.exit(f"Refusing redirected output path: {dest}")
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(contents)
        (stage / LIBRARY).chmod(0o755)
        (stage / LIBRARY).replace(OUTPUT / LIBRARY)
    print(OUTPUT / LIBRARY)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check-only",
        action="store_true",
        help="Verify both wheels without writing files or running lipo.",
    )
    prepare(parser.parse_args().check_only)
