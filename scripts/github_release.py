# /// script
# requires-python = ">=3.12"
# dependencies = []
#
# [tool.uv]
# no-build = true
# exclude-newer = "P7D"
# ///
"""Describe uv's GitHub release using the files produced by release assembly."""

import argparse
import hashlib
import json
import re
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
INSTALLERS = ("uv-installer.sh", "uv-installer.ps1")
SOURCE = "source.tar.gz"
GLOBAL_FILES = (SOURCE, f"{SOURCE}.sha256", *INSTALLERS, "sha256.sum")


def release_version() -> str:
    with (ROOT / "crates/uv/Cargo.toml").open("rb") as file:
        return tomllib.load(file)["package"]["version"]


def configuration() -> dict:
    with (ROOT / "dist-workspace.toml").open("rb") as file:
        config = tomllib.load(file)["dist"]
    targets = config["targets"]
    if not targets or len(set(targets)) != len(targets):
        raise ValueError("Expected a nonempty list of distinct release targets")
    return config


def archive_name(target: str) -> str:
    extension = "zip" if target.endswith("-pc-windows-msvc") else "tar.gz"
    return f"uv-{target}.{extension}"


def digest(path: Path) -> str:
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def check_inventory(directory: Path, expected: set[str]) -> None:
    actual = set()
    for path in directory.iterdir():
        if path.is_symlink() or not path.is_file():
            raise ValueError(f"Expected a regular file at {path}")
        actual.add(path.name)
    if actual != expected:
        raise ValueError(
            f"Unexpected files in {directory}: missing={sorted(expected - actual)}, "
            f"extra={sorted(actual - expected)}"
        )


def check_checksum(archive: Path, checksum: Path) -> str:
    """Accept either the text or binary form of a sha256sum sidecar."""
    actual = digest(archive)
    if checksum.read_text(encoding="utf-8").replace(" *", "  ").split() != [
        actual,
        archive.name,
    ]:
        raise ValueError(f"Archive checksum differs from input: {archive.name}")
    return actual


