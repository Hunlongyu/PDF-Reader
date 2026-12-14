"""Offline tests for the three workflows sharing one release draft."""
import itertools
import unittest

from release_table import END, START, update_body


def asset(suffix, size=42, state="uploaded"):
    return {"name": f"PDF-Reader-1.2.3-{suffix}", "size": size, "state": state}


def render(assets, body=""):
    return update_body("owner/reader", {"tagName": "v1.2.3", "assets": assets, "body": body})


class TableTest(unittest.TestCase):
    def test_only_files_already_uploaded_are_linked(self):
        packages = [asset(suffix) for suffix in (
            "setup.exe", "windows-x86_64.zip", "macos-universal.zip",
            "linux-amd64.deb", "linux-x86_64.rpm", "linux-x86_64.tar.gz",
        )]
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
        table = render([asset(s) for s in (
            "windows-x86_64.zip", "setup.exe", "macos-universal.zip",
            "linux-x86_64.rpm", "linux-x86_64.tar.gz", "linux-amd64.deb",
        )])
        header, _, windows, mac, linux = [line for line in table.splitlines() if line.startswith("|")]
        self.assertEqual(header, "| 系统 | 下载 |")
        for row, system, buttons in (
            (windows, "Windows", ["Setup-x64", "Portable-x64"]),
            (mac, "macOS", ["ZIP-Apple%20Silicon%20%2B%20Intel"]),
            (linux, "Linux", ["tar.gz-x64", "DebPackage-x64", "RpmPackage-x64"]),
        ):
            _, label, cell, _ = row.split("|")
            self.assertEqual(label.strip(), system)
            for link, button in zip(cell.split("<br>"), buttons, strict=True):
                self.assertIn(f"/badge/{button}-", link)
        for logo in ("apple", "debian", "redhat", "linux"):
            self.assertIn(f"?logo={logo}", table)

    def test_preview_groups_formats_without_inventing_release_downloads(self):
        release = {"tagName": "v1.2.3", "assets": [asset("setup.exe"), asset("linux-amd64.deb", size=0)]}
        preview = update_body("owner/reader", release, linux_preview=True)
        self.assertIn("测试版", preview)
        self.assertEqual(preview.count("/actions/workflows/linux.yml"), 1)
        self.assertEqual(preview.count("/releases/download/"), 1)
        self.assertEqual(preview.count("/badge/"), 4)
        release["assets"].append(asset("linux-x86_64.rpm"))
        published = update_body("owner/reader", {**release, "body": preview}, linux_preview=True)
        self.assertNotIn("/actions/", published)
        self.assertNotIn("测试版", published)
        self.assertNotIn("DebPackage", published)
        self.assertIn("RpmPackage", published)

    def test_refresh_preserves_human_notes_and_ignores_metadata(self):
        old = render([asset("setup.exe")])
        body = "说明\n\n" + old + "\n\n## SHA-256\n校验值"
        mac = asset("macos-universal.zip")
        new = render([mac, {**mac, "name": "latest.json"}, asset("setup.exe", size=0),
                      asset("linux-x86_64.rpm", state="starter")], body)
        self.assertEqual(new, body.replace(old, render([mac])))

    def test_damaged_markers_stop_the_update(self):
        for body in (START, END, END + START, START + START + END):
            with self.assertRaises(ValueError):
                render([asset("setup.exe")], body)


if __name__ == "__main__":
    unittest.main()
