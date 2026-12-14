"""Render a download table from the files attached to one GitHub release."""
import json
import re
import sys
from urllib.parse import quote


START = "<!-- pdf-reader:downloads -->"
END = "<!-- /pdf-reader:downloads -->"
# A text baseline keeps image-only lines from collapsing to the badge height
# in compact table renderers. The zero-width space stays outside the links.
BADGE_BREAK = "&#8203;<br>"


def update_body(repository, release):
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

    def row(system, buttons):
        links = []
        for suffix, kind, arch, color, logo, description in buttons:
            if suffix not in files:
                continue
            badge = f"https://img.shields.io/badge/{kind}-{quote(arch)}-{color}.svg?logo={logo}"
            image = f"![{description} {arch}]({badge})"
            links.append(f"[{image}]({download}{suffix})")
        if links:
            rows.append(f"| {system} | {BADGE_BREAK.join(links)} |")

    windows, mac, linux = [], [], []
    for arch, cpu, setup in (("x64", "x86_64", "setup.exe"), ("ARM64", "arm64", "windows-arm64-setup.exe")):
        windows.append((setup, "Setup", arch, "2d7d9a", "windows", "Windows 安装版"))
        windows.append((f"windows-{cpu}.zip", "Portable", arch, "67b7d1", "windows", "Windows 便携版"))
    for arch, cpu, color in (("Apple Silicon", "arm64", "111111"), ("Intel x64", "x86_64", "00a9e0")):
        mac.append((f"macos-{cpu}.dmg", "DMG", arch, color, "apple", "macOS 14+ 安装版"))
        mac.append((f"macos-{cpu}.zip", "ZIP", arch, color, "apple", "macOS 14+ 便携版"))
    for arch, cpu, deb in (("x64", "x86_64", "amd64"), ("ARM64", "aarch64", "arm64")):
        linux.append((f"linux-{cpu}.AppImage", "AppImage", arch, "f84e29", "linux", "Linux 便携版"))
        linux.append((f"linux-{deb}.deb", "DebPackage", arch, "ff9966", "debian", "Ubuntu / Debian 安装版"))
        linux.append((f"linux-{cpu}.rpm", "RpmPackage", arch, "f1b42f", "redhat", "Fedora 安装版"))
    row("Windows", windows)
    row("macOS", mac)
    row("Linux", linux)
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
