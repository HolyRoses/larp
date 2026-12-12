#!/usr/bin/env python3
"""Summarize paired Windows benchmark batches without mixing allocation timing."""
import argparse
import csv
import json
from pathlib import Path
import random
import statistics


def read(path):
    with path.open(encoding="utf-8-sig", newline="") as stream:
        return list(csv.DictReader(stream))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", type=Path)
    args = parser.parse_args()
    samples = {}
    for path in sorted(args.results.glob("timing-*.csv")):
        for row in read(path):
            samples.setdefault(row["case"], {}).setdefault(row["mode"], {})[
                (path.name, int(row["round"]))
            ] = float(row["ns_per_bind"])
    assert samples, "No timing CSV files found"
    allocations = {}
    for row in read(args.results / "allocations.csv"):
        if row["allocations"] == "NA":
            continue
        allocations.setdefault((row["case"], row["mode"]), []).append(
            (int(row["allocations"]) / int(row["iterations"]),
             int(row["allocated_bytes"]) / int(row["iterations"]))
        )
    rng = random.Random(12345)
    result = {}
    print("case,before_ns,combined_ns,median_paired_reduction_percent,paired_reduction_95pct_bootstrap_interval,allocation_calls_before,allocation_calls_combined")
    for name, modes in samples.items():
        keys = sorted(modes["before"])
        assert keys == sorted(modes["combined"]), f"Unpaired batches: {name}"
        reductions = [100 * (1 - modes["combined"][key] / modes["before"][key]) for key in keys]
        boot = sorted(statistics.median(rng.choices(reductions, k=len(keys))) for _ in range(5000))
        entry = {
            "batches_per_mode": len(keys),
            "median_ns": {mode: statistics.median(values.values()) for mode, values in modes.items()},
            "per_run_median_ns": {
                run: {mode: statistics.median(v for (r, _), v in values.items() if r == run) for mode, values in modes.items()}
                for run in sorted({r for r, _ in keys})
            },
            "median_paired_time_reduction_percent": statistics.median(reductions),
            "paired_reduction_95pct_bootstrap_interval": [boot[124], boot[4874]],
            "allocation_calls_and_requested_bytes_per_bind": {
                mode: [statistics.median(v[i] for v in allocations[(name, mode)]) for i in range(2)]
                for mode in modes if (name, mode) in allocations
            },
        }
        result[name] = entry
        alloc = entry["allocation_calls_and_requested_bytes_per_bind"]
        print(f'{name},{entry["median_ns"]["before"]:.3f},{entry["median_ns"]["combined"]:.3f},{statistics.median(reductions):.2f},"{entry["paired_reduction_95pct_bootstrap_interval"]}",{alloc.get("before", ["NA"])[0]},{alloc.get("combined", ["NA"])[0]}')
    comparison_rng = random.Random(54321)
    for name, entry in result.items():
        modes = samples[name]
        if "pr2606" not in modes:
            continue
        entry["comparisons"] = {}
        pairs = [("before", "pr2606"), ("pr2606", "combined")]
        if "previous" in modes:
            pairs.append(("previous", "combined"))
        for baseline, candidate in pairs:
            keys = sorted(modes[baseline])
            assert keys == sorted(modes[candidate]), f"Unpaired {baseline}/{candidate}: {name}"
            values = [100 * (1 - modes[candidate][key] / modes[baseline][key]) for key in keys]
            boot = sorted(statistics.median(comparison_rng.choices(values, k=len(keys))) for _ in range(5000))
            entry["comparisons"][candidate + "_vs_" + baseline] = {
                "median_paired_time_reduction_percent": statistics.median(values),
                "median_paired_ns_saved": statistics.median(modes[baseline][key]-modes[candidate][key] for key in keys),
                "paired_reduction_95pct_bootstrap_interval": [boot[124], boot[4874]],
            }
        c = entry["comparisons"]["combined_vs_pr2606"]
        if "combined_vs_previous" in entry["comparisons"]:
            prior = entry["comparisons"]["combined_vs_previous"]
            print(f"vs previous: {name}: {entry['median_ns']['previous']:.3f} -> {entry['median_ns']['combined']:.3f} ns; paired reduction {prior['median_paired_time_reduction_percent']:.2f}%; interval {prior['paired_reduction_95pct_bootstrap_interval']}")
        print(f"vs PR2606: {name}: {entry['median_ns']['pr2606']:.3f} -> {entry['median_ns']['combined']:.3f} ns; paired reduction {c['median_paired_time_reduction_percent']:.2f}%; interval {c['paired_reduction_95pct_bootstrap_interval']}")
    output = {
        "interpretation": "Positive reduction means faster; negative means regression. These are isolated CPU helpers, not gameplay FPS. Bootstrap intervals describe sampled batches, not all sources of measurement uncertainty.",
        "cases": result,
    }
    (args.results / "analysis.json").write_text(json.dumps(output, indent=2) + "\n")


if __name__ == "__main__":
    main()
