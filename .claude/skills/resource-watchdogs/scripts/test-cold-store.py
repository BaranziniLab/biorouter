#!/usr/bin/env python3
"""Self-test for cold-store.py: two source shapes that once broke it must archive, verify, lose
their source and restore, and an archive that fails verification must leave its source alone, all
inside a temporary folder.

1. Sources whose names start with "-" (a folder "-x" and a file "-y.txt"): tar read the name as
   its own flags ("tar: Invalid replacement flag -").
2. A tar listing that holds a file name that is not UTF-8: decoding `tar -tf` crashed. APFS
   refuses such names, and both bsdtar and GNU tar escape them in a C locale, so a tar shim on
   PATH writes one into the `tar -tf` output. Where the filesystem accepts a real non-UTF-8 name
   (Linux), the source holds one too.
3. Negative controls for the verify step: a tar shim drops one line from the `tar -tf` listing,
   and another lists everything but exits non-zero. Each source must survive unchanged, the exit
   code must be 1, and no .partial file, archive or manifest line may be left.

Archives go to the temporary folder (--allow-any-dest); nothing outside it is touched.

usage: python3 -I test-cold-store.py [--keep] [--script PATH]
  --keep     leave the temporary folder for a look
  --script   test another copy of cold-store.py (point it at an unfixed copy to see checks fail)
"""
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
MARK = b"NOT-UTF8"
BAD = b"NOT-\xff-UTF8"

# Runs the real tar, and changes only a listing (`tar -tf`), by MODE:
#   nonutf8  rewrites MARK in each name to bytes that are not UTF-8
#   drop     leaves out the last line, so the archive seems to hold one entry fewer
#   fail     writes the whole listing but exits 2, as a tar that hit a read error would
SHIM = """import os, subprocess, sys
REAL = {real!r}
MODE = {mode!r}
args = sys.argv[1:]
if args[:1] == ["-tf"]:
    r = subprocess.run([REAL] + args, capture_output=True)
    out, rc = r.stdout, r.returncode
    if MODE == "nonutf8":
        out = out.replace({mark!r}, {bad!r})
    elif MODE == "drop":
        lines = out.splitlines(keepends=True)
        out = b"".join(lines[:-1])
    elif MODE == "fail":
        rc = 2
    sys.stdout.buffer.write(out)
    sys.stderr.buffer.write(r.stderr)
    sys.exit(rc)
os.execv(REAL, [REAL] + args)
"""


def write(path, data):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(data)


def tree(path):
    """Relative path -> bytes (None for a folder), to compare a restore with its source."""
    if not os.path.isdir(path):
        with open(path, "rb") as f:
            return {".": f.read()}
    out = {}
    for root, dirs, files in os.walk(path):
        for d in dirs:
            out[os.path.relpath(os.path.join(root, d), path)] = None
        for name in files:
            full = os.path.join(root, name)
            with open(full, "rb") as f:
                out[os.path.relpath(full, path)] = f.read()
    return out


def cold_store(script, srcs, dest, env=None):
    cmd = [sys.executable, "-I", script] + srcs + ["--dest-root", dest, "--allow-any-dest",
                                                   "--min-idle-min", "0", "--remove-source",
                                                   "--note", "test-cold-store"]
    r = subprocess.run(cmd, capture_output=True, timeout=600, env=env)
    return r.returncode, (r.stdout + r.stderr).decode("utf-8", "replace")


def records(manifest):
    if not os.path.exists(manifest):
        return {}
    with open(manifest) as m:
        return {r["source"]: r for r in map(json.loads, m)}


