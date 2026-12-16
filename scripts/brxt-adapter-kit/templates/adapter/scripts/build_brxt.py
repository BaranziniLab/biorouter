"""Check the release rules, then build the extension bundle.

Writes dist/<id>.brxt, dist/<id>-X.Y.Z.brxt (the same bytes) and dist/SHA256SUMS.

    uv run --frozen python scripts/build_brxt.py                  # check and build
    uv run --frozen python scripts/build_brxt.py --check          # check only
    uv run --frozen python scripts/build_brxt.py --previous old.brxt
    uv run --frozen python scripts/build_brxt.py --previous old.brxt \
        --approved-repository-rename OLD_URL NEW_URL     # the one release that moves the repository

It refuses unless:

* manifest.json, pyproject.toml, src/<package>/__init__.py and the README's
  "Current version" line carry the same X.Y.Z;
* manifest.json, README.md, LICENSE, NOTICE, pyproject.toml, uv.lock and
  src/<package>/ are present, and uv.lock pins fastmcp 4 and this version of the
  project;
* every environment name adapter.json reads is declared in manifest.json, every
  credential is declared secret, no secret has a default, and a tombstone
  declares none at all;
* manifest.json's minimum_biorouter_version equals adapter.json's, and
  adapter.json declares none while the vendored kit names no Biorouter release
  that sends biorouter-host-version (HOST_VERSION_RELEASE, unset in kit 1.2.2):
  a floor makes every tool refuse a call that states no version at or above it,
  so on a Biorouter that sends none it refuses every call. Once a kit names that
  release, a declared floor must be at or above it (kit 1.2.2);
* the vendored kit files match the hashes in _kit/vendored.json, src/<package>/_kit/
  holds no file vendored.json leaves out (its bytecode cache aside), and
  vendored.json lists only the kit's own files: the runtime modules the vendored
  kit names in KIT_MODULES, and the testing half under tests/kit_testing/. Both
  lints below skip _kit/ and the bundle carries every module under
  src/<package>/, so nothing else may sit there;
* with a provenance.json (PV17), the README's "Provenance and credits" section,
  NOTICE and manifest.json's credits are exactly what the record renders, and
  the refusal names the first line that differs; the record lists a dependency
  upstream for every package the adapter depends on (each one pyproject.toml
  declares, each one the vendored kit imports, mcp included, and each one the
  modules under src/<package>/ import, named through the kit's import map),
  bundles no outside component and copies nothing whose licence text would have
  to ship, and its copyright line is the lab's. Without provenance.json the build goes on with a
  warning only when the repository carries none of what kit 1.1.0 renders from
  a record (the README section, manifest credits, the curator line in NOTICE),
  so an adapter rendered before kit 1.1.0 still builds and deleting the record
  does not skip the check;
* the network floor lint (kit 1.2.0): the adapter's own modules under
  src/<package>/ (the vendored kit aside) do not name NetworkPolicy,
  allow_loopback, allow_private_network, address_refusal, the client's private
  parts, the kit's tool scope or the kit's testing half, pass no resolver=, use
  SafeHttpClient only in an import or an annotation (the kit's make_client builds
  the one client from adapter.json), and use none of the dynamic forms that reach
  a name the lint cannot read (setattr, delattr, vars, __dict__, __import__,
  import_module, eval, exec). String literals joined by + or by adjacency are
  read joined. There is no opt-out line. It reads tokens, not behaviour: a name
  computed some other way passes it, so a person still reads the adapter's own
  code before a release;
* a target that sets allow_private_network is a service provenance.json names
  in data_and_services (by the target's title or name), so a private network is
  reached only where the record says so;
* the bundled skills are exactly the ones the manifest declares, and every
  skill path in --previous is still present (an in place update never deletes a
  file, so a dropped skill would keep its old text forever);
* the server starts in process and lists exactly manifest.tools_count tools;
* with --previous, the name is unchanged and the version moved forward;
* with --previous, the repository is unchanged, unless
  --approved-repository-rename OLD_URL NEW_URL names exactly the previous
  release's repository and this one's, and this release is a patch release of
  an explicitly numbered previous X.Y.Z (same major and minor version). The
  argument is refused without --previous and on any release it does not
  describe, so a release workflow passes it for that one release only.

The bundle is built from an explicit allowlist with fixed timestamps, so the
same tree always gives the same bytes. The extension's own icon, icon.svg
beside manifest.json, goes at the bundle's top when it is there. A missing
icon is not refused here: the catalog's checks ask for it. A linked icon.svg
is refused, like any other linked file.
"""

from __future__ import annotations

import argparse
import ast
import asyncio
import hashlib
import importlib
import io
import json
import re
import sys
import tokenize
import tomllib
import zipfile
from pathlib import Path
from typing import Any, Callable, Optional

