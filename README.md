# Componentes incorporados y avisos de licencia de uv y uvx 0.13.12 para linux/amd64

Issue: astral-sh/uv#23574

Classification: duplicate

## Summary

The reporter asks which components are incorporated into the `uv` and `uvx` 0.13.12 Linux AMD64 executables and where to find their license notices. They identify both files by SHA-256 and provide the exact GHCR image digest and source revision. The hashes match the published image. It has an image-level SPDX SBOM and both executables embed Cargo dependency data, but the layer that adds `uv` and `uvx` does not ship a third-party notice bundle. The open redistribution discussion, astral-sh/uv#17035, is the closest match for that request.

## Draft response

Confirmé que ambos SHA-256 corresponden a los binarios de `0.13.12-python3.12-trixie-slim` para `linux/amd64`. Puedes consultar el SBOM de la imagen con `docker buildx imagetools inspect ghcr.io/astral-sh/uv:0.13.12-python3.12-trixie-slim --format '{{json (index .SBOM "linux/amd64").SPDX}}'`. `rust-audit-info` también puede leer el inventario de Cargo de cada archivo, pero ambos contienen la misma lista y esta no indica qué quedó enlazado en cada ejecutable.

La capa que añade `uv` y `uvx` no trae un paquete de avisos de terceros, y el SBOM no contiene todos esos avisos. Las licencias de uv están en `LICENSE-MIT` y `LICENSE-APACHE` de la revisión indicada. Podemos seguir la solicitud de distribuir los avisos junto con los binarios en astral-sh/uv#17035.

## Classification

**Duplicate of astral-sh/uv#17035.** That issue asks for notices for uv and the crates incorporated into its distributed executables, including when taken from GHCR. This report narrows the request to one release, architecture, and pair of binaries; it does not identify a particular missing attribution or a promised notice artifact that disappeared. The inventory question can be answered here without opening a second notice-bundle discussion. The merged SBOM changes predate 0.13.12 and their output is present on the reported artifact; neither change shipped a notice bundle. The shared Cargo inventory is not evidence that the two executables link identical code, and no regression was established.

## Related

- astral-sh/uv#17035 (open issue), “Legally compliant distribution ?” — The canonical discussion explicitly includes official GHCR binaries and asks for uv and third-party crate notices to accompany redistribution. The follow-up identifies the project's own wheel license files separately from the requested dependency notices.
- astral-sh/uv#18276 (merged pull request), “Use `cargo auditable` to include SBOM in uv builds” — Implements the embedded Cargo inventory verified in the two reported executables. The maintainer discussion distinguishes this linker-section data from separate distribution metadata; the inventory does not supply license notices.
- astral-sh/uv#18252 (merged pull request), “Add SBOM attestations to Docker images” — Implements the image-level SBOM found on the reported Linux AMD64 manifest. It covers the container and supplies inventory data, not a binary-specific notice bundle.

## Supporting evidence

- The release was published on December 1, 2026 at `093e301bd35d6fa65f4d3498389c8b13478cdd72`. The published `0.13.12-python3.12-trixie-slim` index records `sha256:47d3284721abc6e5da7435adeee8ca4c15296524af7787db5876f64f28c333dd` as its `linux/amd64` manifest. The image's revision label matches the release.
- The layer that adds uv contains only the two executables and their parent directories. The extracted `/usr/local/bin/uv` hashes to `4cfd33216b2db5da59522f26acd6bc1e34d4582db26a38d59bc3fd5b19ea1a65`; `/usr/local/bin/uvx` hashes to `1355f85ca51afa93da06fe6184abb430352ac6bb5adf3e9a90748e79dc49d1b3`. Neither a uv notice bundle nor additional uv license files are copied in that layer; this does not describe the base image's own notices.
- The tagged `Dockerfile` maps `linux/amd64` to `x86_64-unknown-linux-musl`, builds both executables with `cargo auditable zigbuild`, and copies them into the scratch image. The tagged `build-docker.yml` copies those files into `/usr/local/bin/` in derived images and requests SBOM attestations for both image types. The release's `Cargo.toml` and root `LICENSE-MIT` and `LICENSE-APACHE` describe uv's own dual license.
- Both reported binaries have byte-identical `.dep-v0` sections. The decoded Cargo inventory has 547 package records and no license fields. The tagged `uvx.rs` shows that `uvx` is a launcher that invokes the adjacent `uv` executable with `tool uvx`; the shared Cargo inventory cannot be treated as a per-executable list of linked code or as an exhaustive list of vendored or native components.
- The platform manifest's attestation is SPDX 2.3. The command in the draft reads it from the parent index and selects the reported platform. It includes container packages as well as uv-related entries; for example, the `uv` and `aws-lc-sys` records have `NOASSERTION` for both declared and concluded licenses.

## Search scope

Searched open and closed issues and open, closed, and merged pull requests for the Spanish title phrases, version, revision, image digest, and binary hashes. Searched the component and notice questions separately using SBOM, Cargo dependency inventory, `cargo-auditable`, SPDX, attestations, third-party notices, and binary/container redistribution. Checked release and Dockerfile history for merged fixes and followed candidate discussions and their references. The pull request search returned no pull-request hits for key terms, so tagged workflow history and direct pull request views supplied the merged matches.

Ruled out astral-sh/uv#21617 and astral-sh/uv#6012 because they concern CycloneDX exports of a user's Python project, not the uv binaries. Astral-sh/uv#18352 concerns Windows trampolines. Astral-sh/uv#5584 and its fix, astral-sh/uv#5585, concern adding one vendored source license to the repository, not assembling notices for released binaries.
