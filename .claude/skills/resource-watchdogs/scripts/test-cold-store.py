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
4. The credential check (--scan-only, and the refusal of a real run): every credential file name
   is refused (Claude Code's .claude.json and its backups, auth.json, SSH keys, env files, ...);
   public files inside venvs, node_modules, crate sources and tool caches pass and are named as
   public; the key-name scan refuses a JSON, YAML or TOML file (UTF-8 or UTF-16) in a config,
   profile, electron, home or provider folder that holds a secret-named key with a non-empty
   string or a list holding one, and passes empty, null, boolean and number values, lists of
   environment variable names, files over 1 MiB and node_modules; tar and zip members are judged
   the same way. Every rule (each secret word, word ending, word start, word pair, container,
   descriptor, folder, file name word, public folder, skipped folder, manifest and masked key
   shape) has a probe that only it decides, so taking any one rule out of cold-store.py fails a
   check. A refusal must name exactly the expected key paths. No fake secret VALUE, and no key
   that looks like a token, may appear in any output.

Archives go to the temporary folder (--allow-any-dest); nothing outside it is touched.

usage: python3 -I test-cold-store.py [--keep] [--script PATH]
  --keep     leave the temporary folder for a look
  --script   test another copy of cold-store.py (point it at an unfixed copy to see checks fail)
"""
import hashlib
import json
import os
import re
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


# A fake secret value. It is invented, and it must never appear in cold-store's output.
VALUE = "VALUE-MUST-NOT-PRINT-7f3a"


def scan_only(script, srcs):
    r = subprocess.run([sys.executable, "-I", script, "--scan-only"] + srcs, capture_output=True,
                       timeout=600)
    return r.returncode, (r.stdout + r.stderr).decode("utf-8", "replace")


def verdicts(out):
    """Source -> (status, detail lines) from a --scan-only run; status is clean or FAIL."""
    result, current = {}, None
    for line in out.splitlines():
        for word in ("clean ", "FAIL ", "note "):
            if line.startswith(word):
                src = line[len(word):].split(": ", 1)[0]
                status, lines = result.get(src, ("clean", []))
                result[src] = ("FAIL" if word == "FAIL " else status, lines)
                current = src
                break
        else:
            if line.startswith("    ") and current is not None:
                result[current][1].append(line.strip())
    return result


def line_keys(line):
    """The key paths a refusal line names, sorted; None when it names none."""
    m = re.search(r"  \(keys: (.*)\)$", line)
    return None if m is None else sorted(k for k in m.group(1).split(", ") if k != "...")


def make_tar(path, members):
    """A tar (gzip when PATH ends in .tar.gz) whose members are {name: bytes}."""
    import io
    import tarfile
    with tarfile.open(path, "w:gz" if path.endswith(".gz") else "w") as tf:
        for name, data in members.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            tf.addfile(info, io.BytesIO(data))


def make_zip(path, members):
    import zipfile
    with zipfile.ZipFile(path, "w") as zf:
        for name, data in members.items():
            zf.writestr(name, data)


def credential_checks(script, base, dest, check):
    def j(obj):
        return json.dumps(obj).encode()

    # cold-store judges a folder by its whole path, so the temporary folder itself must not sit
    # under a config, cache, package or sign-in folder, or every case below changes meaning.
    parts = [p for p in os.path.realpath(base).split(os.sep) if p]
    parts = parts[2:] if parts[:1] in (["Users"], ["home"]) else parts
    neutral = not any(re.search(r"config|profile|electron|home|provider|cache|node_modules|"
                                r"packages|venv|^target$|^\.(git|aws|ssh|claude|codex)$", p, re.I)
                      for p in parts)
    check(f"the temporary folder {base} sits under no config, cache or package folder "
          "(set TMPDIR to a plain folder if not)", neutral)

    settings_secret = j({"externalBiorouterd": {"enabled": True, "url": "http://127.0.0.1:9",
                                                "secret": VALUE, "userActionKey": VALUE}})
    # Every source is a folder under BASE whose own name holds no config-like word, so the
    # folder names inside each case decide whether the key-name scan applies.
    refused_names = [
        ".claude.json", ".claude.json.backup.1796084612448", ".credentials.json", "auth.json",
        "credentials", "credentials.json", "credentials.toml", ".netrc", ".pgpass", ".npmrc",
        ".pypirc", ".git-credentials", "id_rsa", "id_ed25519", "id_ecdsa", "id_rsa.pub",
        "server.pem", "tls.key", "bundle.p12", "signing.pfx", ".env", ".env.local", "cdwagent.env",
        "state.env", "secrets.yaml", "secrets.yml", "secrets.yaml.bak-20261104", ".env.orig",
        "user-action-key.json", "live-test.env", "login.keychain-db", "default.keyring",
        "credentials.db", "access_tokens.db",
    ]
    passed_names = [".env.example", ".env.sample", ".env.template", "profile.env.example",
                    "credentials.py", "notes.txt", "keys.md"]
    # (case, {relative path: bytes}, expected status, {flagged path: key paths or None},
    #  public paths that must be named as public)
    cases = []
    for i, name in enumerate(refused_names):
        cases.append((f"name-{i}", {f"run/{name}": b"x\n"}, "FAIL", {f"run/{name}": None}, []))
    cases.append(("name-public-kinds", {f"run/{n}": b"x\n" for n in passed_names}, "clean", {}, []))
    cases += [
        ("public-venv", {"run/.venv/pyvenv.cfg": b"home = /usr\n",
                         "run/.venv/lib/python3.12/site-packages/certifi/cacert.pem": b"x\n",
                         "run/.venv/lib/python3.12/site-packages/fastmcp/cli/deploy/credentials.py": b"x\n"},
         "clean", {}, ["run/.venv/lib/python3.12/site-packages/certifi/cacert.pem"]),
        ("public-venv-any-name", {"run/py/pyvenv.cfg": b"home = /usr\n", "run/py/lib/test.key": b"x\n"},
         "clean", {}, ["run/py/lib/test.key"]),
        ("public-hermit", {"run/gate/Library/Caches/hermit/pkg/cmake-3.31.5/share/cmake-3.31/"
                           "Templates/Windows/Windows_TemporaryKey.pfx": b"x\n"},
         "clean", {}, ["run/gate/Library/Caches/hermit/pkg/cmake-3.31.5/share/cmake-3.31/"
                       "Templates/Windows/Windows_TemporaryKey.pfx"]),
        ("public-node-modules", {"run/node_modules/pkg/.npmrc": b"x\n",
                                 "run/node_modules/pkg/test/fixtures/id_rsa": b"x\n"},
         "clean", {}, ["run/node_modules/pkg/.npmrc", "run/node_modules/pkg/test/fixtures/id_rsa"]),
        ("public-crate", {"run/.cargo/registry/src/index/crate-1.0/tests/key.pem": b"x\n"},
         "clean", {}, ["run/.cargo/registry/src/index/crate-1.0/tests/key.pem"]),
        ("public-keyring-source", {"run/site-packages/keyring/credentials.py": b"x\n"}, "clean", {}, []),
        ("personal-anywhere", {"run/.cache/tool/auth.json": b"{}\n",
                               "run/node_modules/pkg/.claude.json": b"{}\n"},
         "FAIL", {"run/.cache/tool/auth.json": None, "run/node_modules/pkg/.claude.json": None}, []),
        # The key-name scan.
        ("keys-electron", {"run/electron/settings.json": settings_secret}, "FAIL",
         {"run/electron/settings.json": ["externalBiorouterd.secret", "externalBiorouterd.userActionKey"]}, []),
        ("keys-empty-null-bool-number", {
            "run/electron/settings.json": j({"externalBiorouterd": {"enabled": False, "url": "",
                                                                    "secret": "", "userActionKey": None}}),
            "run/profile/config.json": j({"token": True, "auth": False, "password": None,
                                          "api_key": "   ", "maxTokens": 4096, "session_key": 12})},
         "clean", {}, []),
        ("keys-nested", {"run/provider/data.json": j({"a": {"b": [{"c": {"accessToken": VALUE}}]}})},
         "FAIL", {"run/provider/data.json": ["a.b[0].c.accessToken"]}, []),
        ("keys-yaml", {"run/config/app.yaml": (
            "server:\n  port: 8080\n  auth:\n    bearer_token: \"%s\"\n"
            "items:\n  - name: one\n    password: %s\n"
            "cert:\n  private_key: |\n    %s\n    more: lines\n" % (VALUE, VALUE, VALUE)).encode()},
         "FAIL", {"run/config/app.yaml": ["server.auth.bearer_token", "items.password", "cert.private_key"]}, []),
        ("keys-yaml-empty", {"run/config/app.yml": (
            "password: \"\"\ntoken: ~\napi_key: null\nsecret: false\ntoken_url: https://example.test\n"
            "api_key_env: OPENAI_API_KEY\nmax_tokens: 4096\nauth_type: oauth\n"
            "notes: |\n  token: %s\n"
            "configured_secrets:\n  - OPENAI_API_KEY\n  - ANTHROPIC_API_KEY\n"
            "tokens_doc:\n  help: |\n    - %s\n" % (VALUE, VALUE)).encode()}, "clean", {}, []),
        ("keys-toml", {"run/home/.config/tool/settings.toml": (
            "[registry]\ntoken = \"%s\"\n[ui]\ntheme = \"dark\"\n" % VALUE).encode()},
         "FAIL", {"run/home/.config/tool/settings.toml": ["registry.token"]}, []),
        ("keys-toml-empty", {"run/home/tool.toml": b"token = \"\"\nenabled = true\nmax_tokens = 5\n"},
         "clean", {}, []),
        ("keys-over-1-mib", {"run/config/settings.json": j({"secret": VALUE, "pad": "x" * (1 << 20)})},
         "clean", {}, []),
        ("keys-node-modules", {"run/config/node_modules/pkg/config.json": j({"token": VALUE})},
         "clean", {}, []),
        ("keys-elsewhere", {"run/data/records.json": j({"token": VALUE})}, "clean", {}, []),
        ("keys-cache-skipped", {"run/home/.cache/tool/state.json": j({"token": VALUE})}, "clean", {}, []),
        ("keys-signin-folder", {"run/home/.aws/sso/cache/0a1b2c.json": j({"accessToken": VALUE,
                                                                         "expiresAt": "2026-12-06"})},
         "FAIL", {"run/home/.aws/sso/cache/0a1b2c.json": ["accessToken"]}, []),
        ("keys-by-file-name", {"run/data/settings.json": j({"secret": VALUE})}, "FAIL",
         {"run/data/settings.json": ["secret"]}, []),
        ("keys-container", {"run/config/keys.json": j({"tokens": {"github": VALUE, "github_url": "u"}})},
         "FAIL", {"run/config/keys.json": ["tokens.github"]}, []),
        ("keys-descriptors", {"run/config/app.json": j({
            "auth_type": "oauth", "token_url": "https://example.test", "api_key_env": "OPENAI_API_KEY",
            "configured_secrets": ["OPENAI_API_KEY"], "author": "Ann", "secret_name": "x",
            "tokenizer": "cl100k"})}, "clean", {}, []),
        ("keys-manifest", {"run/config/package.json": j({"dependencies": {"@auth/core": "^1",
                                                                          "jsonwebtoken": "^9"}})},
         "clean", {}, []),
        ("keys-jsonc", {"run/electron/settings.json": (
            '{\n  // a comment\n  "secret": "%s",\n  "tokens": ["%s", "GITHUB_TOKEN"],\n}\n'
            % (VALUE, VALUE)).encode()},
         "FAIL", {"run/electron/settings.json": ["secret", "tokens[0]"]}, []),
        ("keys-token-like-key", {"run/config/keys.json": j({"tokens": {"ghp_" + "A" * 36: VALUE}})},
         "FAIL", {"run/config/keys.json": ["tokens.<40-char key>"]}, []),
        # A list under a secret-named key: each string item counts, except an environment
        # variable's name (two or more capital words), which a list of key names holds.
        ("keys-list-json", {"run/config/lists.json": j({
            "tokens": [VALUE, "GITHUB_TOKEN"], "api_keys": ["X" + "7" * 19],
            "passwords": ["HUNTER"], "password": "DB_PASSWORD",
            "configured_secrets": ["OPENAI_API_KEY", "ANTHROPIC_API_KEY"], "secret_names": [VALUE],
            "scopes": ["read"], "credentials": [{"name": "gh", "value": VALUE}]})},
         "FAIL", {"run/config/lists.json": ["tokens[0]", "api_keys[0]", "passwords[0]", "password",
                                            "credentials[0].value"]}, []),
        ("keys-list-toml", {"run/config/lists.toml": (
            'tokens = ["%s", "GITHUB_TOKEN"]\nconfigured_secrets = ["OPENAI_API_KEY"]\n'
            'passwords = [\n  "%s",  # a comment\n  "OPENAI_API_KEY",\n]\n' % (VALUE, VALUE)).encode()},
         "FAIL", {"run/config/lists.toml": ["tokens[0]", "passwords[0]"]}, []),
        ("keys-list-yaml", {"run/config/lists.yaml": (
            'tokens: ["%s,x", GITHUB_TOKEN]\nsecrets:\n  - %s\n  - OPENAI_API_KEY\n'
            "configured_secrets:\n- OPENAI_API_KEY\nouter:\n  passwords:\n  - '%s'\n  port: 1\n"
            % (VALUE, VALUE, VALUE)).encode()},
         "FAIL", {"run/config/lists.yaml": ["tokens[0]", "secrets[0]", "outer.passwords[0]"]}, []),
        # UTF-16, with a byte order mark and without one.
        ("keys-utf16", {"run/electron/settings.json": settings_secret.decode().encode("utf-16")},
         "FAIL", {"run/electron/settings.json": ["externalBiorouterd.secret",
                                                 "externalBiorouterd.userActionKey"]}, []),
        ("keys-utf16le", {"run/config/app.yaml": ("token: %s\n" % VALUE).encode("utf-16-le")},
         "FAIL", {"run/config/app.yaml": ["token"]}, []),
        # A list at the top of a file: an item no key holds is not judged, a map in it is.
        ("keys-top-list", {"run/config/list.json": j([VALUE, {"token": VALUE}])}, "FAIL",
         {"run/config/list.json": ["[1].token"]}, []),
        # Long key names that read as words are shown; masking is for token-shaped names only.
        ("mask-not-names", {"run/config/k.json": j({"secrets": {
            "github_personal_access": VALUE, "externalBiorouterdSecretKey": VALUE}})},
         "FAIL", {"run/config/k.json": ["secrets.github_personal_access",
                                        "secrets.externalBiorouterdSecretKey"]}, []),
    ]

    # One probe per rule, which only that rule decides: taking any one rule out of cold-store.py
    # must fail a check here. A probe file holds one key, so the refusal names exactly that key.
    # Case folder names are plain words and numbers, so the folders inside decide.
    rule_keys = [
        # a word that is a secret by itself
        "tokens", "passphrase", "apikeys", "auth", "authorization", "bearer", "creds",
        "accesskey", "privatekey", "sessionkey", "useractionkey",
        # a word that ends like one
        "clientsecret", "githubtoken", "dbpassword", "rootpasswd", "openaiapikey",
        "awscredential", "awscredentials",
        # a word that starts like one
        "secretvalue", "passwordvalue", "passwdvalue", "credentialvalue", "oauthstate",
        # two words, snake_case and camelCase, one key or several
        "api_key", "apiKey", "api_keys", "access_key", "accessKey", "accessKeys", "private_key",
        "privateKey", "session_key", "sessionKey", "action_key", "userActionKey",
        # words that more than one rule catches
        "secret", "secrets", "token", "password", "passwords", "passwd", "apikey", "oauth",
        "oauth2", "credential", "credentials", "client_secret", "refresh_token", "BEARER_TOKEN",
    ]
    for i, key in enumerate(rule_keys):
        cases.append((f"key-{i}", {"run/config/k.json": j({key: VALUE})}, "FAIL",
                      {"run/config/k.json": [key]}, []))
    # A map whose every child is a secret: its children count whatever they are called.
    containers = ["secret", "secrets", "token", "tokens", "password", "passwords", "credential",
                  "credentials", "creds", "apikeys", "api_keys", "accessKeys"]
    for i, c in enumerate(containers):
        cases.append((f"container-{i}", {"run/config/k.json": j({c: {"github": VALUE}})}, "FAIL",
                      {"run/config/k.json": [f"{c}.github"]}, []))
    # A last word that names, locates or describes a secret keeps the key out.
    descriptors = ["name", "names", "type", "types", "kind", "url", "uri", "urls", "endpoint",
                   "host", "path", "paths", "file", "files", "dir", "directory", "env", "var",
                   "variable", "command", "cmd", "helper", "method", "mode", "provider", "scheme",
                   "enabled", "required", "count", "limit", "limits", "length", "size", "expiry",
                   "expires", "expiration", "ttl", "at", "version", "format", "source", "store",
                   "storage", "backend", "service", "label", "description", "hint", "prompt",
                   "id", "ids", "field", "placeholder"]
    cases.append(("key-descriptors", {"run/config/k.json": j({f"token_{d}": "x" for d in descriptors})},
                  "clean", {}, []))
    # Folders whose structured files are all read: config-like folders and tool sign-in folders
    # (whose cache is read too), and file names that are read wherever they sit.
    for i, d in enumerate(("config", "profile", "electron", "home", "provider")):
        cases.append((f"folder-{i}", {f"run/{d}/data.json": j({"token": VALUE})}, "FAIL",
                      {f"run/{d}/data.json": ["token"]}, []))
    signin = [".aws", ".azure", ".kube", ".docker", ".gnupg", ".ssh", "gcloud", ".claude",
              ".codex", ".gemini", "gh", "github-copilot"]
    for i, d in enumerate(signin):
        cases.append((f"signin-{i}", {f"run/{d}/cache/state.json": j({"accessToken": VALUE})},
                      "FAIL", {f"run/{d}/cache/state.json": ["accessToken"]}, []))
    file_names = ["mysettings.json", "myconfig.json", "myprofile.json", "mycredential.json",
                  "mysecret.json", "mytoken.json", "myauth.json", "myhosts.json", ".mcp.json",
                  "mcp.json"]
    for i, n in enumerate(file_names):
        cases.append((f"file-{i}", {f"run/data/{n}": j({"token": VALUE})}, "FAIL",
                      {f"run/data/{n}": ["token"]}, []))
    # Only an MCP server list is read by its name, not any file whose name holds "mcp" (a
    # GitHub workflow's "id-token: write" is a permission, not a secret).
    cases.append(("file-mcp-word", {"run/data/publish-mcpcentral.yml":
                                    b"permissions:\n  id-token: write\n"}, "clean", {}, []))
    # Folders whose credential-looking names are public files, folders the key-name scan never
    # enters, and package manifests it never reads.
    public_dirs = ["node_modules", "bower_components", "site-packages", "dist-packages", ".venv",
                   "venv", ".tox", ".nox", ".rustup", ".npm", ".pnpm-store", ".yarn", ".m2",
                   ".gradle", ".cargo/registry", ".cargo/git", "hermit/pkg", "go/pkg/mod",
                   "tool-cache"]
    cases.append(("public-each-folder", {f"run/{d}/x/test.pem": b"x\n" for d in public_dirs},
                  "clean", {}, []))
    cases.append(("key-skipped-folders", {f"run/config/{d}/settings.json": j({"token": VALUE})
                                          for d in ("target", ".git", ".hg", ".svn")},
                  "clean", {}, []))
    toml_token, yaml_token = ('token = "%s"\n' % VALUE).encode(), ("token: %s\n" % VALUE).encode()
    cases.append(("key-manifests", {
        "run/config/package.json": j({"token": VALUE}),
        "run/config/package-lock.json": j({"token": VALUE}),
        "run/config/npm-shrinkwrap.json": j({"token": VALUE}),
        "run/config/composer.json": j({"token": VALUE}),
        "run/config/Cargo.toml": toml_token, "run/config/pyproject.toml": toml_token,
        "run/config/pnpm-lock.yaml": yaml_token}, "clean", {}, []))
    # Key names that may themselves be credentials are shown as <N-char key>: a known token
    # prefix, more than 40 characters, or a random-looking mix of cases and digits.
    masked = [p + "A" * 20 for p in ("sk-", "sk_", "ghp_", "gho_", "ghs_", "ghu_", "github_pat_",
                                     "xoxb-", "AKIA", "eyJ")] + ["aB3" * 8, "a" * 41]
    for i, k in enumerate(masked):
        cases.append((f"mask-{i}", {"run/config/k.json": j({"tokens": {k: VALUE}})}, "FAIL",
                      {"run/config/k.json": [f"tokens.<{len(k)}-char key>"]}, []))

    # Archives inside a source: members are judged like files in the tree.
    archive_dir = os.path.join(base, "archives", "run")
    os.makedirs(archive_dir)
    make_tar(os.path.join(archive_dir, "bundle.tar"), {
        "electron/home/.claude.json": b"{}", "electron/electron/settings.json": settings_secret,
        "electron/home/notes.txt": b"x"})
    make_tar(os.path.join(archive_dir, "clean.tar.gz"), {
        "profile/settings.json": j({"secret": ""}), ".venv/lib/site-packages/certifi/cacert.pem": b"x"})
    make_zip(os.path.join(archive_dir, "pack.zip"), {"provider/a.json": j({"api_key": VALUE})})
    with open(os.path.join(archive_dir, "broken.tar"), "wb") as f:
        f.write(b"this is not a tar archive\n" * 40)
    archive_expect = {
        "run/bundle.tar::electron/home/.claude.json": None,
        "run/bundle.tar::electron/electron/settings.json": ["externalBiorouterd.secret",
                                                            "externalBiorouterd.userActionKey"],
        "run/pack.zip::provider/a.json": ["api_key"],
        "run/broken.tar": "archive could not be read",
    }
    # A tar given as the source itself.
    lone_tar = os.path.join(base, "lone", "old-run.tar")
    os.makedirs(os.path.dirname(lone_tar))
    make_tar(lone_tar, {"x/config/settings.yaml": ("token: %s\n" % VALUE).encode()})

    for case, files, *_ in cases:
        for rel, data in files.items():
            write(os.path.join(base, case, rel), data)
    srcs = [os.path.join(base, case) for case, *_ in cases]
    rc, out = scan_only(script, srcs + [os.path.join(base, "archives"), lone_tar])
    found = verdicts(out)
    check("credential scan: no fake secret value in the output", VALUE not in out)
    for k in ["ghp_" + "A" * 36, "aB3" * 4] + masked:
        check(f"credential scan: a key that looks like a token ({len(k)} chars) is not printed",
              k not in out)
    check("credential scan: exits 1 when a source holds credential files", rc == 1)

    for case, files, status, flagged, public in cases:
        src = os.path.join(base, case)
        got, lines = found.get(src, ("missing", []))
        check(f"{case}: {'refused' if status == 'FAIL' else 'passes'}", got == status)
        for rel, keys in flagged.items():
            path = os.path.join(src, rel)
            line = next((l for l in lines if l == path or l.startswith(path + "  (")), None)
            check(f"{case}: names {rel}", line is not None)
            if keys is None:
                check(f"{case}: {rel} is refused by name, with no detail", line == path)
            else:
                check(f"{case}: {rel} names exactly the keys {keys}",
                      line is not None and line_keys(line) == sorted(keys))
        for rel in public:
            check(f"{case}: names {rel} as public", f"public {os.path.join(src, rel)}" in lines)
        flagged_lines = [l for l in lines if not l.startswith("public ") and not l.startswith("...")]
        check(f"{case}: flags nothing else", len(flagged_lines) == len(flagged))

    src = os.path.join(base, "archives")
    got, lines = found.get(src, ("missing", []))
    check("archives: refused", got == "FAIL")
    for rel, detail in archive_expect.items():
        path = os.path.join(src, rel)
        line = next((l for l in lines if l == path or l.startswith(path + "  (")), None)
        check(f"archives: names {rel}", line is not None)
        if detail is None:
            check(f"archives: {rel} is refused by name, with no detail", line == path)
        elif isinstance(detail, str):
            check(f"archives: {rel} says {detail}", line is not None and detail in line)
        else:
            check(f"archives: {rel} names exactly the keys {detail}",
                  line is not None and line_keys(line) == sorted(detail))
    check("archives: the clean tar.gz is not named",
          not [l for l in lines if "clean.tar.gz::" in l and not l.startswith("public ")])
    got, lines = found.get(lone_tar, ("missing", []))
    check("tar given as the source: refused, naming the member and key",
          got == "FAIL" and any(l.startswith(lone_tar + "::x/config/settings.yaml") and "token" in l
                                for l in lines))

    rc, out = scan_only(script, [os.path.join(base, "name-public-kinds"), os.path.join(base, "public-venv")])
    check("credential scan: exits 0 when every source is clean", rc == 0)

    # The refusal in a real run: a dry run must refuse a source the scan flags, and pass one whose
    # only credential-looking names are public.
    def dry(srcs):
        r = subprocess.run([sys.executable, "-I", script] + srcs + [
            "--dest-root", dest, "--allow-any-dest", "--min-idle-min", "0", "--dry-run"],
            capture_output=True, timeout=600)
        return r.returncode, (r.stdout + r.stderr).decode("utf-8", "replace")

    refused = os.path.join(base, "keys-electron")
    rc, out = dry([refused])
    check("dry run: refuses the electron settings.json with a secret",
          rc == 1 and f"FAIL {refused}:" in out and "would archive" not in out and VALUE not in out)
    passed = os.path.join(base, "public-hermit")
    rc, out = dry([passed])
    check("dry run: archives a source whose only credential-looking name is public",
          rc == 0 and f"would archive {passed}" in out and "public " in out)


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

        # 4. The credential check.
        credential_checks(script, os.path.join(root, "cred"), os.path.join(root, "dest-cred"), check)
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
