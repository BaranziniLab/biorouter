#!/usr/bin/env python3
"""Park cold folders on the owner-approved external disk as verified tar archives.

For each source: refuse it if anything was written there recently, if a process has a file or
its working directory inside it, or if it holds credential files. Otherwise write ONE tar file
(an exFAT disk wastes a whole cluster per small file, and tar keeps modes and symlinks), list the
archive and compare its entry count with the source, hash the archive by reading it back from the
external disk, and append a line to MANIFEST.jsonl. The source is removed only with
--remove-source, and only after every check passed. Anything that fails a step stays in place.

The credential check refuses a source that holds:
  * a credential file NAME, anywhere: sign-in state (.claude.json and its backups,
    .credentials.json, auth.json, .netrc, .pgpass, .git-credentials, user-action-key.json),
    keychain and keyring stores, live-test env files;
  * a credential file NAME outside a public package or tool cache: env files (.env, .env.*,
    *.env, but not .env.example, .env.sample or .env.template), secrets.yaml, credentials,
    credentials.db, access_tokens.db, SSH keys (id_rsa, id_ed25519, id_ecdsa, id_dsa and their
    .pub), *.pem, *.key, *.p12, *.pfx, *.keystore, .npmrc, .pypirc. A backup of any of these
    (secrets.yaml.bak-20261104, .env.orig, auth.json~) counts too. node_modules, site-packages,
    venvs, crate and Go module sources and tool caches ship such files publicly (certifi's
    cacert.pem, cmake's .pfx templates), so there they are only noted;
  * a JSON, YAML or TOML file (UTF-8 or UTF-16) under 1 MiB in a config, profile, electron, home
    or provider folder or a tool's sign-in folder (.aws, .azure, .kube, .docker, .gnupg, .ssh,
    gcloud, .claude, .codex, .gemini, gh; a cache inside one, such as ~/.aws/sso/cache, is
    scanned too), or named like settings.json, config.yaml, hosts.yml, .mcp.json or
    *credentials*.json, with a key whose NAME looks secret (secret, token, password, passwd,
    api key(s), access key(s), private key(s), session key(s), userActionKey, auth, oauth,
    credential, bearer) and whose value is a non-empty string, or a list holding one
    (tokens: [...]). An environment variable's name in such a list (configured_secrets:
    [OPENAI_API_KEY]) does not count. A key that names or locates a secret (*_name, *_url,
    *_path, *_file, *_env, *_type, *_id and the like) does not count, nor does an empty, null,
    boolean or number value. This scan skips node_modules, target, .git, venvs and caches, and
    package manifests and lockfiles;
  * the same, for the members of a tar or zip archive found in the source.
The refusal lists file paths and key paths only, never a value; a key name that itself looks like
a token (a known prefix, over 40 characters, or switching between lower case, capitals and digits
the way a random string does) is shown as <N-char key>. --scan-only runs this check alone.

usage:
  python3 -I cold-store.py SRC [SRC ...] --dest-root /Volumes/<disk>/biorouter-backup/<campaign>
                           [--remove-source] [--note TEXT] [--min-idle-min 20] [--dry-run]
  python3 -I cold-store.py SRC [SRC ...] --scan-only

Restore: tar -xf <archive> -C <parent folder>   (check the sha256 in MANIFEST.jsonl first)
Exit codes: 0 every source archived (or skipped as already archived, or clean with --scan-only);
1 any source failed; 2 usage error.
"""
import argparse
import hashlib
import json
import os
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import time
import zipfile

try:
    import tomllib  # Python 3.11 and later; the line reader below covers older ones
except ImportError:
    tomllib = None

MIB = 1 << 20

# Sign-in state and personal key stores: refused wherever they sit.
PERSONAL_NAME = re.compile(
    r"^(\.claude\.json.*|\.credentials\.json|auth\.json|[._]netrc|\.pgpass|\.git-credentials|"
    r"user-action-key\.json|.*live-test\.env.*|.+\.keychain(-db)?|.+\.keyring|keyring_pass\.cfg|"
    r"crypted_pass\.cfg)$",
    re.I,
)
# Keys, certificates and env files: refused outside a public package or tool cache.
SECRET_NAME = re.compile(
    r"^(secrets?\.ya?ml|\.env|\.env\.(?!(example|sample|template)$).+|.+\.env|"
    r"id_(rsa|ed25519|ecdsa|dsa)(\.pub)?|.+\.(pem|p12|pfx|key|keystore)|"
    r"credentials(\.(json|toml|ya?ml|db))?|access_tokens\.db|\.npmrc|\.pypirc)$",
    re.I,
)
# A backup copy of a credential file is one too: secrets.yaml.bak-20261104, .env.orig, auth.json~
BACKUP_SUFFIX = re.compile(r"(\.(bak|backup|old|orig|save|prev)([._-].*)?|~)$", re.I)

