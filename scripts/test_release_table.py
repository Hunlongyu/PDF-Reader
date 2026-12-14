"""Offline tests for the three workflows sharing one release draft."""
import itertools
import unittest

from release_table import END, START, update_body


PACKAGES = (
    "setup.exe", "windows-x86_64.zip", "windows-arm64-setup.exe", "windows-arm64.zip",
    "macos-arm64.dmg", "macos-arm64.zip", "macos-x86_64.dmg", "macos-x86_64.zip",
    "linux-x86_64.AppImage", "linux-amd64.deb", "linux-x86_64.rpm",
    "linux-aarch64.AppImage", "linux-arm64.deb", "linux-aarch64.rpm",
)


def asset(suffix, size=42, state="uploaded"):
    return {"name": f"PDF-Reader-1.2.3-{suffix}", "size": size, "state": state}


def render(assets, body=""):
    return update_body("owner/reader", {"tagName": "v1.2.3", "assets": assets, "body": body})


class TableTest(unittest.TestCase):
    def test_only_files_already_uploaded_are_linked(self):
        packages = [asset(suffix) for suffix in PACKAGES]
        for n in range(1, len(packages) + 1):
            for files in itertools.combinations(packages, n):
                table = render(files)
                self.assertEqual(table.count("/releases/download/"), n)
                self.assertEqual(table.count("/badge/"), n)
                for system in ("Windows", "macOS", "Linux"):
                    self.assertLessEqual(table.count(f"| {system} |"), 1)
                for item in files:
                    self.assertIn("/v1.2.3/" + item["name"] + ")", table)
                self.assertEqual(render(files, table), table)

    def test_two_columns_with_one_vertical_stack_per_system(self):
        table = render([asset(s) for s in reversed(PACKAGES)])
        header, _, windows, mac, linux = [line for line in table.splitlines() if line.startswith("|")]
        self.assertEqual(header, "| 系统 | 下载 |")
        for row, system, buttons in (
            (windows, "Windows", ["Setup-x64", "Portable-x64", "Setup-ARM64", "Portable-ARM64"]),
            (mac, "macOS", ["DMG-Apple%20Silicon", "ZIP-Apple%20Silicon", "DMG-Intel%20x64", "ZIP-Intel%20x64"]),
            (linux, "Linux", ["AppImage-x64", "DebPackage-x64", "RpmPackage-x64",
                              "AppImage-ARM64", "DebPackage-ARM64", "RpmPackage-ARM64"]),
        ):
            _, label, cell, _ = row.split("|")
            self.assertEqual(label.strip(), system)
            self.assertEqual(cell.count("&#8203;"), len(buttons) - 1)
            for link, button in zip(cell.split("&#8203;<br>"), buttons, strict=True):
                self.assertIn(f"/badge/{button}-", link)
        for logo in ("apple", "debian", "redhat", "linux"):
            self.assertIn(f"?logo={logo}", table)

    def test_obsolete_or_wrong_version_files_are_ignored(self):
        other = {**asset("setup.exe"), "name": "PDF-Reader-1.2.30-setup.exe"}
        with self.assertRaises(ValueError):
            render([other, asset("macos-universal.zip"), asset("linux-x86_64.tar.gz")])

    def test_refresh_preserves_human_notes_and_ignores_metadata(self):
        old = render([asset("setup.exe")])
        body = "说明\n\n" + old + "\n\n## SHA-256\n校验值"
        mac = asset("macos-arm64.dmg")
        new = render([mac, {**mac, "name": "latest.json"}, asset("setup.exe", size=0),
                      asset("linux-x86_64.rpm", state="starter")], body)
        self.assertEqual(new, body.replace(old, render([mac])))

    def test_damaged_markers_stop_the_update(self):
        for body in (START, END, END + START, START + START + END):
            with self.assertRaises(ValueError):
                render([asset("setup.exe")], body)


if __name__ == "__main__":
    unittest.main()
