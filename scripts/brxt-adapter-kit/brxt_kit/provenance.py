"""An adapter's provenance record, and the README section and NOTICE rendered from it.

The record is the extension's row in Biorouter's ``landing/catalog/extensions.json``
in miniature: ``{"source": {...}, "contributors": [...]}``, with the field names
of a format 2 row (docs/extensions/provenance.md). ``bin/new_adapter.py`` takes it
from the spec's ``provenance`` key and writes it to the adapter's
``provenance.json``; ``scripts/build_brxt.py`` renders it again and refuses a
bundle whose README section, NOTICE or manifest ``credits`` differ (PV17).

A kit record must also be one the kit can ship (``check_kit_record``: nothing bundled,
nothing copied whose licence text would have to ship) and list a ``dependency``
upstream for every distribution the adapter depends on (``missing_dependencies``):
each package its pyproject.toml declares, each one the vendored kit imports
(``KIT_IMPORTS``; mcp is one, and no pyproject.toml declares it), and each one the
adapter's own modules import, read from their import statements and named through
the explicit ``IMPORT_DISTRIBUTIONS`` map. The renderers themselves take any valid
record, since a hand-made repository follows the same format.

``credit_line`` and ``origin_sentence`` port ``creditLine`` and ``originSentence``
of ``landing/scripts/lib/catalog-rules.mjs`` for an extension row, so the line a
README prints is the line ``landing/credits.json`` publishes for the same row. The
kit's tests compare the two for every row of the catalog.

No network, no file system: callers pass parsed data and text.
"""

from __future__ import annotations

import ast
import copy
import json
import re
from typing import Any, Iterable, Mapping, Optional

RECORD_FILE = "provenance.json"
RECORD_VERSION = 1

CURATED_BY = "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF."
MADE_BY_LAB_STEM = "Made by the Baranzini Lab (Wanjun Gu, UCSF)"
MADE_BY_LAB = f"{MADE_BY_LAB_STEM}."
PACKAGED_BY_LAB = "packaged for Biorouter by the Baranzini Lab"
EXTENSION_BY_LAB = "extension by the Baranzini Lab"
LAB_COPYRIGHT_HOLDER = "Baranzini Lab, University of California, San Francisco"
CREDIT_LINE_MAX = 120

SECTION_HEADING = "## Provenance and credits"
GENERATED_COMMENT = (
    "<!-- Generated from provenance.json by the Biorouter BRXT adapter kit. "
    "Do not edit by hand: scripts/build_brxt.py refuses a section that differs (PV17). -->"
)

ORIGINS = ("in-house", "ideas-derived", "adapted", "third-party")
USES = ("text", "code", "data", "bundled", "bundled-modified", "dependency", "launched", "hosted")
ORIGIN_COPY_USES = ("text", "code", "data", "bundled-modified")
THIRD_PARTY_USES = ("text", "code", "data", "bundled", "bundled-modified", "launched", "hosted")
RUN_USES = ("bundled", "bundled-modified", "launched")
BRIDGE_USES = ("hosted",)
#: Material redistributed with the item, whose licence text and copyright line are owed (SHIPPED_USES in catalog-rules.mjs).
SHIPPED_USES = ("text", "code", "data", "bundled", "bundled-modified")
#: The uses that make a source a component NOTICE must name, with its copyright and licence: every use
#: but hosted. A hosted service runs on its publisher's servers, so nothing of it ships or runs here.
NOTICE_COMPONENT_USES = SHIPPED_USES + ("launched", "dependency")
#: The uses a kit adapter cannot carry: the kit bundles only the adapter's own files and writes no
#: licenses/ folder, so it cannot ship an outside component or the licence text it would owe.
KIT_REFUSED_USES = ("bundled", "bundled-modified")
PUBLICATION_KINDS = ("guideline", "paper")
APPLIES_TO = ("current", "earlier")

#: The Python distribution behind each module name an extension's code imports, for every
#: outside package the BAAM extension repositories import directly. The dependency check
#: knows a module only through this map: a module not in it is not read as a dependency, so
#: an adapter that imports another package declares it in pyproject.toml, or the kit adds it
#: here. docs/extensions/brxt-adapter-kit.md lists the same pairs, and a kit test holds the two equal.
IMPORT_DISTRIBUTIONS = {
    "cellxgene_census": "cellxgene-census",
    "fastmcp": "fastmcp",
    "filelock": "filelock",
    "httpx": "httpx",
    "httpx2": "httpx2",
    "keyring": "keyring",
    "lamindb": "lamindb",
    "lamindb_setup": "lamindb-setup",
    "markitdown": "markitdown",
    "mcp": "mcp",
    "neo4j": "neo4j",
    "opentrons": "opentrons",
    "pydantic": "pydantic",
    "pymssql": "pymssql",
    "rdkit": "rdkit",
    "requests": "requests",
    "rowan": "rowan-python",
    "sqlglot": "sqlglot",
    "stjames": "stjames",
    "tiledbsoma": "tiledbsoma",
}
#: The modules the kit's runtime half (vendored as src/<package>/_kit/) imports, so every kit
#: adapter imports them whatever its pyproject.toml declares. mcp (the MCP Python SDK) arrives
#: with fastmcp and is declared nowhere; a kit test reads brxt_kit/ and holds this list to it.
KIT_IMPORTS = ("fastmcp", "httpx", "mcp", "pydantic")