# Folders whose content is a published package or a tool's download cache.
PUBLIC_DIRS = {"node_modules", "bower_components", "site-packages", "dist-packages", ".venv", "venv",
               ".tox", ".nox", ".rustup", ".npm", ".pnpm-store", ".yarn", ".m2", ".gradle"}
PUBLIC_PAIRS = {(".cargo", "registry"), (".cargo", "git"), ("hermit", "pkg"), ("pkg", "mod")}
# Folders the key-name scan never enters (besides the public ones): build output and VCS data.
SKIP_DIRS = {"target", ".git", ".hg", ".svn"}
# Sign-in folders of command-line tools: always scanned, and a cache inside one (~/.aws/sso/cache
# holds access tokens) is not a public download cache.
CREDENTIAL_DIRS = {".aws", ".azure", ".kube", ".docker", ".gnupg", ".ssh", "gcloud", ".claude",
                   ".codex", ".gemini", "gh", "github-copilot"}
CONFIG_DIR = re.compile(r"config|profile|electron|home|provider", re.I)
CONFIG_FILE = re.compile(r"settings|config|profile|credential|secret|token|auth|hosts|^\.?mcp\.json$", re.I)
STRUCTURED = re.compile(r"\.(json|ya?ml|toml)$", re.I)
# Dependency maps hold package names such as "@auth/core" or "jsonwebtoken", never a secret.
# (Lockfiles that are not JSON, YAML or TOML, such as Cargo.lock, are never read anyway.)
MANIFESTS = {"package.json", "package-lock.json", "npm-shrinkwrap.json", "composer.json",
             "cargo.toml", "pyproject.toml", "pnpm-lock.yaml"}
ARCHIVE = re.compile(r"\.(tar|tgz|tbz2?|txz|tar\.(gz|bz2|xz)|zip)$", re.I)

SECRET_WORDS = {"secret", "secrets", "token", "tokens", "password", "passwords", "passwd",
                "passphrase", "apikey", "apikeys", "auth", "oauth", "oauth2", "authorization",
                "bearer", "credential", "credentials", "creds", "accesskey", "privatekey",
                "sessionkey", "useractionkey"}
# A word ending or starting so is one too (clientsecret, dbpassword, oauthstate); several words
# above are also caught this way and are listed for the reader.
SECRET_ENDS = ("secret", "token", "password", "passwd", "apikey", "credential", "credentials")
SECRET_STARTS = ("secret", "password", "passwd", "credential", "oauth")
# Two words that name a secret together (secret_key needs no pair: "secret" alone is one).
SECRET_PAIRS = {("api", "key"), ("access", "key"), ("private", "key"), ("session", "key"),
                ("action", "key")}
# A parent with one of these names holds secrets under any child name: tokens.github
CONTAINER_WORDS = {"secret", "secrets", "token", "tokens", "password", "passwords", "credential",
                   "credentials", "creds", "apikeys"}
# The last word of a key that names, locates or describes a secret rather than holding it.
DESCRIPTOR_WORDS = {"name", "names", "type", "types", "kind", "url", "uri", "urls", "endpoint",
                    "host", "path", "paths", "file", "files", "dir", "directory", "env", "var",
                    "variable", "command", "cmd", "helper", "method", "mode", "provider", "scheme",
                    "enabled", "required", "count", "limit", "limits", "length", "size", "expiry",
                    "expires", "expiration", "ttl", "at", "version", "format", "source", "store",
                    "storage", "backend", "service", "label", "description", "hint", "prompt",
                    "id", "ids", "field", "placeholder"}
TOKEN_LIKE_KEY = re.compile(r"^(sk-|sk_|ghp_|gho_|ghs_|ghu_|github_pat_|xox[abpr]-|AKIA|eyJ)")
# An environment variable's NAME, as a list of key names holds it (OPENAI_API_KEY, GITHUB_TOKEN):
# capitals and digits in two or more words. One word (TOKEN, an access key id) is not taken for one.
ENV_NAME = re.compile(r"[A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+")


