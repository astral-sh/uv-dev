# /// script
# requires-python = ">=3.11"
# dependencies = []
#
# [tool.uv]
# no-build = true
# exclude-newer = "P7D"
# ///
"""Exercise the generated installers with the native archive from the same release build."""

import argparse
import functools
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading
import zipfile
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

WINDOWS = sys.platform == "win32"


def archive_hashes(path: Path) -> dict[str, str]:
    if WINDOWS:
        with zipfile.ZipFile(path) as archive:
            return {
                name: hashlib.sha256(archive.read(name)).hexdigest()
                for name in archive.namelist()
            }
    hashes = {}
    with tarfile.open(path, "r|gz") as archive:
        for entry in archive:
            if entry.isfile():
                file = archive.extractfile(entry)
                assert file is not None
                hashes[Path(entry.name).name] = hashlib.sha256(file.read()).hexdigest()
    return hashes


def commands(scripts: Path) -> list[tuple[list[str], bytes | None]]:
    sh = (scripts / "uv-installer.sh").read_bytes()
    if not WINDOWS:
        return [(["sh"], sh)]
    script = str(scripts / "uv-installer.ps1").replace("'", "''")
    ps = [
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        f"$ErrorActionPreference = 'Stop'; Get-Content -Raw -LiteralPath '{script}' | iex",
    ]
    git = shutil.which("git")
    assert git is not None
    bash = next(
        p / "bin" / "bash.exe"
        for p in Path(git).parents
        if (p / "bin" / "bash.exe").is_file()
    )
    return [
        (["powershell", *ps], None),
        (["pwsh", *ps], None),
        ([str(bash)], b"export PATH=/usr/bin:$PATH\n" + sh),
    ]


def exercise(
    root: Path,
    base: str,
    command: list[str],
    script: bytes | None,
    expected: dict[str, str],
    version: str,
) -> None:
    print(f"Running {command[0]}", flush=True)
    user = root / "home"
    user.mkdir(parents=True)
    legacy = user / ("local" if WINDOWS else ".config") / "uv" / "uv-receipt.json"
    legacy.parent.mkdir(parents=True)
    other_receipt = json.dumps(
        {
            "install_prefix": str(user / "other"),
            "version": version,
            "binaries": list(expected),
            "provider": {"source": "cargo-dist", "version": "0.32.0"},
            "source": {
                "release_type": "github",
                "owner": "astral-sh",
                "name": "uv",
                "app_name": "uv",
            },
        }
    )
    legacy.write_text(other_receipt)
    config = root / "config"
    directory = root / "user's binaries"
    receipt = config / "uv" / "uv-receipt.json"
    env = {
        k: v
        for k, v in os.environ.items()
        if not k.startswith(("UV_", "AXOUPDATER_", "INSTALLER_", "XDG_"))
    }
    env.update(
        HOME=str(user),
        USERPROFILE=str(user),
        LOCALAPPDATA=str(user / "local"),
        XDG_CONFIG_HOME=str(config),
        UV_INSTALL_DIR=str(directory),
        UV_DOWNLOAD_URL=base,
        UV_NO_MODIFY_PATH="1",
        NO_PROXY="127.0.0.1",
        GITHUB_PATH=str(root / "github-path"),
    )

    # The corrupt archive is served under the same filename.
    rejected = subprocess.run(
        command,
        input=script,
        env={**env, "UV_DOWNLOAD_URL": f"{base}/bad"},
        capture_output=True,
        check=False,
    )
    assert rejected.returncode and b"checksum mismatch" in rejected.stderr, rejected
    assert not (directory.exists() or receipt.exists())
    child = {
        **env,
        "UV_CONFIG_FILE": str(root / "missing.toml"),
        "UV_WORKING_DIR": str(root / "missing"),
        "UV_WORKING_DIRECTORY": str(root / "missing"),
        "UV_COLOR": "invalid",
    }
    subprocess.run(command, input=script, env=child, check=True)
    info = json.loads(receipt.read_text())
    assert info["version"] == version and not info["modify_path"]
    assert set(info["binaries"]) == set(expected)
    assert Path(info["install_prefix"]).samefile(directory)
    for name, digest in expected.items():
        with (directory / name).open("rb") as file:
            assert hashlib.file_digest(file, "sha256").hexdigest() == digest, name
    uv = directory / ("uv.exe" if WINDOWS else "uv")
    assert (
        subprocess.check_output([uv, "self", "version", "--short"], env=env)
        .decode()
        .strip()
        == version
    )
    assert legacy.read_text() == other_receipt

    env["UV_UNMANAGED_INSTALL"] = env.pop("UV_INSTALL_DIR")
    del env["UV_NO_MODIFY_PATH"]
    subprocess.run(command, input=script, env=env, check=True)
    assert not receipt.exists()
    assert not (root / "github-path").exists()
    assert not (directory / "env").exists()


def check_target_selection(directory: Path, installer: Path) -> None:
    """Exercise the glibc boundaries and fallback without depending on the host's libc."""
    directory.mkdir()
    for name, code in {
        "getconf": 'case "$1" in LONG_BIT) echo 64 ;; GNU_LIBC_VERSION) echo "$LIBC" ;; esac',
        "uname": 'case "$1" in -s) echo Linux ;; -m) echo "$ARCH" ;; esac',
        "ldd": 'echo "musl libc"',
    }.items():
        tool = directory / name
        tool.write_text(f"#!/bin/sh\n{code}\n")
        tool.chmod(0o755)
    path = str(directory) + os.pathsep + os.environ["PATH"]
    for arch, minimum in [("x86_64", 17), ("aarch64", 28), ("riscv64gc", 31)]:
        for libc, abi in [
            (f"glibc 2.{minimum}", "gnu"),
            (f"glibc 2.{minimum - 1}", "musl"),
            ("", "musl"),
        ]:
            actual = subprocess.check_output(
                ["sh", installer, "--print-target"],
                text=True,
                env={**os.environ, "PATH": path, "ARCH": arch, "LIBC": libc},
            ).strip()
            assert actual == f"{arch}-unknown-linux-{abi}", (arch, libc, actual)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release", type=Path)
    parser.add_argument("archives", type=Path)
    parser.add_argument("target")
    args = parser.parse_args()
    manifest = json.loads(
        (args.release / "dist-manifest.json").read_text(encoding="utf-8")
    )
    scripts = args.release / "globals"
    name = f"uv-{args.target}.{'zip' if WINDOWS else 'tar.gz'}"
    expected = archive_hashes(args.archives / name)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        if sys.platform == "linux":
            check_target_selection(root / "commands", scripts / "uv-installer.sh")
        mirror = root / "mirror"
        (mirror / "bad").mkdir(parents=True)
        shutil.copyfile(args.archives / name, mirror / name)
        (mirror / "bad" / name).write_bytes(b"corrupt")
        handler = functools.partial(SimpleHTTPRequestHandler, directory=mirror)
        with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
            threading.Thread(target=server.serve_forever, daemon=True).start()
            base = f"http://127.0.0.1:{server.server_port}"
            try:
                for index, (command, script) in enumerate(commands(scripts)):
                    exercise(
                        root / str(index),
                        base,
                        command,
                        script,
                        expected,
                        manifest["announcement_tag"],
                    )
            finally:
                server.shutdown()


if __name__ == "__main__":
    main()
