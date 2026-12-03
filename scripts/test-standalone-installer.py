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
import time
import zipfile
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

WINDOWS = sys.platform == "win32"


# This release uses cargo-dist receipts and runs the downloaded installer on update.
LEGACY = "0.13.11"
LEGACY_SHA256 = {
    "aarch64-apple-darwin": "616883f2325f29ae6788147da00ad262cadd54eae17c8c79c61f848697deefbd",
    "aarch64-pc-windows-msvc": "5713e09f307eca35e4dbf01decf0890938286837746995b43c818f2ad9930ab0",
    "x86_64-pc-windows-msvc": "a3d41202a941be98284f1bd00dd469e9a2450e2207885b1db85b8680ba843b8b",
    "x86_64-unknown-linux-gnu": "302504ac093f11a479d0618c2ebacd08ebeae16eb396b95a306a303a1a5ae6e3",
}


def prepare_round_trip(
    mirror: Path, scripts: Path, version: str, target: str, name: str
) -> None:
    releases = mirror / "github/uv/releases/download"
    current = releases / version
    current.mkdir(parents=True)
    shutil.copyfile(mirror / name, current / name)
    for filename in ["uv-installer.sh", "uv-installer.ps1"]:
        shutil.copyfile(scripts / filename, current / filename)

    legacy = releases / LEGACY
    legacy.mkdir()
    url = f"https://releases.astral.sh/github/uv/releases/download/{LEGACY}/{name}"
    archive = legacy / name
    subprocess.run(
        ["curl", "-fsSL", "--retry", "3", "--max-time", "60", url, "-o", str(archive)],
        check=True,
    )
    with archive.open("rb") as file:
        assert hashlib.file_digest(file, "sha256").hexdigest() == LEGACY_SHA256[target]

    index = mirror / "github/versions/main/v1/uv.ndjson"
    index.parent.mkdir(parents=True)
    with index.open("w", encoding="utf-8") as out:
        for tag in [version, LEGACY]:
            with (releases / tag / name).open("rb") as file:
                digest = hashlib.file_digest(file, "sha256").hexdigest()
            artifact = {
                "platform": target,
                "url": f"https://github.com/astral-sh/uv/releases/download/{tag}/{name}",
                "archive_format": "zip" if WINDOWS else "tar.gz",
                "sha256": digest,
            }
            print(
                json.dumps(
                    {
                        "version": tag,
                        "date": "2026-01-01T00:00:00Z",
                        "artifacts": [artifact],
                    }
                ),
                file=out,
            )


def run_round_trip(
    uv: Path, initial: dict[str, str], receipt: Path, version: str
) -> None:
    env = initial.copy()
    env["UV_ASTRAL_MIRROR_URL"] = env.pop("UV_DOWNLOAD_URL")
    del env["UV_INSTALL_DIR"]
    before = receipt.read_bytes()
    bad = subprocess.run(
        [uv, "self", "update", LEGACY],
        env={**env, "UV_DOWNLOAD_URL": f"{env['UV_ASTRAL_MIRROR_URL']}/bad"},
        check=False,
        capture_output=True,
    )
    assert bad.returncode and b"checksum mismatch" in bad.stderr, bad
    assert receipt.read_bytes() == before
    shared = Path(env["XDG_CONFIG_HOME"]) / "uv" / "uv-receipt.json"
    shared.parent.mkdir(parents=True, exist_ok=True)
    other = json.loads(before)
    other["install_prefix"] = str(uv.parent.parent / "other install")
    shared.write_text(json.dumps(other))
    blocked = subprocess.run(
        [uv, "self", "update", LEGACY], env=env, capture_output=True, check=False
    )
    assert (
        blocked.returncode and b"belongs to another installation" in blocked.stderr
    ), blocked
    assert json.loads(shared.read_text()) == other and receipt.read_bytes() == before
    shared.unlink()

    # Only the candidate release has an installer on the local mirror. The
    # released updater needs it on the return trip to the candidate version.
    enterprise = {**env, "UV_INSTALLER_GHE_BASE_URL": env["UV_ASTRAL_MIRROR_URL"]}
    for tag, source in [
        (LEGACY, env),
        (version, env),
        (LEGACY, enterprise),
        (version, env),
    ]:
        subprocess.run([uv, "self", "update", tag], env=source, check=True)
        assert (
            subprocess.check_output(
                [uv, "self", "version", "--short"], env=env, text=True
            ).strip()
            == tag
        )
        active, obsolete = (shared, receipt) if tag == LEGACY else (receipt, shared)
        assert not json.loads(active.read_text())["modify_path"]
        assert not obsolete.exists()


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
    *,
    round_trip: bool,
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
    receipt = directory / ".uv-receipt.json"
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
    if round_trip:
        run_round_trip(uv, env, receipt, version)
    assert legacy.read_text() == other_receipt

    unrelated = directory / "other-tool"
    unrelated.write_text("user file")
    subprocess.run([uv, "self", "uninstall", "--dry-run"], env=env, check=True)
    companion = directory / ("uvx.exe" if WINDOWS else "uvx")
    with companion.open("ab") as file:
        file.write(b"replacement")
    refused = subprocess.run(
        [uv, "self", "uninstall"], env=env, capture_output=True, check=False
    )
    assert refused.returncode and b"changed since installation" in refused.stderr, (
        refused
    )
    assert receipt.exists() and all((directory / name).exists() for name in expected)
    subprocess.run(command, input=script, env=env, check=True)
    launcher = directory / "uvw.exe" if WINDOWS else uv
    subprocess.run([launcher, "self", "uninstall"], env=env, check=True)
    if WINDOWS:
        deadline = time.monotonic() + 20
        while leftovers := list(directory.glob(".uv-backup-*")):
            assert time.monotonic() < deadline, leftovers
            time.sleep(0.1)
    assert not receipt.exists() and not any(
        (directory / name).exists() for name in expected
    )
    assert unrelated.read_text() == "user file" and legacy.read_text() == other_receipt

    subprocess.run(command, input=script, env=env, check=True)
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
    parser.add_argument("--round-trip", action="store_true")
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
        if args.round_trip:
            prepare_round_trip(
                mirror, scripts, manifest["announcement_tag"], args.target, name
            )
        handler = functools.partial(SimpleHTTPRequestHandler, directory=mirror)
        with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
            threading.Thread(target=server.serve_forever, daemon=True).start()
            base = f"http://127.0.0.1:{server.server_port}"
            try:
                if args.round_trip:
                    api = mirror / "api/v3/repos/astral-sh/uv/releases/tags"
                    api.mkdir(parents=True)
                    asset = {
                        "name": name,
                        "url": f"{base}/github/uv/releases/download/{LEGACY}/{name}",
                        "digest": f"sha256:{LEGACY_SHA256[args.target]}",
                    }
                    metadata = {
                        "tag_name": LEGACY,
                        "prerelease": False,
                        "assets": [asset],
                    }
                    (api / LEGACY).write_text(json.dumps(metadata))
                for index, (command, script) in enumerate(commands(scripts)):
                    exercise(
                        root / str(index),
                        base,
                        command,
                        script,
                        expected,
                        manifest["announcement_tag"],
                        round_trip=args.round_trip and index == 0,
                    )
            finally:
                server.shutdown()


if __name__ == "__main__":
    main()