def newest_mtime(path):
    newest = os.lstat(path).st_mtime
    for root, dirs, files in os.walk(path):
        for name in dirs + files:
            try:
                newest = max(newest, os.lstat(os.path.join(root, name)).st_mtime)
            except OSError:
                pass
    return newest


def count_entries(path):
    total = 1
    for _root, dirs, files in os.walk(path):
        total += len(dirs) + len(files)
    return total


# ---------------------------------------------------------------- credential check: names

def name_kind(name):
    """'personal' (refused anywhere), 'secret' (refused outside public packages) or None."""
    names = {name, BACKUP_SUFFIX.sub("", name)} - {""}
    if any(PERSONAL_NAME.match(n) for n in names):
        return "personal"
    if any(SECRET_NAME.match(n) for n in names):
        return "secret"
    return None


def enter(flags, parent, name):
    """Flags (public, skip_keys, config, sign-in) of folder NAME in a folder with FLAGS named PARENT.

    public: credential-looking names here are public upstream files; skip_keys: the key-name scan
    does not enter; config: the key-name scan reads every structured file; sign-in: inside a
    tool's sign-in folder, where nothing counts as a public cache."""
    public, skip, config, signin = flags
    low, plow = name.lower(), parent.lower()
    signin = signin or low in CREDENTIAL_DIRS
    cache = low.strip("_").endswith(("cache", "caches")) and not signin
    public = public or low in PUBLIC_DIRS or (plow, low) in PUBLIC_PAIRS or cache
    skip = skip or public or low in SKIP_DIRS
    return public, skip, config or signin or bool(CONFIG_DIR.search(low)), signin


def context_flags(folder):
    """Flags of FOLDER from its own path, so a source inside ~/.config or a cache is judged so."""
    parts = [p for p in os.path.realpath(folder).split(os.sep) if p]
    if len(parts) >= 2 and parts[0] in ("Users", "home"):
        parts = parts[2:]  # the home folder itself says nothing about what is under it
    flags, prev = (False, False, False, False), ""
    for part in parts:
        flags, prev = enter(flags, prev, part), part
    return flags


# ---------------------------------------------------------------- credential check: key names

def words(key):
    s = re.sub(r"([a-z0-9])([A-Z])", r"\1 \2", key)
    s = re.sub(r"([A-Z]+)([A-Z][a-z])", r"\1 \2", s)
    return [w for w in re.split(r"[^a-z0-9]+", s.lower()) if w]


def secret_pair(a, b):
    """True when words A, B name a secret together: api key, access keys, userActionKey."""
    return (a, "key" if b == "keys" else b) in SECRET_PAIRS


def secret_key(key):
    w = words(key)
    if not w or w[-1] in DESCRIPTOR_WORDS:
        return False
    if any(x in SECRET_WORDS or x.endswith(SECRET_ENDS) or x.startswith(SECRET_STARTS) for x in w):
        return True
    return any(secret_pair(a, b) for a, b in zip(w, w[1:]))


def container_key(key):
    """A map whose every child is a secret: tokens, credentials, api_keys."""
    w = words(key)
    return bool(w) and (w[-1] in CONTAINER_WORDS
                        or (len(w) > 1 and w[-1] == "keys" and secret_pair(w[-2], w[-1])))


def string_kind(s, item):
    """Kind of string S: empty, a variable's name (only as an ITEM of a list), or a string."""
    s = s.strip()
    return "empty" if not s else "name" if item and ENV_NAME.fullmatch(s) else "string"


def value_kind(v, item=False):
    if isinstance(v, bool):
        return "bool"
    if v is None:
        return "null"
    if isinstance(v, str):
        return string_kind(v, item)
    if isinstance(v, (int, float)):
        return "number"
    return "other"


def json_leaves(obj, keys=(), item=False):
    """(key path, value kind) for every scalar; a list index is an int in the path."""
    if isinstance(obj, dict):
        for k, v in obj.items():
            yield from json_leaves(v, keys + (str(k),))
    elif isinstance(obj, list):
        for i, v in enumerate(obj):
            yield from json_leaves(v, keys + (i,), True)
    elif keys:
        yield keys, value_kind(obj, item)


JSON_PAIR = re.compile(r'"((?:[^"\\]|\\.)*)"\s*:\s*"((?:[^"\\]|\\.)*)"')
JSON_LIST = re.compile(r'"((?:[^"\\]|\\.)*)"\s*:\s*(\[[^\[\]{}]*\])')


