"""Summarize isolated reader startup runs without disclosing paths or PDF content.

Run after reader_compare.py. Optional titles.json contains a list of
[app, previous_poll_ms, title_poll_ms, window_id] from the external observer.
"""
import argparse
import csv
import json
from pathlib import Path
import statistics

BASE = Path(__file__).resolve().parents[1] / "target/compare"


def records(base, app, tag):
    folder = base / f"{app}-{tag}"
    record = json.loads((folder / "result.json").read_text())
    rows = list(map(json.loads, (folder / "trace.jsonl").read_text().splitlines()))
    assert rows[-1]["sec"] >= 5.95
    # Older single-process traces contain only the main process counters.
    if "tree_uss" not in record["steady"]:
        if record["children"]:
            raise ValueError(f"{app}-{tag}: resample with child memory counters")
        for row in [*rows, record["steady"]]:
            row.update(tree_uss=row["uss"], tree_commit=row["commit"])
    return record, rows


def summarize(base, app, tag, titles):
    rec, trace = records(base, app, tag)
    launch = rec["launch_t"]
    row = rec["last"]
    found = [(t0-launch, t1-launch) for kind, t0, t1, _ in titles if
             kind == app and launch <= t1 <= row["t"]]
    # A title can disappear briefly as the program adds the PDF metadata.
    # Take the first observed filename, regardless of later title changes.
    before, seen = min(found, key=lambda x: x[1]) if found else ("", "")
    gpu = row.get("gpu") or {}
    result = {"app": app, "tag": tag, "sidebar": rec["sidebar"],
            "empty": rec["empty"],
            "theme": "system" if app == "leaf" else (
                "One Dark" if rec.get("one_dark") else "Light-Warm"),
            **rec["steady"],
            "peak_tree_uss": rec.get("peak_tree_uss", rec["peak_uss"]),
            "peak_ws": row["peak_ws"], "peak_commit": row["peak_commit"],
            "gpu_dedicated": gpu.get("Dedicated Usage", ""),
            "gpu_shared": gpu.get("Shared Usage", ""),
            "input_idle_ms": rec["input_idle_ms"],
            "before_title_poll_ms": before, "title_ms": seen,
            "cpu_ms": row["cpu_ms"], "cpu_last_2s_ms": round(
                row["cpu_ms"] - min(trace, key=lambda s: abs(s["sec"] - 4))["cpu_ms"], 3),
            "read_mib": row["read_mib"], "threads": row["threads"],
            "elapsed_s": row["sec"], "doc_sha256": rec["doc_sha256"],
            "exe_sha256": rec["exe_sha256"]}
    frames = base / f"{app}-{tag}" / "frames.jsonl"
    if frames.is_file():
        draws = list(map(json.loads, frames.read_text().splitlines()))
        for event in ("first_tile", "complete"):
            result[f"main_to_{event}_ms"] = next(
                (row["main_ms"] for row in draws
                 if row["action"] == "open" and row["event"] == event), "")
    return result


def interactive(base, out, stages, apps):
    # The external observer records the time immediately before each action.
    # Do not use wall time between actions as rendering time.
    result = []
    for app in apps:
        rec, trace = records(base, app, "keys")
        at = stages[app]
        assert len(at) >= 10 and at == sorted(at)
        times = [
            ("open", rec["launch_t"], 5000, 6000),
            ("p139", at[0], 1500, 2300),
            ("p132", at[1], 1500, 2300),
            ("z120", at[2], 4000, 5600),
            ("z144", at[3], 4000, 5600),
            ("z173", at[4], 4000, 5600),
            ("z207", at[5], 4000, 5600),
            ("reset", at[6], 4000, 5600),
            ("home", at[7], 8000, 9800),
            ("pgdn6", at[9], 4000, 5600),
        ]
        if len(at) == 11:
            times.append(("close_doc", at[10], 8000, 10000))
        for stage, t, low, high in times:
            batch = [s for s in trace if low <= s["t"]-t <= high]
            assert len(batch) >= 4, (app, stage, batch)
            def median(vals):
                return round(statistics.median(vals), 3) if vals else ""
            result.append(dict(app=app, stage=stage, low_ms=low, high_ms=high,
                               n=len(batch),
                               **{k: median([row[k] for row in batch])
                                  for k in ("uss", "ws", "commit", "tree_uss", "tree_commit",
                                            "peak_ws", "peak_commit",
                                            "cpu_ms", "threads")},
                               **{k: median([s["gpu"][name] for s in batch if s.get("gpu")])
                                  for k, name in (("gpu_dedicated", "Dedicated Usage"),
                                                  ("gpu_shared", "Shared Usage"))}))
    with out.open("w", encoding="utf-8", newline="") as file:
        writer = csv.DictWriter(file, result[0].keys())
        writer.writeheader()
        writer.writerows(result)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=BASE)
    parser.add_argument("--app", choices=("leaf", "sum"), help="summarize one reader only")
    parser.add_argument("output", type=Path)
    parser.add_argument("tags", nargs="*")
    args = parser.parse_args()
    out = args.output
    tags = args.tags or ["r1", "r2", "r3", "r4", "r5"]
    titles_file = args.source / "titles.json"
    titles = json.loads(titles_file.read_text()) if titles_file.exists() else []
    apps = [args.app] if args.app else ["leaf", "sum"]
    rows = [summarize(args.source, app, tag, titles) for app in apps for tag in tags
            if not (app == "leaf" and tag.startswith("dark"))]
    assert len({r["doc_sha256"] for r in rows}) == 1
    with out.open("w", encoding="utf-8", newline="") as f:
        data = csv.DictWriter(f, dict.fromkeys(k for row in rows for k in row))
        data.writeheader()
        data.writerows(rows)
    stages = args.source / "stages.json"
    if stages.exists():
        interactive(args.source, out.with_name(out.stem + "-reading.csv"),
                    json.loads(stages.read_text()), apps)
    for app in apps:
        trials = [r for r in rows if r["app"] == app and r["tag"].startswith("r")]
        if trials:
            for k in trials[0]:
                nums = [r[k] for r in trials if type(r[k]) in (float, int)]
                if nums:
                    print(app, k, statistics.median(nums), (min(nums), max(nums)))


if __name__ == "__main__":
    main()
