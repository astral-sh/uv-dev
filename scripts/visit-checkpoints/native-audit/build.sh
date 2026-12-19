#!/usr/bin/env bash
# Usage: bash native-audit/build.sh NEW_DIRECTORY
# Run with GitHub access for charliermarsh and Python 3.12 on PATH.
set -euo pipefail
audit_dir="$(cd -- "$(dirname -- "$0")" && pwd -P)"
mkdir -- "$1"
cd -- "$1"
root="$(pwd -P)"
uv_base=3f339bd8176a51e7cc1d810b81a0dac46e79b722
pg_base=6449055dabbd4f0d6b8387c06746751dd47d1d8c
git clone https://github.com/astral-sh/uv-dev.git uv
git clone https://github.com/charliermarsh/pubgrub.git pg
git -C pg checkout --detach "$pg_base"
git -C pg apply --check "$audit_dir/pubgrub.patch"
git -C pg apply "$audit_dir/pubgrub.patch"
git -C pg diff --binary > pubgrub.applied.patch
git -C pg rev-parse HEAD > pubgrub.revision
mkdir bin records
rustc +1.100.0 -vV > records/toolchain
export CARGO_TARGET_DIR="$root/target"

build_variant() {
    local label="$1" revision="$2" pg="$3"
    git -C "$root/uv" worktree add --detach "$root/$label" "$revision"
    cd -- "$root/$label"
    git rev-parse HEAD > "$root/records/$label.revision"
    git apply --check "$audit_dir/$label.patch"
    git apply "$audit_dir/$label.patch"
    cargo +1.100.0 metadata --locked --format-version 1 > "$root/records/$label.registry.json"
    cat >> Cargo.toml <<PATCH

[patch.crates-io]
astral-pubgrub = { path = "../$pg" }
astral-version-ranges = { path = "../$pg/version-ranges" }
PATCH
    cargo +1.100.0 update --offline --package astral-pubgrub --precise 0.7.1
    cargo +1.100.0 update --offline --package astral-version-ranges --precise 0.2.3
    git diff > "$root/records/$label.patch"
    local metadata="$root/records/$label.metadata.json"
    cargo +1.100.0 metadata --locked --format-version 1 > "$metadata"
    python3 - "$metadata" "$pg" "$root/records/$label.registry.json" <<'PY'
import json, subprocess, sys, tomllib
from pathlib import Path
data = json.loads(Path(sys.argv[1]).read_text())
stock = tomllib.loads(subprocess.check_output(["git", "show", "HEAD:Cargo.lock"], text=True))
local = tomllib.loads(Path("Cargo.lock").read_text())
target = {"astral-pubgrub", "astral-version-ranges"}
assert [p for p in local["package"] if p["name"] not in target] == [
    p for p in stock["package"] if p["name"] not in target
], "Check unrelated Cargo.lock differences before benchmarking"
packages = {p["id"]: p for p in data["packages"]}
graph = {p["id"]: p["dependencies"] for p in data["resolve"]["nodes"]}
work = [p["id"] for p in packages.values() if p["name"] == "uv"]
seen = set()
while work:
    pkg = work.pop()
    if pkg not in seen:
        seen.add(pkg)
        work.extend(graph[pkg])
published = json.loads(Path(sys.argv[3]).read_text())
def features(meta, pkg):
    return next(r["features"] for r in meta["resolve"]["nodes"] if r["id"] == pkg["id"])

def verify_src(base, manifest, root):
    # Compare the unmodified full checkout at HEAD with what Cargo unpacked.
    source = root / "src"
    git = ["git", "-C", str(base)]
    paths = subprocess.check_output(git + ["ls-tree", "-rz", "--name-only", "HEAD", str(source)])
    expected = {}
    for name in paths.decode().rstrip("\0").split("\0"):
        expected[Path(name).relative_to(source)] = subprocess.check_output(git + ["show", "HEAD:"+name])
    actual = Path(manifest).parent / "src"
    assert expected and expected == {f.relative_to(actual): f.read_bytes()
                                    for f in actual.rglob("*") if f.is_file()}

for name, version, path in [
    ("astral-pubgrub", "0.7.1", "Cargo.toml"),
    ("astral-version-ranges", "0.2.3", "version-ranges/Cargo.toml"),
]:
    [p] = [packages[key] for key in seen if packages[key]["name"] == name]
    assert p["version"] == version
    expected = Path("..", sys.argv[2], path).resolve()
    assert p["source"] is None and Path(p["manifest_path"]) == expected
    [ref] = [x for x in published["packages"] if x["name"] == name]
    assert ref["version"] == version and ref["source"].startswith("registry+")
    assert set(features(published, ref)) == set(features(data, p))
    verify_src(Path("..", sys.argv[2]), ref["manifest_path"], Path(path).parent)
PY
    cargo +1.100.0 tree --locked --package uv > "$root/records/$label.tree"
    cargo +1.100.0 build --locked --release --package uv --bin uv
    cp "$CARGO_TARGET_DIR/release/uv" "$root/bin/$label-audit"
    sha256sum "$root/bin/$label-audit" > "$root/records/$label.sha256"
    cd -- "$root"
}

build_variant stock "$uv_base" pg
build_variant combined 7bde63506ff21ad4eb187bb3e63fed65d110d119 pg
