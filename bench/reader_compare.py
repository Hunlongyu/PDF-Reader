"""Sample PDF Reader and SumatraPDF on Windows, including renderer processes.

tree_uss and tree_commit cover the reader and its children. The original
process counters describe the main window's process. Never sum working
sets with shared pages or peaks taken at different times.

Launch one app per run. Without --trial, leave the window open for visual
verification or interactive testing. No keyboard, mouse or window automation. Requires
Python, psutil and pywin32. Ignore the generated profiles and raw traces
under target/compare. See the accompanying report for the workload.
"""
import argparse
import ctypes as ct
import hashlib
import json
import os
from pathlib import Path
import re
import statistics
import subprocess
import time

import psutil
import win32pdh as pdh

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "target/compare"
MIB = 1024 * 1024


def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def launch_args(args, profile):
    env = os.environ.copy()
    side = "true" if args.sidebar else "false"
    if args.app == "leaf":
        exe = args.leaf.resolve(strict=True)
        env["APPDATA"] = str(profile)
        if args.isolate:
            env["LEAF_BENCH_ISOLATED"] = "1"
        if args.frames:
            env["LEAF_PERF_LOG"] = str(profile / "frames.jsonl")
        config = profile / "org.hunlongyu.leafreader/storage.json"
        config.parent.mkdir(exist_ok=True)
        window = {"mode": "normal", "bounds": {"origin": {"x": 112, "y": 72},
                  "size": {"width": 1202, "height": 822}}}
        config.write_text(json.dumps({"nsh.window:main": json.dumps(window),
                          "reader.theme": "system", "reader.open_thumbnails": side}))
        cmd = [exe]
    else:
        exe = args.sumatra.resolve(strict=True)
        (profile / "SumatraPDF-settings.txt").write_text(f"""DefaultDisplayMode = continuous
DefaultZoom = 100
RememberOpenedFiles = false
RememberStatePerDocument = false
RestoreSession = false
ReuseInstance = false
ShowToolbar = true
ShowToc = {side}
ShowFavorites = false
ShowStartPage = false
Theme = {"One Dark" if args.one_dark else "Light-Warm"}
UseTabs = true
WindowState = 1
WindowPos = 112 72 1202 801
ZoomLevels = 100 120 144 172.8 207.36 248.832 300
CheckForUpdates = false
""", encoding="ascii")
        cmd = [exe, "-appdata", profile]
        if not args.empty:
            cmd.extend(["-view", "continuous", "-zoom", "100", "-page", "1"])
    if not args.empty:
        cmd.append(args.doc.resolve(strict=True))
    return cmd, env


def gpu(pid):
    names = ["Dedicated Usage", "Shared Usage", "Total Committed"]
    query = pdh.OpenQuery()
    try:
        _, instances = pdh.EnumObjectItems(None, None, "GPU Process Memory",
                                           pdh.PERF_DETAIL_WIZARD)
        counters = []
        for inst in instances:
            if inst.startswith(f"pid_{pid}_"):
                for name in names:
                    path = pdh.MakeCounterPath((None, "GPU Process Memory", inst, None, 0, name))
                    counters.append((name, pdh.AddCounter(query, path)))
        if not counters:
            return None
        pdh.CollectQueryData(query)
        vals = {name: 0.0 for name in names}
        for name, counter in counters:
            vals[name] += pdh.GetFormattedCounterValue(counter, pdh.PDH_FMT_LARGE)[1] / MIB
        return {key: round(val, 3) for key, val in vals.items()}
    except pdh.error:
        return None
    finally:
        pdh.CloseQuery(query)