def json_fallback_leaves(text):
    """For JSON that does not parse (comments, trailing commas): every "key": "string" pair and
    every "key": [flat list] (a comment inside the list is read as an item, which only adds)."""
    for m in JSON_PAIR.finditer(text):
        yield (m.group(1),), string_kind(m.group(2), False)
    for m in JSON_LIST.finditer(text):
        for n, item in enumerate(seq_items(m.group(2))):
            yield (m.group(1), n), inline_kind(item, True)


def scalar_kind(raw):
    """Kind of a plain YAML or TOML scalar written without quotes."""
    v = raw.strip()
    if not v or v in ("~",) or v.lower() == "null":
        return "null" if v else "empty"
    if v.lower() in ("true", "false", "yes", "no", "on", "off"):
        return "bool"
    if re.match(r"^[-+]?(\d[\d_]*(\.\d*)?([eE][-+]?\d+)?|0x[0-9a-fA-F_]+|0o[0-7_]+|\.inf|\.nan|inf|nan)$", v):
        return "number"
    if re.match(r"^\d{4}-\d\d-\d\d([T ][\d:.]+(Z|[-+]\d\d:?\d\d)?)?$", v):
        return "other"  # a date
    return "string"


def quoted(v, q):
    """(content, closed) of a string that starts with quote Q."""
    i, out = 1, []
    while i < len(v):
        c = v[i]
        if q == '"' and c == "\\" and i + 1 < len(v):
            out.append(v[i:i + 2])
            i += 2
            continue
        if c == q:
            if q == "'" and v[i + 1:i + 2] == "'":
                out.append("'")
                i += 2
                continue
            return "".join(out), True
        out.append(c)
        i += 1
    return "".join(out), False


def outside_quotes(v):
    """(index, character) of each character of V that is not inside a quoted string."""
    quote, escaped = None, False
    for i, c in enumerate(v):
        if quote:
            if escaped:
                escaped = False
            elif c == "\\" and quote == '"':
                escaped = True
            elif c == quote:
                quote = None
        elif c in "\"'":
            quote = c
        else:
            yield i, c


def split_top(body):
    """Split an inline {..} or [..] body at the commas outside brackets and quotes."""
    depth, start, parts = 0, 0, []
    for i, c in outside_quotes(body):
        if c in "[{":
            depth += 1
        elif c in "]}":
            depth -= 1
        elif c == "," and depth == 0:
            parts.append(body[start:i])
            start = i + 1
    parts.append(body[start:])
    return [p for p in parts if p.strip()]


def flow_pairs(body, sep):
    """Split an inline {k: v} or {k = v} body at top-level commas into (key, value) pairs."""
    for part in split_top(body):
        if sep in part:
            k, v = part.split(sep, 1)
            yield k.strip().strip("\"'"), v.strip()


def seq_items(v):
    """The items of an inline [a, b] list written from its "[" on (unclosed: to the end)."""
    depth = 0
    for i, c in outside_quotes(v):
        if c in "[{":
            depth += 1
        elif c in "]}":
            depth -= 1
            if depth == 0:
                return split_top(v[1:i])
    return split_top(v[1:])


def inline_kind(v, item=False):
    v = v.strip()
    if v[:1] in ("'", '"'):
        content, _ = quoted(v, v[0])
        return string_kind(content, item)
    if v[:1] in ("[", "{"):
        return "other"
    kind = scalar_kind(v)
    return string_kind(v, item) if kind == "string" else kind


YAML_KEY = re.compile(
    r"""^(?P<ind>[ \t]*)(?P<dash>(?:-[ \t]+)*)"""
    r"""(?:"(?P<dq>(?:[^"\\]|\\.)*)"|'(?P<sq>(?:[^']|'')*)'|(?P<pk>[^\s#'"{\[&*!|>%@`-][^#]*?|-[^\s#][^#]*?))"""
    r"""[ \t]*:(?:[ \t]+(?P<val>.*?))?[ \t]*$""")
YAML_ITEM = re.compile(r"^(?P<ind>[ \t]*)(?:-[ \t]+)+(?P<val>\S.*?)[ \t]*$")