ORIGIN_SENTENCES = {
    "in-house": "Original work of the Baranzini Lab.",
    "ideas-derived": "Written by the Baranzini Lab. The sources below shaped its design; none of their text or code is included.",
    "adapted": "Includes text or code from the sources below, changed for Biorouter. Their licences and copyright lines ship with it.",
    "third-party": "The sources below, kept largely as published and packaged for Biorouter. Their licences and copyright lines ship with it.",
    "third-party-extension": "The program below does the work; the Baranzini Lab wrote the extension around it.",
    "third-party-bridge": "The service below, run by its publisher, does the work; the Baranzini Lab wrote the extension that forwards calls to it.",
}

#: How each use reads in the README and NOTICE.
USE_WORDS = {
    "text": "text copied",
    "code": "code copied",
    "data": "data copied",
    "bundled": "bundled",
    "bundled-modified": "bundled with changes",
    "dependency": "installed as a dependency",
    "launched": "launched at run time",
    "hosted": "run by its publisher, which the extension forwards calls to",
}

_RECORD_KEYS = {"source", "contributors"}
_FILE_KEYS = {"kit_provenance", "copyright", "source", "contributors"}
_SOURCE_KEYS = {
    "origin", "upstreams", "ideas_from", "data_and_services", "references", "refused_sources",
    "changes", "built_with", "content_moved_to", "maintained_here",
}
_UPSTREAM_KEYS = {
    "kind", "repo", "display", "name", "url", "doi", "path", "commit", "version", "licence", "licence_note",
    "licence_file", "copyright", "copyright_note", "credit", "people", "people_basis", "use", "what", "files",
    "via", "upstream_notice", "owner", "taken", "cite",
}
_IDEA_KEYS = {
    "kind", "name", "display", "repo", "url", "doi", "cite", "credit", "people", "people_basis", "what", "evidence",
    "applies_to", "version_read", "licence", "skills",
}
_DATA_KEYS = {"kind", "name", "url", "terms", "credit", "cite", "how"}
_REFERENCE_KEYS = {"kind", "name", "url", "doi", "cite", "credit", "note"}
_REFUSED_KEYS = {"kind", "name", "repo", "url", "licence", "reason", "note"}
_CONTRIBUTOR_KEYS = {"name", "affiliation", "role"}

_HTTP = re.compile(r"^https?://[^\s\"'<>]+$", re.I)
_COMMIT = re.compile(r"^[0-9a-f]{7,40}$")
_YEAR = re.compile(r"^\d{4}$")
_MARKDOWN_SPECIAL = re.compile(r"([\\`*\[\]<>|])")
_MARKDOWN_ESCAPE = re.compile(r"\\([!-/:-@\[-`{-~])")


class ProvenanceError(ValueError):
    """A provenance record that cannot be rendered as it stands."""


# --------------------------------------------------------------------------- helpers


def _filled(value: Any) -> bool:
    return isinstance(value, str) and value.strip() != ""


def _text(value: Any) -> Optional[str]:
    return value.strip() if _filled(value) else None


def _list(value: Any) -> list[Any]:
    return value if isinstance(value, list) else []


def uses_of(u: Mapping[str, Any]) -> list[str]:
    return [x for x in _list(u.get("use")) if isinstance(x, str)]


def _has_any(u: Mapping[str, Any], uses: Iterable[str]) -> bool:
    wanted = set(uses)
    return any(x in wanted for x in uses_of(u))


def is_lab_owned(u: Mapping[str, Any]) -> bool:
    return u.get("owner") == "lab"


def licence_tokens(expr: Any) -> list[str]:
    """SPDX expression to licence ids, as catalog-rules.mjs licenceTokens reads it."""

    text = re.sub(r"[()]", " ", "" if expr is None else str(expr))
    return [t for t in re.split(r"\s+(?:AND|OR|WITH)\s+|\s+", text) if t and t not in ("AND", "OR")]


def source_key(u: Mapping[str, Any]) -> str:
    for key in ("repo", "url", "doi", "display", "name"):
        if u.get(key) is not None:
            return str(u[key])
    return ""


def source_name(u: Mapping[str, Any]) -> str:
    """The short name a line shows: display, else name, else the repository's name, else the URL."""

    if _filled(u.get("display")):
        return u["display"]
    if _filled(u.get("name")):
        return u["name"]
    if _filled(u.get("repo")):
        return str(u["repo"]).split("/")[-1]
    return u["url"] if u.get("url") is not None else "an unnamed source"


def source_url(u: Mapping[str, Any]) -> Optional[str]:
    if _filled(u.get("url")):
        return u["url"]
    if _filled(u.get("doi")):
        return f"https://doi.org/{u['doi']}"
    return None


