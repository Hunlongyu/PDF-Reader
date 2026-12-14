"""Extract the pinned native glibc PDFium and license notices without installing Python packages."""

import argparse
from pathlib import Path
import platform
import struct
import sys
import tempfile

from pdfium_wheel import read_wheel, write_notices


LIBRARY = "libpdfium.so"
WHEELS = {
    "x86_64": (
        "https://files.pythonhosted.org/packages/c8/e5/2e668bc1bc6fe22f9006694b5571a2dd2c9b874d6a21d16ee839c8f7f6ea/"
        "pypdfium2-5.15.2-py3-none-manylinux_2_17_x86_64.manylinux2014_x86_64.whl",
        "dc31aea5b0fb9fefc9b537a65f4113980b2c40798445736a7e6565bc85161e37", 62,
    ),
    "aarch64": (
        "https://files.pythonhosted.org/packages/03/1f/7a18e64c50049dce8512239bcdb9f8469d0a0c352dd42ae85b6b01d143f8/"
        "pypdfium2-5.15.2-py3-none-manylinux_2_17_aarch64.manylinux2014_aarch64.whl",
        "dd46e93c0c3a73f6cea8489baff6d77a5d0759dd53fbbce0aeb49c91830176fc", 183,
    ),
}


def prepare(arch, check_only):
    if arch not in WHEELS:
        sys.exit(f"Unsupported Linux architecture: {arch}")
    url, sha, machine = WHEELS[arch]
    binary, version, notices = read_wheel(url, sha, LIBRARY)
    # ELF64, little-endian, ET_DYN, native e_machine.
    if struct.unpack_from("<6s10xHH", binary) != (b"\x7fELF\x02\x01", 3, machine):
        sys.exit(f"Expected a {arch} ELF shared object")
    number = ".".join(str(version[k]) for k in ("major", "minor", "build", "patch"))
    print(f"Linux {arch} PDFium {number}, {len(notices)} license files")
    if check_only:
        return

    output = Path(__file__).resolve().parents[1] / "runtime" / f"linux-{arch}"
    if output.resolve() != output:
        sys.exit(f"Refusing redirected output path: {output}")
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output) as tmp:
        stage = Path(tmp)
        write_notices(output, notices)
        (stage / LIBRARY).write_bytes(binary)
        (stage / LIBRARY).chmod(0o755)
        (stage / LIBRARY).replace(output / LIBRARY)
    print(output / LIBRARY)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check-only", action="store_true", help="Verify the wheel without writing files.")
    args = parser.parse_args()
    for arch in WHEELS if args.check_only else [platform.machine()]:
        prepare(arch, args.check_only)
