"""Create a one-page PDF for launching the packaged reader on a clean runner."""

from pathlib import Path
import sys


def document():
    # Use a standard PDF font and vector graphics, independent of local fonts.
    commands = (
        b"1 0 0 rg 206 346 200 200 re f\n"
        b"0 0 0 rg BT /F1 24 Tf 238 300 Td (PDF Reader) Tj ET"
    )
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] "
        b"/Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        b"<< /Length %d >>\nstream\n%s\nendstream" % (len(commands), commands),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        b"<< /Title (PDF Reader) >>",
    ]
    pdf = bytearray(b"%PDF-1.4\n")
    count = len(objects) + 1
    xref = bytearray(b"xref\n0 %d\n0000000000 65535 f \n" % count)
    for i, obj in enumerate(objects, 1):
        xref += b"%010d 00000 n \n" % len(pdf)
        pdf += b"%d 0 obj\n%s\nendobj\n" % (i, obj)
    xref += b"trailer\n<< /Size %d /Root 1 0 R /Info 6 0 R >>\n" % count
    xref += b"startxref\n%d\n%%%%EOF\n" % len(pdf)
    return pdf + xref


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("Usage: python3 scripts/make-smoke-pdf.py <output.pdf>")
    Path(sys.argv[1]).write_bytes(document())