def http_url(value: Any) -> Optional[str]:
    """`value` when it is an http(s) URL, else None: a record value never becomes another kind of link."""

    return value.strip() if isinstance(value, str) and _HTTP.match(value.strip()) else None


def pin_text(u: Mapping[str, Any]) -> Optional[str]:
    """'version 0.9.3', 'commit 7e9d133', 'DOI 10.x/y' or None, as credits.json pins a source."""

    if u.get("kind") in PUBLICATION_KINDS:
        return f"DOI {u['doi'].strip()}" if _filled(u.get("doi")) else None
    version = _text(u.get("version"))
    if version:
        return "version " + re.sub(r"^v(?=\d)", "", version)
    commit = u.get("commit")
    if isinstance(commit, str) and _COMMIT.match(commit):
        return f"commit {commit[:7]}"
    return None


def lab_copyright_line(year: Any, holder: str = LAB_COPYRIGHT_HOLDER) -> str:
    return f"Copyright {year} {holder}"


_LAB_COPYRIGHT_LINE = re.compile(r"Copyright \d{4} " + re.escape(LAB_COPYRIGHT_HOLDER))


def is_lab_copyright_line(line: Any) -> bool:
    """True for 'Copyright <four digit year> Baranzini Lab, University of California, San Francisco' exactly."""

    return isinstance(line, str) and _LAB_COPYRIGHT_LINE.fullmatch(line) is not None


_REQUIREMENT_NAME = re.compile(r"\s*([A-Za-z0-9](?:[A-Za-z0-9._-]*[A-Za-z0-9])?)")
_PYPI_PROJECT = re.compile(r"^https?://pypi\.org/project/([^/?#]+)", re.I)


def package_key(name: Any) -> str:
    """A Python package name as PEP 503 compares it: lower case, runs of -, _ and . as one -."""

    return re.sub(r"[-_.]+", "-", str(name).strip()).lower()


def requirement_names(requirements: Iterable[Any]) -> list[str]:
    """The package names of PEP 508 requirements ('rdkit==2026.9.2; sys_platform != "win32"' is rdkit), once each, in order."""

    names: list[str] = []
    seen: set[str] = set()
    for requirement in requirements:
        match = _REQUIREMENT_NAME.match(str(requirement))
        if match and package_key(match.group(1)) not in seen:
            seen.add(package_key(match.group(1)))
            names.append(match.group(1))
    return names


def _dependency_keys(u: Mapping[str, Any]) -> set[str]:
    keys = {package_key(u[k]) for k in ("display", "name") if _filled(u.get(k))}
    if _filled(u.get("repo")):
        keys.add(package_key(str(u["repo"]).split("/")[-1]))
    match = _PYPI_PROJECT.match(str(u.get("url") or ""))
    if match:
        keys.add(package_key(match.group(1)))
    return keys


def imported_modules(text: str) -> list[str]:
    """The top-level module of every absolute import statement in Python source `text`, once each, in order.

    Only `import x` and `from x import y` are read, wherever they sit (a function body
    included); relative imports are skipped, and a module named only in a string, as
    importlib.import_module takes it, is not seen. Nothing is run.
    """

    try:
        tree = ast.parse(text)
    except SyntaxError as error:
        raise ProvenanceError(f"the module does not parse as Python: {error.msg} at line {error.lineno}") from None
    modules: list[str] = []
    statements = [n for n in ast.walk(tree) if isinstance(n, (ast.Import, ast.ImportFrom))]
    for node in sorted(statements, key=lambda n: (n.lineno, n.col_offset)):
        if isinstance(node, ast.Import):
            names = [alias.name for alias in node.names]
        elif isinstance(node, ast.ImportFrom) and node.level == 0 and node.module:
            names = [node.module]
        else:
            continue
        for name in names:
            top = name.split(".")[0]
            if top not in modules:
                modules.append(top)
    return modules


def required_dependencies(requirements: Iterable[Any], imports: Optional[Mapping[str, str]] = None) -> dict[str, str]:
    """Every distribution a kit adapter's record lists as a dependency upstream, with why, in order.

    That is each package `requirements` (pyproject.toml's dependencies) names, each
    distribution behind a module the vendored kit imports (KIT_IMPORTS), and each one
    behind a module the adapter's own code imports (`imports`, module name to the file
    that imports it), named through IMPORT_DISTRIBUTIONS. A module the map does not
    name, the standard library and the adapter's own package among them, adds nothing.
    """

    needed: dict[str, str] = {}
    seen: set[str] = set()

    def add(name: str, why: str) -> None:
        if package_key(name) not in seen:
            seen.add(package_key(name))
            needed[name] = why

    for name in requirement_names(requirements):
        add(name, "pyproject.toml declares it")
    for module in KIT_IMPORTS:
        add(IMPORT_DISTRIBUTIONS[module], f"the vendored kit imports {module}")
    for module, where in (imports or {}).items():
        if module in IMPORT_DISTRIBUTIONS:
            add(IMPORT_DISTRIBUTIONS[module], f"{where} imports {module}")
    return needed