ROOT = Path(__file__).resolve().parents[1]
REQUIRED_FILES = ("manifest.json", "README.md", "LICENSE", "NOTICE", "pyproject.toml", "uv.lock")
# The extension's own icon. Biorouter reads it from the bundle's top, beside manifest.json.
ICON_FILE = "icon.svg"
NAME = re.compile(r"[a-z][a-z0-9]*(?:-[a-z0-9]+)*")
VERSION = re.compile(r"\d+\.\d+\.\d+")
ENV = re.compile(r"[A-Z][A-Z0-9_]{0,127}")
README_VERSION = re.compile(r"Current version: \*\*(\d+\.\d+\.\d+)\*\*")
INIT_VERSION = re.compile(r'(?m)^__version__ = "([^"]+)"')
ZIP_TIME = (2020, 1, 1, 0, 0, 0)


class Refused(SystemExit):
    def __init__(self, message: str) -> None:
        super().__init__(f"build_brxt: refused: {message}")
        self.message = message


def _version_tuple(text: str) -> tuple[int, ...]:
    return tuple(int(part) for part in text.split("."))


def _frontmatter_name(text: str) -> Optional[str]:
    match = re.match(r"---\r?\n(.*?)\r?\n---\r?\n", text, re.S)
    if not match:
        return None
    for line in match.group(1).splitlines():
        if line.startswith("name:"):
            return line.split(":", 1)[1].strip().strip("'\"")
    return None


def _count_tools(root: Path, package: str) -> list[str]:
    sys.path.insert(0, str(root / "src"))
    try:
        for cached in [m for m in sys.modules if m == package or m.startswith(package + ".")]:
            del sys.modules[cached]
        server = importlib.import_module(f"{package}.server")
        mcp = server.create_server()
        from fastmcp import Client

        async def names() -> list[str]:
            async with Client(mcp) as client:
                return sorted(t.name for t in await client.list_tools())

        return asyncio.run(names())
    finally:
        sys.path.remove(str(root / "src"))


def _warn(message: str) -> None:
    print(f"build_brxt: warning: {message}", file=sys.stderr)


SECTION_HEADING = "## Provenance and credits"
CURATED_BY = "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF."


def _rendered_from_a_record(root: Path, manifest: dict[str, Any]) -> list[str]:
    """What in the repository kit 1.1.0 writes only from a provenance record."""

    found = []
    readme = (root / "README.md").read_text(encoding="utf-8")
    if any(line.rstrip() == SECTION_HEADING for line in readme.splitlines()):
        found.append(f"README.md's '{SECTION_HEADING}' section")
    if "credits" in manifest:
        found.append("manifest.json's credits")
    if any(line.strip() == CURATED_BY for line in (root / "NOTICE").read_text(encoding="utf-8").splitlines()):
        found.append("NOTICE's curator line")
    return found


def own_imports(root: Path, package: str, prov: Any) -> dict[str, str]:
    """Module name to the first file under src/<package>/ (the vendored _kit/ left out) that imports it.

    The vendored kit's own imports are the kit's KIT_IMPORTS, which the dependency check adds itself.
    """

    source = root / "src" / package
    imports: dict[str, str] = {}
    for path in sorted(source.rglob("*.py")):
        relative = path.relative_to(root).as_posix()
        if "__pycache__" in path.parts or path.relative_to(source).parts[0] == "_kit":
            continue
        try:
            modules = prov.imported_modules(path.read_text(encoding="utf-8"))
        except prov.ProvenanceError as error:
            raise Refused(f"{relative}: {error} (PV17 reads its imports).") from None
        for module in modules:
            imports.setdefault(module, relative)
    return imports


