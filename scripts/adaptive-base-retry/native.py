"""Offline uv diagnostic for replay after a base or extra conflict.

Usage: python3 native.py /absolute/path/to/stock/uv /absolute/path/to/candidate/uv
Use Python 3.12. The script retains every input, lock and diagnostic log.
"""

import base64
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib
import zipfile


def wheel(directory, name, version, requirements=(), extras=()):
    distribution = f"{name.replace('-', '_')}-{version}"
    prefix = f"{distribution}.dist-info"
    metadata = [
        "Metadata-Version: 2.3", f"Name: {name}", f"Version: {version}",
        *(f"Provides-Extra: {extra}" for extra in extras),
        *(f"Requires-Dist: {req}" for req in requirements),
    ]
    files = {
        "METADATA": ("\n".join(metadata) + "\n\n").encode(),
        "WHEEL": b"Wheel-Version: 1.0\nRoot-Is-Purelib: true\nTag: py3-none-any\n",
    }
    record = []
    with zipfile.ZipFile(directory / f"{distribution}-py3-none-any.whl", "w") as z:
        for file, data in files.items():
            path = f"{prefix}/{file}"
            z.writestr(zipfile.ZipInfo(path), data)
            digest = base64.urlsafe_b64encode(hashlib.sha256(data).digest()).decode().rstrip("=")
            record.append(f"{path},sha256={digest},{len(data)}")
        path = f"{prefix}/RECORD"
        record.append(f"{path},,")
        z.writestr(zipfile.ZipInfo(path), "\n".join(record) + "\n")


def run(binary, case, label, *args):
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(("UV_", "PIP_"))}
    env.update(
        UV_CACHE_DIR=str(case / f"cache-{label}"),
        UV_PYTHON_DOWNLOADS="never", UV_OFFLINE="1",
        RUST_LOG="uv_resolver::resolver=debug,pubgrub=info,astral_pubgrub=info",
        NO_COLOR="1",
    )
    command = [
        str(binary), "--no-config", "lock", "--python", sys.executable,
        "--no-index", "--find-links", "wheels", *args,
    ]
    result = subprocess.run(command, cwd=case, env=env, capture_output=True, text=True)
    (case / f"{label}.log").write_text(result.stderr)
    return result


def compare(root, binaries, scenario):
    case = root / scenario
    wheels = case / "wheels"
    wheels.mkdir(parents=True)
    extras = ["docx", "epub", "md", "ppt", "pptx"]
    parents = ["entry", "storage", *(f"independent-{i}" for i in range(16))]
    wheel(wheels, "entry", "1", [f"target[{','.join(extras)}]>=1"])
    wheel(wheels, "storage", "1", ["shared==1"])
    for name in parents[2:]:
        wheel(wheels, name, "1")
    for version in ["1", "2"]:
        wheel(wheels, "shared", version)
    wheel(wheels, "target", "1", ["shared>=1"], extras)
    manifest = (
        '[project]\nname = "case"\nversion = "1"\nrequires-python = "==3.12.*"\n'
        f'dependencies = {json.dumps([name+"==1" for name in parents])}\n'
    )
    (case / "pyproject.toml").write_text(manifest)
    run(binaries[0], case, "seed").check_returncode()
    lock = case / "uv.lock"
    seed = lock.read_bytes()
    (case / "seed.lock").write_bytes(seed)

    for version in range(2, 26):
        requirement = "shared>=1" if scenario == "compatible" else "shared>=2"
        if scenario == "extra" or (scenario == "mixed" and version < 24):
            requirement += "; extra == 'docx'"
        wheel(wheels, "target", str(version), [requirement], extras)

    results = []
    for binary, label in zip(binaries, ["stock", "candidate"], strict=True):
        lock.write_bytes(seed)
        target = "target>=2" if scenario == "unsatisfiable" else "target"
        result = run(binary, case, label, "--upgrade-package", target)
        log = result.stderr
        if scenario == "unsatisfiable":
            if result.returncode != 1 or "No solution found" not in log:
                raise AssertionError(log)
            results.append(None)
        else:
            result.check_returncode()
            results.append(lock.read_bytes())
            (case / f"{label}.lock").write_bytes(results[-1])
            expected = "25" if scenario == "compatible" else "1"
            packages = tomllib.loads(lock.read_text())["package"]
            selected = [p["version"] for p in packages if p["name"] == "target"]
            if selected != [expected]:
                raise AssertionError((scenario, selected))
        selections = re.findall(r"Selecting: (\S+)", log)
        if not selections:
            raise AssertionError(f"Missing selector logging in {label}.log")
        # A build may omit PubGrub log events. Distinguish that from zero jumps.
        jumps = log.count("backtrack to ") if "add_decision:" in log else None
        print(json.dumps(dict(
            scenario=scenario, binary=label, selector_log_entries=len(selections),
            distinct_logged_selections=len(set(selections)),
            logged_candidate_searches=log.count("Searching for a compatible version"),
            automatic_jumps=jumps,
        )))
    if results[0] != results[1]:
        raise AssertionError(f"Locks differ in {case}")


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.version_info[:2] != (3, 12):
        sys.exit(__doc__)
    root = Path(tempfile.mkdtemp(prefix="uv-proxy-retries-"))
    print(f"Retaining results in {root}", file=sys.stderr)
    for scenario in ["base", "extra", "compatible", "mixed", "unsatisfiable"]:
        compare(root, [Path(arg).resolve() for arg in sys.argv[1:]], scenario)
