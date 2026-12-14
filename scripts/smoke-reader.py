"""Launch the packaged app and wait until the real viewport draws every visible tile."""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


def wait_for_draw(app, trace, after=0, action="open"):
    deadline = time.monotonic() + 60
    while time.monotonic() < deadline:
        if app.poll() is not None:
            sys.exit(f"PDF Reader stopped before drawing the document ({app.returncode})")
        if trace.exists():
            for row in trace.read_bytes().split(b"\n")[:-1]:
                data = json.loads(row)
                if (data["event"] == "complete" and data["action"] == action and data["seq"] > after
                        and data["page"] == 1 and data["drawn"] == data["visible"] > 0):
                    print(f"Packaged app rendered the test PDF: {data}", flush=True)
                    return data["seq"]
        time.sleep(0.25)
    sys.exit(f"Timed out waiting for PDF rendering after sequence {after}")


def check_ui(app, trace, after, executable):
    # Only requested on the Linux package's private Xvfb display.
    out = Path("target/linux-ui-pro" if executable.name == "pdf-reader-pro" else "target/linux-ui").resolve()
    out.mkdir(exist_ok=True)
    windows = subprocess.check_output(
        ["xdotool", "search", "--onlyvisible", "--pid", str(app.pid)], text=True, timeout=10)
    window = windows.splitlines()[0]
    subprocess.run(["xdotool", "windowfocus", window, "mousemove", "--window", window, "650", "390",
                    "keydown", "ctrl", "click", "4", "keyup", "ctrl"], check=True, timeout=10)
    zoom = wait_for_draw(app, trace, after, "zoom")
    # Allow GTK a frame to present the finished tiles before capturing the window.
    time.sleep(0.3)
    subprocess.run(["import", "-window", window, out / "reading.png"], check=True, timeout=10)
    subprocess.run(["xdotool", "key", "ctrl+shift+f", "sleep", "0.4", "type", "CONTOUR"],
                   check=True, timeout=10)
    time.sleep(0.8)
    subprocess.run(["import", "-window", window, out / "find.png"], check=True, timeout=10)
    return zoom


def capture_mac(app, executable):
    # Select only the visible document window owned by this process.
    source = r"""
import CoreGraphics
import Foundation

let pid = Int(CommandLine.arguments[1])!
let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements],
                                         kCGNullWindowID) as! [[String: Any]]
for window in windows {
    guard window[kCGWindowOwnerPID as String] as? Int == pid,
          window[kCGWindowLayer as String] as? Int == 0,
          let bounds = window[kCGWindowBounds as String] as? [String: Any],
          let width = bounds["Width"] as? Int, width > 500,
          let number = window[kCGWindowNumber as String] as? Int else { continue }
    print(number)
    exit(0)
}
exit(1)
"""
    out = Path("target/macos-ui").resolve()
    out.mkdir(parents=True, exist_ok=True)
    script = out / "window.swift"
    script.write_text(source)
    # Launching the Mach-O executable directly can leave the window inactive.
    # Ask Launch Services to foreground the running bundle before the snapshot.
    subprocess.run(["open", "-a", executable.parents[2]], check=True, timeout=10)
    time.sleep(0.7)
    window = subprocess.check_output(["xcrun", "swift", str(script), str(app.pid)],
                                     text=True, timeout=90).strip()
    if not window.isdecimal() or int(window) <= 0 or app.poll() is not None:
        sys.exit("Reader window unavailable")
    subprocess.run(["screencapture", "-x", "-o", "-l", window, out / "reading.png"],
                   check=True, timeout=15)


@contextmanager
def smoke_directory():
    temp = tempfile.TemporaryDirectory()
    try:
        yield temp.name
    finally:
        # The Windows renderer inherits the temporary working directory. After
        # the main process exits, it needs a moment to see EOF and release it.
        deadline = time.monotonic() + 5
        while True:
            try:
                temp.cleanup()
                break
            except PermissionError as error:
                if getattr(error, "winerror", None) not in (5, 32) or time.monotonic() >= deadline:
                    raise
                time.sleep(0.1)


def check(executable, handoff, ui, mac_window):
    with smoke_directory() as directory:
        sample = Path(directory) / ("自然地理读本.pdf" if mac_window else "阅读 test.pdf")
        trace = sample.with_suffix(".jsonl")
        if ui or mac_window:
            sample.write_bytes(Path("target/samples/reading.pdf").read_bytes())
        else:
            generator = Path(__file__).with_name("make-smoke-pdf.py")
            subprocess.run([sys.executable, generator, sample], check=True)
        env = dict(os.environ, LEAF_PERF_LOG=str(trace), LEAF_BENCH_ISOLATED="0" if handoff else "1")
        command = [executable, sample]
        if mac_window:
            command.extend(["-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"])
        with subprocess.Popen(command, env=env, cwd=directory) as app:
            try:
                first = wait_for_draw(app, trace)
                if mac_window:
                    capture_mac(app, executable)
                if ui:
                    first = check_ui(app, trace, first, executable)
                if handoff:
                    # The second launch must exit, and the original process must
                    # open the relative path using the second process's directory.
                    second = Path(directory) / "other" / "第二份 test.pdf"
                    second.parent.mkdir()
                    second.write_bytes(sample.read_bytes())
                    subprocess.run([executable, second.name], cwd=second.parent, check=True, timeout=20)
                    wait_for_draw(app, trace, after=first)
            finally:
                if app.poll() is None:
                    app.terminate()
                    try:
                        app.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        app.kill()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--handoff", action="store_true", help="Check a second launch on a private session bus.")
    visuals = parser.add_mutually_exclusive_group()
    visuals.add_argument("--mac-window", action="store_true", help="Capture the published macOS app window.")
    visuals.add_argument("--ui", action="store_true", help="Exercise GTK zoom and capture the test window.")
    args = parser.parse_args()
    # Preserve /usr/bin/pdf-reader when testing the Debian package's symlink.
    check(args.executable.absolute(), args.handoff, args.ui, args.mac_window)
