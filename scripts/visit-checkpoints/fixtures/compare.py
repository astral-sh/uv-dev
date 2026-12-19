"""Locate the first selection at which a native trace differs from the model."""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import threading
import tomllib
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from packaging.version import Version

HERE = Path(__file__).resolve().parent
ROOT = "langflow-projection"


class Handler(SimpleHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def end_headers(self):
        policy = "max-age=86400"
        if self.path.startswith("/wheels/"):
            policy += ", immutable"
        self.send_header("Cache-Control", policy)
        super().end_headers()

    def log_request(self, code="-", size="-"):
        self.server.traffic.append([self.command, self.path, code])


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def selection(project):
    lock = tomllib.loads((project / "uv.lock").read_text())
    chosen = {}
    for package in lock["package"]:
        name = package["name"]
        if name == ROOT:
            continue
        if name in chosen:
            raise ValueError(f"unexpected fork for {name}")
        chosen[name] = package["version"]
    return chosen


def differences(expected, observed):
    result = {}
    for name in sorted(expected.keys() | observed.keys()):
        a, b = expected.get(name), observed.get(name)
        if a is None or b is None or Version(a) != Version(b):
            result[name] = [a, b]
    return result


def trace_diff(log, expected):
    pattern = r"Selecting: ([\w.-]+)==([^\s]+) \["
    seen = [(p, Version(v)) for p, v in re.findall(pattern, log) if p != ROOT]
    model = [(p, Version(v)) for p, v in expected["attempts"]]
    if not seen:
        raise ValueError("no registry selections found in uv output")
    i = 0
    while i < min(len(seen), len(model)) and seen[i] == model[i]:
        i += 1
    return {
        "observed_attempts": len(seen),
        "observed_packages": len({p for p, v in seen}),
        "observed_pairs": len(set(seen)),
        "model_attempts": len(model),
        "model_pairs": len(set(model)),
        "common_prefix": i,
        "next_model_attempts": model[i:i + 3],
        "next_native_attempts": seen[i:i + 3],
    }


def run(args, server):
    output = args.output
    output.mkdir(parents=True)
    src = args.fixture / "projects" / args.tag
    manifest = (src / "pyproject.toml").read_bytes()
    expected_lock = json.loads((src / "locked.json").read_text())
    args_file = output / "isolate.toml"
    args_file.write_bytes(b"")
    # Ignore inherited uv indexes and proxy settings. The generated projects
    # have no sources except this loopback registry.
    env = {
        "PATH": os.environ.get("PATH", os.defpath),
        "HOME": str(output),
        "UV_PYTHON_DOWNLOADS": "never",
        "UV_NO_PROGRESS": "1",
    }
    address = f"http://127.0.0.1:{server.server_port}/simple"
    options = [
        "--config-file", args_file, "--default-index", address,
        "--python", args.python, "--prerelease", "allow", "--color", "never", "-vv",
    ]
    mode = ["--upgrade"] if args.operation == "upgrade" else []
    if args.operation == "target":
        mode = ["--upgrade-package", args.target]

    def invoke(binary, project, cache, flags, log):
        cmd = [binary, "lock", *options, "--cache-dir", cache, *flags]
        with log.open("wb") as stream:
            subprocess.run(
                cmd, cwd=project, env=env, check=True,
                stdout=stream, stderr=subprocess.STDOUT,
            )

    seed = output / "seed"
    seed.mkdir()
    path = seed / "pyproject.toml"
    path.write_bytes((src / "seed.toml").read_bytes())
    cache = output / "seed-cache"
    invoke(args.stock, seed, cache, [], output / "seed.log")
    path.write_bytes(manifest)
    invoke(args.stock, seed, cache, [], output / "restore.log")
    wrong = differences(expected_lock, selection(seed))
    if wrong:
        raise ValueError(f"starting locked closure changed: {wrong}")
    initial_lock = (seed / "uv.lock").read_bytes()

    def restore(project):
        project.mkdir()
        (project / "pyproject.toml").write_bytes(manifest)
        if args.operation != "fresh":
            (project / "uv.lock").write_bytes(initial_lock)

    prime, warm = output / "prime", output / "snapshot"
    restore(prime)
    invoke(args.stock, prime, warm, mode, output / "prime.log")

    query = [args.tag, args.target or ""]
    expected = json.loads(subprocess.check_output(["node", HERE / "expected.mjs", *query]))
    summary = {
        "fixture_sha256": digest(args.fixture / "SHA256SUMS"),
        "initial_lock_sha256": digest(seed / "uv.lock"),
        "operation": args.operation, "tag": args.tag, "target": args.target,
        "index": address, "python_sha256": digest(args.python),
        "binaries": {}, "runs": {},
    }
    baseline = None
    for label, binary in [("stock", args.stock), ("test", args.test)]:
        if binary is None:
            continue
        version = subprocess.check_output([binary, "--version"], env=env, text=True)
        summary["binaries"][label] = {"sha256": digest(binary), "version": version.strip()}
        for state in ["cold", "warm"]:
            name = f"{label}-{state}"
            cache, project = output / (name + "-cache"), output / name
            if state == "warm":
                shutil.copytree(warm, cache, symlinks=True)
            restore(project)
            start = len(server.traffic)
            log = output / (name + ".log")
            invoke(binary, project, cache, mode, log)
            traffic = server.traffic[start:]
            (project / "requests.json").write_text(json.dumps(traffic, indent=2))
            versions = selection(project)
            if baseline is None:
                baseline = versions
            summary["runs"][name] = {
                "requests": len(traffic),
                "changed_from_stock_cold": differences(baseline, versions),
                "changed_from_model": differences(expected["solution"], versions),
                **trace_diff(log.read_text(), expected),
            }
    report = json.dumps(summary, indent=2, default=str)
    (output / "report.json").write_text(report)
    print(report)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    def path(value):
        return Path(value).resolve()

    parser.add_argument("fixture", type=path)
    parser.add_argument("output", type=path)
    parser.add_argument("--tag", default="v0.6.5")
    parser.add_argument("--operation", required=True, choices=["fresh", "upgrade", "target"])
    parser.add_argument("--target")
    parser.add_argument("--stock", required=True, type=path)
    parser.add_argument("--test", type=path)
    parser.add_argument("--python", required=True, type=path)
    args = parser.parse_args()
    if (args.operation == "target") != bool(args.target):
        parser.error("only targeted upgrades require --target")
    version = subprocess.check_output([args.python, "--version"], text=True).strip()
    if version != "Python 3.10.14":
        parser.error("--python must identify Python 3.10.14")
    for line in (args.fixture / "SHA256SUMS").read_text().splitlines():
        checksum, item = line.split("  ", 1)
        if digest(args.fixture / item) != checksum:
            raise ValueError(f"fixture mismatch: {item}")

    serve = partial(Handler, directory=args.fixture)
    with ThreadingHTTPServer(("127.0.0.1", 0), serve) as server:
        server.traffic = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            run(args, server)
        finally:
            server.shutdown()


if __name__ == "__main__":
    main()
