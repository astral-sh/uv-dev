# /// script
# requires-python = ">=3.12"
# dependencies = []
#
# [tool.uv]
# no-build = true
# exclude-newer = "P7D"
#
# [tool.ty.environment]
# extra-paths = ["."]
# ///
"""Assemble uv's complete release distributions from built and signed artifacts.

Every configured target contributes one wheel per package and one GitHub archive.
Use the signing job's replacements where signing is required; copy other builds
and the source distributions unchanged.
"""

import argparse
import json
import os
import shutil
from pathlib import Path

from github_release import archive_name, check_checksum, check_inventory

PACKAGES = ("uv", "uv_build")


def one_file(directory: Path, pattern: str) -> Path:
    """Return the only path matching `pattern` in `directory`.

    Reject missing or duplicate build outputs instead of choosing one implicitly.
    """
    files = sorted(directory.glob(pattern))
    if len(files) != 1:
        raise ValueError(f"Expected one {pattern} in {directory}, found {len(files)}")
    return files[0]


def copy_distribution(source: Path, directory: Path) -> None:
    """Copy `source` into an existing directory, preserving its name and bytes.

    Reject a filename collision rather than overwrite another target's output.
    """
    destination = directory / source.name
    if destination.exists():
        raise ValueError(f"Duplicate release distribution: {source.name}")
    shutil.copyfile(source, destination)


def assemble(
    built: Path, signed_wheels: Path, signed_archives: Path, output: Path
) -> None:
    """Assemble every configured target into new publication directories.

    `built` contains `wheels/<target>`, `sdists/<package>`, and `github-archives`.
    `signed_wheels` contains `<system>/<target>` directories; `signed_archives`
    is flat. The JSON values in `RELEASE_TARGETS`, `MACOS_TARGETS`, and
    `WINDOWS_TARGETS` identify the expected archives and signed replacements.

    Require complete inputs, use signed replacements for macOS and Windows, and
    copy the other distributions unchanged. Missing replacements never fall back
    to the original binaries. `output` must not exist; it receives
    `wheels/<package>`, `sdists/<package>`, and `github-archives` directories.
    """
    targets = json.loads(os.environ["RELEASE_TARGETS"])
    signed_targets = {
        platform["target"]: system
        for system in ("macos", "windows")
        for platform in json.loads(os.environ[f"{system.upper()}_TARGETS"])
    }
    archives = {}
    for target in targets:
        name = archive_name(target)
        archives[target] = (name, f"{name}.sha256")
    if not signed_targets.keys() <= archives.keys():
        raise ValueError("Signing includes targets outside the release inventory")

    output.mkdir()
    selected_signed_wheels = set()
    for package in PACKAGES:
        wheels = output / "wheels" / package
        wheels.mkdir(parents=True)
        for target in targets:
            source = one_file(built / "wheels" / target, f"{package}-*.whl")
            if system := signed_targets.get(target):
                source = signed_wheels / system / target / source.name
                selected_signed_wheels.add(source)
            copy_distribution(source, wheels)

        sdists = output / "sdists" / package
        sdists.mkdir(parents=True)
        source = one_file(built / "sdists" / package, f"{package}-*.tar.gz")
        check_inventory(source.parent, {source.name})
        copy_distribution(source, sdists)

    for target in targets:
        directory = built / "wheels" / target
        check_inventory(
            directory,
            {one_file(directory, f"{package}-*.whl").name for package in PACKAGES},
        )
    if set(signed_wheels.rglob("*.whl")) != selected_signed_wheels:
        raise ValueError("Signed wheels differ from the signing target inventory")

    destination = output / "github-archives"
    destination.mkdir()
    expected_built = {name for names in archives.values() for name in names}
    expected_signed = {name for target in signed_targets for name in archives[target]}
    check_inventory(built / "github-archives", expected_built)
    check_inventory(signed_archives, expected_signed)
    for target, (archive, checksum) in archives.items():
        source = (
            signed_archives if target in signed_targets else built / "github-archives"
        )
        check_checksum(source / archive, source / checksum)
        for name in (archive, checksum):
            copy_distribution(source / name, destination)


def main() -> None:
    """Parse the four directory arguments and assemble the release.

    The calling signing workflow supplies the target matrices through the environment.
    """
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("built", type=Path)
    parser.add_argument("signed_wheels", type=Path)
    parser.add_argument("signed_archives", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    assemble(args.built, args.signed_wheels, args.signed_archives, args.output)


if __name__ == "__main__":
    main()
