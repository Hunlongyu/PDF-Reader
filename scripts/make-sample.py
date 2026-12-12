"""Generate a local reader fixture. Requires ReportLab, Pillow and pypdfium2.

Run python scripts/make-sample.py [--output path.pdf] on Windows.
The default invocation also creates web-links.pdf for link hit testing.
All maps and text are synthetic. No user documents are read.
"""
from __future__ import annotations

import argparse
from io import BytesIO
import math
import os
from pathlib import Path

import pypdfium2 as pdfium
from reportlab.lib.colors import HexColor
from reportlab.lib.utils import ImageReader
from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.ttfonts import TTFont
from reportlab.pdfgen.canvas import Canvas


DEFAULT = Path(__file__).resolve().parents[1] / "target/samples/reading.pdf"
W, H = 612, 792
INK, GREEN, MUTED = "#152f31", "#11665c", "#486763"
PAPER = "#ffffff"
CHAPTERS = [
    ("从等高线读懂山谷", "CONTOUR LINES", "平面上的一条细线，能让我们看见山坡的起伏。"),
    ("山脊与鞍部", "RIDGES AND SADDLES", "站在两座山峰之间，向两边各走一步，地势会怎样变化？"),
    ("沿着溪流向上走", "FOLLOW THE STREAM", "顺着一条蓝线，找到水流穿过的每一道山弯。"),
    ("从俯视图到剖面图", "ELEVATION PROFILE", "将地图上的高度依次记下，试着画出穿过山谷的路线。"),
    ("野外笔记", "FIELD NOTES", "把沿途看到的山脊、溪流和小径，画在同一张草图上。"),
]


def register_fonts():
    # CI has no Windows language packs. This font is only for test PDFs.
    if font := os.environ.get("PDF_READER_TEST_FONT"):
        for role in ("Body", "Title"):
            pdfmetrics.registerFont(TTFont(role, font))
        return
    folder = Path(os.environ.get("WINDIR", r"C:\Windows")) / "Fonts"
    for family, choices in [
        ("Body", ["Deng.ttf", "msyh.ttc", "simsun.ttc"]),
        ("Title", ["msyhbd.ttc", "Dengb.ttf", "simhei.ttf"]),
    ]:
        font = next((folder / name for name in choices if (folder / name).is_file()), None)
        if not font:
            raise SystemExit(f"Missing a Chinese font in {folder}. Tried {choices}")
        pdfmetrics.registerFont(TTFont(family, str(font)))


def text(c, x, y, value, size=13, font="Body", color=INK, right=False):
    c.setFont(font, size)
    c.setFillColor(HexColor(color))
    (c.drawRightString if right else c.drawString)(x, y, value)


def line(c, x, y, x2, y2, color="#b6ccc5", width=0.6):
    c.setStrokeColor(HexColor(color))
    c.setLineWidth(width)
    c.line(x, y, x2, y2)