def check_provenance(
    root: Path,
    manifest: dict[str, Any],
    package: str,
    kit_module: Any,
    prov: Any,
    warn: Callable[[str], None],
    dependencies: list[str],
) -> None:
    """PV17: the README section, NOTICE and manifest credits are what provenance.json renders."""

    record_path = root / "provenance.json"
    if not record_path.is_file():
        rendered = _rendered_from_a_record(root, manifest)
        if rendered:
            raise Refused(
                f"provenance.json is missing, but the repository carries {', '.join(rendered)}, which the kit renders "
                "from it (PV17). Restore provenance.json, or render the repository again from the spec."
            )
        warn(
            "provenance.json is missing, so the README's Provenance and credits section and NOTICE are not "
            "checked (PV17). Add a provenance key to the kit spec and render the repository again before "
            "the next release."
        )
        return
    if prov is None:
        raise Refused("provenance.json needs the kit's provenance module (kit 1.1.0 or later). Vendor the kit again.")
    try:
        record, copyright_line = prov.load_record_file(record_path.read_text(encoding="utf-8"))
        section = prov.readme_section((root / "README.md").read_text(encoding="utf-8"))
    except prov.ProvenanceError as error:
        raise Refused(f"provenance.json: {error} (PV17).") from None
    again = "Render the repository again with the kit's bin/new_adapter.py instead of editing the generated text."
    refusal = prov.dependency_refusal(record, dependencies, own_imports(root, package, prov), holder="provenance.json")
    if refusal:
        raise Refused(
            f"{refusal} (PV17). Add each one to the extension's "
            "row with use [\"dependency\"], its licence and the copyright line its own licence file gives (the MCP "
            f"Python SDK entry carries \"name\": \"mcp\"), then copy the row into the spec. {again}"
        )
    if section is None:
        raise Refused(f"README.md has no '{prov.SECTION_HEADING}' section, which provenance.json renders (PV17). {again}")
    difference = prov.first_difference(prov.render_readme_section(record), section)
    if difference:
        raise Refused(f"README.md's Provenance and credits section differs from what provenance.json renders (PV17), {difference}. {again}")
    notice = prov.render_notice(
        record,
        display_name=manifest["display_name"],
        copyright_line=copyright_line,
        kit_version=kit_module.KIT_VERSION,
        package=package,
    )
    difference = prov.first_difference(notice, (root / "NOTICE").read_text(encoding="utf-8"))
    if difference:
        raise Refused(f"NOTICE differs from what provenance.json renders (PV17), {difference}. {again}")
    expected = prov.manifest_credits(record)
    if manifest.get("credits") != expected:
        raise Refused(f"manifest.json credits must be {json.dumps(expected, ensure_ascii=False)} (PV17), found {json.dumps(manifest.get('credits'), ensure_ascii=False)}. {again}")


def kit_folder_offenders(
    root: Path,
    package: str,
    record: dict[str, Any],
    kit_modules: Optional[Any] = None,
) -> list[str]:
    """What in src/<package>/_kit/ or in vendored.json is not the vendored kit, as "path: what".

    ``record`` is vendored.json as read; ``kit_modules`` is the vendored kit's
    KIT_MODULES (kit 1.2.0), or None for an older kit, which names none. The
    folder may hold what vendored.json lists, vendored.json itself and Python's
    bytecode cache. vendored.json may list the runtime modules the kit names
    under _kit/ and flat modules of the testing half under tests/kit_testing/.
    This catches drift and a module planted beside the kit; it is not a
    boundary, since the adapter's repository holds vendored.json too.
    bin/vendor_kit.py --check, run from the kit itself, compares every byte.
    """

    runtime = f"src/{package}/_kit/"
    testing = "tests/kit_testing/"
    listed = record.get("files") if isinstance(record, dict) else None
    if not isinstance(listed, dict) or not listed:
        return [f"{runtime}vendored.json: lists no files"]
    found: list[str] = []
    for relative in sorted(listed):
        prefix = runtime if relative.startswith(runtime) else testing if relative.startswith(testing) else None
        name = relative[len(prefix):] if prefix else ""
        if not prefix or "/" in name or name.startswith(".") or not name.endswith(".py"):
            found.append(f"{relative}: vendored.json lists it, but it is not a kit file")
        elif prefix == runtime and kit_modules is not None and name not in kit_modules:
            found.append(f"{relative}: vendored.json lists it, but the vendored kit has no such module")
    if kit_modules is not None:
        for name in sorted(set(kit_modules) - {r[len(runtime):] for r in listed if r.startswith(runtime)}):
            found.append(f"{runtime}{name}: a module of the vendored kit that vendored.json does not list")
    kit_dir = root / "src" / package / "_kit"
    if kit_dir.is_dir():
        for path in sorted(kit_dir.rglob("*")):
            if "__pycache__" in path.relative_to(kit_dir).parts or (path.is_dir() and not path.is_symlink()):
                continue
            relative = path.relative_to(root).as_posix()
            if relative != f"{runtime}vendored.json" and relative not in listed:
                found.append(f"{relative}: not a file of the vendored kit (vendored.json does not list it)")
    return found


