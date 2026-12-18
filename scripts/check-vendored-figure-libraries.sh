#!/usr/bin/env bash
# The vendored figure libraries (Vega, Vega-Lite, the expression interpreter, the tooltip and the
# whole Plotly package) must match pin.json in both directions and survive a fresh checkout on any
# platform unchanged. Nothing is fetched at build or run time: these files are the only copies the
# build and the figure worker read.
#
# Usage:
#   scripts/check-vendored-figure-libraries.sh               verify (CI `guards`)
#   scripts/check-vendored-figure-libraries.sh --self-test   prove the check fails when it must
#
# The tree is written by `node scripts/vendor-figure-libraries.mjs --vendor <empty folder>`, the
# only step that reaches the npm registry. That script's --check-derived mode re-derives the three
# derived files with the repository's pinned esbuild (CI `Static checks`); this one needs no Node.
#
# What "verify" checks, and why each one exists:
#   1. pin.json is a JSON object with every field: per package its name, exact version, registry
#      tarball address, npm integrity (SHA-512), licence, licence file and files; per derived file
#      its source, the source's SHA-256, the esbuild version and the exact arguments. A pin that
#      parses to `null` or a list is refused by name, or it would skip every check that reads it.
#   2. Every file under figure/lib is listed with its size and SHA-256, and every listed file is
#      there: an unrecorded file is refused as loudly as an edited or missing one, because it would
#      be shipped bytes nobody reviewed.
#   3. A package kept whole (Plotly) holds exactly the tarball's file list, each at its own path.
#   4. Each package keeps its own licence file, and its package.json names the pinned name and
#      version.
#   5. A derived file names a source that is a pinned published file, with that file's SHA-256.
#   6. No file is gitignored (it would verify here and never reach a fresh clone), a symbolic
#      link, or subject to end-of-line conversion (`-text` in .gitattributes: a Windows checkout
#      would rewrite bytes nobody edited, and the hashes would fail on a clean tree).
#
# Python 3 is the only requirement beyond git; the program below uses the standard library alone.
set -euo pipefail
cd "$(dirname "$0")/.."
exec python3 -I - "$@" <<'PY'
import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path.cwd()
SCRIPT_REL = "scripts/check-vendored-figure-libraries.sh"
LIB_REL = "crates/biorouter-mcp/src/autovisualiser/figure/lib"
LIB = ROOT / LIB_REL
PIN = LIB / "pin.json"
SCHEMA = 1
REGISTRY = "https://registry.npmjs.org"
NAME = re.compile(r"(@[a-z0-9][a-z0-9._-]*/)?[a-z0-9][a-z0-9._-]*")
VERSION = re.compile(r"\d+\.\d+\.\d+")
INTEGRITY = re.compile(r"sha512-[A-Za-z0-9+/]{86}==")
SHA256 = re.compile(r"[0-9a-f]{64}")


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def safe_rel(rel):
    return (
        isinstance(rel, str)
        and rel != ""
        and "\\" not in rel
        and not rel.startswith("/")
        and all(part not in ("", ".", "..") for part in rel.split("/"))
    )


def walk(base):
    """(files, links): every regular file under base as {rel: {size, sha256}}, and every
    symbolic link, without following any."""
    files, links = {}, []
    if not base.is_dir():
        return files, links
    for dirpath, dirnames, filenames in os.walk(base, followlinks=False):
        here = Path(dirpath)
        for name in list(dirnames):
            if (here / name).is_symlink():
                links.append(str((here / name).relative_to(base)).replace(os.sep, "/"))
        for name in filenames:
            path = here / name
            rel = str(path.relative_to(base)).replace(os.sep, "/")
            if path.is_symlink():
                links.append(rel)
                continue
            data = path.read_bytes()
            files[rel] = {"size": len(data), "sha256": sha256(data)}
    return files, sorted(links)


def load_pin(problems):
    try:
        pin = json.loads(PIN.read_text(encoding="utf-8"))
    except FileNotFoundError:
        problems.append(f"pin.json is missing: {LIB_REL}/pin.json")
        return None
    except (ValueError, UnicodeDecodeError) as error:
        problems.append(f"pin.json is not valid JSON: {error}")
        return None
    if not isinstance(pin, dict):
        problems.append("pin.json must be a JSON object")
        return None
    return pin


