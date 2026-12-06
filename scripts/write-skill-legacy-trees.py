#!/usr/bin/env python3
"""Write the table of BAAM skill trees released before the BAAM marker existed.

Before 2026-11-22 the skills BAAM published carried no `metadata.version` and
no `metadata.origin` in their SKILL.md front matter (the marker the update
engine reads, docs/extensions/skill-updates.md). A copy installed from one of
those releases therefore cannot be recognised by its marker, and without a
receipt it would never be updated. This script lists every committed state of
every BAAM skill folder in the biorouter-skills history whose SKILL.md files
carry no marker, and records the digest of its file tree, computed exactly as
`receipt::tree_digest` computes it from a folder on disk. A folder whose tree
digest is in this table is byte for byte a BAAM release from before the
marker, which is the positive evidence the engine needs to adopt it.

The set is closed: every release since 2026-11-22 carries the marker, so this
table never needs a new row. It is generated once, checked in, and embedded in
the binary (`crates/biorouter/src/agents/skill_package/legacy_trees.json`).

Usage:
    scripts/write-skill-legacy-trees.py <biorouter-skills checkout> \
        landing/declarations.json \
        crates/biorouter/src/agents/skill_package/legacy_trees.json

The checkout is only read (`git ls-tree`, `git cat-file`), never changed.
"""

import hashlib
import json
import re
import subprocess
import sys
import unicodedata

RECEIPT_FILE = ".biorouter-receipt.json"
PACKAGE_RECORD_FILE = "biorouter-package.json"


def git(repo, *args, data=None):
    return subprocess.run(
        ["git", "-C", repo, *args],
        input=data,
        capture_output=True,
        check=True,
    ).stdout


def is_receipt_name(segment):
    return unicodedata.normalize("NFKC", segment).lower() == RECEIPT_FILE


def is_untracked(path):
    """`receipt::is_untracked`: the receipt in any spelling, the package record."""
    return is_receipt_name(path.rsplit("/", 1)[-1]) or path == PACKAGE_RECORD_FILE


def is_tool_made(path):
    """`receipt::is_tool_made`: files tools write on their own."""
    leaf = path.rsplit("/", 1)[-1]
    return (
        leaf == ".DS_Store"
        or leaf.startswith("._")
        or leaf.lower() == "thumbs.db"
        or leaf.lower() == "desktop.ini"
        or leaf.endswith(".pyc")
        or any(s in ("__pycache__", ".ipynb_checkpoints") for s in path.split("/"))
        or leaf.startswith(".br-receipt-")
    )


def tree_digest(files):
    """`receipt::tree_digest`: SHA-256 over `<path>\\t<sha256>\\n`, paths sorted."""
    h = hashlib.sha256()
    for path in sorted(files):
        h.update(f"{path}\t{files[path]}\n".encode("utf-8"))
    return h.hexdigest()


FRONT = re.compile(r"\A---\r?\n(.*?)\r?\n---", re.S)


def has_marker(text):
    """A SKILL.md whose front matter names both `metadata.version` and
    `metadata.origin` is marked; the engine's own reader decides the rest."""
    match = FRONT.match(text)
    if not match:
        return False
    front = match.group(1)
    in_metadata = False
    keys = set()
    for line in front.splitlines():
        if re.match(r"^metadata:\s*$", line):
            in_metadata = True
            continue
        if in_metadata:
            if line and not line[0].isspace():
                in_metadata = False
                continue
            key = re.match(r"^\s+([A-Za-z_]+):", line)
            if key:
                keys.add(key.group(1))
    return {"version", "origin"} <= keys


def main():
    if len(sys.argv) != 4:
        print(__doc__, file=sys.stderr)
        return 2
    repo, declarations_path, out_path = sys.argv[1:]
    declarations = json.load(open(declarations_path, encoding="utf-8"))
    skills = declarations["skills"]

    commits = git(repo, "rev-list", "--all").decode().split()
    blob_digest = {}
    trees = {}

    def digest_of(blobs):
        missing = [b for b in blobs if b not in blob_digest]
        if missing:
            out = git(repo, "cat-file", "--batch", data="".join(f"{b}\n" for b in missing).encode())
            at = 0
            for blob in missing:
                header_end = out.index(b"\n", at)
                header = out[at:header_end].decode().split()
                size = int(header[2])
                start = header_end + 1
                blob_digest[blob] = hashlib.sha256(out[start : start + size]).hexdigest()
                at = start + size + 1
        return {b: blob_digest[b] for b in blobs}

    # Each skill folder's tree object, deduplicated across commits: a folder
    # that did not change between two commits has the same tree id.
    subtrees = {}
    for commit in commits:
        for parent in ("", "bio-skills/"):
            try:
                where = [parent] if parent else []
                listing = git(repo, "ls-tree", "-z", commit, *where).split(b"\0")
            except subprocess.CalledProcessError:
                continue
            for raw in listing:
                if not raw:
                    continue
                meta, path = raw.split(b"\t", 1)
                _, kind, oid = meta.decode().split()
                name = path.decode("utf-8")[len(parent) :]
                if kind == "tree" and name in skills:
                    subtrees.setdefault(name, set()).add(oid)

    for skill_id, oids in sorted(subtrees.items()):
        row = skills[skill_id]
        for oid in sorted(oids):
            entries = []
            for raw in git(repo, "ls-tree", "-r", "-z", oid).split(b"\0"):
                if not raw:
                    continue
                meta, path = raw.split(b"\t", 1)
                mode, kind, blob = meta.decode().split()
                entries.append((mode, kind, blob, path.decode("utf-8")))
            if any(m == "120000" for (m, _, _, _) in entries):
                continue  # the engine never adopts a folder holding a link
            files = {
                p: b
                for (_, k, b, p) in entries
                if k == "blob" and not is_untracked(p) and not is_tool_made(p)
            }
            if row["kind"] == "skill":
                if "SKILL.md" not in files or any(p.endswith("/SKILL.md") for p in files):
                    continue  # not the single-skill shape
                skill_files = ["SKILL.md"]
            else:
                skill_files = [p for p in files if p.count("/") == 1 and p.endswith("/SKILL.md")]
                if not skill_files:
                    continue
            texts = [
                git(repo, "cat-file", "blob", files[p]).decode("utf-8", "replace")
                for p in skill_files
            ]
            if any(has_marker(t) for t in texts):
                continue
            digests = digest_of(sorted(set(files.values())))
            tree = {p: digests[b] for p, b in files.items()}
            trees.setdefault(skill_id, set()).add(tree_digest(tree))

    table = {
        "format": 1,
        "about": (
            "Tree digests (receipt::tree_digest) of every committed BAAM skill folder "
            "state without the BAAM marker, from the biorouter-skills history. Written by "
            "scripts/write-skill-legacy-trees.py; a closed set, never extended."
        ),
        "trees": {k: sorted(v) for k, v in sorted(trees.items())},
    }
    with open(out_path, "w", encoding="utf-8") as out:
        json.dump(table, out, indent=1, sort_keys=False)
        out.write("\n")
    total = sum(len(v) for v in trees.values())
    print(f"{len(trees)} skills, {total} trees", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