def release_notes(version: str) -> str:
    changelog = (ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
    section = re.search(
        rf"^## {re.escape(version)}[ \t]*\n(.*?)(?=^## |^<!-- prettier-ignore-end -->|\Z)",
        changelog,
        flags=re.MULTILINE | re.DOTALL,
    )
    if section is None:
        raise ValueError(f"Missing changelog entry for {version}")
    return section[1].strip()


def platform_label(target: str) -> str:
    if target.endswith("-apple-darwin"):
        return "Apple Silicon macOS" if target.startswith("aarch64-") else "Intel macOS"
    architecture = target.split("-")[0]
    label = {
        "x86_64": "x64",
        "i686": "x86",
        "aarch64": "ARM64",
        "arm": "ARMv6",
        "armv7": "ARMv7",
        "riscv64gc": "RISCV",
        "powerpc64le": "PPC64LE",
        "s390x": "S390x",
    }[architecture]
    if target.endswith("-pc-windows-msvc"):
        return f"{label} Windows"
    if target == "arm-unknown-linux-musleabihf":
        return f"{label} MUSL Linux (Hardfloat)"
    if "-linux-musl" in target:
        return f"{label} MUSL Linux"
    return f"{label} Linux"


def installer_platforms(targets: list[str]) -> tuple[list[str], list[str]]:
    """List the hosts supported by each installer in the public manifest's notation."""
    shell = set()
    powershell = set()
    for target in targets:
        if target.endswith("-windows-msvc"):
            mingw = target.removesuffix("msvc") + "gnu"
            powershell.update((target, mingw))
            shell.add(mingw)
        elif "-linux-musl" in target:
            # A statically linked musl archive runs on all three host variants.
            for libc in ("musl-static", "musl-dynamic", "gnu"):
                shell.add(target.replace("-linux-musl", f"-linux-{libc}"))
        else:
            shell.add(target)
    return sorted(shell), sorted(powershell)


def asset_metadata(
    targets: list[str], sums: dict[str, str], sh_hint: str, ps_hint: str
) -> dict[str, dict]:
    shell_targets, powershell_targets = installer_platforms(targets)
    artifacts: dict[str, dict] = {
        SOURCE: {"kind": "source-tarball", "checksum": f"{SOURCE}.sha256"},
        f"{SOURCE}.sha256": {"kind": "checksum"},
        INSTALLERS[0]: {
            "kind": "installer",
            "target_triples": shell_targets,
            "install_hint": sh_hint,
            "description": "Install prebuilt binaries via shell script",
        },
        INSTALLERS[1]: {
            "kind": "installer",
            "target_triples": powershell_targets,
            "install_hint": ps_hint,
            "description": "Install prebuilt binaries via powershell script",
        },
        "sha256.sum": {"kind": "unified-checksum"},
    }
    for target in targets:
        name = archive_name(target)
        windows = target.endswith("-pc-windows-msvc")
        binaries = ("uv", "uvw", "uvx") if windows else ("uv", "uvx")
        artifacts[name] = {
            "kind": "executable-zip",
            "target_triples": [target],
            "checksum": f"{name}.sha256",
            "assets": [
                {
                    "id": f"uv-{target}-exe-{binary}",
                    "name": binary,
                    "path": f"{binary}.exe" if windows else binary,
                    "kind": "executable",
                }
                for binary in binaries
            ],
        }
        artifacts[f"{name}.sha256"] = {"kind": "checksum", "target_triples": [target]}
    for name, info in artifacts.items():
        info["name"] = name
        if "checksum" in info:
            info["checksums"] = {"sha256": sums[name]}

    return artifacts


def release_body(
    version: str,
    notes: str,
    targets: list[str],
    download: str,
    sh_hint: str,
    ps_hint: str,
) -> str:
    rows = []
    # Group downloads by OS and ABI, then by architecture.
    for target in sorted(targets, key=lambda t: (t.split("-", 1)[1], t)):
        name = archive_name(target)
        url = f"{download}/{name}"
        rows.append(
            f"| [{name}]({url}) | {platform_label(target)} | [checksum]({url}.sha256) |"
        )
    table = "\n".join(rows)
    return f"""## Release Notes

{notes}

## Install uv {version}

### Install prebuilt binaries via shell script

```sh
{sh_hint}
```

### Install prebuilt binaries via powershell script

```sh
{ps_hint}
```

## Download uv {version}

|  File  | Platform | Checksum |
|--------|----------|----------|
{table}

## Verifying GitHub Artifact Attestations

The artifacts in this release have attestations generated with GitHub Artifact Attestations. These can be verified by using the [GitHub CLI](https://cli.github.com/manual/gh_attestation_verify):
```sh
gh attestation verify <file-path of downloaded artifact> --repo astral-sh/uv
```

You can also download the attestation from [GitHub](https://github.com/astral-sh/uv/attestations) and verify against that directly:
```sh
gh attestation verify <file-path of downloaded artifact> --bundle <file-path of downloaded attestation>
```

"""


def manifest(version: str, config: dict, sums: dict[str, str]) -> dict:
    """Serialize the asset inventory for release publication, recovery and the versions index."""
    notes = release_notes(version)
    targets = sorted(config["targets"])
    download = config["simple-download-url"].format(tag=version)
    sh_hint = f"curl --proto '=https' --tlsv1.2 -LsSf {download}/uv-installer.sh | sh"
    ps_hint = (
        f'powershell -ExecutionPolicy Bypass -c "irm {download}/uv-installer.ps1 | iex"'
    )
    artifacts = asset_metadata(targets, sums, sh_hint, ps_hint)
    body = release_body(version, notes, targets, download, sh_hint, ps_hint)
    release = {
        "app_name": "uv",
        "app_version": version,
        "display_name": "uv",
        "display": True,
        "artifacts": list(artifacts),
        "env": {
            "install_dir_env_var": "UV_INSTALL_DIR",
            "unmanaged_dir_env_var": "UV_UNMANAGED_INSTALL",
            "disable_update_env_var": "UV_DISABLE_UPDATE",
            "no_modify_path_env_var": "UV_NO_MODIFY_PATH",
            "print_quiet_env_var": "UV_PRINT_QUIET",
            "print_verbose_env_var": "UV_PRINT_VERBOSE",
            "download_url_env_var": "UV_DOWNLOAD_URL",
            "github_base_url_env_var": "UV_INSTALLER_GITHUB_BASE_URL",
            "ghe_base_url_env_var": "UV_INSTALLER_GHE_BASE_URL",
            "github_token_env_var": "UV_GITHUB_TOKEN",
        },
        "hosting": {
            "order": ["simple", "github"],
            "simple": {"download_url": download},
            "github": {
                "artifact_base_url": "https://github.com",
                "artifact_download_path": f"/astral-sh/uv/releases/download/{version}",
                "owner": "astral-sh",
                "repo": "uv",
            },
        },
    }
    return {
        "announcement_tag": version,
        "announcement_tag_is_implicit": False,
        "announcement_is_prerelease": "-" in version.split("+")[0],
        "announcement_title": version,
        "announcement_changelog": notes,
        "announcement_github_body": body,
        "publish_prereleases": False,
        "force_latest": False,
        "releases": [release],
        "artifacts": artifacts,
        "linkage": [],
        "upload_files": [],
        "github_attestations": True,
        "github_attestations_filters": ["*.json", "*.sh", "*.ps1", "*.zip", "*.tar.gz"],
        "github_attestations_phase": "announce",
    }


def checksum_list(sums: dict[str, str]) -> str:
    return "".join(f"{value} *{name}\n" for name, value in sorted(sums.items()))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    directory = args.directory
    config = configuration()
    names = [archive_name(target) for target in config["targets"]]
    expected = {*names, *(f"{name}.sha256" for name in names), *GLOBAL_FILES}
    check_inventory(directory, expected)
    sums = {
        name: check_checksum(directory / name, directory / f"{name}.sha256")
        for name in [SOURCE, *names]
    }
    unified = (directory / "sha256.sum").read_text(encoding="utf-8")
    if unified.strip() != checksum_list(sums).strip():
        raise ValueError("sha256.sum differs from the assembled release")
    print(json.dumps(manifest(release_version(), config, sums), indent=2))


if __name__ == "__main__":
    main()
