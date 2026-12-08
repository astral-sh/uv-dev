# Bundled components and license notices for uv and uvx 0.13.12 on linux/amd64

Issue: astral-sh/uv#23574

Classification: duplicate

## Summary

The reporter asks for an official record keyed to each `uv` and `uvx` 0.13.12 Linux AMD64 binary's SHA-256: which portions of the Rust standard library, startup objects, and native libraries were linked into each executable, and which license notices apply. The hashes match the published image. The image-level SPDX SBOM and embedded Cargo inventory are available, but neither resolves that question at the linker-object level. The open redistribution discussion, astral-sh/uv#17035, is the closest match for the notice request.

## Published inventories and limits

The maintainer confirmed that uv does not publish a linker map, a complete per-executable breakdown of the requested components, or a corresponding set of notices at that level of detail. The maintainer also verified that the SPDX SBOM records the reported image digest and both executable hashes. This confirms which artifacts the inventory describes, not which objects were linked into either binary.

Retrieve the official image inventory for the reported platform:

```sh
docker buildx imagetools inspect ghcr.io/astral-sh/uv:0.13.12-python3.12-trixie-slim \
  --format '{{json (index .SBOM "linux/amd64").SPDX}}' > sbom.json
```

On a system with the matching executables at the reported paths, extract the embedded inventory from each file:

```sh
cargo install --locked rust-audit-info
rust-audit-info /usr/local/bin/uv > uv.json
rust-audit-info /usr/local/bin/uvx > uvx.json
```

The release-tagged `Dockerfile` and `Cargo.lock` provide the build recipe and resolved Cargo dependencies, not a list of the objects retained in each executable.

## Classification

**Duplicate of astral-sh/uv#17035 for the notice request.** That issue asks for notices for uv and the crates incorporated into its distributed executables, including when taken from GHCR. It does not track a linker map or per-object inventory. The maintainer answered the narrower inventory question here by clarifying what is published for the reported binaries. The report does not identify a particular missing attribution or a promised notice artifact that disappeared. The merged SBOM changes predate 0.13.12 and their output is present on the reported artifact; neither change shipped a notice bundle. The shared Cargo inventory is not evidence that the two executables link identical code, and no regression was established.

## Related

- astral-sh/uv#17035 (open issue), “Legally compliant distribution ?” — The canonical discussion explicitly includes official GHCR binaries and asks for uv and third-party crate notices to accompany redistribution. The follow-up identifies the project's own wheel license files separately from the requested dependency notices.
- astral-sh/uv#18276 (merged pull request), “Use `cargo auditable` to include SBOM in uv builds” — Implements the embedded Cargo inventory verified in the two reported executables. The maintainer discussion distinguishes this linker-section data from separate distribution metadata; the inventory does not supply license notices.
- astral-sh/uv#18252 (merged pull request), “Add SBOM attestations to Docker images” — Implements the image-level SBOM found on the reported Linux AMD64 manifest. It covers the container and supplies inventory data, not a binary-specific notice bundle.

## Supporting evidence

- The release was published on December 1, 2026 at `093e301bd35d6fa65f4d3498389c8b13478cdd72`. The published `0.13.12-python3.12-trixie-slim` index records `sha256:47d3284721abc6e5da7435adeee8ca4c15296524af7787db5876f64f28c333dd` as its `linux/amd64` manifest. The image's revision label matches the release.
- The layer that adds uv contains only the two executables and their parent directories. The extracted `/usr/local/bin/uv` hashes to `4cfd33216b2db5da59522f26acd6bc1e34d4582db26a38d59bc3fd5b19ea1a65`; `/usr/local/bin/uvx` hashes to `1355f85ca51afa93da06fe6184abb430352ac6bb5adf3e9a90748e79dc49d1b3`. Neither a uv notice bundle nor additional uv license files are copied in that layer; this does not describe the base image's own notices.
- The tagged `Dockerfile` maps `linux/amd64` to `x86_64-unknown-linux-musl`, builds both executables with `cargo auditable zigbuild`, and copies them into the scratch image. The tagged `build-docker.yml` copies those files into `/usr/local/bin/` in derived images and requests SBOM attestations for both image types. The release's `Cargo.toml` and root `LICENSE-MIT` and `LICENSE-APACHE` describe uv's own dual license.
- Both reported binaries have byte-identical `.dep-v0` sections. The decoded Cargo inventory has 547 package records and no license fields. The tagged `uvx.rs` shows that `uvx` is a launcher that invokes the adjacent `uv` executable with `tool uvx`; the shared Cargo inventory cannot be treated as a per-executable list of linked code or as an exhaustive list of vendored or native components.
- The platform manifest's attestation is SPDX 2.3. The command above reads it from the parent index and selects the reported platform. It includes container packages as well as uv-related entries; for example, the `uv` and `aws-lc-sys` records have `NOASSERTION` for both declared and concluded licenses.

## Search scope

Searched open and closed issues and open, closed, and merged pull requests for the Spanish title phrases, version, revision, image digest, and binary hashes. Searched the component and notice questions separately using SBOM, Cargo dependency inventory, `cargo-auditable`, SPDX, attestations, third-party notices, and binary/container redistribution. Checked release and Dockerfile history for merged fixes and followed candidate discussions and their references. The pull request search returned no pull-request hits for key terms, so tagged workflow history and direct pull request views supplied the merged matches.

Ruled out astral-sh/uv#21617 and astral-sh/uv#6012 because they concern CycloneDX exports of a user's Python project, not the uv binaries. Astral-sh/uv#18352 concerns Windows trampolines. Astral-sh/uv#5584 and its fix, astral-sh/uv#5585, concern adding one vendored source license to the repository, not assembling notices for released binaries.
