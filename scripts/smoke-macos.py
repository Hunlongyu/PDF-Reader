"""Launch the packaged app and wait until the real viewport draws every visible tile."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


def check(executable):
    with tempfile.TemporaryDirectory() as directory:
        sample = Path(directory) / "阅读 test.pdf"
        trace = sample.with_suffix(".jsonl")
        subprocess.run([sys.executable, "scripts/make-smoke-pdf.py", sample], check=True)
        env = dict(os.environ, LEAF_PERF_LOG=str(trace), LEAF_BENCH_ISOLATED="1")
        with subprocess.Popen([executable, sample], env=env, cwd=directory) as app:
            try:
                deadline = time.monotonic() + 60
                while time.monotonic() < deadline:
                    if app.poll() is not None:
                        sys.exit(f"PDF Reader stopped before drawing the document ({app.returncode})")
                    if trace.exists():
                        for row in trace.read_bytes().split(b"\n")[:-1]:
                            data = json.loads(row)
                            if (data["event"] == "complete" and data["action"] == "open"
                                    and data["page"] == 1 and data["drawn"] == data["visible"] > 0):
                                print(f"Packaged app rendered the test PDF: {data}")
                                return
                    time.sleep(0.25)
                sys.exit("Timed out waiting for the packaged app to render its first page")
            finally:
                if app.poll() is None:
                    app.terminate()
                    try:
                        app.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        app.kill()


if __name__ == "__main__":
    check(Path(sys.argv[1]).resolve(strict=True))