# The network floor lint (kit 1.2.0). The kit's make_client builds the adapter's
# one client from adapter.json, so the adapter's own code has no reason to name
# these: each turns the address floor, the certificate store or the tool scope
# off, or reaches around them. They are refused as code and as a string (also
# when the string is built from literals joined by + or by adjacency), never in
# a comment or a docstring, and no line opts a file out. The lint reads tokens,
# so a name computed any other way passes it: it catches the plain spellings and
# a reviewer reads the rest.
FLOOR_NAMES = frozenset(
    {
        "NetworkPolicy",
        "allow_loopback",
        "allow_private_network",
        "address_refusal",
        "_PinnedBackend",
        "_pinned_transport",
        "_vetted_addresses",
        "_ssl_context",
        "_TOOL_SCOPE",
        "_tool_scope",
        "require_tool_scope",
        "kit_testing",
        "brxt_kit_testing",
    }
)
# A client's private attributes, refused after a dot (http._network) or as a string.
FLOOR_ATTRIBUTES = frozenset(
    {
        "_network",
        "_verify",
        "_environ",
        "_targets",
        "_pace_locks",
        "_last_sent",
        "_user_agent",
        "_require_tool_scope",
        "_check_tool_scope",
    }
)
# Forms that reach an attribute or a module by a name the lint cannot read.
DYNAMIC_NAMES = frozenset(
    {"setattr", "delattr", "vars", "__dict__", "__setattr__", "__delattr__", "__getattribute__", "__import__", "import_module"}
)
# Refused as built-in calls; a method of the same name (model.eval()) is not one.
DYNAMIC_BUILTINS = frozenset({"eval", "exec"})
# Where SafeHttpClient may stand when it is not in an import: an annotation.
_ANNOTATION_BEFORE = frozenset({":", "->", "[", "|"})
_LAYOUT_TOKENS = frozenset({tokenize.COMMENT, tokenize.NL, tokenize.INDENT, tokenize.DEDENT, tokenize.ENCODING})


def _string_run(tokens: list[tokenize.TokenInfo], start: int) -> tuple[int, list[str]]:
    """The literals from ``start`` that Python joins (adjacent, or with +), and the index after them.

    Returns each literal's text and, when there is more than one, the joined
    text last. A part that is not a plain str literal (an f-string, bytes)
    stops the join.
    """

    values: list[str] = []
    i = start
    while i < len(tokens) and tokens[i].type == tokenize.STRING:
        try:
            value = ast.literal_eval(tokens[i].string)
        except (ValueError, SyntaxError):
            value = None
        if not isinstance(value, str):
            i += 1
            break
        values.append(value)
        i += 1
        if i + 1 < len(tokens) and tokens[i].string == "+" and tokens[i + 1].type == tokenize.STRING:
            i += 1
    if len(values) > 1:
        values.append("".join(values))
    return max(i, start + 1), values


def _floor_tokens(tokens: list[tokenize.TokenInfo]) -> list[tuple[int, str]]:
    """(line, what) for every floor knob in one module's significant tokens."""

    found: list[tuple[int, str]] = []
    brackets: list[tuple[str, str]] = []  # (opening bracket, the name just before it)
    statement_start, in_import = True, False
    i = 0
    while i < len(tokens):
        token = tokens[i]
        before = tokens[i - 1] if i else None
        after = tokens[i + 1].string if i + 1 < len(tokens) else ""
        if token.type == tokenize.NEWLINE:
            statement_start, in_import = True, False
            i += 1
            continue
        if statement_start:
            in_import = token.type == tokenize.NAME and token.string in ("import", "from")
            statement_start = False
        what = None
        if token.type == tokenize.OP and token.string in "([{":
            brackets.append((token.string, before.string if before is not None and before.type == tokenize.NAME else ""))
        elif token.type == tokenize.OP and token.string in ")]}":
            if brackets:
                brackets.pop()
        elif token.type == tokenize.NAME:
            name, previous = token.string, before.string if before is not None else ""
            if name in FLOOR_NAMES:
                what = name
            elif name in FLOOR_ATTRIBUTES and previous == ".":
                what = "." + name
            elif name in DYNAMIC_NAMES or (name in DYNAMIC_BUILTINS and previous != "."):
                what = name
            elif name == "SafeHttpClient" and not in_import:
                # Walk back over a dotted chain (kit.safe_http.SafeHttpClient).
                start = i
                while start >= 2 and tokens[start - 1].string == "." and tokens[start - 2].type == tokenize.NAME:
                    start -= 2
                lead = tokens[start - 1].string if start else ""
                annotation = lead in _ANNOTATION_BEFORE or (lead == "," and brackets and brackets[-1][0] == "[")
                if after in ("(", ".") or not annotation:
                    what = "SafeHttpClient used as a value"
            elif name == "resolver" and brackets and brackets[-1][0] == "(" and previous in ("(", ",") and after == "=":
                what = "resolver="
        elif token.type == tokenize.STRING:
            end, values = _string_run(tokens, i)
            reading_attribute = bool(brackets) and brackets[-1] in (("(", "getattr"), ("(", "hasattr"))
            for value in values:
                if value in FLOOR_NAMES or value in FLOOR_ATTRIBUTES or (reading_attribute and value == "SafeHttpClient"):
                    what = repr(value)
                    break
            if what:
                found.append((token.start[0], what))
            i = end
            continue
        if what:
            found.append((token.start[0], what))
        i += 1
    return found


