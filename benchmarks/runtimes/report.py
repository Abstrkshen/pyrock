"""Per-program latency table of a stored autobench run: median of the repeats per record and
target, speedup against python3 and the min-max spread.

    autobench run get <run-id> --json | python3 report.py
"""

import json
import statistics
import sys

run = json.load(sys.stdin)
lat = {}
for p in run["targets"]:
    for rec in p["records"]:
        if rec.get("error"):
            continue
        lat.setdefault((rec["record_id"], p["target"]), []).append(rec["latency_ms"])
targets = [t["name"] for t in json.load(open(run["path"]))["targets"]] if run.get("path") else sorted({t for _, t in lat})
records = list(dict.fromkeys(r for r, _ in lat))
host = run.get("env", {}).get("before", {}).get("host", {})
print(f"run {run['id']}: {host.get('cpu_model', '?')}, {host.get('cpus', '?')} CPUs; median of {run['options']['repeats']} repeats, ms")
print()
print("| Record | " + " | ".join(targets) + " |")
print("|---|" + "---|" * len(targets))
for r in records:
    base = statistics.median(lat[(r, "python3")]) if (r, "python3") in lat else None
    cells = []
    for t in targets:
        v = lat.get((r, t))
        if not v:
            cells.append("failed")
            continue
        m = statistics.median(v)
        spread = (max(v) - min(v)) / m * 100
        speed = f" ({base / m:.2f}x)" if base and t != "python3" else ""
        cells.append(f"{m:.0f}{speed} ±{spread:.0f}%")
    print(f"| {r} | " + " | ".join(cells) + " |")
