"""Compare the same precompiled nextest workload with isolated setup archives."""

from collections import Counter
import json
import os
from pathlib import Path
import shutil
import subprocess as sp
import sys
import xml.etree.ElementTree as ET

platform = sys.argv[1]
shard = sys.argv[2] if platform == "windows" else ""
out = Path("target/trial-results")
out.mkdir(exist_ok=True, parents=True)
seed = Path(os.environ["UV_PYTHON_CACHE_DIR"])
print(
    "TLS file set:",
    bool(os.getenv("SSL_CERT_FILE")),
    "directory set:",
    bool(os.getenv("SSL_CERT_DIR")),
    flush=True,
)
if os.getenv("SSL_CERT_FILE") and Path(os.environ["SSL_CERT_FILE"]).is_file():
    print(
        "Certificate file bytes:",
        Path(os.environ["SSL_CERT_FILE"]).stat().st_size,
        flush=True,
    )
features = {
    "linux": "test-python-patch,test-universal,native-auth,secret-service",
    "macos": "test-python,test-python-managed,test-pypi,test-git,test-git-lfs,performance,test-crates-io,native-auth,apple-native",
    "windows": "test-python,test-pypi,test-python-managed,test-windows-registry,native-auth,windows-native",
}[platform]
flags = ([] if platform == "linux" else ["--no-default-features"]) + [
    "--features",
    features,
]
partition = ["--partition", f"hash:{shard}/3"] if shard else []
profile = "ci-" + platform
refs = {
    "base": "2fd8d0efb78e9bda537597c60962268b8bfc0b2e",
    "probe": "2e85b593de1ae5e4a76736da471e1998d8010d75",
    "bundle": "d1e40799f042b9214988c6c06e78d39d580b4f3d",
    "scheduled": "b8a29b4e41f4989b8c1e084a8e95c587dd1881b0",
}
files = sp.check_output(
    ["git", "diff", "--name-only", refs["base"], refs["scheduled"]],
    text=True,
).splitlines()
assert files and all(
    f == ".config/nextest.toml"
    or f.startswith(("crates/uv/tests/", "crates/uv-test/", "test/packages/"))
    for f in files
)
assert os.environ.get("GITHUB_REPOSITORY") == "astral-sh/uv-dev"


def select(arm):
    # Only the files changed in the experiment vary between arms.
    sp.run(
        ["git", "restore", "--worktree", "--source", refs[arm], "--", *files],
        check=True,
    )


def capture(arm):
    path = Path("target") / ("timings-" + arm)
    path.mkdir(exist_ok=True)
    args = [
        "cargo",
        "nextest",
        "list",
        "--workspace",
        "--locked",
        "--cargo-profile",
        "fast-build-nightly",
        "-Z",
        "panic-abort-tests",
        "-Z",
        "checksum-freshness",
        "--list-type",
        "binaries-only",
        "--message-format",
        "json",
        *flags,
    ]
    manifest = json.loads(sp.check_output(args))
    for binary in manifest["rust-binaries"].values():
        orig = Path(binary["binary-path"])
        new = (path / orig.name).absolute()
        assert not new.exists()
        shutil.copy2(orig, new)
        binary["binary-path"] = str(new)
    (path / "binaries.json").write_text(json.dumps(manifest), encoding="utf8")


sp.run(["cargo", "nextest", "--version"], check=True)
meta = Path("target/metadata.json")
meta.write_bytes(
    sp.check_output(["cargo", "metadata", "--format-version", "1", "--locked", *flags])
)
variants = ["base", "bundle", "scheduled"] if shard else ["base", "probe", "bundle"]
for arm in variants:
    if arm != "scheduled":
        select(arm)
        capture(arm)
failures = []
ids = None
# Each arm runs once in each position of a matched block.
arms = [variants[n] for n in [0, 1, 2, 1, 2, 0, 2, 0, 1]]
for i, arm in enumerate(arms, 1):
    binary_arm = "bundle" if arm == "scheduled" else arm
    select(arm)
    env = os.environ.copy()
    v = seed.with_name(seed.name + "-" + str(i))
    # The first leg and all later legs start with the same setup archives.
    shutil.copytree(seed, v, copy_function=os.link)
    env["UV_PYTHON_CACHE_DIR"] = str(v)
    print("Run", i, arm, flush=True)
    command = [
        "cargo",
        "nextest",
        "run",
        "--profile",
        profile,
        *partition,
        "--binaries-metadata",
        f"target/timings-{binary_arm}/binaries.json",
        "--cargo-metadata",
        str(meta),
        "--status-level",
        "fail",
        "--final-status-level",
        "fail",
    ]
    proc = sp.run(command, env=env)
    if proc.returncode:
        failures.append((i, arm, proc.returncode))
    # Only remove the disposable archive links made for this leg.
    shutil.rmtree(v, ignore_errors=True)
    f = out / f"{i}-{arm}.xml"
    shutil.move(Path("target/nextest") / profile / "junit.xml", f)
    top = ET.parse(f).getroot()
    current_ids = Counter(
        (t.get("classname"), t.get("name")) for t in top.iter("testcase")
    )
    if ids is None:
        ids = current_ids
    assert current_ids == ids
    print("nextest seconds", top.get("time"), "tests", top.get("tests"), flush=True)
if failures:
    raise SystemExit(f"Nonzero outcomes: {failures}")
