#!/usr/bin/env bash
# Usage: bash build.sh NEW_DIRECTORY
set -euo pipefail

mkdir -- "$1"
cd -- "$1"
root="$(pwd -P)"
export CARGO_TARGET_DIR="$root/target"
base=3f339bd8176a51e7cc1d810b81a0dac46e79b722
candidate=be2613b1256577f67ddc460798cedb1e8bd098e5
pg=6449055dabbd4f0d6b8387c06746751dd47d1d8c

mkdir bin records
git clone https://github.com/astral-sh/uv-dev.git uv
git clone https://github.com/charliermarsh/pubgrub.git pg
git -C pg checkout --detach "$pg"
rustc +1.100.0 -vV > records/toolchain

build_visit_variant() (
    label="$1"
    revision="$2"
    git -C "$root/uv" worktree add --detach "$root/$label" "$revision"
    cd -- "$root/$label"
    git rev-parse HEAD > "$root/records/$label.revision"
    git diff --exit-code "$base" -- Cargo.toml Cargo.lock '**/Cargo.toml'
    cargo +1.100.0 tree --locked --package uv > "$root/records/$label.tree"
    grep -F 'astral-pubgrub v0.7.1' "$root/records/$label.tree" > /dev/null
    grep -F 'astral-version-ranges v0.2.3' "$root/records/$label.tree" > /dev/null
    cargo +1.100.0 build --locked --release --package uv --bin uv
    cp "$CARGO_TARGET_DIR/release/uv" "$root/bin/$label"
    sha256sum "$root/bin/$label" > "$root/records/$label.sha256"
)

test_visit_variant() (
    label="$1"
    cd -- "$root/$label"
    # Test stock against the new fixture without changing either library.
    if [[ "$label" == stock ]]; then
        git diff "$base" "$candidate" -- crates/uv/tests/pip_compile/pip_compile.rs | git apply
    fi
    cargo +1.100.0 test --locked --package uv-resolver --lib
    cargo +1.100.0 test --locked --package uv --features test-python,test-pypi \
        --test pip_compile prefetch
    cargo +1.100.0 test --locked --package uv --features test-python,test-pypi \
        --test pip_compile invalid_metadata
    cargo +1.100.0 test --locked --package uv --features test-python,test-pypi,test-universal \
        --test lock conflict
)

build_visit_variant stock "$base"
build_visit_variant joint 8614cc6c60443405d1d78992c126157eb5bad49c
build_visit_variant inline e3da4b9956a2419e85dbf3317aa731e2c462b871
build_visit_variant candidate "$candidate"
for name in stock joint inline candidate; do
    test_visit_variant "$name" > "records/$name.tests" 2>&1
done
(cd pg && cargo +1.100.0 test --locked --workspace --all-features) 2>&1 | tee records/pubgrub.tests
