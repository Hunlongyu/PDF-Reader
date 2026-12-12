"""Extract the pinned x86-64 glibc PDFium and license notices without installing Python packages."""

import argparse
from pathlib import Path
import struct
import sys
import tempfile

from pdfium_wheel import read_wheel, write_notices


OUTPUT = Path(__file__).resolve().parents[1] / "runtime" / "linux-x86_64"
LIBRARY = "libpdfium.so"
WHEEL = (
    "https://files.pythonhosted.org/packages/c8/e5/2e668bc1bc6fe22f9006694b5571a2dd2c9b874d6a21d16ee839c8f7f6ea/"
    "pypdfium2-5.15.2-py3-none-manylinux_2_17_x86_64.manylinux2014_x86_64.whl"
)
SHA256 = "dc31aea5b0fb9fefc9b537a65f4113980b2c40798445736a7e6565bc85161e37"


def prepare(check_only):
    binary, version, notices = read_wheel(WHEEL, SHA256, LIBRARY)
    # ELF64, little-endian, ET_DYN, EM_X86_64.
    if struct.unpack_from("<6s10xHH", binary) != (b"\x7fELF\x02\x01", 3, 62):
        sys.exit("Expected an x86-64 ELF shared object")
    number = ".".join(str(version[k]) for k in ("major", "minor", "build", "patch"))
    print(f"Linux x86-64 PDFium {number}, {len(notices)} license files")
    if check_only:
        return

    if OUTPUT.resolve() != OUTPUT:
        sys.exit(f"Refusing redirected output path: {OUTPUT}")
    OUTPUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=OUTPUT) as tmp:
        stage = Path(tmp)
        write_notices(OUTPUT, notices)
        (stage / LIBRARY).write_bytes(binary)
        (stage / LIBRARY).chmod(0o755)
        (stage / LIBRARY).replace(OUTPUT / LIBRARY)
    print(OUTPUT / LIBRARY)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check-only", action="store_true", help="Verify the wheel without writing files.")
    prepare(parser.parse_args().check_only)
