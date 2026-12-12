"""只在 Windows 上运行。依赖 pypdfium2、reportlab、pillow、psutil、numpy。

python bench/pdfium_sample.py
输出 JSON 到标准输出。可用 --output 指定一个结果文件。
只在临时目录内生成两页测试素材，并逐个启动独立进程测量。
"""
from __future__ import annotations

import argparse
from importlib.metadata import version
import json
import math
from pathlib import Path
import platform
from statistics import median
import subprocess
import sys
import tempfile
import time

import psutil
import pypdfium2 as pdfium

PAGE_W, PAGE_H = 612, 792
VIEW, TILE = 1024, 512
LAUNCHES, WARM = 3, 7
MIB = 1024**2


def samples(root):
    from reportlab.pdfgen.canvas import Canvas
    vector = root / "vector.pdf"
    canvas = Canvas(str(vector), pagesize=(PAGE_W, PAGE_H), invariant=1)
    canvas.setFont("Helvetica-Bold", 21)
    canvas.drawString(36, 742, "Section 03   /   A synthetic test page")
    canvas.setFont("Courier", 10)
    for row in range(52):
        y = 710 - row * 12
        canvas.drawString(36, y, f"{row+1:02}   Vector text in rows for PDF rasterization.  abc0123  " + "Wm- " * 7)
        canvas.setStrokeColorRGB(0.84, 0.88, 0.95)
        canvas.setLineWidth(0.4)
        canvas.line(36, y-3, 575, y-3)
    for curve in range(10):
        canvas.setStrokeColorRGB(0.08, 0.25 + 0.04 * curve, 0.55)
        canvas.setLineWidth(0.8)
        line = canvas.beginPath()
        line.moveTo(36, 65)
        for x in range(1, 539):
            line.lineTo(36+x, 65+22*math.sin(x/(19+curve)))
        canvas.drawPath(line)
    canvas.save()
    # 同一版面先栅格化，再仅嵌入一张 RGB JPEG，无文字层。
    jpg = root / "scan.jpg"
    with pdfium.PdfDocument(vector) as doc:
        page = doc[0]
        bmp = page.render(scale=4, rev_byteorder=True)
        bmp.to_pil().save(jpg, quality=88)
        bmp.close()
        page.close()
    scan = root / "scan.pdf"
    canvas = Canvas(str(scan), pagesize=(PAGE_W, PAGE_H), invariant=1)
    canvas.drawImage(str(jpg), 0, 0, PAGE_W, PAGE_H)
    canvas.save()
    return [vector, scan]


def regions(scale, mode):
    w, h = PAGE_W * scale, PAGE_H * scale
    x, y = (w - VIEW) // 2, (h - VIEW) // 2
    if mode == "full":
        return [(0, 0, w, h)]
    if mode == "view":
        return [(x, y, VIEW, VIEW)]
    if mode == "wide_view":
        return [(x - 256, y, VIEW + 512, VIEW)]
    return [(x + dx, y + dy, TILE, TILE)
            for dy in range(0, VIEW, TILE) for dx in range(0, VIEW, TILE)]


def render(page, scale, rect):
    x, y, w, h = rect
    crop = (x / scale, PAGE_H - (y+h) / scale, PAGE_W - (x+w) / scale, y / scale)
    return page.render(scale=scale, crop=crop, prefer_bgrx=True)


