#!/usr/bin/env python3
"""Summarise stress runs, one row each, as a Markdown table, a CSV and an SVG plot against max_in_flight.

Usage: stress/sweep.py OUT_PREFIX RUN_DIR... (writes OUT_PREFIX.md, OUT_PREFIX.csv and OUT_PREFIX.svg).
Each RUN_DIR is a target/stress/<run> directory written by scripts/stress.sh.
"""
import csv
import gzip
import json
import re
import sys
from collections import defaultdict
from pathlib import Path

WARMUP_SECS = 30
SIGNALS = ("metrics", "logs")


def percentile(values, p):
    if not values:
        return None
    values = sorted(values)
    return values[min(len(values) - 1, int(round(p / 100 * (len(values) - 1))))]


def run_info(run):
    info = {}
    for line in (run / "run.txt").read_text().splitlines():
        key, _, value = line.partition(":")
        info[key.strip()] = value.strip()
        if "=" in line and ":" not in line:
            key, _, value = line.partition("=")
            info[key] = value
    return info


def peak(run):
    text = (run / "peak.txt").read_text()
    match = re.search(r"memory_peak_bytes: (\d+)", text)
    return {
        "memory_peak_mib": round(int(match.group(1)) / 2**20, 1) if match else None,
        "oom_killed": "oom_killed=true" in text,
    }


def refused(run):
    """tinyobserve.ingest.refused per reason, as saved by scripts/stress.sh after the run."""
    path = run / "refused.json"
    if not path.exists():
        return {}
    return {
        group["labels"].get("reason"): int(max(v for v in group["values"] if v is not None))
        for group in json.loads(path.read_text()).get("groups", [])
    }


def cpu(run):
    rows = list(csv.DictReader((run / "samples.csv").open()))
    rows = [r for r in rows if r.get("usage_usec")]
    if len(rows) < 2:
        return None, None
    secs = int(rows[-1]["epoch"]) - int(rows[0]["epoch"])
    used = (int(rows[-1]["usage_usec"]) - int(rows[0]["usage_usec"])) / 1e6 / secs
    steal = None
    if rows[0].get("host_steal_ticks") and rows[-1].get("host_steal_ticks"):
        # /proc/stat counts in USER_HZ, 100 per second on Linux.
        steal = (int(rows[-1]["host_steal_ticks"]) - int(rows[0]["host_steal_ticks"])) / 100 / secs
    return round(used, 2), None if steal is None else round(steal, 2)


def k6(run):
    accepted = defaultdict(float)
    outcomes = defaultdict(lambda: defaultdict(int))
    latency = defaultdict(list)
    queries = []
    first = last = None
    with gzip.open(run / "k6-points.csv.gz", "rt") as f:
        for row in csv.DictReader(f):
            name = row["metric_name"]
            if name not in ("ingest_units_accepted", "ingest_outcome", "ingest_latency", "query_latency"):
                continue
            t = int(row["timestamp"])
            first = t if first is None else min(first, t)
            last = t if last is None else max(last, t)
            tags = dict(kv.split("=", 1) for kv in row["extra_tags"].split("&") if "=" in kv)
            accepted_row((name, t, float(row["metric_value"]), tags), accepted, outcomes, latency, queries)
    return first, last, accepted, outcomes, latency, queries


def accepted_row(row, accepted, outcomes, latency, queries):
    name, t, value, tags = row
    signal = tags.get("signal")
    if name == "ingest_units_accepted":
        accepted[(signal, t)] += value
    elif name == "ingest_outcome":
        outcomes[signal][(tags["outcome"], t)] += 1
    elif name == "ingest_latency" and tags.get("outcome") == "ok":
        latency[signal].append((t, value))
    elif name == "query_latency" and tags.get("outcome") == "ok":
        queries.append((t, value))


def summarise(run):
    info = run_info(run)
    first, last, accepted, outcomes, latency, queries = k6(run)
    start = first + WARMUP_SECS
    secs = max(1, last - start)
    row = {
        "run": run.name,
        "store": info.get("store", "sqlite"),
        "max_in_flight": info.get("max_in_flight", "default"),
        "metrics_rate": info.get("METRICS_RATE_END", ""),
        "logs_rate": info.get("LOGS_RATE_END", ""),
    }
    for signal in SIGNALS:
        units = sum(v for (s, t), v in accepted.items() if s == signal and t >= start)
        row[f"{signal}_units_per_s"] = round(units / secs)
        counts = defaultdict(int)
        for (outcome, t), n in outcomes[signal].items():
            if t >= start:
                counts[outcome] += n
        total = sum(counts.values()) or 1
        row[f"{signal}_ok_per_s"] = round(counts["ok"] / secs, 1)
        for outcome in ("shed", "timeout", "error"):
            row[f"{signal}_{outcome}_pct"] = round(100 * counts[outcome] / total, 1)
        ok = [v for t, v in latency[signal] if t >= start]
        row[f"{signal}_p50_ms"] = round(percentile(ok, 50) or 0)
        row[f"{signal}_p95_ms"] = round(percentile(ok, 95) or 0)
        row[f"{signal}_p99_ms"] = round(percentile(ok, 99) or 0)
    row["query_p95_ms"] = round(percentile([v for t, v in queries if t >= start], 95) or 0)
    row["cpu_used"], row["host_steal"] = cpu(run)
    row["cpu_total"] = None if row["host_steal"] is None else round(row["cpu_used"] + row["host_steal"], 2)
    reasons = refused(run)
    row["busy"] = reasons.get("busy")
    row["queue_full"] = reasons.get("storage_unavailable")
    row.update(peak(run))
    return row


