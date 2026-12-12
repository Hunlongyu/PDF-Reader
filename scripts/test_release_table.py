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
                for item in files:
                    self.assertIn("/v1.2.3/" + item["name"] + ")", table)
                self.assertEqual(render(files, table), table)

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