def terrain(c, phase):
    """Draw a clipped vector map with two ridges, a stream and a marked trail."""
    c.saveState()
    c.translate(56, 348)
    clip = c.beginPath()
    clip.rect(0, 0, 500, 246)
    c.clipPath(clip, stroke=0)
    c.setFillColor(HexColor("#e6f1df"))
    c.rect(0, 0, 500, 246, fill=1, stroke=0)
    colors = ["#c6e5cd", "#a4d4bc", "#76b9a4", "#489b8c", "#287f77", "#156564"]
    for cx, cy, angle in [(77, 94, 29), (435, 175, -42)]:
        c.saveState()
        c.translate(cx, cy)
        c.rotate(angle + phase * 8)
        for k in range(30):
            radius = 153 - 5 * k
            p = c.beginPath()
            for j in range(193):
                t = 2 * math.pi * j / 192
                noise = 0.14 * math.sin(3*t+phase) + 0.075 * math.sin(6*t+phase)
                noise += 0.035 * math.sin(11*t) + 0.015 * math.cos(20*t)
                r = radius * (1 + noise)
                (p.moveTo if j == 0 else p.lineTo)(1.13*r*math.cos(t), 0.78*r*math.sin(t))
            p.close()
            c.setFillColor(HexColor(colors[k//5]))
            c.setStrokeColor(HexColor("#508c7a" if k < 15 else "#a6cfb5"))
            c.setLineWidth(0.7 if k % 5 == 0 else 0.28)
            c.drawPath(p, fill=int(k % 5 == 0))
        c.restoreState()
    for i in range(0, 500, 50):
        line(c, i, 0, i, 246, "#83b49a", 0.2)
    for i in range(23, 246, 50):
        line(c, 0, i, 500, i, "#83b49a", 0.2)
    river = c.beginPath()
    river.moveTo(210, 251)
    river.curveTo(202, 201, 302, 217, 261, 151)
    river.curveTo(217, 86, 323, 136, 284, 66)
    river.curveTo(267, 36, 227, 45, 247, -5)
    for width, color in [(10, "#e6f1df"), (5.4, "#408eb4"), (2.2, "#a3e2eb")]:
        c.setLineWidth(width)
        c.setStrokeColor(HexColor(color))
        c.drawPath(river)
    trail = c.beginPath()
    trail.moveTo(126, 130)
    trail.curveTo(154, 141, 187, 64, 243, 81)
    trail.curveTo(324, 99, 296, 142, 373, 155)
    for width, color, dash in [(3.5, PAPER, []), (1.8, "#bb572b", [4, 3])]:
        c.setLineWidth(width)
        c.setStrokeColor(HexColor(color))
        c.setDash(dash)
        c.drawPath(trail)
    c.setDash([])
    for x, y, letter in [(126, 130, "A"), (373, 155, "B")]:
        c.setFillColor(HexColor(INK))
        c.setStrokeColor(HexColor(PAPER))
        c.setLineWidth(1.3)
        c.circle(x, y, 10, fill=1)
        text(c, x-3.7, y-3.5, letter, 10, "Helvetica-Bold", PAPER)
    text(c, 20, 215, "N", 10, "Helvetica-Bold")
    line(c, 24, 190, 24, 209, INK, 1.5)
    line(c, 20, 201, 24, 209, INK, 1.5)
    line(c, 28, 201, 24, 209, INK, 1.5)
    c.restoreState()


def profile(c, phase):
    c.saveState()
    c.translate(56, 348)
    c.setFillColor(HexColor("#edf5f0"))
    c.rect(0, 0, 500, 246, stroke=0, fill=1)
    for y in range(40, 230, 40):
        line(c, 44, y, 480, y, "#b9d5c8")
        text(c, 37, y-3, str(5*y), 9, "Helvetica", MUTED, right=True)
    for offset, color in [(26, "#b5d8c7"), (0, "#73b29e"), (-25, "#2d786f")]:
        path = c.beginPath()
        path.moveTo(44, 25)
        for x in range(437):
            z = x + offset
            v = 108 * math.exp(-((z-95)/65)**2) + 94 * math.exp(-((z-332)/86)**2)
            y = 65 + offset + v + 5*math.sin(x/11+phase) + 2*math.cos(z/3)
            path.lineTo(44+x, y)
        path.lineTo(480, 25)
        path.close()
        c.setFillColor(HexColor(color))
        c.drawPath(path, fill=1, stroke=0)
    text(c, 15, 224, "m", 9, "Helvetica", MUTED)
    text(c, 44, 10, "A", 10, "Helvetica-Bold", GREEN)
    text(c, 472, 10, "B", 10, "Helvetica-Bold", GREEN)
    c.restoreState()


SECTIONS = [
    ("读图的起点", "等高线把海拔相同的地点连在一起。图中的山峰藏在一圈圈闭合的曲线里，"
     "浅色谷地沿着溪流展开。试着从 A 点走到 B 点，先下坡，再过河，最后沿东侧山坡向上。", "线条的疏密",
     "等高距相同时，线条越密，坡面越陡。沿着小径观察相邻两条线的距离，找出最适合停下来休息的地方。"),
    ("沿着高处行走", "山脊从山峰向外延伸，像屋顶两面相接的边。雨水落到山脊的两边，沿不同的方向流走。"
     "读图时，可以先找最高的几组闭合曲线。", "辨认鞍部",
     "两座山峰之间常有一段低下去的地方。沿山脊走来，它是低处。从两侧山谷看过去，它却在高处。"),
    ("看水流的方向", "溪流沿谷底流向更低的地方。把手指放在图上的蓝线上，沿着它划过每一道弯，"
     "再看看两侧山坡的等高线有怎样的变化。", "山谷里的路径",
     "小径在河岸边转弯，穿过溪流后，逐渐离开谷底。回望另一侧的山坡，试着在图上找到出发的位置。"),
    ("记录交点", "先在图上选好起点 A 和终点 B。用一张窄纸条沿着路线标出相交的等高线，"
     "在每个标记旁写下高度，保留交点之间的距离。", "连成曲线",
     "将距离作为横轴，海拔作为纵轴，把交点逐个放上去。连好这些点以后，读出路线经过的山坡和低谷。"),
    ("观察记录", "清晨从西坡的小径出发，沿山谷向东走。溪流在转弯处贴近石壁，一排细小的脚印"
     "停在岸边。我们在草图上记下第一处渡口。", "归途",
     "回程时再看两侧的等高线。西侧山峰的轮廓已在暮色里变得模糊，溪流仍然清晰可见。"),
]


def body(c, n):
    title, en, subtitle = CHAPTERS[n-1]
    text(c, 56, 744, "自然地理读本", 11, "Title", GREEN)
    text(c, 556, 744, "FIELD ATLAS    /    LANDSCAPES", 9, "Helvetica-Bold", GREEN, right=True)
    line(c, 56, 729, 556, 729)
    text(c, 56, 701, f"0{n}     /     {en}", 10, "Helvetica-Bold", GREEN)
    text(c, 54, 650, title, 34, "Title")
    text(c, 56, 619, subtitle, 14, color=MUTED)
    if n in (2, 4):
        profile(c, n)
        description = "山地起伏示意图"
    else:
        terrain(c, n-1)
        description = "溪谷等高线与穿越路线"
    text(c, 56, 329, f"图 0{n}    {description}", 10, color=MUTED)
    text(c, 556, 329, "示意图，非实测数据", 9, color=MUTED, right=True)
    blocks = SECTIONS[n-1]
    for y, heading, paragraph in [(286, *blocks[:2]), (162, *blocks[2:])]:
        text(c, 56, y, heading, 17, "Title", GREEN)
        row = ""
        for ch in paragraph:
            if pdfmetrics.stringWidth(row + ch, "Body", 13) > 490 and ch not in "。，、":
                y -= 24
                text(c, 56, y, row)
                row = ""
            row += ch
        text(c, 56, y-24, row)
    line(c, 56, 58, 556, 58)
    text(c, 56, 35, "山地与水系     /     自然观察手册", 10, color=MUTED)
    text(c, 556, 35, f"{n:02d}    /    {len(CHAPTERS):02d}", 10, "Helvetica-Bold", GREEN, right=True)


def scan(n):
    # Render an original vector sheet to a 288 dpi JPEG with no hidden text.
    document = BytesIO()
    sheet = Canvas(document, pagesize=(W, H), invariant=1)
    body(sheet, n)
    sheet.save()
    image = BytesIO()
    with pdfium.PdfDocument(document.getvalue()) as doc:
        page = doc[0]
        bitmap = page.render(scale=4, rev_byteorder=True)
        bitmap.to_pil().save(image, format="JPEG", quality=90)
        bitmap.close()
        page.close()
    return ImageReader(image)


def make(output):
    register_fonts()
    output.parent.mkdir(parents=True, exist_ok=True)
    book = Canvas(str(output), pagesize=(W, H), invariant=1, pageCompression=1)
    book.setTitle("自然地理读本 · 山地与水系")
    book.setAuthor("PDF Reader")
    for n, (title, _, _) in enumerate(CHAPTERS, 1):
        book.bookmarkPage(str(n))
        book.addOutlineEntry(title, str(n))
        if n == len(CHAPTERS):
            book.drawImage(scan(n), 0, 0, W, H)
        else:
            body(book, n)
            book.linkRect("Next page", str(n+1), (500, 27, 556, 49), thickness=0)
        book.showPage()
    book.save()
    print(output.resolve())


def make_web_links(output):
    """Exercise annotations, implicit URLs and rotated text independently."""
    book = Canvas(str(output), pagesize=(W, H), invariant=1, pageCompression=1)
    book.setTitle("PDF Reader · Web links")
    # Keep the displayed URL and the actual annotation destination distinct.
    rows = [
        ("https://example.org/display", "https://example.com/target?q=leaf&lang=zh#section"),
        ("https://example.org/plain", None),
        ("www.example.net/help", None),
        ("https://example.org/blocked", "file:///C:/blocked.pdf"),
        ("https://example.org/guide，后面的文字", None),
    ]
    for i, (label, destination) in enumerate(rows):
        y = 680 - 80 * i
        text(book, 72, y, label, 16)
        if destination:
            right = 72 + pdfmetrics.stringWidth(label, "Body", 16)
            book.linkURL(destination, (70, y - 6, right + 2, y + 18), thickness=0)
    book.showPage()
    book.setPageRotation(90)
    text(book, 72, 440, "https://example.org/rotated", 16)
    book.showPage()
    book.setPageRotation(0)
    text(book, 72, 680, "Contact support", 16)
    book.linkURL("mailto:help@example.org?subject=PDF", (70, 674, 210, 698), thickness=0)
    text(book, 72, 600, "联系：team+docs@example.org。", 16)
    text(book, 72, 520, "blocked@example.org", 16)
    book.linkURL("mailto:blocked@example.org?bcc=hidden@example.org", (70, 514, 320, 538), thickness=0)
    book.showPage()
    book.save()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=DEFAULT)
    output = parser.parse_args().output
    make(output)
    if output == DEFAULT:
        make_web_links(DEFAULT.with_name("web-links.pdf"))
