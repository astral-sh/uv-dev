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
"""Build the global GitHub assets and print the manifest for a complete set of archives."""

import argparse
import json
import re
import stat
import subprocess
import tarfile
import tomllib
import zipfile
from pathlib import Path

from github_release import (
    GLOBAL_FILES,
    INSTALLERS,
    ROOT,
    SOURCE,
    archive_name,
    check_checksum,
    check_inventory,
    checksum_list,
    configuration,
    digest,
    manifest,
    release_version,
)


def check_contents(target: str, path: Path) -> None:
    """Check the layout the installer expects, including all companion executables."""
    files = []
    if path.suffix == ".zip":
        expected = ["uv.exe", "uvw.exe", "uvx.exe"]
        with zipfile.ZipFile(path) as archive:
            for entry in archive.infolist():
                if stat.S_ISLNK(entry.external_attr >> 16) or not entry.file_size:
                    raise ValueError(
                        f"Unexpected entry in {path.name}: {entry.filename}"
                    )
                files.append(entry.filename)
    else:
        prefix = f"uv-{target}"
        expected = [f"{prefix}/uv", f"{prefix}/uvx"]
        with tarfile.open(path, "r|gz") as archive:
            for member in archive:
                if member.isdir() and member.name == prefix:
                    continue
                if not (member.isfile() and member.size and member.mode & 0o111):
                    raise ValueError(f"Unexpected entry in {path.name}: {member.name}")
                files.append(member.name)
    if sorted(files) != expected:
        raise ValueError(f"Unexpected contents of {path.name}: {files}")


def write_installers(
    output: Path, config: dict, version: str, sums: dict[str, str]
) -> None:
    with (ROOT / "Cargo.toml").open("rb") as file:
        url = tomllib.load(file)["workspace"]["package"]["repository"]
    repository = (
        url.removeprefix("https://github.com/").rstrip("/").removesuffix(".git")
    )
    if not re.fullmatch(r"[\w.-]+/[\w.-]+", repository, re.ASCII):
        raise ValueError(f"Invalid release repository: {repository}")
    download = config["simple-download-url"].format(tag=version)
    if repository != "astral-sh/uv":
        download = f"https://github.com/{repository}/releases/download/{version}"
    if not re.fullmatch(r"https://[\w./+-]+", download, re.ASCII):
        raise ValueError(f"Invalid download URL: {download}")

    requirements = []
    sh_checksums = []
    ps_checksums = []
    glibc = config["min-glibc-version"]
    for target in sorted(config["targets"]):
        if not re.fullmatch(r"[\w-]+", target, re.ASCII):
            raise ValueError(f"Invalid target: {target}")
        checksum = sums[archive_name(target)]
        sh_checksums.append(f"        {target}) expected={checksum} ;;")
        if target.endswith("-windows-msvc"):
            ps_checksums.append(f"        '{target}' = '{checksum}'")
        if "-linux-gnu" in target:
            minimum = glibc.get(target, glibc["*"])
            if not re.fullmatch(r"[0-9]+\.[0-9]+", minimum):
                raise ValueError(f"Invalid glibc requirement for {target}: {minimum}")
            requirements.append(f"        {target}) minimum={minimum} ;;")

    # The bootstrap handles download and verbosity settings. These are the
    # remaining uv variables that configure the native install command.
    settings = (
        "UV_INSTALL_DIR",
        "UV_UNMANAGED_INSTALL",
        "UV_NO_MODIFY_PATH",
        "UV_DISABLE_UPDATE",
    )
    for script in INSTALLERS:
        template = ROOT / "scripts" / "installers" / f"{script}.in"
        values = {
            "VERSION": version,
            "REPOSITORY": repository,
            "DOWNLOAD_URL": download,
            "INSTALL_SETTINGS": (
                ", ".join(f"'{name}'" for name in settings)
                if script.endswith(".ps1")
                else "|".join(settings)
            ),
            "GLIBC_REQUIREMENTS": "\n".join(requirements),
            "CHECKSUMS": "\n".join(
                ps_checksums if script.endswith(".ps1") else sh_checksums
            ),
        }
        rendered = re.sub(
            r"@([A-Z_]+)@",
            lambda m, values=values: values[m[1]],
            template.read_text("utf-8"),
        )
        (output / script).write_text(rendered, encoding="utf-8", newline="\n")


def build(archives: Path, output: Path) -> dict:
    version = release_version()
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:[-+][a-zA-Z0-9.+-]+)?", version):
        raise ValueError(f"Invalid release version: {version}")
    config = configuration()
    names = [archive_name(target) for target in config["targets"]]
    check_inventory(archives, {*names, *(f"{name}.sha256" for name in names)})
    sums = {}
    for target in config["targets"]:
        name = archive_name(target)
        sums[name] = check_checksum(archives / name, archives / f"{name}.sha256")
        check_contents(target, archives / name)

    output.mkdir(parents=True)
    subprocess.run(
        [
            "git",
            "archive",
            "--format=tar.gz",
            f"--prefix=uv-{version}/",
            "--output",
            str((output / SOURCE).resolve()),
            "HEAD",
        ],
        cwd=ROOT,
        check=True,
    )
    sums[SOURCE] = digest(output / SOURCE)
    (output / f"{SOURCE}.sha256").write_text(
        checksum_list({SOURCE: sums[SOURCE]}), encoding="utf-8"
    )
    (output / "sha256.sum").write_text(checksum_list(sums), encoding="utf-8")
    write_installers(output, config, version, sums)
    check_inventory(output, set(GLOBAL_FILES))
    return manifest(version, config, sums)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archives", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    print(json.dumps(build(args.archives, args.output), indent=2))


if __name__ == "__main__":
    main()