def missing_dependencies(
    record: Mapping[str, Any], requirements: Iterable[Any], imports: Optional[Mapping[str, str]] = None
) -> list[str]:
    """The distributions required_dependencies names that no `dependency` upstream of the record names.

    An upstream names a package by its display, its name, its repository's name or a
    https://pypi.org/project/<name> address, compared as package_key compares them, so
    the MCP Python SDK's entry carries "name": "mcp".
    """

    named: set[str] = set()
    for u in _list(record.get("source", {}).get("upstreams")):
        if isinstance(u, dict) and "dependency" in uses_of(u):
            named |= _dependency_keys(u)
    return [name for name in required_dependencies(requirements, imports) if package_key(name) not in named]


def dependency_refusal(
    record: Mapping[str, Any],
    requirements: Iterable[Any],
    imports: Optional[Mapping[str, str]] = None,
    *,
    holder: str = "the record",
) -> Optional[str]:
    """None when the record names every required dependency, else the start of the refusal: what is missing and why."""

    missing = missing_dependencies(record, requirements, imports)
    if not missing:
        return None
    why = required_dependencies(requirements, imports)
    return (
        f"the adapter depends on {', '.join(missing)} ({'; '.join(f'{name}: {why[name]}' for name in missing)}), "
        f"which {holder} lists as no dependency upstream, so NOTICE leaves them out"
    )


def _licence_text_waived(u: Mapping[str, Any]) -> bool:
    """CC0-1.0, or the lab's own Apache-2.0 material, which the repository's LICENSE covers (noticeSources)."""

    ids = licence_tokens(u.get("licence"))
    if ids and all(t == "CC0-1.0" for t in ids):
        return True
    return is_lab_owned(u) and bool(ids) and all(t == "Apache-2.0" for t in ids)


def kit_record_problems(record: Mapping[str, Any]) -> list[str]:
    """What a kit adapter's record lists that the kit cannot ship as the licence asks.

    The kit bundles only the adapter's own files (build_brxt.py's allowlist) and writes no
    licenses/ folder and no source's NOTICE text. So a kit record bundles no other component,
    copies no text, code or data whose licence asks for its licence text to ship with it
    (everything but CC0-1.0 and the lab's own Apache-2.0 material), and sets upstream_notice on
    no source it copies. A dependency, a launched program or a hosted service ships nothing, so
    its upstream_notice is only a record and is accepted.
    """

    problems = []
    for u in _list(record.get("source", {}).get("upstreams")):
        if not isinstance(u, dict):
            continue
        name = source_name(u)
        refused = [x for x in uses_of(u) if x in KIT_REFUSED_USES]
        shipped = [x for x in uses_of(u) if x in SHIPPED_USES]
        if refused:
            problems.append(
                f"{name} is {' and '.join(USE_WORDS[x] for x in refused)}, but a kit adapter bundles only its own files "
                "and ships no licence text, so it bundles no other component"
            )
        elif shipped and u.get("upstream_notice") is True:
            problems.append(f"{name} sets upstream_notice, but the kit ships no source's NOTICE text, so a kit adapter copies nothing from it")
        elif shipped and not _licence_text_waived(u):
            problems.append(
                f"{name} is {' and '.join(USE_WORDS[x] for x in shipped)} under {_one_line(u.get('licence'))}, which asks for its "
                "licence text to ship with it, and the kit writes no licenses/ folder"
            )
    return problems


def check_kit_record(record: Mapping[str, Any]) -> None:
    """Raise ProvenanceError when kit_record_problems finds anything."""

    problems = kit_record_problems(record)
    if problems:
        raise ProvenanceError(
            "the kit cannot carry this record: " + "; ".join(problems)
            + ". Build such an extension by hand (docs/extensions/provenance.md, licence files by licence)."
        )


def current_ideas(record: Mapping[str, Any]) -> list[Mapping[str, Any]]:
    return [i for i in _list(record.get("source", {}).get("ideas_from")) if isinstance(i, dict) and i.get("applies_to") == "current"]


def notice_components(record: Mapping[str, Any]) -> list[Mapping[str, Any]]:
    """The sources NOTICE names: every upstream it copies from, bundles, launches or depends on (all but hosted ones)."""

    return [u for u in _list(record.get("source", {}).get("upstreams")) if _has_any(u, NOTICE_COMPONENT_USES)]


# --------------------------------------------------------------------------- the line


def _primary_sources(record: Mapping[str, Any]) -> list[Mapping[str, Any]]:
    source = record.get("source", {})
    origin = source.get("origin")
    if origin == "ideas-derived":
        return current_ideas(record)
    external = [u for u in _list(source.get("upstreams")) if not is_lab_owned(u)]
    if origin == "adapted":
        return [u for u in external if _has_any(u, ORIGIN_COPY_USES)]
    if origin == "third-party":
        made = [u for u in external if _has_any(u, THIRD_PARTY_USES)]
        runs = [u for u in made if _has_any(u, RUN_USES)]
        bridged = [u for u in made if not _has_any(u, RUN_USES) and _has_any(u, BRIDGE_USES)]
        return runs + bridged + [u for u in made if u not in runs and u not in bridged]
    return []


