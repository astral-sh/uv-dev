"""Build/test recipe for Linux, Python 3.11+. Not executed in this study."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tomllib

UV = "3f339bd8176a51e7cc1d810b81a0dac46e79b722"
PG = "6449055dabbd4f0d6b8387c06746751dd47d1d8c"
CARGO = ["cargo", "+1.100.0"]
HERE = Path(__file__).resolve().parent
LOCAL = {"astral-pubgrub": "", "astral-version-ranges": "version-ranges"}


def run(cwd, *args):
    print(cwd, *args, flush=True)
    return subprocess.check_output(args, cwd=cwd, text=True)


def checkout(repo, dest, sha):
    if run(repo, "git", "rev-parse", "--is-shallow-repository").strip() != "false":
        raise ValueError(f"{repo} is shallow")
    run(repo, "git", "worktree", "add", "--detach", str(dest), sha)
    if run(dest, "git", "rev-parse", "HEAD").strip() != sha:
        raise ValueError("wrong commit")


def hash_file(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def lock(uv):
    with (uv / "Cargo.lock").open("rb") as f:
        packages = tomllib.load(f)["package"]
    for p in packages:
        if p["name"] in LOCAL:
            p.pop("source", None)
            p.pop("checksum", None)
    return sorted(json.dumps(p, sort_keys=True) for p in packages)


def main(uv_repo, pg_repo, out, diagnostic=False):
    out.mkdir(parents=True, exist_ok=False)
    target = out / "target"
    os.environ["CARGO_TARGET_DIR"] = str(target)
    common = {
        "rustc": run(out, "rustc", "+1.100.0", "-vV"),
        "cargo": run(out, *CARGO, "-V"),
        "profile": "release, uv default features",
        "uv": UV,
        "pubgrub_local_base": PG,
    }
    variants = ("stock", "local-base", "cache", "remove", "combined")
    if diagnostic:
        variants = ("diagnostic",)
    for variant in variants:
        work = out / variant
        work.mkdir()
        uv, pg = work / "uv-dev", work / "pubgrub"
        checkout(uv_repo, uv, UV)
        original_lock = lock(uv)
        cargo = CARGO.copy()
        record = dict(common)
        if variant != "stock":
            checkout(pg_repo, pg, PG)
            if variant != "local-base":
                name = "combined" if diagnostic else variant
                patch = HERE / (name + ".patch")
                record["patch_sha256"] = hash_file(patch)
                run(pg, "git", "apply", "--check", str(patch))
                run(pg, "git", "apply", str(patch))
                if diagnostic:
                    counters = HERE / "diagnostic.patch"
                    record["diagnostic_patch_sha256"] = hash_file(counters)
                    run(pg, "git", "apply", str(counters))
            for name, folder in LOCAL.items():
                value = json.dumps(str(pg / folder))
                cargo += ["--config", f"patch.crates-io.{name}.path={value}"]
            tests = run(pg, *CARGO, "test", "--workspace", "--all-features", "--locked")
            (work / "pg-test.txt").write_text(tests)

        metadata_args = ["metadata", "--format-version", "1"]
        if variant == "stock":
            metadata_args += ["--locked"]
        data = json.loads(run(uv, *cargo, *metadata_args))
        selected = {}
        nodes = {n["id"]: n["dependencies"] for n in data["resolve"]["nodes"]}
        pending = [p["id"] for p in data["packages"] if p["name"] == "uv"
                   and p["id"] in data["workspace_members"]]
        reachable = set()
        while pending:
            node = pending.pop()
            if node not in reachable:
                reachable.add(node)
                pending.extend(nodes[node])
        for name, folder in LOCAL.items():
            [p] = [p for p in data["packages"] if p["name"] == name and p["id"] in reachable]
            if variant == "stock":
                if not (p["source"] or "").startswith("registry+"):
                    raise ValueError("baseline has a non-registry crate")
            elif p["source"] or Path(p["manifest_path"]).parent.resolve() != pg / folder:
                raise ValueError("Cargo did not select the local crate")
            selected[name] = p["id"]
        if lock(uv) != original_lock:
            raise ValueError("lock changed beyond the two expected crate origins")
        record["linked"] = selected
        (work / "lock.diff").write_text(run(uv, "git", "diff", "--", "Cargo.lock"))
        for name in ("uv-resolver", "uv"):
            tests = run(uv, *cargo, "test", "--locked", "-p", name)
            (work / (name + "-test.txt")).write_text(tests)

        output = run(uv, *cargo, "build", "--release", "--locked", "-p", "uv", "--bin", "uv",
                     "--message-format=json-render-diagnostics")
        artifacts = [json.loads(line) for line in output.splitlines() if line.startswith("{")]
        built = {a["package_id"] for a in artifacts if a["reason"] == "compiler-artifact"}
        if not set(selected.values()) <= built:
            raise ValueError("build artifacts do not match metadata")
        [binary] = [a["executable"] for a in artifacts if a.get("executable")
                    and a.get("target", {}).get("name") == "uv"]
        shutil.copy2(binary, work / "uv")
        record["binary_sha256"] = hash_file(work / "uv")
        (work / "manifest.json").write_text(json.dumps(record, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("uv_repo", "pg_repo", "out"):
        parser.add_argument(arg, type=lambda s: Path(s).resolve())
    parser.add_argument("--diagnostic", action="store_true")
    main(**vars(parser.parse_args()))