def sample(proc, children):
    ts = time.time_ns() // 1_000_000
    m = proc.memory_full_info()
    uss, commit = m.uss, m.private
    for child in children:
        try:
            mem = child.memory_full_info()
        except psutil.NoSuchProcess:
            continue  # The document closed during sampling.
        uss += mem.uss
        commit += mem.private
    cpu = proc.cpu_times()
    io = proc.io_counters()
    return dict(t=ts, uss=round(m.uss/MIB, 3), commit=round(m.private/MIB, 3),
                tree_uss=round(uss/MIB, 3), tree_commit=round(commit/MIB, 3),
                ws=round(m.wset/MIB, 3), peak_ws=round(m.peak_wset/MIB, 3),
                peak_commit=round(m.peak_pagefile/MIB, 3),
                cpu_ms=round((cpu.user + cpu.system)*1000, 3),
                read_mib=round(io.read_bytes/MIB, 3), threads=proc.num_threads())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", choices=["leaf", "sum"])
    parser.add_argument("tag", type=str)
    parser.add_argument("--doc", type=Path, required=True)
    parser.add_argument("--leaf", type=Path, default=ROOT / "dist/PDF-Reader/pdf-reader.exe")
    parser.add_argument("--sumatra", type=Path)
    parser.add_argument("--frames", action="store_true", help="record PDF Reader draw submissions")
    parser.add_argument("--isolate", action="store_true",
                        help="start a separate PDF Reader benchmark with --frames")
    parser.add_argument("--passive", action="store_true",
                        help="request a visible, non-activating benchmark window at launch")
    parser.add_argument("--modules", action="store_true",
                        help="check PDFium, RichEdit and input method libraries after sampling")
    parser.add_argument("--empty", action="store_true")
    parser.add_argument("--sidebar", action="store_true")
    parser.add_argument("--one-dark", action="store_true", help="use Sumatra PDF Plus One Dark")
    parser.add_argument("--seconds", type=float, default=6)
    parser.add_argument("--watch", type=int, help="observe an existing reader PID")
    parser.add_argument("--trial", action="store_true",
                        help="end only this new, isolated benchmark process after sampling")
    a = parser.parse_args()
    if a.app == "sum" and a.sumatra is None:
        parser.error("--sumatra is required for a SumatraPDF run")
    if a.trial and a.watch:
        parser.error("--trial cannot be used for an existing process")
    if a.isolate and (a.app != "leaf" or not a.frames or a.watch):
        parser.error("--isolate requires a new PDF Reader process with --frames")
    if not re.fullmatch("[a-zA-Z0-9_-]+", a.tag):
        parser.error("choose a unique short tag")
    output = OUT / f"{a.app}-{a.tag}"
    output.mkdir(parents=True, exist_ok=False)
    cmd, env = launch_args(a, output)
    exe = cmd[0]
    result = dict(app=a.app, tag=a.tag, exe_sha256=sha(exe), doc_sha256=sha(a.doc),
                  empty=a.empty, sidebar=a.sidebar, one_dark=a.one_dark)
    if not a.watch:
        if not a.isolate and any(p.info["name"].lower() == exe.name.lower()
                                 for p in psutil.process_iter(["name"]) if p.info["name"]):
            raise SystemExit("Close the existing reader instance before launching a new test.")
        idle = ct.windll.user32.WaitForInputIdle
        idle.argtypes = [ct.c_void_p, ct.c_uint32]
        idle.restype = ct.c_uint32
        result["launch_t"] = time.time_ns() // 1_000_000
        start = time.perf_counter()
        startup = None
        if a.passive:
            startup = subprocess.STARTUPINFO()
            startup.dwFlags |= subprocess.STARTF_USESHOWWINDOW
            startup.wShowWindow = 4  # SW_SHOWNOACTIVATE
        child = subprocess.Popen(cmd, env=env, cwd=exe.parent, startupinfo=startup)
        status = idle(int(child._handle), 3000)
        result["input_idle_ms"] = round((time.perf_counter()-start)*1000, 2) if status == 0 else None
        proc = psutil.Process(child.pid)
    else:
        start = time.perf_counter()
        proc = psutil.Process(a.watch)
        if not Path(proc.exe()).samefile(exe):
            raise SystemExit("The PID does not match the requested reader")
    result["pid"] = proc.pid
    samples = []
    result["children"] = []
    tick = 0 if a.watch else 3
    with (output / "trace.jsonl").open("w") as out:
        while proc.is_running():
            try:
                children = proc.children(recursive=True)
                result["children"] = sorted(set(result["children"]) | {c.pid for c in children})
                row = sample(proc, children)
                row["sec"] = round(time.perf_counter()-start, 4)
                if row["sec"] >= tick or row["sec"] >= a.seconds:
                    row["gpu"] = gpu(proc.pid)
                    tick = int(row["sec"])+1
                samples.append(row)
                print(json.dumps(row), file=out, flush=True)
                if row["sec"] >= a.seconds:
                    break
                time.sleep(0.05 if a.watch or row["sec"] < 3 else 0.10)
            except psutil.NoSuchProcess:
                break
    if not samples:
        raise SystemExit("reader exited before first sample")
    tail = samples[-10:]
    result.update(samples=len(samples), last=samples[-1],
                  steady={k: round(statistics.median(s[k] for s in tail), 3)
                          for k in ("uss", "ws", "commit", "tree_uss", "tree_commit")},
                  peak_tree_uss=max(s["tree_uss"] for s in samples),
                  peak_uss=max(s["uss"] for s in samples))
    if a.modules and proc.is_running():
        # Keep the potentially expensive enumeration outside all timed samples.
        # Never store local paths or the full list of loaded libraries.
        with proc.oneshot():
            names = {Path(m.path).name.lower() for m in proc.memory_maps(grouped=False)}
        result["modules"] = {
            "pdfium": "pdfium.dll" in names,
            "rich_edit": bool(names & {"msftedit.dll", "riched20.dll"}),
            "ime": any(name.endswith(".ime") or "pinyin" in name for name in names),
        }
    (output/"result.json").write_text(json.dumps(result, indent=2))
    print(json.dumps(result), flush=True)
    if a.trial and child.poll() is None and proc.is_running():
        # Restrict cleanup to the new child in its disposable benchmark profile.
        if not Path(proc.exe()).samefile(exe) or proc.cmdline() != list(map(str, cmd)):
            raise RuntimeError("Unexpected process identity or arguments")
        child.terminate()
        child.wait(timeout=5)


if __name__ == "__main__":
    main()