def floor_knob_offenders(root: Path, package: str) -> list[str]:
    """Where the adapter's own code reaches for the network floor's knobs, as "path:line: what".

    Reads every module under src/<package>/ except the vendored kit (which
    kit_folder_offenders holds to the kit's own files). A module that cannot be
    read is an offender too, since it cannot be checked.
    """

    source = root / "src" / package
    found: list[str] = []
    for path in sorted(source.rglob("*.py")):
        parts = path.relative_to(source).parts
        if parts[0] == "_kit" or "__pycache__" in parts:
            continue
        relative = path.relative_to(root).as_posix()
        try:
            tokens = [
                t for t in tokenize.tokenize(io.BytesIO(path.read_bytes()).readline) if t.type not in _LAYOUT_TOKENS
            ]
        except (OSError, SyntaxError, tokenize.TokenError, UnicodeDecodeError) as error:
            found.append(f"{relative}: cannot be read ({type(error).__name__})")
            continue
        found.extend(f"{relative}:{line}: {what}" for line, what in _floor_tokens(tokens))
    return found


def _service_key(text: Any) -> str:
    return " ".join(text.split()).casefold() if isinstance(text, str) else ""


def private_network_refusal(adapter: dict[str, Any], record: Optional[dict[str, Any]]) -> Optional[str]:
    """Why a target may not serve a private network, or None.

    A target that sets allow_private_network must be a service provenance.json
    (``record``, the file as read, or None when there is none) names in
    source.data_and_services, matched by the target's title or name with case
    and spacing ignored.
    """

    source = record.get("source") if isinstance(record, dict) else None
    services = source.get("data_and_services") if isinstance(source, dict) else None
    named = {_service_key(item.get("name")) for item in services or [] if isinstance(item, dict)}
    named.discard("")
    for target in adapter.get("targets") or []:
        if not isinstance(target, dict) or not target.get("allow_private_network"):
            continue
        keys = {_service_key(target.get("title")), _service_key(target.get("name"))} - {""}
        if keys & named:
            continue
        name = target.get("name")
        title = target.get("title")
        where = "provenance.json names no such service" if record is not None else "there is no provenance.json"
        return (
            f"target {name} sets allow_private_network, but {where} in source.data_and_services "
            f"(looked for {title!r} and {name!r}). A private network is reached only for a service the "
            "record names; add it there, or take allow_private_network off the target."
        )
    return None


def host_floor_refusal(floor: Any, release: Any, spec_module: Any) -> Optional[str]:
    """Why a release may not declare this Biorouter floor, or None (kit 1.2.2).

    ``floor`` is adapter.json's minimum_biorouter_version (None when it declares
    none) and ``release`` the vendored kit's HOST_VERSION_RELEASE: the first
    Biorouter release that sends biorouter-host-version, None while the kit
    names none. A declared floor makes every tool refuse a call that states no
    version at or above it, so a floor may name only a Biorouter that sends one.
    """

    if floor is None:
        return None
    if release is None:
        return (
            f"adapter.json declares minimum_biorouter_version {floor}, but the vendored kit names no Biorouter "
            "release that sends biorouter-host-version, so the adapter would refuse every tool call on every "
            "released Biorouter. Declare no floor until a released Biorouter sends the host version: take "
            "minimum_biorouter_version out of the kit spec and render the repository again."
        )
    parse = getattr(spec_module, "parse_version", None)
    wanted = parse(release) if parse is not None else None
    if wanted is None:
        return (
            f"the vendored kit's HOST_VERSION_RELEASE {release!r} is not a version, so a floor cannot be checked "
            "against it. Vendor a reviewed kit again."
        )
    declared = parse(floor)
    if declared is None or not spec_module.version_at_least(declared, wanted):
        return (
            f"adapter.json's minimum_biorouter_version {floor} is below {release}, the first Biorouter "
            "release that sends biorouter-host-version, so a Biorouter at or above the floor but older than that "
            f"release would install the adapter and have every tool call refused. Declare {release} or later, or "
            "no floor."
        )
    return None