def markdown(rows):
    keys = list(rows[0])
    lines = ["| " + " | ".join(keys) + " |", "|" + " --- |" * len(keys)]
    lines += ["| " + " | ".join(str(r[k]) for k in keys) + " |" for r in rows]
    return "\n".join(lines) + "\n"


# One panel per measure, each with a line per offered load, against max_in_flight on a log2 axis.
PANELS = [
    ("Accepted metric points/s", "metrics_units_per_s"),
    ("Accepted log records/s", "logs_units_per_s"),
    ("Accepted p95 latency, metrics (ms)", "metrics_p95_ms"),
    ("Accepted p95 latency, logs (ms)", "logs_p95_ms"),
    ("Requests refused, metrics (%)", "metrics_shed_pct"),
    ("Requests refused, logs (%)", "logs_shed_pct"),
    ("Refused at the cap, before reading (busy)", "busy"),
    ("Refused by a full writer queue, after decoding", "queue_full"),
    ("Memory peak (MiB, limit 256)", "memory_peak_mib"),
    ("CPU used and stolen by the hypervisor (cores)", "cpu_total"),
]
COLOURS = ["#2a6fdb", "#d9480f", "#2b8a3e", "#862e9c"]


def svg(rows):
    import math

    w, h, cols = 330, 210, 2
    pad_l, pad_r, pad_t, pad_b = 56, 16, 30, 34
    loads = sorted({(r["metrics_rate"], r["logs_rate"]) for r in rows}, key=lambda x: float(x[0] or 0))
    caps = sorted({int(r["max_in_flight"]) for r in rows})
    xs = {c: i for i, c in enumerate(caps)}
    out = []
    width, height = w * cols, h * math.ceil(len(PANELS) / cols) + 30
    out.append(f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" font-family="sans-serif" font-size="11">')
    out.append(f'<rect width="{width}" height="{height}" fill="white"/>')
    for n, (lx, ly) in enumerate(loads):
        out.append(f'<rect x="{10 + n * 190}" y="{height - 18}" width="10" height="10" fill="{COLOURS[n % len(COLOURS)]}"/>')
        out.append(f'<text x="{24 + n * 190}" y="{height - 9}">{lx} metric + {ly} log req/s offered</text>')
    for p, (title, key) in enumerate(PANELS):
        ox, oy = (p % cols) * w, (p // cols) * h
        values = [float(r[key]) for r in rows if r[key] not in (None, "")]
        top = max(values + [1]) * 1.1
        pw, ph = w - pad_l - pad_r, h - pad_t - pad_b

        def px(c):
            return ox + pad_l + (xs[c] / max(1, len(caps) - 1)) * pw

        def py(v):
            return oy + pad_t + ph - v / top * ph

        out.append(f'<text x="{ox + pad_l}" y="{oy + 18}" font-weight="bold">{title}</text>')
        out.append(f'<line x1="{ox + pad_l}" y1="{oy + pad_t + ph}" x2="{ox + pad_l + pw}" y2="{oy + pad_t + ph}" stroke="#888"/>')
        out.append(f'<line x1="{ox + pad_l}" y1="{oy + pad_t}" x2="{ox + pad_l}" y2="{oy + pad_t + ph}" stroke="#888"/>')
        for frac in (0, 0.5, 1):
            v = top / 1.1 * frac
            out.append(f'<text x="{ox + pad_l - 4}" y="{py(v) + 4:.1f}" text-anchor="end">{v:.{0 if top > 11 else 1}f}</text>')
        for c in caps:
            out.append(f'<text x="{px(c):.1f}" y="{oy + pad_t + ph + 14}" text-anchor="middle">{c}</text>')
        out.append(f'<text x="{ox + pad_l + pw / 2}" y="{oy + pad_t + ph + 28}" text-anchor="middle" fill="#555">max_in_flight</text>')
        for n, load in enumerate(loads):
            points = sorted(
                (int(r["max_in_flight"]), float(r[key]))
                for r in rows
                if (r["metrics_rate"], r["logs_rate"]) == load and r[key] not in (None, "")
            )
            # Repeated runs show as separate dots, and the line goes through their mean.
            means = defaultdict(list)
            for c, v in points:
                means[c].append(v)
            colour = COLOURS[n % len(COLOURS)]
            path = " ".join(f"{px(c):.1f},{py(sum(vs) / len(vs)):.1f}" for c, vs in sorted(means.items()))
            out.append(f'<polyline points="{path}" fill="none" stroke="{colour}" stroke-width="2"/>')
            for c, v in points:
                out.append(f'<circle cx="{px(c):.1f}" cy="{py(v):.1f}" r="3" fill="{colour}"/>')
    out.append("</svg>")
    return "\n".join(out) + "\n"


def main():
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    prefix = Path(sys.argv[1])
    rows = [summarise(Path(arg)) for arg in sys.argv[2:]]
    rows.sort(key=lambda r: (float(r["metrics_rate"] or 0), int(r["max_in_flight"]) if r["max_in_flight"].isdigit() else 0))
    prefix.with_suffix(".md").write_text(markdown(rows))
    with prefix.with_suffix(".csv").open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)
    if all(r["max_in_flight"].isdigit() for r in rows):
        prefix.with_suffix(".svg").write_text(svg(rows))
    print(markdown(rows))


if __name__ == "__main__":
    main()
