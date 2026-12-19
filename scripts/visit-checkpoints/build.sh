#!/usr/bin/env bash
# Usage: bash build.sh NEW_DIRECTORY
set -euo pipefail

mkdir -- "$1"
cd -- "$1"
root="$(pwd -P)"
export CARGO_TARGET_DIR="$root/target"
base=3f339bd8176a51e7cc1d810b81a0dac46e79b722
candidate=7bde63506ff21ad4eb187bb3e63fed65d110d119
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
    # Use exactly the same regressions for all variants, after building the timed binaries.
    git restore --source "$candidate" --worktree -- crates/uv/tests/pip_compile/pip_compile.rs
    cargo +1.100.0 test --locked --package uv-resolver --lib
    cargo +1.100.0 test --locked --package uv --features test-python,test-pypi \
        --test pip_compile prefetch
    cargo +1.100.0 test --locked --package uv --features test-python,test-pypi \
        --test pip_compile invalid_metadata
    cargo +1.100.0 test --locked --package uv --features test-python,test-pypi,test-universal \
        --test pip_compile select_shared_dependency_in_sibling_forks
    cargo +1.100.0 test --locked --package uv --features test-python,test-pypi,test-universal \
        --test lock conflict
    cargo +1.100.0 test --locked --package uv --features test-python,test-pypi,test-universal \
        --test lock fork
)

build_visit_variant stock 3f339bd8176a51e7cc1d810b81a0dac46e79b722
build_visit_variant joint 8614cc6c60443405d1d78992c126157eb5bad49c
build_visit_variant inline e3da4b9956a2419e85dbf3317aa731e2c462b871
build_visit_variant shared be2613b1256577f67ddc460798cedb1e8bd098e5
build_visit_variant checkpoint cb442bb6cc2a2a42e8ba6f7c7f57daff9825a874
build_visit_variant bounded faf0c99b947e6cb3990b19e8ebb1a0fc33c23ef6
build_visit_variant local 867a8a4172d7c7c4d1a45dd21cc654a13e1dc760
build_visit_variant reuse 7380058ba072f875bd620309b4017c445790be04
build_visit_variant combined 7bde63506ff21ad4eb187bb3e63fed65d110d119
for name in stock joint inline shared checkpoint bounded local reuse combined; do
    test_visit_variant "$name" > "records/$name.tests" 2>&1
done
(cd pg && cargo +1.100.0 test --locked --workspace --all-features) 2>&1 | tee records/pubgrub.tests
