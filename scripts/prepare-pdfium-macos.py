"""Extract the native PDFium dylib from a pinned macOS wheel without installing it."""

import argparse
from pathlib import Path
import platform
import struct
import sys
import tempfile

from pdfium_wheel import read_wheel, write_notices


OUTPUT = Path(__file__).resolve().parents[1] / "runtime" / "macos"
LIBRARY = "libpdfium.dylib"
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


def read_slice(arch):
    url, expected, cpu = WHEELS[arch]
    binary, version, notices = read_wheel(url, expected, LIBRARY)
    # MH_MAGIC_64, CPU type, CPU subtype (ignored), MH_DYLIB.
    if struct.unpack_from("<II4xI", binary) != (0xFEEDFACF, cpu, 6):
        sys.exit(f"Expected a 64-bit {arch} Mach-O dynamic library")
    return binary, version, notices


def prepare(arch, check_only):
    binary, version, notices = read_slice(arch)
    number = ".".join(str(version[k]) for k in ("major", "minor", "build", "patch"))
    print(f"macOS {arch} PDFium {number}, {len(notices)} license files")
    if check_only:
        return

    if OUTPUT.resolve() != OUTPUT:
        sys.exit(f"Refusing redirected output path: {OUTPUT}")
    OUTPUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=OUTPUT) as tmp:
        stage = Path(tmp)
        (stage / LIBRARY).write_bytes(binary)
        write_notices(OUTPUT, notices)
        (stage / LIBRARY).chmod(0o755)
        (stage / LIBRARY).replace(OUTPUT / LIBRARY)
    print(OUTPUT / LIBRARY)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check-only",
        action="store_true",
        help="Verify both wheels without writing files.",
    )
    if parser.parse_args().check_only:
        for architecture in WHEELS:
            prepare(architecture, True)
    else:
        native = platform.machine()
        if sys.platform != "darwin" or native not in WHEELS:
            sys.exit("Run on an Apple silicon or Intel Mac, or use --check-only to verify both wheels.")
        prepare(native, False)