def yaml_leaves(text):
    """(key path, value kind) from a YAML file, read line by line; no YAML library needed."""
    lines = text.splitlines()
    stack, skip_deeper = [], None  # stack of (column, key); skip lines of a block scalar
    counts = {}  # key path -> index of the last "- item" seen under it
    i = 0
    while i < len(lines):
        line = lines[i]
        i += 1
        stripped = line.strip()
        col = len(line) - len(line.lstrip())
        if skip_deeper is not None:
            if not stripped or col > skip_deeper:
                continue
            skip_deeper = None
        if not stripped or stripped.startswith("#") or stripped.startswith("%"):
            continue
        if stripped in ("---", "...") or stripped.startswith("--- "):
            stack, counts = [], {}
            continue
        m = YAML_KEY.match(line)
        if m:  # key: value
            key = m.group("dq") if m.group("dq") is not None else (
                m.group("sq").replace("''", "'") if m.group("sq") is not None else m.group("pk").strip())
            kcol = len(m.group("ind")) + len(m.group("dash"))
            while stack and stack[-1][0] >= kcol:
                stack.pop()
            path, item = tuple(k for _, k in stack) + (key,), False
        else:  # - value: an item of the list under the nearest key above it
            m = YAML_ITEM.match(line)
            if not m:
                continue
            kcol = len(m.group("ind"))
            while stack and stack[-1][0] > kcol:
                stack.pop()
            parent = tuple(k for _, k in stack)
            if not parent:
                continue
            counts[parent] = counts.get(parent, -1) + 1
            path, item = parent + (counts[parent],), True
        v = (m.group("val") or "").strip()
        while v[:1] in ("&", "!"):  # an anchor or a tag before the value
            v = v.split(None, 1)[1] if len(v.split(None, 1)) > 1 else ""
        if not v or v.startswith("#"):
            if not item:
                stack.append((kcol, key))
            continue
        if v[0] in "|>":
            following = [l for l in lines[i:i + 50] if l.strip()]
            deeper = bool(following) and len(following[0]) - len(following[0].lstrip()) > kcol
            yield path, "string" if deeper else "empty"
            skip_deeper = kcol
            continue
        if v[0] == "{":
            for k, sub in flow_pairs(v.strip("{} "), ":"):
                yield path + (k,), inline_kind(sub)
            continue
        if v[0] == "[":
            for n, sub in enumerate(seq_items(v)):
                yield path + (n,), inline_kind(sub, True)
            continue
        if v[0] == "*":
            yield path, "other"
            continue
        if v[0] in "'\"":
            content, closed = quoted(v, v[0])
            yield path, string_kind(content, item) if closed else "string"
            continue
        yield path, inline_kind(re.split(r"\s#", v, maxsplit=1)[0], item)


TOML_TABLE = re.compile(r"^\s*\[\[?\s*(.+?)\s*\]\]?\s*(#.*)?$")
TOML_KV = re.compile(r"""^\s*((?:"(?:[^"\\]|\\.)*"|'[^']*'|[A-Za-z0-9_\-]+)"""
                     r"""(?:\s*\.\s*(?:"(?:[^"\\]|\\.)*"|'[^']*'|[A-Za-z0-9_\-]+))*)\s*=\s*(.*)$""")
TOML_KEY_PART = re.compile(r'"((?:[^"\\]|\\.)*)"|\'([^\']*)\'|([A-Za-z0-9_\-]+)')
TOML_COMMENT = re.compile(r"(^|\s)#.*$")  # a "#" inside a string cuts it too, which only adds


def toml_key(raw):
    return tuple(a or b or c for a, b, c in TOML_KEY_PART.findall(raw))


def toml_line_leaves(text):
    """(key path, value kind) from a TOML file, read line by line (Python before 3.11)."""
    lines = text.splitlines()
    table, i = (), 0
    while i < len(lines):
        line = lines[i]
        i += 1
        if not line.strip() or line.strip().startswith("#"):
            continue
        t = TOML_TABLE.match(line)
        if t and not TOML_KV.match(line):
            table = toml_key(t.group(1))
            continue
        m = TOML_KV.match(line)
        if not m:
            continue
        path, v = table + toml_key(m.group(1)), m.group(2).strip()
        for q in ('"""', "'''"):
            if v.startswith(q):
                rest = v[3:]
                parts = [rest]
                while q not in rest and i < len(lines):
                    rest = lines[i]
                    i += 1
                    parts.append(rest)
                body = "\n".join(parts).split(q, 1)[0]
                yield path, "string" if body.strip() else "empty"
                break
        else:
            if v.startswith("{"):
                for k, sub in flow_pairs(v.strip("{} "), "="):
                    yield path + toml_key(k), inline_kind(sub)
            elif v.startswith("["):
                depth = v.count("[") - v.count("]")
                parts = [TOML_COMMENT.sub("", v)]
                while depth > 0 and i < len(lines):  # a multi-line array
                    depth += lines[i].count("[") - lines[i].count("]")
                    parts.append(TOML_COMMENT.sub("", lines[i]))
                    i += 1
                for n, sub in enumerate(seq_items("\n".join(parts))):
                    yield path + (n,), inline_kind(sub, True)
            else:
                yield path, inline_kind(re.split(r"\s#", v, maxsplit=1)[0])