def check(
    root: Path,
    previous: Optional[Path] = None,
    *,
    approved_repository_rename: Optional[tuple[str, str]] = None,
    count_tools: bool = True,
    warn: Optional[Callable[[str], None]] = None,
) -> tuple[dict[str, Any], list[Path]]:
    """Run every rule and return the manifest and the files to bundle. Warnings go to `warn` (stderr by default).

    `approved_repository_rename` is the (OLD_URL, NEW_URL) pair a reviewer approved for the one patch release
    that moves the repository; see the module docstring.
    """

    warn = warn or _warn

    if approved_repository_rename is not None:
        if previous is None:
            raise Refused(
                "--approved-repository-rename needs --previous, the release whose repository it renames."
            )
        if (
            not isinstance(approved_repository_rename, tuple)
            or len(approved_repository_rename) != 2
            or not all(isinstance(url, str) and url.strip() and url == url.strip() for url in approved_repository_rename)
            or approved_repository_rename[0] == approved_repository_rename[1]
        ):
            raise Refused("--approved-repository-rename needs two different repository URLs, OLD_URL then NEW_URL.")

    for filename in REQUIRED_FILES:
        if not (root / filename).is_file():
            raise Refused(f"{filename} is missing.")
    manifest = json.loads((root / "manifest.json").read_text(encoding="utf-8"))
    project = tomllib.loads((root / "pyproject.toml").read_text(encoding="utf-8")).get("project", {})
    for key in ("name", "display_name", "description", "version", "entry_point", "repository"):
        if not isinstance(manifest.get(key), str) or not manifest[key].strip():
            raise Refused(f"manifest.json needs {key}.")
    name, version = manifest["name"], manifest["version"]
    if not NAME.fullmatch(name):
        raise Refused(f"manifest name {name!r} is not a valid extension name.")
    if not VERSION.fullmatch(version):
        raise Refused(f"manifest version {version!r} is not X.Y.Z.")
    package = name.replace("-", "_")
    source = root / "src" / package
    if not source.is_dir():
        raise Refused(f"src/{package}/ is missing.")

    init_text = (source / "__init__.py").read_text(encoding="utf-8") if (source / "__init__.py").is_file() else ""
    init_match = INIT_VERSION.search(init_text)
    readme_match = README_VERSION.search((root / "README.md").read_text(encoding="utf-8"))
    versions = {
        "manifest.json": version,
        "pyproject.toml": project.get("version"),
        f"src/{package}/__init__.py": init_match.group(1) if init_match else None,
        "README.md (Current version line)": readme_match.group(1) if readme_match else None,
    }
    if len(set(versions.values())) != 1:
        raise Refused(f"the versions disagree: {versions}. Run scripts/version.py.")
    if project.get("name") != name:
        raise Refused("pyproject project.name must equal the manifest name.")
    if manifest["entry_point"] not in (project.get("scripts") or {}):
        raise Refused("the manifest entry_point is not a pyproject script.")
    dependencies = project.get("dependencies") or []
    fastmcp = [d for d in dependencies if re.match(r"fastmcp\b", d)]
    if not fastmcp or not any(">=4" in d and "<5" in d for d in fastmcp):
        raise Refused("pyproject must depend on fastmcp>=4.0,<5.")

    lock = tomllib.loads((root / "uv.lock").read_text(encoding="utf-8"))
    packages = lock.get("package") or []
    locked_fastmcp = [p.get("version", "") for p in packages if p.get("name") == "fastmcp"]
    if not locked_fastmcp or not all(v.split(".")[0] == "4" for v in locked_fastmcp):
        raise Refused(f"uv.lock must pin fastmcp 4 (found {locked_fastmcp or 'none'}).")
    own = [p for p in packages if p.get("name") == name]
    if not own or own[0].get("version") != version:
        raise Refused("uv.lock was made for another version of this project. Run uv lock.")

    env_vars = manifest.get("env_vars")
    if not isinstance(env_vars, list):
        raise Refused("manifest env_vars must be a list.")
    declared: dict[str, dict[str, Any]] = {}
    for item in env_vars:
        key = item.get("key", "") if isinstance(item, dict) else ""
        if not ENV.fullmatch(key):
            raise Refused(f"env var {key!r} is not an upper case name.")
        if key in declared:
            raise Refused(f"env var {key} is declared twice.")
        if item.get("secret") and item.get("default"):
            raise Refused(f"secret {key} must not have a default.")
        if item.get("secret") and item.get("auto_propagate"):
            raise Refused(f"secret {key} must not be auto propagated from the machine.")
        declared[key] = item

    sys.path.insert(0, str(root / "src"))
    try:
        for cached in [m for m in sys.modules if m == package or m.startswith(package + ".")]:
            del sys.modules[cached]
        spec_module = importlib.import_module(f"{package}._kit.spec")
        kit_module = importlib.import_module(f"{package}._kit")
        try:
            provenance_module = importlib.import_module(f"{package}._kit.provenance")
        except ModuleNotFoundError as error:
            # A kit vendored before 1.1.0 has no provenance module.
            if error.name != f"{package}._kit.provenance":
                raise
            provenance_module = None
        spec = spec_module.load_adapter_spec((source / "adapter.json").read_text(encoding="utf-8"))
    finally:
        sys.path.remove(str(root / "src"))
    if spec.id != name or spec.display_name != manifest["display_name"]:
        raise Refused("adapter.json id and display_name must equal the manifest's.")
    floor = getattr(spec, "minimum_biorouter_version", None)
    if manifest.get("minimum_biorouter_version") != floor:
        # Biorouter refuses to install a bundle above its own version, and the
        # adapter refuses to run on one below the floor it declares: the two agree.
        raise Refused(
            f"manifest.json minimum_biorouter_version must equal adapter.json's ({floor or 'absent'}), found "
            f"{manifest.get('minimum_biorouter_version') or 'absent'}. Render the repository again from the spec."
        )
    refusal = host_floor_refusal(floor, getattr(kit_module, "HOST_VERSION_RELEASE", None), spec_module)
    if refusal:
        raise Refused(refusal)
    credentials = set(spec.credential_envs())
    for env in spec.environment_names():
        if env not in declared:
            raise Refused(f"adapter.json reads {env}, which manifest.json does not declare.")
    for env in credentials:
        if not declared[env].get("secret"):
            raise Refused(f"{env} is a credential and must be declared secret.")
    secrets = set(spec.secret_envs())
    for key, item in declared.items():
        if item.get("secret") and key not in secrets:
            raise Refused(f"secret {key} is neither a target credential nor an extra_secrets entry in adapter.json.")
    for env in secrets - credentials:
        if env not in declared or not declared[env].get("secret"):
            raise Refused(f"extra secret {env} must be declared secret in manifest.json.")
    if spec.log_level_env and spec.kind != "tombstone" and spec.log_level_env not in declared:
        raise Refused(f"log_level_env {spec.log_level_env} is not declared in manifest.json.")
    if spec.kind == "tombstone" and env_vars:
        raise Refused("a tombstone declares no env_vars: it reads no credential and no setting.")

    vendored_record = source / "_kit" / "vendored.json"
    if not vendored_record.is_file():
        raise Refused("src/<package>/_kit/vendored.json is missing. Run the kit's bin/vendor_kit.py.")
    record = json.loads(vendored_record.read_text(encoding="utf-8"))
    if record.get("kit_version") != kit_module.KIT_VERSION:
        raise Refused("the vendored kit version does not match _kit/vendored.json.")
    for relative, digest in sorted((record.get("files") or {}).items()):
        path = root / relative
        if not path.is_file() or hashlib.sha256(path.read_bytes()).hexdigest() != digest:
            raise Refused(f"vendored kit file {relative} was changed or removed. Vendor the kit again.")
    strays = kit_folder_offenders(root, package, record, getattr(kit_module, "KIT_MODULES", None))
    if strays:
        raise Refused(
            f"src/{package}/_kit/ holds the vendored kit and nothing else ({'; '.join(strays)}). Put the adapter's "
            "own modules outside _kit/ and vendor the kit again with the kit's bin/vendor_kit.py."
        )
    check_provenance(root, manifest, package, kit_module, provenance_module, warn, list(dependencies))

    offenders = floor_knob_offenders(root, package)
    if offenders:
        raise Refused(
            "the network floor lint: the adapter's own code may not name the kit's network policy, its private "
            "parts, its tool scope or its testing half, pass resolver=, use SafeHttpClient outside an import or an "
            "annotation, or reach a name by setattr, vars, __dict__, a dynamic import, eval or exec; make_client "
            f"builds the client from adapter.json ({'; '.join(offenders)}). The lint reads plain spellings only, so a "
            "person still reads the adapter's own code before a release."
        )
    record_path = root / "provenance.json"
    raw_record = json.loads(record_path.read_text(encoding="utf-8")) if record_path.is_file() else None
    refusal = private_network_refusal(json.loads((source / "adapter.json").read_text(encoding="utf-8")), raw_record)
    if refusal:
        raise Refused(refusal)

    skills_dir = root / "skills"
    found = sorted(p.parent.name for p in skills_dir.glob("*/SKILL.md")) if skills_dir.is_dir() else []
    declared_skills = sorted(s["name"] for s in manifest.get("skills") or [])
    if found != declared_skills:
        raise Refused(f"bundled skills {found} differ from the manifest's {declared_skills}.")
    for skill in found:
        if _frontmatter_name((skills_dir / skill / "SKILL.md").read_text(encoding="utf-8")) != skill:
            raise Refused(f"skills/{skill}/SKILL.md must name itself {skill} in its frontmatter.")

    if previous is not None:
        with zipfile.ZipFile(previous) as archive:
            previous_names = set(archive.namelist())
            previous_manifest = json.loads(archive.read("manifest.json"))
        if previous_manifest.get("name") != name:
            raise Refused("the manifest name changed since the previous release.")
        previous_repository = previous_manifest.get("repository")
        repository = manifest["repository"]
        previous_version = previous_manifest.get("version", "0.0.0")
        previous_core = VERSION.match(str(previous_version))
        current_parts = _version_tuple(version)
        previous_parts = _version_tuple(previous_core.group(0)) if previous_core else ()
        if approved_repository_rename is not None:
            old_url, new_url = approved_repository_rename
            if previous_repository != old_url or repository != new_url:
                raise Refused(
                    f"--approved-repository-rename {old_url} {new_url} does not match this release: the previous "
                    f"release's repository is {previous_repository!r} and this one's is {repository!r}. Pass it "
                    "only for the release that moves the repository."
                )
            if (
                "version" not in previous_manifest
                or not isinstance(previous_version, str)
                or not VERSION.fullmatch(previous_version)
                or previous_parts[:2] != current_parts[:2]
            ):
                raise Refused(
                    "an approved manifest repository change requires a patch release of an explicitly numbered "
                    f"previous X.Y.Z with the same major and minor version (previous {previous_version!r}, this "
                    f"release {version})."
                )
        elif previous_repository != repository:
            raise Refused(
                "the manifest repository changed since the previous release. A reviewed rename is passed as "
                "--approved-repository-rename OLD_URL NEW_URL in its patch release."
            )
        if previous_parts and current_parts <= previous_parts:
            raise Refused(f"version {version} does not move forward from {previous_version}.")
        previous_skills = {n for n in previous_names if n.startswith("skills/") and n.endswith("/SKILL.md")}
        current_skills = {f"skills/{s}/SKILL.md" for s in found}
        missing = sorted(previous_skills - current_skills)
        if missing:
            raise Refused(
                f"the previous release bundled {missing}. Keep every bundled skill path "
                "(rewrite it as a moved notice if it is no longer needed)."
            )

    if count_tools:
        tools = _count_tools(root, package)
        if manifest.get("tools_count") != len(tools):
            raise Refused(f"manifest tools_count is {manifest.get('tools_count')}, the server lists {len(tools)}: {tools}.")
        missing_kit_tools = sorted(set(spec.tool_names()) - set(tools))
        if missing_kit_tools:
            raise Refused(f"the server does not list the kit tools {missing_kit_tools}.")

    files = [root / f for f in REQUIRED_FILES]
    icon = root / ICON_FILE
    # is_symlink as well, so a link (even a broken one) meets the refusal below instead of being skipped.
    if icon.is_file() or icon.is_symlink():
        files.append(icon)
    files += sorted(p for p in source.rglob("*.py") if "__pycache__" not in p.parts)
    files += [source / "adapter.json", vendored_record]
    files += [skills_dir / s / "SKILL.md" for s in found]
    for path in files:
        if path.is_symlink():
            raise Refused(f"{path.relative_to(root)} is a symbolic link.")
        relative = path.relative_to(root).as_posix()
        if any(part.startswith(".") for part in Path(relative).parts):
            raise Refused(f"{relative} is a hidden path.")
    return manifest, files


