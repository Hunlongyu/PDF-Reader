"""Launch the packaged app and wait until the real viewport draws every visible tile."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


def wait_for_open(app, trace, after=0):
    deadline = time.monotonic() + 60
    while time.monotonic() < deadline:
        if app.poll() is not None:
            sys.exit(f"PDF Reader stopped before drawing the document ({app.returncode})")
        if trace.exists():
            for row in trace.read_bytes().split(b"\n")[:-1]:
                data = json.loads(row)
                if (data["event"] == "complete" and data["action"] == "open" and data["seq"] > after
                        and data["page"] == 1 and data["drawn"] == data["visible"] > 0):
                    print(f"Packaged app rendered the test PDF: {data}", flush=True)
                    return data["seq"]
        time.sleep(0.25)
    sys.exit(f"Timed out waiting for PDF rendering after sequence {after}")


def check(executable, handoff):
    with tempfile.TemporaryDirectory() as directory:
        sample = Path(directory) / "阅读 test.pdf"
        trace = sample.with_suffix(".jsonl")
        generator = Path(__file__).with_name("make-smoke-pdf.py")
        subprocess.run([sys.executable, generator, sample], check=True)
        env = dict(os.environ, LEAF_PERF_LOG=str(trace), LEAF_BENCH_ISOLATED="0" if handoff else "1")
        with subprocess.Popen([executable, sample], env=env, cwd=directory) as app:
            try:
                first = wait_for_open(app, trace)
                if handoff:
                    # The second launch must exit, and the original process must
                    # open the relative path using the second process's directory.
                    second = Path(directory) / "other" / "第二份 test.pdf"
                    second.parent.mkdir()
                    second.write_bytes(sample.read_bytes())
                    subprocess.run([executable, second.name], cwd=second.parent, check=True, timeout=20)
                    wait_for_open(app, trace, after=first)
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
    args = parser.parse_args()
    # Preserve /usr/bin/pdf-reader when testing the Debian package's symlink.
    check(args.executable.absolute(), args.handoff)
