"""Generate a mixed scan and native text fixture with Pillow and ReportLab.

Run python scripts/make-ocr-sample.py. Set PDF_READER_TEST_FONT to a CJK
font outside Windows, as for make-sample.py. With OCR enabled, ATLAS should
match once on each page and 本地识别 once on each of the two scans. Only
the second scan has a native folio. Also create a copy-restricted fixture.
"""
from __future__ import annotations

import argparse
import os
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont
from reportlab.lib.utils import ImageReader
from reportlab.lib.pdfencrypt import StandardEncryption
from reportlab.pdfgen.canvas import Canvas


DEFAULT = Path(__file__).resolve().parents[1] / "target/samples/ocr-scan.pdf"
W, H = 612, 792
SCALE = 3  # 216 dpi
SCANS = [
    ("溪谷观察", "The stream bends east at the foot of the hill.",
     "清晨，溪水沿着山谷向东流去。", "溪流"),
    ("山脊观察", "The ridge rises above a quiet valley.",
     "傍晚，山脊的轮廓在夕阳下格外清晰。", "山脊"),
]


def scan(font_path, heading, english, chinese, keyword):
    image = Image.new("RGB", (W * SCALE, H * SCALE), "white")
    draw = ImageDraw.Draw(image)

    def line(y, value, size=15):
        font = ImageFont.truetype(str(font_path), size * SCALE)
        draw.text((60 * SCALE, y * SCALE), value, font=font, fill="#152f31")

    line(54, "FIELD ATLAS", 20)
    line(120, heading, 24)
    line(178, english)
    line(212, chinese)
    line(286, "本地识别可以提取扫描页中的文字。")
    line(320, f"试着在搜索框中输入“{keyword}”，找到这段记录。")
    return ImageReader(image)


def make(output):
    folder = Path(os.environ.get("WINDIR", r"C:\Windows")) / "Fonts"
    font = Path(os.environ.get("PDF_READER_TEST_FONT", folder / "msyh.ttc"))
    if not font.is_file():
        raise SystemExit("Set PDF_READER_TEST_FONT to a Chinese font file.")
    output.parent.mkdir(parents=True, exist_ok=True)
    book = Canvas(str(output), pagesize=(W, H), invariant=1, pageCompression=1)
    book.setTitle("PDF Reader OCR sample")
    for index, page in enumerate(SCANS):
        book.drawImage(scan(font, *page), 0, 0, W, H)
        if index == 1:
            book.setFont("Helvetica", 16)
            book.drawString(290, 42, "42")
        book.showPage()
    book.setFont("Helvetica-Bold", 20)
    book.drawString(60, H - 76, "FIELD ATLAS")
    book.setFont("Helvetica", 15)
    book.drawString(60, H - 146, "Index of field observations")
    book.drawString(60, H - 188, "Page 1    Stream")
    book.drawString(60, H - 222, "Page 2    Ridge")
    book.showPage()
    book.save()
    print(output.resolve())
    restricted = output.with_name(output.stem + "-restricted.pdf")
    book = Canvas(str(restricted), pagesize=(W, H), invariant=1,
                  encrypt=StandardEncryption("", "fixture-owner", canCopy=False))
    book.drawImage(scan(font, *SCANS[0]), 0, 0, W, H)
    book.showPage()
    book.save()
    print(restricted.resolve())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=DEFAULT)
    make(parser.parse_args().output)