def sha256(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def tar_shim(bin_dir, real_tar, mode):
    """A folder whose `tar` is the shim in MODE, and an environment that puts it first on PATH."""
    os.makedirs(bin_dir)
    shim = os.path.join(bin_dir, "tar-shim.py")
    write(shim, SHIM.format(real=real_tar, mode=mode, mark=MARK, bad=BAD).encode())
    wrapper = os.path.join(bin_dir, "tar")
    write(wrapper, f'#!/bin/sh\nexec "{sys.executable}" -I "{shim}" "$@"\n'.encode())
    os.chmod(wrapper, 0o755)
    return wrapper, dict(os.environ, PATH=bin_dir + os.pathsep + os.environ.get("PATH", ""))


def read_bytes(path):
    if not os.path.exists(path):
        return None
    with open(path, "rb") as f:
        return f.read()


def main(argv):
    keep = "--keep" in argv
    script = (os.path.abspath(argv[argv.index("--script") + 1]) if "--script" in argv
              else os.path.join(HERE, "cold-store.py"))
    real_tar = shutil.which("tar")
    assert real_tar, "no tar on PATH"
    root = os.path.realpath(tempfile.mkdtemp(prefix="cold-store-test-"))
    failures = []

    def check(name, cond):
        print(f"{'ok  ' if cond else 'FAIL'} {name}")
        if not cond:
            failures.append(name)

    def archived_and_restores(label, src, before, rc, manifest, entries):
        rec = records(manifest).get(src)
        check(f"{label}: cold-store exits 0", rc == 0)
        check(f"{label}: manifest records {entries} entries", rec is not None and rec["entries"] == entries)
        check(f"{label}: source removed after the checks", not os.path.lexists(src))
        if rec is None or not os.path.exists(rec["archive"]):
            check(f"{label}: archive exists", False)
            return
        check(f"{label}: manifest sha256 matches the archive", sha256(rec["archive"]) == rec["archive_sha256"])
        restore = tempfile.mkdtemp(dir=root, prefix="restore-")
        r = subprocess.run([real_tar, "-xf", rec["archive"], "-C", restore], capture_output=True)
        back = os.path.join(restore, os.path.basename(src))
        check(f"{label}: archive restores to the same tree",
              r.returncode == 0 and os.path.lexists(back) and tree(back) == before)

    try:
        dest = os.path.join(root, "dest")
        manifest = os.path.join(dest, "MANIFEST.jsonl")

        # 1. Names that start with "-".
        folder = os.path.join(root, "src1", "-x")
        write(os.path.join(folder, "a.txt"), b"alpha\n")
        write(os.path.join(folder, "sub", "b.txt"), b"beta\n")
        single = os.path.join(root, "src1", "-y.txt")
        write(single, b"gamma\n")
        before_folder, before_single = tree(folder), tree(single)
        rc, out = cold_store(script, [folder, single], dest)
        print(out.rstrip())
        archived_and_restores("folder named -x", folder, before_folder, rc, manifest, 4)
        archived_and_restores("file named -y.txt", single, before_single, rc, manifest, 1)

        # 2. A listing with a file name that is not UTF-8.
        wrapper, env = tar_shim(os.path.join(root, "bin-nonutf8"), real_tar, "nonutf8")

        names = os.path.join(root, "src2", "names")
        write(os.path.join(names, MARK.decode() + ".txt"), b"delta\n")
        write(os.path.join(names, "plain.txt"), b"epsilon\n")
        try:
            write(os.path.join(os.fsencode(names), b"real-\xff.txt"), b"zeta\n")
            print("this filesystem accepts a real non-UTF-8 name; the source holds one")
        except OSError:
            print("this filesystem refuses non-UTF-8 names; the tar shim alone supplies one")

        # The shim must really put bytes that are not UTF-8 into a listing, or case 2 tests nothing.
        probe = os.path.join(root, "probe.tar")
        subprocess.run([wrapper, "-cf", probe, "-C", os.path.dirname(names), "names"], check=True)
        listing = subprocess.run([wrapper, "-tf", probe], capture_output=True, check=True).stdout
        os.remove(probe)
        try:
            listing.decode("utf-8")
            shim_works = False
        except UnicodeDecodeError:
            shim_works = True
        check("tar shim lists a name that is not UTF-8", shim_works)

        before_names = tree(names)
        entries = 1 + len(before_names)
        rc, out = cold_store(script, [names], dest, env=env)
        print(out.rstrip())
        archived_and_restores("non-UTF-8 name in the listing", names, before_names, rc, manifest, entries)
        check("no .partial archive left behind",
              not [n for n in os.listdir(dest) if n.endswith(".partial")])

        # 3. Negative controls: verification fails, so every source must stay where it was.
        for mode, what in (("drop", "the listing misses one entry"), ("fail", "tar -tf exits non-zero")):
            wrapper, env = tar_shim(os.path.join(root, "bin-" + mode), real_tar, mode)
            base = os.path.join(root, "src3-" + mode)
            folder = os.path.join(base, "dir")
            write(os.path.join(folder, "a.txt"), b"eta\n")
            write(os.path.join(folder, "sub", "b.txt"), b"theta\n")
            single = os.path.join(base, "file.txt")
            write(single, b"iota\n")

            # The shim must really spoil the verify step, or this case tests nothing.
            probe = os.path.join(root, "probe.tar")
            subprocess.run([real_tar, "-cf", probe, "-C", base, "dir"], check=True)
            real = subprocess.run([real_tar, "-tf", probe], capture_output=True, check=True).stdout
            shimmed = subprocess.run([wrapper, "-tf", probe], capture_output=True)
            os.remove(probe)
            spoiled = (len(shimmed.stdout.splitlines()) == len(real.splitlines()) - 1 if mode == "drop"
                       else shimmed.returncode != 0 and shimmed.stdout == real)
            check(f"tar shim ({mode}): {what}", spoiled)

            sources = {folder: tree(folder), single: tree(single)}
            dest_before = sorted(os.listdir(dest))
            manifest_before = read_bytes(manifest)
            rc, out = cold_store(script, list(sources), dest, env=env)
            print(out.rstrip())
            label = f"verify fails ({what})"
            check(f"{label}: cold-store exits 1", rc == 1)
            for src, before in sources.items():
                name = os.path.basename(src)
                check(f"{label}: {name} kept unchanged",
                      os.path.lexists(src) and tree(src) == before)
                check(f"{label}: {name} has no manifest line", src not in records(manifest))
            check(f"{label}: manifest unchanged", read_bytes(manifest) == manifest_before)
            check(f"{label}: no archive or .partial file left",
                  sorted(os.listdir(dest)) == dest_before)
    finally:
        if keep:
            print(f"left {root}")
        else:
            subprocess.run(["chmod", "-R", "u+w", root], capture_output=True)
            shutil.rmtree(root, ignore_errors=True)
    print(f"\n{len(failures)} failed" if failures else "\nall checks passed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
