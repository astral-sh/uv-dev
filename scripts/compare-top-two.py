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
    "split12": "0a805e51feb3631833ee753eab4df0890a4f9d36",
    "duo": "614b36f6cba147c6d5b5730a07492573be8cf741",
    "black": "c54125e4f2c2569c411273c5e72d60ddb478b601",
    "tool": "28958582372fb2a7b0ba0919230ea981167cc4ef",
}
files = sp.check_output(
    ["git", "diff", "--name-only", refs["base"], refs["tool"]],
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
    if arm == "tool":
        args += ["--test", "tool"]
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
assert platform == "windows"
variants = ["base", "split12", "duo"]
for arm in ("base", "duo"):
    select(arm)
    capture(arm)
failures = []
ids = None
# Each arm runs once in each position of a matched block.
arms = [variants[n] for n in [0, 1, 2, 1, 2, 0, 2, 0, 1]]
for i, arm in enumerate(arms, 1):
    binary_arm = "base" if arm == "split12" else arm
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

# Timing only the three editable commands on one shard keeps the extra
# Python and package work out of the complete matrix comparisons.
if shard == "1":
    select("tool")
    capture("tool")
    folder = Path("target/tool-results")
    folder.mkdir()
    # The two arms have the same Black manifest and both use probe reuse.
    for i, arm in enumerate(
        [
            "black",
            "tool",
            "tool",
            "black",
            "black",
            "tool",
            "tool",
            "black",
            "black",
            "tool",
        ],
        1,
    ):
        select(arm)
        binary_arm = "duo" if arm == "black" else "tool"
        command = [
            "cargo",
            "nextest",
            "run",
            "--profile",
            profile,
            "--binaries-metadata",
            f"target/timings-{binary_arm}/binaries.json",
            "--cargo-metadata",
            str(meta),
            "--no-tests=fail",
            "-E",
            "test(=tool_run::tool_run_with_editable)",
        ]
        proc = sp.run(command)
        f = folder / f"{i}-{arm}.xml"
        shutil.move(Path("target/nextest") / profile / "junit.xml", f)
        current = [x for x in ET.parse(f).iter("testcase") if x.find("skipped") is None]
        assert (
            len(current) == 1
            and current[0].get("name") == "tool_run::tool_run_with_editable"
        )
        if proc.returncode:
            failures.append((i, arm, proc.returncode))
    if failures:
        raise SystemExit(f"Nonzero focused outcomes: {failures}")
