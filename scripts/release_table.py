"""Render a download table from the files attached to one GitHub release."""
import json
import re
import sys
from urllib.parse import quote


START = "<!-- pdf-reader:downloads -->"
END = "<!-- /pdf-reader:downloads -->"


def update_body(repository, release, linux_preview=False):
    tag = release["tagName"]
    if not re.fullmatch(r"v[0-9]+[.][0-9]+[.][0-9]+", tag):
        raise ValueError("Expected a release tag vX.Y.Z")
    files = {a["name"] for a in release["assets"] if a["state"] == "uploaded" and a["size"] > 0}
    repo = f"https://github.com/{repository}"
    rows = []

    def row(system, platform, *buttons):
        links = []
        for suffix, kind, label, color in buttons:
            name = f"PDF-Reader-{tag[1:]}-{suffix}"
            if name in files:
                badge = f"https://img.shields.io/badge/{kind}-{quote(label)}-{color}"
                links.append(f"[![{kind} {label}]({badge})]({repo}/releases/download/{tag}/{name})")
        if links:
            rows.append(f"| {system} | {platform} | {' &nbsp; '.join(links)} |")
        return bool(links)

    row("Windows", "x64",
        ("setup.exe", "EXE", "安装版", "1868b7"),
        ("windows-x86_64.zip", "ZIP", "便携版", "1868b7"))
    row("macOS 14+", "Apple 芯片 / Intel",
        ("macos-universal.zip", "ZIP", "通用版", "484d59"))
    linux = row("Linux", "Ubuntu / Debian · x86_64",
                ("linux-amd64.deb", "DEB", "安装版", "b32250"))
    linux |= row("Linux", "Fedora · x86_64",
                 ("linux-x86_64.rpm", "RPM", "安装版", "3368ac"))
    linux |= row("Linux", "其他兼容发行版 · x86_64",
                 ("linux-x86_64.tar.gz", "tar.gz", "解压运行", "21766b"))
    if not linux and linux_preview:
        rows.append(f"| Linux | x86_64 | [DEB · RPM · tar.gz 测试版]({repo}/actions/workflows/linux.yml) |")
    if not rows:
        raise ValueError("No downloadable reader packages found")
    table = "\n".join([START, "## 快捷下载", "", "| 系统 | 适用平台 | 下载 |", "| --- | --- | --- |",
                       *rows, END])
    body = release.get("body") or ""
    if START not in body and END not in body:
        return table + ("\n\n" + body if body else "")
    if body.count(START) != 1 or body.count(END) != 1 or body.index(START) > body.index(END):
        raise ValueError("Mismatched download table markers, leaving release notes intact")
    return body[:body.index(START)] + table + body[body.index(END) + len(END):]


if __name__ == "__main__":
    repository, tag = sys.argv[1:]
    release = json.load(sys.stdin)
    if not release["isDraft"] or release["tagName"] != tag:
        sys.exit("Expected a matching release draft")
    sys.stdout.write(update_body(repository, release))
