"""Time the same 32 pip tests on each platform using precompiled dev builds.

Run in a uv checkout. Pass a path to cross-pip-names.txt. The dev-base
and dev-probe directories from bench.py capture must already exist.
"""

import csv
import itertools
import os
from pathlib import Path
import platform
import re
import subprocess as sp
import sys
import time
from xml.etree import ElementTree as ET


def cli():
    tests = Path(sys.argv[1]).read_text().splitlines()
    assert len(tests) == 32 and sorted(set(tests)) == tests
    assert all(re.fullmatch(r"pip_\w+::\w+", t) for t in tests)
    expr = "test(/^(" + "|".join(tests) + ")$/)"
    study = Path("target/study")
    out = study / "cross-pip"
    out.mkdir(parents=True, exist_ok=True)
    arms = ("base", "root", "probe")
    series = [arms, *itertools.permutations(arms)]
    sp.run(["cargo", "nextest", "--version"], check=True)
    sp.run(["rustc", "--version"], check=True)
    platform_key = {"Linux": "linux", "Darwin": "macos", "Windows": "windows"}[
        platform.system()
    ]
    with (out / (platform_key + ".csv")).open("w", newline="") as f:
        writer = csv.writer(f)
        writer.writerow(
            [
                "platform",
                "block",
                "position",
                "arm",
                "elapsed",
                "invocation",
                "binary",
                "test",
                "seconds",
                "outcome",
            ]
        )
        for block, order in enumerate(series):
            for pos, arm in enumerate(order, 1):
                env = os.environ.copy()
                env["INSTA_UPDATE"] = "no"
                env.pop("INSTA_WORKSPACE_ROOT", None)
                if arm != "base":
                    env["INSTA_WORKSPACE_ROOT"] = str(Path.cwd())
                binary = study / ("dev-probe" if arm == "probe" else "dev-base")
                cmd = [
                    "cargo",
                    "nextest",
                    "run",
                    "--binaries-metadata",
                    str(binary / "binaries.json"),
                    "--cargo-metadata",
                    str(binary / "meta.json"),
                    "-E",
                    expr,
                    "--profile",
                    "ci",
                    "-j4",
                    "--status-level",
                    "fail",
                    "--final-status-level",
                    "fail",
                    "--retries",
                    "0",
                ]
                start = time.perf_counter()
                sp.run(cmd, env=env, check=True)
                total = time.perf_counter() - start
                xml = ET.parse("target/nextest/ci/junit.xml").getroot()
                assert not any(
                    int(xml.get(k)) for k in ("skipped", "failures", "errors")
                )
                scores = {}
                for case in xml.iter("testcase"):
                    if case.get("classname").startswith("@"):
                        continue
                    assert case.get("classname") == "uv::pip"
                    assert case.get("name") not in scores
                    scores[case.get("name")] = case.get("time")
                assert sorted(scores) == tests
                for name in tests:
                    writer.writerow(
                        [
                            platform_key,
                            block,
                            pos,
                            arm,
                            xml.get("time"),
                            round(total, 3),
                            "uv::pip",
                            name,
                            scores[name],
                            "pass",
                        ]
                    )
                print(platform_key, block, arm, xml.get("time"), flush=True)
                f.flush()


if __name__ == "__main__":
    cli()