def build(root: Path, out: Path, files: list[Path], manifest: dict[str, Any]) -> tuple[Path, Path, str]:
    name, version = manifest["name"], manifest["version"]
    out.mkdir(parents=True, exist_ok=True)
    stable = out / f"{name}.brxt"
    versioned = out / f"{name}-{version}.brxt"
    with zipfile.ZipFile(stable, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        for path in sorted(files, key=lambda p: p.relative_to(root).as_posix()):
            info = zipfile.ZipInfo(path.relative_to(root).as_posix(), date_time=ZIP_TIME)
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o100644 << 16
            archive.writestr(info, path.read_bytes())
    data = stable.read_bytes()
    versioned.write_bytes(data)
    digest = hashlib.sha256(data).hexdigest()
    (out / "SHA256SUMS").write_text(f"{digest}  {stable.name}\n{digest}  {versioned.name}\n", encoding="utf-8")
    return stable, versioned, digest


def main(argv: Optional[list[str]] = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--previous", type=Path, help="the previous release's <id>.brxt, for the skill path and identity checks")
    parser.add_argument("--out", type=Path, default=ROOT / "dist")
    parser.add_argument(
        "--approved-repository-rename",
        nargs=2,
        metavar=("OLD_URL", "NEW_URL"),
        help="the reviewed repository move this patch release makes: the previous release's manifest repository, "
        "then this one's. Needs --previous.",
    )
    parser.add_argument("--check", action="store_true", help="run the checks and write nothing")
    args = parser.parse_args(argv)
    rename = tuple(args.approved_repository_rename) if args.approved_repository_rename is not None else None
    manifest, files = check(ROOT, args.previous, approved_repository_rename=rename)
    if args.check:
        print(f"{manifest['name']} {manifest['version']}: every release check passed ({len(files)} files).")
        return 0
    stable, versioned, digest = build(ROOT, args.out, files, manifest)
    print(f"{stable.name} and {versioned.name}: {len(files)} files, {stable.stat().st_size} bytes, SHA-256 {digest}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