def file_entry_problems(where, entry, prefix):
    problems = []
    if not isinstance(entry, dict):
        return [f"{where}: every file must be an object"]
    path = entry.get("path")
    if not (safe_rel(path) and path.startswith(prefix)):
        problems.append(f"{where}: `path` {path!r} must be a plain relative path under {prefix}")
    if not (isinstance(entry.get("size"), int) and not isinstance(entry.get("size"), bool) and entry["size"] >= 0):
        problems.append(f"{where}: {path}: `size` must be a whole number of bytes")
    if not (isinstance(entry.get("sha256"), str) and SHA256.fullmatch(entry["sha256"])):
        problems.append(f"{where}: {path}: `sha256` must be 64 lowercase hex digits")
    return problems


def pin_problems(pin):
    """Shape and cross references inside pin.json. Returns (problems, recorded files by path,
    package names)."""
    problems = []
    recorded = {}
    names = []
    if pin.get("schema_version") != SCHEMA:
        problems.append(f"pin.json: unsupported schema_version {pin.get('schema_version')!r}")
    if pin.get("registry") != REGISTRY:
        problems.append(f"pin.json: `registry` must be {REGISTRY}")
    packages = pin.get("packages")
    if not (isinstance(packages, list) and packages):
        problems.append("pin.json: `packages` must be a non-empty list")
        packages = []
    for index, package in enumerate(packages):
        where = f"pin.json packages[{index}]"
        if not isinstance(package, dict):
            problems.append(f"{where} must be an object")
            continue
        name = package.get("name")
        if not (isinstance(name, str) and NAME.fullmatch(name)):
            problems.append(f"{where}: `name` must be an npm package name")
            continue
        where = f"pin.json {name}"
        if name in names:
            problems.append(f"{where} is pinned twice")
        names.append(name)
        version = package.get("version")
        if not (isinstance(version, str) and VERSION.fullmatch(version)):
            problems.append(f"{where}: `version` must be an exact MAJOR.MINOR.PATCH version")
        expected = f"{REGISTRY}/{name}/-/{name.split('/')[-1]}-{version}.tgz"
        if package.get("tarball") != expected:
            problems.append(f"{where}: `tarball` must be the registry's address for that version, {expected}")
        if not (isinstance(package.get("integrity"), str) and INTEGRITY.fullmatch(package["integrity"])):
            problems.append(f"{where}: `integrity` must be the npm integrity, sha512-<base64>")
        if not (isinstance(package.get("license"), str) and package["license"].strip()):
            problems.append(f"{where}: `license` must name the package's licence")
        whole = package.get("whole_package")
        if not isinstance(whole, bool):
            problems.append(f"{where}: `whole_package` must be true or false")
        files = package.get("files")
        if not (isinstance(files, list) and files):
            problems.append(f"{where}: `files` must be a non-empty list")
            files = []
        own = {}
        for entry in files:
            entry_problems = file_entry_problems(where, entry, f"{name}/")
            problems += entry_problems
            if entry_problems:
                continue
            if not safe_rel(entry.get("from")):
                problems.append(f"{where}: {entry['path']}: `from` must be the file's plain relative path in the tarball")
                continue
            if entry["path"] in recorded or entry["path"] in own:
                problems.append(f"pin.json lists {entry['path']} twice")
            own[entry["path"]] = entry
        recorded.update(own)
        licence = package.get("license_file")
        if not (isinstance(licence, str) and licence in own):
            problems.append(f"{where}: `license_file` must name the package's own licence file among its files; each package keeps its licence")
        manifest = f"{name}/package.json"
        if manifest not in own:
            problems.append(f"{where}: {manifest} must be among its files")
        if whole is True:
            listing = package.get("tarball_files")
            if not (isinstance(listing, list) and listing and all(safe_rel(p) for p in listing)):
                problems.append(f"{where}: a package kept whole must record `tarball_files`, the tarball's file list")
            else:
                kept = sorted(entry["from"] for entry in own.values())
                if kept != sorted(listing) or any(entry["path"] != f"{name}/{entry['from']}" for entry in own.values()):
                    problems.append(
                        f"{where} is kept whole, so its folder must hold exactly the tarball's files at their own paths; "
                        f"the tarball has {sorted(listing)}, the pin keeps {kept}"
                    )
    derived = pin.get("derived")
    if not isinstance(derived, list):
        problems.append("pin.json: `derived` must be a list")
        derived = []
    published = dict(recorded)
    for index, entry in enumerate(derived):
        where = f"pin.json derived[{index}]"
        if not isinstance(entry, dict):
            problems.append(f"{where} must be an object")
            continue
        package = entry.get("path", "").split("/")[0] if isinstance(entry.get("path"), str) else ""
        entry_problems = file_entry_problems(where, entry, f"{package}/" if package in names else "<a pinned package>/")
        problems += entry_problems
        if entry_problems:
            continue
        if entry["path"] in recorded:
            problems.append(f"pin.json lists {entry['path']} twice")
        source = entry.get("source")
        if source not in published:
            problems.append(f"{where}: {entry['path']}: `source` must be one of the pinned published files")
        elif entry.get("source_sha256") != published[source]["sha256"]:
            problems.append(f"{where}: {entry['path']}: `source_sha256` is not the SHA-256 pinned for its source {source}")
        if not (isinstance(entry.get("esbuild"), str) and VERSION.fullmatch(entry["esbuild"])):
            problems.append(f"{where}: {entry['path']}: `esbuild` must be the esbuild version it was derived with")
        if not (isinstance(entry.get("arguments"), dict) and entry["arguments"]):
            problems.append(f"{where}: {entry['path']}: `arguments` must record esbuild's exact arguments")
        recorded[entry["path"]] = entry
    return problems, recorded, names