def toml_leaves(text):
    if tomllib is not None:
        try:
            return list(json_leaves(tomllib.loads(text)))
        except (ValueError, RecursionError):
            pass
    return list(toml_line_leaves(text))


def looks_random(k):
    """True for a key name of 16 or more characters that switches between lower case, capitals,
    digits and other characters as often as a random token does (at least once in every three
    characters); a camelCase or snake_case name switches about twice a word."""
    if len(k) < 16 or any(c.isspace() for c in k):
        return False
    cls = ["l" if c.islower() else "u" if c.isupper() else "d" if c.isdigit() else "o" for c in k]
    return sum(a != b for a, b in zip(cls, cls[1:])) * 3 >= len(k) - 1


def show_key(keys):
    out = ""
    for k in keys:
        if isinstance(k, int):
            out += f"[{k}]"
            continue
        if len(k) > 40 or TOKEN_LIKE_KEY.match(k) or looks_random(k):
            k = f"<{len(k)}-char key>"  # a key that may itself be a credential
        out += ("." if out else "") + k
    return out


def decode(data):
    """Text of a structured file: UTF-8 (with or without a byte order mark), UTF-16 or UTF-32."""
    return data.decode(json.detect_encoding(data), "replace").lstrip("﻿")


def secret_key_paths(data, name):
    """Key paths of DATA (a JSON, YAML or TOML file's bytes) that hold a secret-looking string."""
    text = decode(data)
    ext = name.lower().rsplit(".", 1)[-1]
    try:
        if ext == "json":
            try:
                leaves = list(json_leaves(json.loads(text)))
            except (ValueError, RecursionError):
                leaves = list(json_fallback_leaves(text))
        elif ext in ("yaml", "yml"):
            leaves = list(yaml_leaves(text))
        else:
            leaves = toml_leaves(text)
    except RecursionError:
        return []
    found = []
    for keys, kind in leaves:
        if kind != "string":
            continue  # "name": a variable's name in a list of key names (configured_secrets)
        names = [k for k in keys if not isinstance(k, int)]
        if not names:
            continue  # an item of a list that no key holds
        leaf = names[-1]  # for an item of a list, the key that holds the list
        lw = words(leaf)
        inherited = (len(names) > 1 and container_key(names[-2])
                     and not (lw and lw[-1] in DESCRIPTOR_WORDS))
        if secret_key(leaf) or inherited:
            found.append(show_key(keys))
    return found


# ---------------------------------------------------------------- credential check: the walk

def judge(path, name, flags, read, info, lone, flagged, public, archive_ok=True):
    """Record PATH in FLAGGED or PUBLIC when it is a credential file. READ() returns its first
    MiB and INFO() its (size, is a regular file); both run only for a file the name rules pass."""
    is_public, skip, config, _signin = flags
    kind = name_kind(name)
    if kind == "personal" or (kind == "secret" and not is_public):
        flagged.append((path, None))
        return
    if kind == "secret":
        public.append(path)
        return
    if skip:
        return
    structured = (STRUCTURED.search(name) and name.lower() not in MANIFESTS
                  and (lone or config or CONFIG_FILE.search(name)))
    archive = archive_ok and ARCHIVE.search(name)
    if not (structured or archive):
        return
    size, regular = info()
    if not regular:
        return
    if structured:
        if size >= MIB:
            return
        try:
            keys = secret_key_paths(read(), name)
        except OSError:
            return  # unreadable here means tar fails on it too, and then nothing is archived
        if keys:
            flagged.append((path, "keys: " + ", ".join(keys[:8]) + (", ..." if len(keys) > 8 else "")))
    else:
        scan_archive(path, flags, flagged, public)


def archive_members(path):
    """(member name, size, is a regular file, reader) for each non-folder member."""
    if path.lower().endswith(".zip"):
        with zipfile.ZipFile(path) as zf:
            for info in zf.infolist():
                if not info.is_dir():
                    yield info.filename, info.file_size, True, (lambda i=info: zf.open(i).read(MIB))
        return
    with tarfile.open(path, "r:*") as tf:
        for m in tf:
            if not m.isdir():
                yield m.name, m.size, m.isfile(), (lambda m=m: tf.extractfile(m).read(MIB))


