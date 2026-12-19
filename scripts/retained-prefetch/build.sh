#!/usr/bin/env bash
# Usage: bash build.sh NEW_DIRECTORY
# Run with GitHub access for charliermarsh and Python 3.12 on PATH.
set -euo pipefail
mkdir -- "$1"
cd -- "$1"
root="$(pwd -P)"
uv_base=3f339bd8176a51e7cc1d810b81a0dac46e79b722
pg_base=6449055dabbd4f0d6b8387c06746751dd47d1d8c
git clone https://github.com/astral-sh/uv-dev.git uv
git clone https://github.com/charliermarsh/pubgrub.git pg
git -C pg checkout --detach "$pg_base"
git -C pg worktree add --detach "$root/pg-original" "$pg_base"
git -C uv show 367fd8c61d2c1340c158a8c83bf1d57c2ce3daea:scripts/retained-prefetch/pubgrub.patch > pubgrub.patch
git -C pg apply --check ../pubgrub.patch
git -C pg apply ../pubgrub.patch
test "$(git -C pg hash-object src/internal/partial_solution.rs)" = 764fa32c39ec84b0d9c273274bd49ebd0c3cd12b
git -C pg diff --binary > applied.patch
mkdir bin records
rustc +1.100.0 -vV > records/toolchain
export CARGO_TARGET_DIR="$root/target"

build_variant() {
    local label="$1" revision="$2" pg="$3"
    git -C "$root/uv" worktree add --detach "$root/$label" "$revision"
    cd -- "$root/$label"
    git rev-parse HEAD > "$root/records/$label.revision"
    if [[ "$pg" != registry ]]; then
        cat >> Cargo.toml <<PATCH

[patch.crates-io]
astral-pubgrub = { path = "../$pg" }
astral-version-ranges = { path = "../$pg/version-ranges" }
PATCH
        cargo +1.100.0 update --offline --package astral-pubgrub --precise 0.7.1
        cargo +1.100.0 update --offline --package astral-version-ranges --precise 0.2.3
    fi
    git diff > "$root/records/$label.patch"
    local metadata="$root/records/$label.metadata.json"
    cargo +1.100.0 metadata --locked --format-version 1 > "$metadata"
    python3 - "$metadata" "$pg" <<'PY'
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
for name, version, path in [
    ("astral-pubgrub", "0.7.1", "Cargo.toml"),
    ("astral-version-ranges", "0.2.3", "version-ranges/Cargo.toml"),
]:
    [p] = [packages[key] for key in seen if packages[key]["name"] == name]
    assert p["version"] == version
    if sys.argv[2] == "registry":
        assert p["source"].startswith("registry+")
    else:
        expected = Path("..", sys.argv[2], path).resolve()
        assert p["source"] is None and Path(p["manifest_path"]) == expected
PY
    cargo +1.100.0 tree --locked --package uv > "$root/records/$label.tree"
    cargo +1.100.0 build --locked --release --package uv --bin uv
    cp "$CARGO_TARGET_DIR/release/uv" "$root/bin/$label"
    sha256sum "$root/bin/$label" > "$root/records/$label.sha256"
    cd -- "$root"
}

build_variant stock "$uv_base" registry
build_variant lazy 65660bd4b5dec23a1f560659bdb3595fbae35c2c registry
build_variant local-original "$uv_base" pg-original
build_variant local-api "$uv_base" pg
build_variant local-lazy 65660bd4b5dec23a1f560659bdb3595fbae35c2c pg
build_variant hard-cut 7f2b468a5932658ff96fe4c65ddf5ea8c7581e9c pg
build_variant candidate 3d11d91ee16d4c34e2ad6de533b66d2b7f289b6d pg

(cd pg && cargo +1.100.0 test --locked --workspace --all-features) 2>&1 | tee records/pg-tests
(
    cd candidate
    cargo +1.100.0 test --locked --release --package uv \
        --features test-python,test-pypi --test pip_compile compile_prefetch_
) 2>&1 | tee records/uv-regressions
