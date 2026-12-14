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
    prefix = f"PDF-Reader-{tag[1:]}-"
    files = {
        a["name"][len(prefix):] for a in release["assets"]
        if a["state"] == "uploaded" and a["size"] > 0 and a["name"].startswith(prefix)
    }
    repo = f"https://github.com/{repository}"
    download = f"{repo}/releases/download/{tag}/{prefix}"
    rows = []

    def row(system, *buttons, preview=False):
        links = []
        for suffix, kind, arch, color, logo, description in buttons:
            if suffix not in files and not preview:
                continue
            badge = f"https://img.shields.io/badge/{kind}-{quote(arch)}-{color}.svg?logo={logo}"
            image = f"![{description} {arch}]({badge})"
            links.append(image if preview else f"[{image}]({download}{suffix})")
        if not links:
            return
        downloads = "<br>".join(links)
        if preview:
            # The three Linux formats share a single Actions artifact.
            system += "<br><sub>测试版</sub>"
            downloads = f'[{downloads}]({repo}/actions/workflows/linux.yml "登录 GitHub 下载 Linux 合集")'
        rows.append(f"| {system} | {downloads} |")

    row("Windows",
        ("setup.exe", "Setup", "x64", "2d7d9a", "windows", "Windows 安装版"),
        ("windows-x86_64.zip", "Portable", "x64", "67b7d1", "windows", "Windows 便携版"))
    row("macOS",
        ("macos-universal.zip", "ZIP", "Apple Silicon + Intel", "111111", "apple", "macOS 14+ 通用版"))
    linux = (
        ("linux-x86_64.tar.gz", "tar.gz", "x64", "f84e29", "linux", "Linux 便携版"),
        ("linux-amd64.deb", "DebPackage", "x64", "ff9966", "debian", "Ubuntu / Debian 安装版"),
        ("linux-x86_64.rpm", "RpmPackage", "x64", "f1b42f", "redhat", "Fedora 安装版"),
    )
    has_linux = any(suffix in files for suffix, *_ in linux)
    row("Linux", *linux, preview=linux_preview and not has_linux)
    if not rows:
        raise ValueError("No downloadable reader packages found")
    table = "\n".join([START, "**按操作系统下载**", "", "| 系统 | 下载 |", "| :--- | :--- |",
                       *rows, "", END])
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
