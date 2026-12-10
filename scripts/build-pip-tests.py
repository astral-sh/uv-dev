"""Build two pip test binaries without an embedded snapshot root."""

import json
import os
from pathlib import Path
import shutil
import subprocess as sp

base = "2fd8d0efb78e9bda537597c60962268b8bfc0b2e"
probe = "2e85b593de1ae5e4a76736da471e1998d8010d75"
assert os.environ.get("GITHUB_REPOSITORY") == "astral-sh/uv-dev"
assert os.environ.get("GITHUB_ACTOR") == "zaniebot"
assert "INSTA_WORKSPACE_ROOT" not in os.environ
assert sp.check_output(["git", "rev-parse", "HEAD~1"], text=True).strip() == probe
files = sp.check_output(
    ["git", "diff", "--name-only", base, probe], text=True
).splitlines()
assert len(files) == 3 and all(
    f.startswith(("crates/uv-test/", "crates/uv/tests/")) for f in files
)
assert not sp.check_output(["git", "diff", "HEAD", "--", *files])
metadata = sp.check_output(["cargo", "metadata", "--locked", "--format-version", "1"])
for arm, ref in [("dev-base", base), ("dev-probe", probe)]:
    sp.run(["git", "restore", "--worktree", "--source", ref, "--", *files], check=True)
    folder = Path("target/study", arm).absolute()
    folder.mkdir(parents=True, exist_ok=False)
    (folder / "meta.json").write_bytes(metadata)
    data = json.loads(
        sp.check_output(
            [
                "cargo",
                "nextest",
                "list",
                "--locked",
                "-p",
                "uv",
                "--test",
                "pip",
                "--cargo-profile",
                "test",
                "--list-type",
                "binaries-only",
                "--message-format",
                "json",
            ]
        )
    )
    assert list(data["rust-binaries"]) == ["uv::pip"]
    binary = data["rust-binaries"]["uv::pip"]
    source = Path(binary["binary-path"])
    dest = folder / source.name
    shutil.copy2(source, dest)
    binary["binary-path"] = str(dest)
    (folder / "binaries.json").write_text(json.dumps(data), encoding="utf-8")