def scan_archive(path, flags, flagged, public):
    """Judge every member of a tar or zip archive the way a file in the tree is judged."""
    try:
        for member, size, regular, read in archive_members(path):
            parts = [p for p in member.replace("\\", "/").split("/") if p not in ("", ".")]
            if not parts:
                continue
            f, prev = flags, ""
            for part in parts[:-1]:
                f, prev = enter(f, prev, part), part
            judge(f"{path}::{member}", parts[-1], f, read, lambda s=size, r=regular: (s, r), False,
                  flagged, public, archive_ok=False)
    except Exception as e:  # noqa: BLE001  any archive that cannot be read is not proven clean
        flagged.append((path, f"archive could not be read ({type(e).__name__}); its members were not checked"))


def credential_scan(src):
    """(flagged, public): flagged is a list of (path, detail); public names files let through."""
    flagged, public = [], []

    def read_file(p):
        with open(p, "rb") as f:
            return f.read(MIB)

    def file_info(p):
        try:
            st = os.lstat(p)
        except OSError:
            return 0, False
        return st.st_size, stat.S_ISREG(st.st_mode)

    if not os.path.isdir(src):
        judge(src, os.path.basename(src), context_flags(os.path.dirname(src)),
              lambda: read_file(src), lambda: file_info(src), True, flagged, public)
        return flagged, public
    flags = {src: context_flags(src)}
    for root, dirs, files in os.walk(src):
        here = flags.pop(root)
        if "pyvenv.cfg" in files:  # a Python virtual environment, whatever its folder is named
            here = (True, True, here[2], here[3])
        for d in dirs:
            flags[os.path.join(root, d)] = enter(here, os.path.basename(root), d)
        for name in files:
            p = os.path.join(root, name)
            judge(p, name, here, lambda p=p: read_file(p), lambda p=p: file_info(p), False,
                  flagged, public)
    return flagged, public


def report_scan(src, flagged, public):
    """Print the scan's verdict for SRC (paths and key paths only); True when SRC is clean."""
    if public:
        print(f"note {src}: {len(public)} credential-looking name(s) inside packages or tool caches "
              f"are public upstream files, not refused:")
        for p in public[:3]:
            print(f"    public {p}")
        if len(public) > 3:
            print(f"    ... and {len(public) - 3} more")
    if not flagged:
        return True
    print(f"FAIL {src}: holds credential files; remove them or ask the owner first:")
    for p, detail in flagged[:20]:
        print(f"    {p}" + (f"  ({detail})" if detail else ""))
    if len(flagged) > 20:
        print(f"    ... and {len(flagged) - 20} more")
    return False


# ---------------------------------------------------------------- archiving