def git(args, paths=None):
    payload = None if paths is None else ("\0".join(paths) + "\0").encode()
    return subprocess.run(["git", *args], input=payload, capture_output=True, cwd=ROOT)


def nul_fields(output):
    fields = output.decode("utf-8", errors="replace").split("\0")
    if fields and fields[-1] == "":
        fields.pop()
    return fields


def git_problems(files):
    probe = git(["rev-parse", "--is-inside-work-tree"])
    if probe.returncode != 0 or probe.stdout.strip() != b"true":
        return [f"{ROOT} is not a git work tree; the committable checks need git"]
    problems = []
    every = [f"{LIB_REL}/{rel}" for rel in sorted(files)]
    if not every:
        return problems
    ignored = git(["check-ignore", "-z", "--stdin", "--no-index"], every)
    if ignored.returncode not in (0, 1):
        problems.append("git check-ignore failed: " + ignored.stderr.decode(errors="replace").strip())
    elif nul_fields(ignored.stdout):
        hits = nul_fields(ignored.stdout)
        problems.append(
            f"{len(hits)} vendored file(s) are matched by an ignore rule (ignored), so they would never "
            "reach a fresh clone:\n    " + "\n    ".join(hits[:20])
        )
    attrs = git(["check-attr", "-z", "--stdin", "text"], every)
    if attrs.returncode != 0:
        problems.append("git check-attr failed: " + attrs.stderr.decode(errors="replace").strip())
    else:
        fields = nul_fields(attrs.stdout)
        unpinned = [
            f"{fields[i]} (text: {fields[i + 2]})"
            for i in range(0, len(fields) - 2, 3)
            if fields[i + 2] != "unset"
        ]
        if unpinned:
            problems.append(
                f"{len(unpinned)} file(s) are not exempt from end-of-line conversion, so a Windows checkout "
                f"would rewrite them; .gitattributes needs `{LIB_REL}/** -text`:\n    " + "\n    ".join(unpinned[:20])
            )
    return problems


def manifest_problems(files, recorded, names, pin):
    problems = []
    for package in pin.get("packages") or []:
        if not isinstance(package, dict) or not isinstance(package.get("name"), str):
            continue
        rel = f"{package['name']}/package.json"
        if rel not in files:
            continue
        try:
            manifest = json.loads((LIB / rel).read_text(encoding="utf-8"))
        except (ValueError, UnicodeDecodeError):
            problems.append(f"{rel} is not valid JSON")
            continue
        if not isinstance(manifest, dict) or manifest.get("name") != package["name"] or manifest.get("version") != package.get("version"):
            problems.append(
                f"{rel} names {manifest.get('name') if isinstance(manifest, dict) else None!r} "
                f"{manifest.get('version') if isinstance(manifest, dict) else None!r}, "
                f"but pin.json pins {package['name']} {package.get('version')}"
            )
    return problems


