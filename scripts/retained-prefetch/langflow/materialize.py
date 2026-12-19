"""Make an offline diagnostic index. Only write into a new directory."""

import argparse
import base64
import hashlib
import html
import io
import json
import subprocess
import tomllib
from collections import defaultdict
from email.parser import Parser
from functools import cache
from pathlib import Path
from zipfile import ZipFile, ZipInfo

from packaging.requirements import Requirement
from packaging.utils import parse_wheel_filename
from packaging.version import Version

HERE = Path(__file__).resolve().parent


def sha(data):
    return hashlib.sha256(data).hexdigest()


def make_wheel(name, version, metadata):
    dist = name.replace("-", "_") + "-" + str(Version(version))
    filename = dist + "-py3-none-any.whl"
    if parse_wheel_filename(filename)[:2] != (name, Version(version)):
        raise ValueError(filename)
    files = {
        "METADATA": metadata,
        "WHEEL": b"Wheel-Version: 1.0\nRoot-Is-Purelib: true\nTag: py3-none-any\n",
    }
    prefix = dist + ".dist-info/"
    record = []
    for member, data in files.items():
        digest = base64.urlsafe_b64encode(bytes.fromhex(sha(data))).rstrip(b"=").decode()
        record.append(f"{prefix}{member},sha256={digest},{len(data)}")
    files["RECORD"] = ("\n".join([*record, f"{prefix}RECORD,,"]) + "\n").encode()
    buffer = io.BytesIO()
    with ZipFile(buffer, "w") as archive:
        for member, data in files.items():
            info = ZipInfo(prefix + member)
            info.create_system = 3
            info.external_attr = 0o644 << 16
            archive.writestr(info, data)
    with ZipFile(io.BytesIO(buffer.getvalue())) as archive:
        if archive.testzip() or archive.read(prefix + "METADATA") != metadata:
            raise ValueError(filename)
    return filename, buffer.getvalue()


def validate(rows):
    """Compare every edge against independent PEP 440 membership tests."""
    pool = [json.loads(line) for line in (HERE / "pool.jsonl").read_text().splitlines()]
    tags, matrix = json.loads((HERE / "index.json").read_text())
    def at(col, i=0):
        return col[i] if isinstance(col, list) else col

    names = [pool[at(routes)][0] for routes, _ in matrix]
    packages = {p: rs for p, _, rs in pool if p != "$root"}
    edges = {(p, v): deps for p, releases in packages.items() for v, _, _, deps in releases}

    @cache
    def check(text, package, mask):
        req = Requirement(text)
        if req.name != package:
            raise ValueError(req)
        for v, bit, _, _ in packages[package]:
            if req.specifier.contains(v, prereleases=True) != bool(mask & int(bit, 16)):
                raise ValueError((req, v))

    for row in rows:
        if row["kind"] == "wheel":
            p, v = row["name"], row["version"]
            deps = edges.pop((p, v))
            actual = Parser().parsestr(row["metadata"]).get_all("Requires-Dist", [])
        else:
            tag = tags.index(row["tag"])
            root = pool[at(matrix[0][0], tag)]
            deps = root[2][0][3]
            actual = tomllib.loads(row["project"])["project"]["dependencies"]
        for text, (q, mask, _) in zip(actual, deps, strict=True):
            check(text, names[q], int(mask, 16))
    if edges or len(tags) != sum(r["kind"] == "project" for r in rows):
        raise ValueError("missing releases or roots")


def materialize(destination):
    raw = subprocess.check_output(["node", HERE / "wheel-plans.mjs"])
    rows = [json.loads(line) for line in raw.splitlines()]
    validate(rows)
    destination.mkdir(parents=True)
    wheels = destination / "wheels"
    wheels.mkdir()
    links = defaultdict(list)
    for row in rows:
        if row["kind"] == "project":
            path = destination / "projects" / row["tag"]
            path.mkdir(parents=True)
            (path / "pyproject.toml").write_bytes(row["project"].encode())
            (path / "seed.toml").write_bytes(row["seed"].encode())
            (path / "locked.json").write_bytes(json.dumps(row["locked"]).encode())
            continue
        name = row["name"]
        meta = row["metadata"].encode()
        filename, data = make_wheel(name, row["version"], meta)
        (wheels / filename).write_bytes(data)
        (wheels / (filename + ".metadata")).write_bytes(meta)
        python = html.escape(row["requiresPython"])
        links[name].append(
            f'<a href="../../wheels/{filename}#sha256={sha(data)}" '
            f'data-requires-python="{python}" '
            f'data-core-metadata="sha256={sha(meta)}">{filename}</a>'
        )
    links[""] = [f'<a href="{name}/">{name}</a>' for name in sorted(links)]
    for name, entries in links.items():
        page = "<!DOCTYPE html>\n" + "\n".join(entries) + "\n"
        folder = destination / "simple" / name
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "index.html").write_bytes(page.encode())
    manifest = destination / "SHA256SUMS"
    sums = (
        f"{sha(p.read_bytes())}  {p.relative_to(destination).as_posix()}\n"
        for p in sorted(destination.rglob("*")) if p.is_file()
    )
    manifest.write_bytes("".join(sums).encode())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path)
    materialize(parser.parse_args().destination)
