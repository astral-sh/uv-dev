"""Sum operations from a diagnostic-only uv build."""
from collections import Counter
import json
import sys


def slots(lines):
    fields = {
        "scan": "eligible_rows id_probes visits relations skipped prefix_writes",
        "edit": "retain_scan reverse_scan moved_ids",
    }
    result = Counter()
    for line in lines:
        if line.startswith("PGCOST1 "):
            _, kind, *values = line.split()
            counts = list(map(int, values))
            if min(counts) < 0:
                raise ValueError(line)
            result.update(dict(zip(fields[kind].split(), counts, strict=True)))
            result[kind + "_events"] += 1
    if not result["scan_events"]:
        raise ValueError("no package scans found in log")
    result["original_visits"] = result["visits"] + result["skipped"]
    return dict(result)


def summarize(lines):
    expected = {
        "Pops", "Rows", "Visits", "Relations", "QueueChecks", "QueueComparisons",
        "QueuePushes", "MergeComparisons", "Moves", "BitReads", "SetCalls",
        "WordWrites", "WordInitializations", "Resets",
    }
    result, seen, old = Counter(), Counter(), []
    for line in lines:
        if line.startswith("PGSCAN2 "):
            _, label, value = line.split()
            n = int(value)
            if label not in expected or n < 0:
                raise ValueError(line)
            result[label] += n
            seen[label] += 1
        elif line.startswith("PGCOST1 "):
            old.append(line)
    if old and not seen:
        return slots(old)
    if old or set(seen) != expected or len(set(seen.values())) != 1:
        raise ValueError("missing, mixed or incomplete counter output")
    return dict(result)


if __name__ == "__main__":
    print(json.dumps(summarize(sys.stdin), sort_keys=True, indent=2))