def verify():
    problems = []
    if not LIB.is_dir():
        return [f"the vendored figure libraries are missing: {LIB_REL}"], {}, None
    pin = load_pin(problems)
    files, links = walk(LIB)
    files.pop("pin.json", None)
    if pin is not None:
        shape, recorded, names = pin_problems(pin)
        problems += shape
        missing = sorted(set(recorded) - set(files))
        extra = sorted(set(files) - set(recorded))
        changed = sorted(
            rel for rel in set(recorded) & set(files)
            if recorded[rel].get("size") != files[rel]["size"] or recorded[rel].get("sha256") != files[rel]["sha256"]
        )
        if missing:
            problems.append(f"{len(missing)} file(s) listed in pin.json but missing:\n    " + "\n    ".join(missing[:20]))
        if extra:
            problems.append(f"{len(extra)} file(s) present but unrecorded in pin.json:\n    " + "\n    ".join(extra[:20]))
        if changed:
            problems.append(f"{len(changed)} file(s) differ from pin.json (changed):\n    " + "\n    ".join(changed[:20]))
        unknown = sorted(
            entry.name for entry in LIB.iterdir()
            if entry.name != "pin.json" and entry.name.split("/")[0] not in {n.split("/")[0] for n in names}
        )
        if unknown:
            problems.append(f"unexpected entries in {LIB_REL}/ (each folder is a pinned package): " + ", ".join(unknown))
        problems += manifest_problems(files, recorded, names, pin)
    if links:
        problems.append("symlinks under figure/lib (the vendored tree holds regular files only):\n    " + "\n    ".join(links[:20]))
    problems += git_problems(list(files) + ["pin.json"])
    return problems, files, pin


def report(problems, files, pin):
    if problems:
        print(f"{len(problems)} problem(s) with the vendored figure libraries ({LIB_REL}):\n", file=sys.stderr)
        for problem in problems:
            print(f"::error::{problem}\n", file=sys.stderr)
        return 1
    total = sum(f["size"] for f in files.values())
    pinned = ", ".join(f"{p['name']} {p['version']}" for p in pin["packages"])
    print(
        f"vendored figure libraries OK: {len(files)} files, {total} B ({pinned}; "
        f"{len(pin['derived'])} derived); committable and EOL pinned"
    )
    return 0


