"""Sum operations from a diagnostic-only uv build."""
from collections import Counter
import json
import sys


def summarize(lines):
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


if __name__ == "__main__":
    print(json.dumps(summarize(sys.stdin), sort_keys=True, indent=2))