def _group_sources(entries: list[Mapping[str, Any]]) -> list[dict[str, Any]]:
    groups: dict[str, dict[str, Any]] = {}
    for u in entries:
        key = source_key(u)
        if key not in groups:
            groups[key] = {"name": source_name(u), "credit": u.get("credit"), "version": u.get("version"), "licences": [], "entries": []}
        group = groups[key]
        group["entries"].append(u)
        for token in licence_tokens(u.get("licence")):
            if token not in group["licences"]:
                group["licences"].append(token)
        if not group["credit"] and u.get("credit"):
            group["credit"] = u["credit"]
        if not group["version"] and u.get("version"):
            group["version"] = u["version"]
    return list(groups.values())


def _bridges(record: Mapping[str, Any], groups: list[dict[str, Any]]) -> bool:
    if record.get("source", {}).get("origin") != "third-party" or not groups:
        return False
    lead = groups[0]["entries"]
    return not any(_has_any(u, RUN_USES) for u in lead) and any(_has_any(u, BRIDGE_USES) for u in lead)


_UNRECORDED = "a source not yet recorded"


def credit_line(record: Mapping[str, Any]) -> str:
    """The one line a card, the app, the README and the manifest print (creditLine, extension catalog)."""

    origin = record.get("source", {}).get("origin")
    if origin == "in-house":
        return MADE_BY_LAB
    groups = _group_sources(_primary_sources(record))
    first = groups[0] if groups else None
    others = max(0, len(groups) - 1)
    name = first["name"] if first else _UNRECORDED
    credit = (first["credit"] if first else None) or "an uncredited author"
    lic = ", ".join(first["licences"]) if first and first["licences"] else "licence not recorded"

    def build(with_more: bool) -> str:
        more = f" and {others} more" if with_more and others > 0 else ""
        if origin == "ideas-derived":
            by = f" ({first['credit']})" if first and first["credit"] and first["credit"] != first["name"] else ""
            return f"{MADE_BY_LAB_STEM}, with ideas from {name}{by}{more}."
        if not first:
            if origin == "adapted":
                return f"Adapted from {_UNRECORDED}."
            if origin == "third-party":
                return f"Runs {_UNRECORDED}; {EXTENSION_BY_LAB}."
            return f'Provenance not recorded (origin "{origin}").'
        if origin == "adapted":
            return f"Adapted from {name} by {credit} ({lic}){more}."
        if _bridges(record, groups):
            return f"Bridges to {name} by {credit}{more}; {EXTENSION_BY_LAB}."
        if origin == "third-party":
            version = f" {first['version']}" if first["version"] else ""
            return f"Runs {name}{version} by {credit} ({lic}){more}; {EXTENSION_BY_LAB}."
        return f'Provenance not recorded (origin "{origin}").'

    long = build(True)
    return build(False) if len(long) > CREDIT_LINE_MAX else long


def origin_sentence(record: Mapping[str, Any]) -> str:
    """The sentence a full record opens with (originSentence, extension catalog)."""

    origin = record.get("source", {}).get("origin")
    if _bridges(record, _group_sources(_primary_sources(record))):
        return ORIGIN_SENTENCES["third-party-bridge"]
    if origin == "third-party":
        return ORIGIN_SENTENCES["third-party-extension"]
    return ORIGIN_SENTENCES.get(origin, f'Provenance not recorded (origin "{origin}").')


def manifest_credits(record: Mapping[str, Any]) -> dict[str, str]:
    """The machine-readable copy manifest.json carries under `credits`."""

    return {"origin": record["source"]["origin"], "line": credit_line(record), "curated_by": CURATED_BY}


# --------------------------------------------------------------------------- validation


def _refuse_unknown(where: str, data: Mapping[str, Any], allowed: set[str]) -> None:
    unknown = sorted(set(data) - allowed)
    if unknown:
        raise ProvenanceError(f"{where} has unknown keys: {', '.join(unknown)}")


def _objects(where: str, value: Any) -> list[dict[str, Any]]:
    if value is None:
        return []
    if not isinstance(value, list) or not all(isinstance(v, dict) for v in value):
        raise ProvenanceError(f"{where} must be a list of objects")
    return value


def _names(where: str, value: Any) -> None:
    if value is not None and (not isinstance(value, list) or not all(_filled(v) for v in value)):
        raise ProvenanceError(f"{where} must be a list of names")


