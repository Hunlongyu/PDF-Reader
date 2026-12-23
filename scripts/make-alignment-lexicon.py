"""Rebuild the optional Pro matching hints from a local ECDICT checkout.

Run python scripts/make-alignment-lexicon.py PATH_TO_ECDICT with
https://github.com/skywind3000/ECDICT/tree/39cfb9672c0906b63569e0453c2e6abfb9ab182a
The reader itself never downloads a dictionary. The notice is part of the
embedded data, including in portable binaries.
"""
import csv
import hashlib
from pathlib import Path
import re
import sys


# Prefer current software terminology and common compound spellings over
# standalone glosses. Overridden entries replace ambiguous technical senses.
REPLACE = {
    "account": "账号 帐号 账户 帐户 叙述 解释",
    "battery": "电池 蓄电池 电池组",
    "cloud": "云层 云朵 云端 云计算",
    "customer": "顾客 客户 消费者",
    "download": "下载",
    "internet": "互联网 因特网",
    "online": "在线 线上 联机",
    "page": "页面 网页 页码 分页 书页",
    "reader": "读者 阅读器 读物",
    "screen": "屏幕 银幕 屏蔽 筛选 荧幕",
    "server": "服务器 服务端 发球员",
    "upload": "上传",
}
COMPOUNDS = {
    "application": "应用 应用程序", "bus": "公交车 巴士", "camera": "相机 摄像头",
    "device": "设备 装置", "display": "显示器 显示", "field": "田野 字段",
    "flower": "花朵 鲜花", "forest": "树林", "hill": "山丘 山坡 山顶 山脚 山腰 山下",
    "image": "图片 影像", "installation": "安装", "keyboard": "键盘",
    "lake": "湖泊 湖边 湖面 湖水 湖畔", "mountain": "高山 山峰 山间 山顶 山脚",
    "paper": "纸张 论文", "path": "小路 小径 路径", "power": "电源 电力 功率",
    "printer": "打印机", "program": "程序", "river": "河流 河水 河边 河岸",
    "scan": "扫描", "scanner": "扫描仪", "settings": "设置",
    "shore": "岸边 湖岸", "star": "星星 星辰", "stream": "小溪 溪流",
    "tree": "树木 大树", "video": "视频", "village": "村子",
    "window": "窗口 窗户", "wood": "树林", "word": "单词 词语",
}


def candidates(row):
    for sense in row["translation"].split(r"\n"):
        if not re.match(r"(?:n|pl|a|adv|v|vt|vi)\. |\[计\] ", sense):
            continue
        for term in re.split(r"[,;，；] *", sense.split(" ", 1)[1]):
            if sense.startswith("a. ") and len(term) > 2:
                term = term.removesuffix("的")
            # Bare Han characters have many unrelated uses inside compounds.
            if re.fullmatch(r"[\u4e00-\u9fff]{2,6}", term):
                yield term


def main(root):
    source = root / "ecdict.csv"
    if hashlib.sha256(source.read_bytes()).hexdigest() != (
        "d1ecbdf9ee2b920afb6f430ca6b6bb9f559588cf0dff86e04bd255f9390843cc"
    ):
        raise ValueError("Expected the pinned ecdict.csv (LF line endings)")
    entries = {}
    with source.open(encoding="utf-8", newline="") as data:
        for row in csv.DictReader(data):
            word = row["word"]
            if not re.fullmatch("[a-z]{3,24}", word):
                continue
            if not any(0 < int(row[f] or 0) <= 10_000 for f in ("frq", "bnc")):
                continue
            terms = list(dict.fromkeys(candidates(row)))[:6]
            if terms:
                entries[word] = terms
    for word, extra in COMPOUNDS.items():
        entries[word] = list(dict.fromkeys(extra.split() + entries.get(word, [])))
    for word, terms in REPLACE.items():
        entries[word] = terms.split()
    path = Path(__file__).resolve().parents[1] / "assets" / "translation" / "en-zh.txt"
    path.parent.mkdir(exist_ok=True)
    with path.open("w", encoding="utf-8", newline="\n") as output:
        print("ECDICT • https://github.com/skywind3000/ECDICT", file=output)
        print((root / "LICENSE").read_text(encoding="utf-8").strip(), file=output)
        print("---", file=output)
        for key in sorted(entries):
            print(key, *entries[key], file=output)


if __name__ == "__main__":
    main(Path(sys.argv[1]))