def self_test():
    """Each case copies the real vendored tree into a scratch git repository, breaks one thing,
    and runs this script there. The untouched copy must pass and every broken one must fail for
    its own reason (the expected words must appear in the output)."""
    sandbox = Path(tempfile.mkdtemp(prefix="figure-lib-selftest-"))
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(HOME=str(sandbox / "home"), XDG_CONFIG_HOME=str(sandbox / "xdg"), GIT_CONFIG_NOSYSTEM="1")
    pristine = sandbox / "pristine"
    for rel in (SCRIPT_REL, ".gitattributes", ".gitignore"):
        (pristine / rel).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / rel, pristine / rel)
    shutil.copytree(LIB, pristine / LIB_REL, symlinks=True)
    pin = json.loads(PIN.read_text(encoding="utf-8"))
    whole = next(p for p in pin["packages"] if p["whole_package"])
    partial = next(p for p in pin["packages"] if not p["whole_package"])
    derived = pin["derived"][0]

    def lib(repo, rel):
        return repo / LIB_REL / rel

    def edit_pin(change):
        def mutate(repo):
            path = lib(repo, "pin.json")
            data = json.loads(path.read_text(encoding="utf-8"))
            change(data)
            path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
        return mutate

    def package_in(data, name):
        return next(p for p in data["packages"] if p["name"] == name)

    def overwrite(rel, text):
        def mutate(repo):
            lib(repo, rel).write_text(text, encoding="utf-8")
        return mutate

    def same_size_edit(repo):
        path = lib(repo, derived["path"])
        data = bytearray(path.read_bytes())
        data[0] = ord("/") if data[0] != ord("/") else ord("#")
        path.write_bytes(bytes(data))

    def extra(repo):
        lib(repo, f"{partial['name']}/build/unreviewed.js").parent.mkdir(parents=True, exist_ok=True)
        lib(repo, f"{partial['name']}/build/unreviewed.js").write_text("var unreviewed;\n")

    def blessed_extra_in_whole(repo):
        # An extra file in the package kept whole, with a pin record that matches it: the hashes
        # agree, but it is not in the tarball's file list.
        data = b"extra\n"
        lib(repo, f"{whole['name']}/extra.js").write_bytes(data)
        edit_pin(lambda p: package_in(p, whole["name"])["files"].append(
            {"path": f"{whole['name']}/extra.js", "from": "extra.js", "size": len(data), "sha256": sha256(data)}
        ))(repo)

    def licence_gone(repo):
        lib(repo, partial["license_file"]).unlink()
        edit_pin(lambda p: package_in(p, partial["name"]).update(
            files=[f for f in package_in(p, partial["name"])["files"] if f["path"] != partial["license_file"]]
        ))(repo)

    def manifest_disagrees(repo):
        def change(p):
            package = package_in(p, partial["name"])
            package["version"] = "0.0.1"
            package["tarball"] = f"{REGISTRY}/{partial['name']}/-/{partial['name']}-0.0.1.tgz"
        edit_pin(change)(repo)

    def ignored(repo):
        with open(repo / ".gitignore", "a") as handle:
            handle.write("\n*.min.js\n")

    def eol_unpinned(repo):
        path = repo / ".gitattributes"
        lines = path.read_text().splitlines(keepends=True)
        path.write_text("".join(l for l in lines if not l.startswith(LIB_REL)))

    def symlink(repo):
        os.symlink("vega.js", lib(repo, f"{partial['name']}/build/linked.js"))

    def stray_folder(repo):
        lib(repo, "unpinned-package").mkdir()
        lib(repo, "unpinned-package/index.js").write_text("var x;\n")
        edit_pin(lambda p: None)(repo)

    cases = [
        ("the vendored tree as committed passes", lambda repo: None, None),
        ("an edit that keeps the size fails", same_size_edit, "changed"),
        ("an appended byte fails", lambda repo: open(lib(repo, whole["license_file"]), "ab").write(b"\n"), "changed"),
        ("a missing file fails", lambda repo: lib(repo, derived["path"]).unlink(), "missing"),
        ("an extra file fails", extra, "unrecorded"),
        ("an extra file in the package kept whole, recorded in the pin, fails", blessed_extra_in_whole, "kept whole"),
        ("a package without its licence fails", licence_gone, "licence"),
        ("a package.json that is not the pinned version fails", manifest_disagrees, "but pin.json pins"),
        ("pin.json replaced by null fails", overwrite("pin.json", "null\n"), "JSON object"),
        ("pin.json replaced by [] fails", overwrite("pin.json", "[]\n"), "JSON object"),
        ("an integrity that is not SHA-512 fails", edit_pin(lambda p: p["packages"][0].update(integrity="sha1-abc")), "`integrity`"),
        ("a tarball address that is not the registry's fails", edit_pin(lambda p: p["packages"][0].update(tarball="https://example.com/x.tgz")), "`tarball`"),
        ("a version range fails", edit_pin(lambda p: p["packages"][0].update(version="^6.4.3")), "exact"),
        (
            "a derived file naming the wrong source hash fails",
            edit_pin(lambda p: p["derived"][0].update(source_sha256="0" * 64)),
            "source_sha256",
        ),
        (
            "a derived file whose source is not a pinned file fails",
            edit_pin(lambda p: p["derived"][0].update(source="vega-lite/upstream/other.js")),
            "pinned published files",
        ),
        ("a derived file without its esbuild version fails", edit_pin(lambda p: p["derived"][0].pop("esbuild")), "`esbuild`"),
        ("a folder that is not a pinned package fails", stray_folder, "unexpected entries"),
        ("a gitignored file fails", ignored, "ignored"),
        ("a file not pinned against end-of-line conversion fails", eol_unpinned, "end-of-line"),
    ]
    if hasattr(os, "symlink") and os.name != "nt":
        cases.append(("a symlink fails", symlink, "symlink"))

    failures = []
    try:
        for name, mutate, expected in cases:
            repo = sandbox / "repo"
            if repo.exists():
                shutil.rmtree(repo)
            shutil.copytree(pristine, repo, symlinks=True)
            subprocess.run(["git", "init", "-q", str(repo)], env=env, check=True)
            mutate(repo)
            run = subprocess.run(["bash", str(repo / SCRIPT_REL)], env=env, capture_output=True, text=True)
            output = run.stdout + run.stderr
            good = run.returncode == 0 if expected is None else (run.returncode != 0 and expected in output)
            print(f"{'ok  ' if good else 'FAIL'} {name}")
            if not good:
                failures.append((name, run.returncode, output))
    finally:
        shutil.rmtree(sandbox, ignore_errors=True)
    for name, code, output in failures:
        print(f"\n--- {name} (exit {code}) ---\n{output}", file=sys.stderr)
    if failures:
        print(f"\n::error::{len(failures)} of {len(cases)} self test case(s) did not behave as expected", file=sys.stderr)
        return 1
    print(f"check-vendored-figure-libraries self test: {len(cases)} cases behaved as expected")
    return 0


def main():
    parser = argparse.ArgumentParser(prog=SCRIPT_REL, description="Check the vendored figure libraries.")
    parser.add_argument("--self-test", action="store_true", help="prove the check fails when it must")
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    return report(*verify())


sys.exit(main())
PY