def measure(file, scale, mode):
    process = psutil.Process()
    rects = regions(scale, mode)
    ms, first_tile, private_delta = [], [], []
    with pdfium.PdfDocument(file) as doc:
        page = doc[0]
        baseline = process.memory_info()
        for i in range(WARM+1):
            buffers = []
            t0 = time.perf_counter_ns()
            for rect in rects:
                buffers.append(render(page, scale, rect))
                if mode == "tiles" and len(buffers) == 1:
                    first_tile.append((time.perf_counter_ns()-t0) / 1e6)
            ms.append((time.perf_counter_ns()-t0) / 1e6)
            # 保留全部结果直到本轮结束。计时和内存采样先于裁剪校验和写文件。
            mem = process.memory_info()
            private_delta.append((mem.private - baseline.private) / MIB)
            if i == WARM:
                for j, (bitmap, (_, _, w, h)) in enumerate(zip(buffers, rects)):
                    assert (bitmap.width, bitmap.height, bitmap.stride) == (w, h, w * 4)
                    # 只写入中心可视区，供主进程检查图像。
                    n = TILE if mode == "tiles" else VIEW
                    pixels = memoryview(bitmap.buffer).cast("B")
                    with (file.parent / f"{mode}-{j}.raw").open("wb") as out:
                        for row in range((h-n)//2, (h+n)//2):
                            start = (row * w + (w-n)//2) * 4
                            out.write(pixels[start:start+n*4])
            for item in buffers:
                item.close()
            del item, buffers
        page.close()
    print(json.dumps(dict(ms=ms, tile=first_tile, private=max(private_delta),
                          peak_ws=mem.peak_wset / MIB, base_ws=baseline.wset / MIB)))


def check(root, mode, scale):
    import numpy as np
    def read(i, size):
        return np.fromfile(root / f"{mode}-{i}.raw", dtype="uint8").reshape(size, size, 4)
    if mode == "tiles":
        image = np.vstack([np.hstack([read(i, TILE), read(i+1, TILE)]) for i in [0, 2]])
    else:
        image = read(0, VIEW)
    rgb = image[:, :, :3].astype("int16")
    assert rgb.std() > 5, f"Blank output for {scale} {mode}"
    ref = np.fromfile(root / "full-0.raw", dtype="uint8").reshape(VIEW, VIEW, 4)
    diff = np.abs(rgb - ref[:, :, :3])
    return dict(rgb_mae=round(float(diff.mean()), 5),
                pct_pixels_diff_gt_8=round(float((diff.max(axis=2) > 8).mean() * 100), 4))


def compare_page_reuse(file):
    """校验渲染顺序对同页画质的影响，独立于计时样本。"""
    import numpy as np

    def pixels(page, mode):
        pieces = []
        for rect in regions(8, mode):
            bitmap = render(page, 8, rect)
            try:
                side = TILE if mode == "tiles" else VIEW
                x = (bitmap.width - side) // 2
                y = (bitmap.height - side) // 2
                pieces.append(bitmap.to_numpy()[y:y+side, x:x+side, :3].astype("int16"))
            finally:
                bitmap.close()
        if mode == "tiles":
            return np.vstack([np.hstack(pieces[:2]), np.hstack(pieces[2:])])
        return pieces[0]

    with pdfium.PdfDocument(file) as doc:
        page = doc[0]
        ref = pixels(page, "full")
        page.close()
    sequence = ["tiles", "wide_view", "tiles"]
    result = {"note": "同一扫描模拟页，8 px/pt。每组独立重新打开文档，按给定顺序绘制。仅记录同一中心区域的 RGB 平均绝对误差，单次验证，不计时。",
              "sequence": sequence}
    for reuse in (False, True):
        errors = []
        with pdfium.PdfDocument(file) as doc:
            page = None
            for mode in sequence:
                if page is None:
                    page = doc[0]
                errors.append(round(float(np.abs(pixels(page, mode) - ref).mean()), 5))
                if not reuse:
                    page.close()
                    page = None
            if page is not None:
                page.close()
        result["reuse_page_mae" if reuse else "reload_page_mae"] = errors
    return result


def bench():
    import winreg
    with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE,
                        r"HARDWARE\DESCRIPTION\System\CentralProcessor\0") as key:
        cpu = winreg.QueryValueEx(key, "ProcessorNameString")[0].strip()
    rows = []
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        files = samples(root)
        for file in files:
            for scale in [2, 8]:
                modes = ["full", "view", "tiles"]
                if file.stem == "scan" and scale == 8:
                    modes.append("wide_view")
                for mode in modes:
                    runs = [json.loads(subprocess.check_output(
                        [sys.executable, __file__, "--worker", str(file), str(scale), mode]))
                            for _ in range(LAUNCHES)]
                    def med(vals):
                        return round(median(vals), 2)
                    output = sum(w*h*4 for _, _, w, h in regions(scale, mode))
                    row = dict(page=file.stem, scale=scale, mode=mode, bitmap_MiB=round(output/MIB, 3),
                               first_ms=med(r["ms"][0] for r in runs),
                               warm_ms=med(t for r in runs for t in r["ms"][1:]),
                               sampled_private_delta_MiB=med(r["private"] for r in runs),
                               base_ws_MiB=med(r["base_ws"] for r in runs),
                               peak_ws_MiB=med(r["peak_ws"] for r in runs),
                               **check(root, mode, scale))
                    if mode == "tiles":
                        row["first_tile_warm_ms"] = med(t for r in runs for t in r["tile"][1:])
                    rows.append(row)
        page_reuse = compare_page_reuse(files[1])
    return {
        "environment": {"cpu": cpu, "os": platform.platform(), "arch": platform.machine(),
                        "python": platform.python_version(), "pdfium": str(pdfium.PDFIUM_INFO),
                        **{name: version(name) for name in
                           ("pypdfium2", "reportlab", "pillow", "psutil", "numpy")}},
        "samples": "两份单页合成文件，612 × 792 pt。矢量页含英文、线条和曲线，扫描模拟页仅含矢量页转成的 2448 × 3168 RGB JPEG（质量 88）。",
        "scale": "每 PDF 点映射 2 或 8 个像素，输出分别为 1224 × 1584 和 4896 × 6336。与产品缩放百分比无关。",
        "mode": "full 整页，view 一次绘制居中 1024 × 1024，tiles 串行四块 512 × 512 覆盖同一区域，无重叠、不复用应用层瓦片，PDFium 可能复用同页缓存。BGRx 4 字节每像素，保留每轮全部位图。",
        "wide_view": "仅在高倍扫描页另测 1536 × 1024 宽缓冲，左右各扩 256，检验目标位图宽度对 JPEG 解码细节的影响。1536 仅用于该样本，不是通用阈值。",
        "timing": f"每格 {LAUNCHES} 个独立 Python 进程，打开文档、加载页后计时。first_ms 取各进程首次渲染的中位数，warm_ms 取同一页随后各 {WARM} 次合并的中位数。包括位图分配、填白、PDFium 渲染，排除启动、开文件、释放、验证、纹理上传和显示。未清系统文件缓存。",
        "memory": "每格各进程取中位数。base_ws 为载入页后工作集，peak_ws 为校验前进程历史工作集峰值（含 Python）。sampled_private_delta 为各轮结果尚在内存时采样的最大 Private Bytes 减载入页后基线，非瞬时峰值。bitmap 为该轮输出缓冲总和。1 MiB = 1048576 B。",
        "check": "取每格最后一进程最后一轮，确认非空白。比较同一中心区域与整页参考的 RGB 平均绝对误差（0 至 255），以及任一通道绝对差大于 8 的像素百分比。差异大的样本并非同画质，不能仅按速度排名。",
        "limits": "仅验证单页 CPU 光栅化，不能外推到所有文件或 Rust 产品内存、首屏、滚动帧率。固定顺序，无 GPU、系统预热控制和复杂遮罩。",
        "results": rows,
        "page_reuse": page_reuse
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--worker", nargs=3, help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        measure(Path(args.worker[0]), int(args.worker[1]), args.worker[2])
    else:
        data = json.dumps(bench(), ensure_ascii=False, indent=2)
        if args.output:
            args.output.write_text(data + "\n", encoding="utf-8")
        else:
            print(data)