def in_use(path):
    """True when a process has a file or its cwd inside path; None when lsof failed."""
    try:
        r = subprocess.run(["lsof", "-w", "-nP", "-Fn"], capture_output=True, text=True, timeout=180)
    except (OSError, subprocess.SubprocessError):
        return None
    if r.returncode not in (0, 1) or (r.returncode == 1 and r.stderr.strip()):
        return None
    prefix = path.rstrip("/") + "/"
    return any(l[1:] == path or l[1:].startswith(prefix) for l in r.stdout.splitlines() if l.startswith("n/"))


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(8 * 1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def du_bytes(path):
    out = subprocess.run(["du", "-sk", path], capture_output=True, text=True).stdout.split()
    return int(out[0]) * 1024 if out else 0


def main(argv):
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("src", nargs="+", help="folders (or files) to archive")
    p.add_argument("--dest-root", help="folder on the external disk (required unless --scan-only)")
    p.add_argument("--remove-source", action="store_true", help="delete each source once its archive verifies")
    p.add_argument("--note", default="", help="why these were parked, recorded in the manifest")
    p.add_argument("--min-idle-min", type=float, default=20, help="refuse sources written to this recently")
    p.add_argument("--allow-secrets", action="store_true", help="the owner said credential files may go too")
    p.add_argument("--allow-any-dest", action="store_true", help="destination need not be under /Volumes/")
    p.add_argument("--dry-run", action="store_true", help="run the refusal checks only")
    p.add_argument("--scan-only", action="store_true", help="run the credential check only; no destination")
    a = p.parse_args(argv)

    if a.scan_only:
        dirty = 0
        for raw in a.src:
            src = os.path.realpath(os.path.expanduser(raw))
            if os.path.islink(raw) or not os.path.exists(src):
                print(f"FAIL {raw}: missing or a symlink")
                dirty += 1
                continue
            if report_scan(src, *credential_scan(src)):
                print(f"clean {src}")
            else:
                dirty += 1
        print(f"SUMMARY scanned {len(a.src)}, holding credential files or unreadable {dirty}")
        return 1 if dirty else 0
    if not a.dest_root:
        p.error("--dest-root is required unless --scan-only")

    dest_root = os.path.realpath(os.path.expanduser(a.dest_root))
    parts = dest_root.split(os.sep)
    if not a.allow_any_dest:
        if len(parts) < 3 or parts[1] != "Volumes" or not os.path.ismount(os.sep.join(parts[:3])):
            print(f"refusing: {dest_root} is not on a mounted external volume under /Volumes/")
            return 2
    os.makedirs(dest_root, exist_ok=True)
    manifest = os.path.join(dest_root, "MANIFEST.jsonl")
    home = os.path.expanduser("~")
    failed = moved = 0
    freed = 0
    for raw in a.src:
        src = os.path.realpath(os.path.expanduser(raw))
        if os.path.islink(raw) or not os.path.exists(src):
            print(f"FAIL {raw}: missing or a symlink")
            failed += 1
            continue
        if src == dest_root or src.startswith(dest_root + "/"):
            print(f"FAIL {src}: already on the destination")
            failed += 1
            continue
        idle_min = (time.time() - newest_mtime(src)) / 60
        if idle_min < a.min_idle_min:
            print(f"FAIL {src}: written {idle_min:.0f} min ago; something may still use it")
            failed += 1
            continue
        busy = in_use(src)
        if busy is None or busy:
            print(f"FAIL {src}: {'lsof failed, cannot prove it is unused' if busy is None else 'a process uses it'}")
            failed += 1
            continue
        if not a.allow_secrets and not report_scan(src, *credential_scan(src)):
            failed += 1
            continue
        rel = os.path.relpath(src, home) if src.startswith(home + "/") else src.lstrip("/")
        dest = os.path.join(dest_root, rel.replace("/", "__") + ".tar")
        if os.path.exists(dest):
            print(f"skip {src}: {dest} already exists")
            continue
        size = du_bytes(src)
        if a.dry_run:
            print(f"would archive {src} ({size / 2**30:.2f} GiB) -> {dest}")
            continue
        if shutil.disk_usage(dest_root).free < size * 1.05:
            print(f"FAIL {src}: destination reports less free space than {size / 2**30:.2f} GiB")
            failed += 1
            continue
        parent, name = os.path.split(src)
        tmp = dest + ".partial"
        made = subprocess.run(["tar", "-cf", tmp, "-C", parent, ("./" + name) if name.startswith("-") else name], capture_output=True, text=True, errors="replace")  # a name starting with "-" reads as a tar flag
        if made.returncode != 0:
            print(f"FAIL tar {src}: rc {made.returncode}: {made.stderr.strip()[:300]}")
            if os.path.exists(tmp):
                os.remove(tmp)
            failed += 1
            continue
        listed = subprocess.run(["tar", "-tf", tmp], capture_output=True, text=True, errors="surrogateescape")  # names need not be UTF-8
        archived = len([l for l in listed.stdout.splitlines() if l.strip()])
        expected = count_entries(src) if os.path.isdir(src) else 1
        if listed.returncode != 0 or archived != expected:
            print(f"FAIL verify {src}: archive lists {archived} entries, source has {expected}; kept in place")
            os.remove(tmp)
            failed += 1
            continue
        os.rename(tmp, dest)
        digest = sha256(dest)  # read back from the external disk, not from memory
        with open(manifest, "a") as m:
            m.write(json.dumps({"source": src, "archive": dest, "entries": archived, "source_bytes": size,
                                "archive_bytes": os.path.getsize(dest), "archive_sha256": digest,
                                "archived_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
                                "source_removed": a.remove_source, "note": a.note}) + "\n")
        if a.remove_source:
            subprocess.run(["chmod", "-R", "u+w", src], capture_output=True)
            if os.path.isdir(src):
                shutil.rmtree(src)
            else:
                os.remove(src)
            freed += size
        moved += 1
        print(f"archived {src} ({size / 2**30:.2f} GiB, {archived} entries, sha256 {digest[:12]}) -> {dest}"
              f"{'; source removed' if a.remove_source else '; source kept'}")
    print(f"SUMMARY archived {moved}, failed {failed}, freed {freed / 2**30:.2f} GiB; manifest {manifest}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