def load_provenance(data: Any) -> dict[str, Any]:
    """Validate a provenance record ({source, contributors}) and return a copy of it."""

    if not isinstance(data, dict):
        raise ProvenanceError("provenance must be an object with source and contributors")
    _refuse_unknown("provenance", data, _RECORD_KEYS)
    record = copy.deepcopy(data)
    source = record.get("source")
    if not isinstance(source, dict):
        raise ProvenanceError("provenance.source must be an object")
    _refuse_unknown("provenance.source", source, _SOURCE_KEYS)
    origin = source.get("origin")
    if origin not in ORIGINS:
        raise ProvenanceError(f"provenance.source.origin must be one of {', '.join(ORIGINS)} (it is {origin!r})")

    upstreams = _objects("provenance.source.upstreams", source.get("upstreams"))
    for n, u in enumerate(upstreams):
        where = f"provenance.source.upstreams[{n}] ({source_key(u) or 'unnamed'})"
        _refuse_unknown(where, u, _UPSTREAM_KEYS)
        uses = u.get("use")
        if not isinstance(uses, list) or not uses or not all(isinstance(x, str) for x in uses):
            raise ProvenanceError(f"{where}: use must be a non-empty list of {', '.join(USES)}")
        unknown = sorted(set(uses) - set(USES))
        if unknown:
            raise ProvenanceError(f"{where}: use {', '.join(unknown)} is not one of {', '.join(USES)}")
        if not (_filled(u.get("repo")) or _filled(u.get("url")) or _filled(u.get("doi"))):
            raise ProvenanceError(f"{where} needs a repo, url or doi")
        for key in ("credit", "what"):
            if not _filled(u.get(key)):
                raise ProvenanceError(f"{where} needs a {key}")
        if _has_any(u, NOTICE_COMPONENT_USES + ORIGIN_COPY_USES) and not licence_tokens(u.get("licence")):
            raise ProvenanceError(f"{where} is {', '.join(uses)} and needs a licence")
        if u.get("owner") is not None and u.get("owner") not in ("external", "lab"):
            raise ProvenanceError(f"{where}: owner is external or lab")
        _names(f"{where}.people", u.get("people"))
        for key in ("copyright", "copyright_note", "version", "commit", "display"):
            if u.get(key) is not None and not isinstance(u[key], str):
                raise ProvenanceError(f"{where}.{key} must be text or null")

    for n, idea in enumerate(_objects("provenance.source.ideas_from", source.get("ideas_from"))):
        where = f"provenance.source.ideas_from[{n}]"
        _refuse_unknown(where, idea, _IDEA_KEYS)
        if not _filled(idea.get("name")):
            raise ProvenanceError(f"{where} needs a name")
        if idea.get("applies_to") not in APPLIES_TO:
            raise ProvenanceError(f"{where}: applies_to is current or earlier")
        _names(f"{where}.people", idea.get("people"))

    for n, item in enumerate(_objects("provenance.source.data_and_services", source.get("data_and_services"))):
        where = f"provenance.source.data_and_services[{n}] ({item.get('name') or 'unnamed'})"
        _refuse_unknown(where, item, _DATA_KEYS)
        if not _filled(item.get("name")):
            raise ProvenanceError(f"{where} needs a name")
        if not http_url(item.get("url")):
            raise ProvenanceError(f"{where} needs an http(s) url")
        if not _filled(item.get("terms")):
            raise ProvenanceError(f"{where} needs terms")

    for n, ref in enumerate(_objects("provenance.source.references", source.get("references"))):
        where = f"provenance.source.references[{n}]"
        _refuse_unknown(where, ref, _REFERENCE_KEYS)
        if not _filled(ref.get("name")):
            raise ProvenanceError(f"{where} needs a name")

    for n, refused in enumerate(_objects("provenance.source.refused_sources", source.get("refused_sources"))):
        _refuse_unknown(f"provenance.source.refused_sources[{n}]", refused, _REFUSED_KEYS)

    for key in ("changes", "built_with", "content_moved_to"):
        if source.get(key) is not None and not isinstance(source[key], str):
            raise ProvenanceError(f"provenance.source.{key} must be text or null")

    contributors = _objects("provenance.contributors", record.get("contributors"))
    if not contributors:
        raise ProvenanceError("provenance.contributors needs at least one contributor")
    for n, person in enumerate(contributors):
        where = f"provenance.contributors[{n}]"
        _refuse_unknown(where, person, _CONTRIBUTOR_KEYS)
        for key in ("name", "role"):
            if not _filled(person.get(key)):
                raise ProvenanceError(f"{where} needs a {key}")

    # The origin agrees with the sources (PV2 to PV5 of the catalog rules).
    copying = [u for u in upstreams if not is_lab_owned(u) and _has_any(u, ORIGIN_COPY_USES)]
    if origin == "in-house" and (copying or current_ideas(record)):
        raise ProvenanceError("an in-house record copies no outside source and follows no current idea; its origin is adapted, third-party or ideas-derived")
    if origin == "ideas-derived" and (not current_ideas(record) or copying):
        raise ProvenanceError("an ideas-derived record needs a current ideas_from entry and copies no outside source")
    if origin == "adapted" and not copying:
        raise ProvenanceError("an adapted record needs an outside source it copies (text, code, data or bundled-modified)")
    if origin == "third-party" and not [u for u in upstreams if not is_lab_owned(u) and _has_any(u, THIRD_PARTY_USES)]:
        raise ProvenanceError("a third-party record needs an outside source it is made of, bundles, launches or forwards calls to")
    if origin in ("adapted", "third-party") and not _filled(source.get("changes")):
        raise ProvenanceError(f"an {origin} record needs changes (\"Packaging only\" when that is all)")

    line = credit_line(record)
    if len(line) > CREDIT_LINE_MAX:
        raise ProvenanceError(f"the credit line is {len(line)} characters, more than {CREDIT_LINE_MAX}; give the lead source a shorter display: {line}")
    return record


