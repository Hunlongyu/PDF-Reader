"""Recompute Leaf 0.1.2 paired startup measurements and check the scripted read."""
import argparse
import csv
import json
from pathlib import Path
from statistics import median

from summarize_readers import records


def events(folder):
    return [json.loads(row) for row in (folder / "frames.jsonl").read_text().splitlines()]


def verify_read(source):
    rows = events(source / "leaf-verify12")
    states = [r for r in rows if r["event"] == "state"]
    assert [(s["tabs"], s["active"], s["count"]) for s in states] == [
        (0, 0, 0), (2, 1, 5), (2, 0, 139), (1, 0, 5)
    ], states
    assert states[1]["matches"] == "1 / 6", states[1]
    assert not any(s["matches"] for s in states[2:]), states[2:]
    frames = [r for r in rows if r["event"] == "complete" and r["epoch"] == 1]
    assert frames[0]["page"] == 1 and frames[0]["action"] == "open"
    assert any(f["action"] == "scroll" and f["visible"] >= 2 for f in frames)
    assert any(f["page"] == 132 and round(f["zoom"]) == 207 for f in frames)
    assert frames[-1]["page"] == 1 and round(frames[-1]["zoom"]) == 100
    for f in frames:
        print(f["action"], f["page"], round(f["zoom"]), f["elapsed_ms"])


def startup(source, tag):
    record, trace = records(source, "leaf", tag)
    frames = events(source / f"leaf-{tag}")
    opening = next(f for f in frames if f["event"] == "complete" and f["action"] == "open")
    # This shared interval precedes the first scroll in the collected runs.
    # It describes initial memory, separately from the six-second values.
    batch = [r for r in trace if 0.7 <= r["sec"] <= 1.0]
    assert len(batch) >= 3 and opening["main_ms"] < 600
    assert all(f["main_ms"] - f["elapsed_ms"] > 1000
               for f in frames if f["action"] != "open")
    return dict(tag=tag, main_ms=opening["main_ms"],
                **{f"initial_{key}": median(r[key] for r in batch)
                   for key in ("uss", "ws", "commit", "cpu_ms", "threads")},
                **{f"end_{k}": v for k, v in record["steady"].items()},
                end_dedicated=record["last"]["gpu"]["Dedicated Usage"],
                end_mode=(source / f"leaf-{tag}" / "mode.txt").read_text().strip(),
                scroll=any(f["action"] == "scroll" for f in frames),
                exe_sha256=record["exe_sha256"], doc_sha256=record["doc_sha256"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    verify_read(args.source)
    rows = []
    for prefix in ("c11r", "n12r"):
        group = [startup(args.source, prefix + str(i)) for i in range(1, 6)]
        assert len({r["exe_sha256"] for r in group}) == 1
        rows.extend(group)
        print(prefix, {k: median(r[k] for r in group) for k in group[0]
                       if k.startswith("initial_") or k == "main_ms"})
    assert len({r["doc_sha256"] for r in rows}) == 1
    with args.output.open("w", encoding="utf8", newline="") as file:
        writer = csv.DictWriter(file, rows[0].keys())
        writer.writeheader()
        writer.writerows(rows)


if __name__ == "__main__":
    main()
