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
    pro_prefix = f"PDF-Reader-Pro-{tag[1:]}-"
    files = {
        a["name"] for a in release["assets"]
        if a["state"] == "uploaded" and a["size"] > 0
    }
    repo = f"https://github.com/{repository}"
    download = f"{repo}/releases/download/{tag}/"
    rows = []

    def badges(buttons, package_prefix=prefix, edition=""):
        links = []
        for suffix, kind, arch, color, logo, description in buttons:
            filename = package_prefix + suffix
            if filename not in files:
                continue
            label = quote(edition + kind)
            badge = f"https://img.shields.io/badge/{label}-{quote(arch)}-{color}.svg?logo={logo}"
            image = f"![{description} {edition}{arch}]({badge})"
            links.append(f"[{image}]({download}{filename})")
        return links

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
    systems = (("Windows", windows), ("macOS", mac), ("Linux", linux))
    dual = any(pro_prefix + b[0] in files for _, buttons in systems for b in buttons)
    for system, buttons in systems:
        lite = badges(buttons, prefix, "Lite " if dual else "")
        pro = badges(buttons, pro_prefix, "Pro ")
        if not lite and not pro:
            continue
        cells = [BADGE_BREAK.join(lite) or "—"]
        if dual:
            cells.append(BADGE_BREAK.join(pro) or "—")
        rows.append("| " + " | ".join([system, *cells]) + " |")
    if not rows:
        raise ValueError("No downloadable reader packages found")
    header = ["| 系统 | Lite | Pro |", "| :--- | :--- | :--- |"] if dual else [
        "| 系统 | 下载 |", "| :--- | :--- |"]
    table = "\n".join([START, "**按操作系统下载**", "", *header,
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