def make_record_file(record: Mapping[str, Any], copyright_line: str) -> str:
    """The text of provenance.json: the record and the repository's own copyright line."""

    data = {
        "kit_provenance": RECORD_VERSION,
        "copyright": copyright_line,
        "source": record["source"],
        "contributors": record["contributors"],
    }
    return json.dumps(data, indent=2, ensure_ascii=False) + "\n"


def load_record_file(text: str) -> tuple[dict[str, Any], str]:
    """Read provenance.json: (the validated record, the repository's copyright line).

    The record must be one the kit can carry (check_kit_record), and the copyright line is
    the lab's, 'Copyright <year> Baranzini Lab, University of California, San Francisco'.
    """

    try:
        data = json.loads(text)
    except json.JSONDecodeError as error:
        raise ProvenanceError(f"provenance.json is not JSON: {error.msg} at line {error.lineno}") from None
    if not isinstance(data, dict):
        raise ProvenanceError("provenance.json must be one object")
    _refuse_unknown("provenance.json", data, _FILE_KEYS)
    if data.get("kit_provenance") != RECORD_VERSION:
        raise ProvenanceError(f"provenance.json must say kit_provenance {RECORD_VERSION}")
    line = data.get("copyright")
    if not is_lab_copyright_line(line):
        raise ProvenanceError(
            f"provenance.json's copyright line must be '{lab_copyright_line('<year>')}' with a four digit year "
            f"(found {_shown(line if isinstance(line, str) else None)})"
        )
    record = load_provenance({"source": data.get("source"), "contributors": data.get("contributors")})
    check_kit_record(record)
    return record, line


# --------------------------------------------------------------------------- rendering


def _one_line(value: Any) -> str:
    return re.sub(r"\s+", " ", "" if value is None else str(value)).strip()


def markdown_text(value: Any) -> str:
    """A record value as Markdown text: one line, with the characters that make links, code, HTML or table cells escaped."""

    return _MARKDOWN_SPECIAL.sub(r"\\\1", _one_line(value))


def markdown_unescape(text: str) -> str:
    """The text a reader sees: backslash escapes removed (what PV16 compares)."""

    return _MARKDOWN_ESCAPE.sub(r"\1", text)


def _linked(name: str, url: Optional[str]) -> str:
    label = markdown_text(name)
    link = http_url(url)
    if link and not re.search(r"[()\s]", link):
        return f"[{label}]({link})"
    return label


def _credit_and_people(credit: Any, people: Any) -> str:
    names = [n.strip() for n in _list(people) if _filled(n)]
    parts = [_text(credit) or "not recorded"]
    if names:
        parts.append("people: " + ", ".join(names))
    return markdown_text("; ".join(parts))


def _uses_text(u: Mapping[str, Any]) -> str:
    return " and ".join(USE_WORDS.get(x, x) for x in uses_of(u))


def _table(header: list[str], rows: list[list[str]]) -> list[str]:
    lines = ["| " + " | ".join(header) + " |", "| " + " | ".join("---" for _ in header) + " |"]
    lines += ["| " + " | ".join(cell for cell in row) + " |" for row in rows]
    return lines


def render_readme_section(record: Mapping[str, Any]) -> str:
    """The README's '## Provenance and credits' section, without a trailing newline."""

    source = record["source"]
    upstreams = _list(source.get("upstreams"))
    by_repo = {u.get("repo"): source_name(u) for u in upstreams if _filled(u.get("repo"))}
    out = [SECTION_HEADING, "", GENERATED_COMMENT, "", markdown_text(credit_line(record)), "", markdown_text(origin_sentence(record))]
    moved = _text(source.get("content_moved_to"))
    if moved:
        out += ["", markdown_text(f"Its content now lives in {moved}.")]

    if upstreams:
        rows = []
        for u in upstreams:
            via = u.get("via")
            via = via if isinstance(via, list) else ([via] if isinstance(via, str) else [])
            what = _uses_text(u) + (f": {_one_line(u.get('what'))}" if _filled(u.get("what")) else "")
            if via:
                what += "; its own sources: " + ", ".join(by_repo.get(v, v) for v in via)
            rows.append([
                _linked(source_name(u), source_url(u)),
                markdown_text(pin_text(u) or "not recorded"),
                markdown_text(u.get("licence") or "not recorded"),
                _credit_and_people(u.get("credit"), u.get("people")),
                markdown_text(what),
            ])
        out += ["", "### Sources", ""] + _table(["Source", "Version or commit", "Licence", "Credit and people", "Use and what"], rows)
    if _filled(source.get("changes")):
        out += ["", markdown_text(f"Changes for Biorouter: {_one_line(source['changes'])}")]

    def idea_rows(ideas: list[Mapping[str, Any]]) -> list[list[str]]:
        return [[
            _linked(source_name(i), source_url(i)),
            _credit_and_people(i.get("credit"), i.get("people")),
            markdown_text(i.get("what") or ""),
            markdown_text(i.get("cite") or ""),
        ] for i in ideas]

    ideas = current_ideas(record)
    if ideas:
        out += ["", "### Ideas", ""] + _table(["Idea", "Credit and people", "What it follows", "Citation"], idea_rows(ideas))

    data = _list(source.get("data_and_services"))
    if data:
        rows = [[
            _linked(d.get("name"), d.get("url")),
            markdown_text(d.get("kind") or ""),
            markdown_text(d.get("credit") or "not recorded"),
            markdown_text(d.get("terms")),
            markdown_text(d.get("how") or ""),
            markdown_text(d.get("cite") or ""),
        ] for d in data]
        out += ["", "### Data and services", ""] + _table(["Data or service", "Kind", "Provider", "Terms", "How it is used", "Citation"], rows)

    references = _list(source.get("references"))
    if references:
        rows = [[
            _linked(r.get("name"), source_url(r)),
            markdown_text(r.get("credit") or ""),
            markdown_text("; ".join(x for x in (_text(r.get("cite")), _text(r.get("note"))) if x)),
        ] for r in references]
        out += ["", "### References", ""] + _table(["Reference", "Credit", "Citation or note"], rows)

    earlier = [i for i in _list(source.get("ideas_from")) if isinstance(i, dict) and i.get("applies_to") == "earlier"]
    if earlier:
        out += ["", "### Earlier versions", ""] + _table(["Idea", "Credit and people", "What it shaped", "Citation"], idea_rows(earlier))

    out += ["", "### Contributors", ""]
    for person in record["contributors"]:
        who = ", ".join(x for x in (_text(person.get("name")), _text(person.get("affiliation"))) if x)
        out.append(f"- {markdown_text(who)}: {markdown_text(person.get('role'))}")
    if notice_components(record):
        out += ["", "The copyright lines and licences of the components above are in `NOTICE`."]
    else:
        out += ["", "This extension's copyright line and licence are in `LICENSE` and `NOTICE`."]
    out += ["", CURATED_BY]
    return "\n".join(out)


def render_notice(
    record: Optional[Mapping[str, Any]],
    *,
    display_name: str,
    copyright_line: str,
    kit_version: str,
    package: str,
) -> str:
    """The whole NOTICE file. Without a record it is the kit 1.0 NOTICE."""

    lines = [
        _one_line(display_name),
        _one_line(copyright_line),
        "",
        "Licensed under the Apache License, Version 2.0.",
        "",
        f"Built with the Biorouter BRXT adapter kit {kit_version} (Apache-2.0), whose",
        f"files are vendored under src/{package}/_kit/ and tests/kit_testing/.",
    ]
    if record is None:
        return "\n".join(lines) + "\n"
    components = notice_components(record)
    lines += ["", "Components", ""]
    if not components:
        lines.append("The provenance record lists no component the extension copies from, bundles, launches or depends on.")
    else:
        lines += [
            "This extension copies from, bundles, launches or depends on the components",
            "below, as each one's first line says. Each keeps its own copyright and licence.",
        ]
        for u in components:
            head = ", ".join(x for x in (source_name(u), pin_text(u), _uses_text(u)) if x)
            lines += ["", "* " + _one_line(head)]
            url = http_url(source_url(u))
            if url:
                lines.append(f"  {url}")
            lines.append(f"  {_one_line(u['copyright'])}" if _filled(u.get("copyright")) else "  Copyright: no copyright line recorded")
            lines.append(f"  Licence: {_one_line(u.get('licence'))}")
            lines.append(f"  Credit: {_one_line(u.get('credit'))}")
            if _filled(u.get("what")):
                lines.append(f"  {_one_line(u['what'])}")
    lines += [
        "",
        'Sources, data and services, and the people behind them: the "Provenance and',
        'credits" section of README.md.',
        "",
        CURATED_BY,
    ]
    return "\n".join(lines) + "\n"


# --------------------------------------------------------------------------- reading back


def readme_section(text: str) -> Optional[str]:
    """The README's Provenance and credits section, up to the next first or second level heading; None when absent."""

    lines = text.splitlines()
    starts = [n for n, line in enumerate(lines) if line.rstrip() == SECTION_HEADING]
    if not starts:
        return None
    if len(starts) > 1:
        raise ProvenanceError(f"README.md has {len(starts)} '{SECTION_HEADING}' sections; keep one")
    start = starts[0]
    end = len(lines)
    for n in range(start + 1, len(lines)):
        if re.match(r"^#{1,2}\s", lines[n]):
            end = n
            break
    return "\n".join(lines[start:end]).rstrip()


def _shown(line: Optional[str]) -> str:
    if line is None:
        return "nothing"
    return repr(line if len(line) <= 160 else line[:157] + "...")


def first_difference(expected: str, actual: str) -> Optional[str]:
    """None when equal, else where the two texts first differ, by line."""

    want = expected.rstrip("\n").split("\n")
    have = actual.rstrip("\n").split("\n")
    for n in range(max(len(want), len(have))):
        a = want[n] if n < len(want) else None
        b = have[n] if n < len(have) else None
        if a != b:
            return f"first at line {n + 1}: expected {_shown(a)}, found {_shown(b)}"
    return None
