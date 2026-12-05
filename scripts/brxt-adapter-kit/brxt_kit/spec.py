"""Read and validate an adapter's ``adapter.json``.

``adapter.json`` sits next to the adapter's ``server.py`` and declares the whole
service surface: the targets, their credentials and routes, the server
instructions and, for a sunset or tombstone release, the notice. Unknown keys are
refused, so a misspelt key (``credentail``) fails the build instead of quietly
dropping a credential binding or a host rule.

Kit 1.2.0 adds:

* ``minimum_biorouter_version``, optional (kit 1.2.0 required it for an
  adapter and a sunset release; kit 1.2.1 does not): the oldest Biorouter that
  may run the adapter's tools. When it is declared, every tool refuses a call
  whose ``_meta`` does not state a Biorouter at least that new
  (``tools.HostGate``). When it is not, the tools run whatever the host states.
  Declare only a released Biorouter that sends ``biorouter-host-version``; no
  release sends it yet, so leave the floor out for now.
* ``tools``: ``"generic"`` (the default: ``<svc>_status``, ``<svc>_get`` and,
  with write routes, ``<svc>_write``) or ``"typed"`` (``<svc>_status`` and the
  typed tools the author registers). A typed target has no default
  ``get_routes``, and every route it declares names the query parameters it
  accepts.
* A read route may be written ``{"path": "/search", "query": ["q", "limit"]}``
  and a write route may carry ``"query"``: the route then accepts only those
  query parameters.
* Target keys ``allow_private_network``, ``min_interval_s``,
  ``download_hosts`` and ``download_folder_env`` (see ``safe_http``).
"""

from __future__ import annotations

import json
import re
from dataclasses import dataclass
from typing import Any, Mapping, Optional, Union

from .safe_http import (
    DEFAULT_MAX_RESPONSE_BYTES,
    DEFAULT_TIMEOUT_S,
    Credential,
    SpecError,
    Target,
    WriteRoute,
)

SPEC_VERSION = 1
KINDS = ("adapter", "sunset", "tombstone")
NOTICE_STATUSES = ("superseded_by", "retired")
TOOL_VARIANTS = ("generic", "typed")

# Semantic Versioning 2.0.0, whole string: no leading "v", no leading zeros, no
# surrounding space. Build metadata is allowed and ignored when comparing.
_IDENT = r"(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)"
_SEMVER = re.compile(
    r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
    rf"(?:-({_IDENT}(?:\.{_IDENT})*))?"
    r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?"
)
MAX_VERSION_LENGTH = 128

_ID = re.compile(r"[a-z][a-z0-9]*(?:-[a-z0-9]+)*")
_SERVICE = re.compile(r"[a-z][a-z0-9_]{1,30}")
_ENV = re.compile(r"[A-Z][A-Z0-9_]{0,127}")

_TOP_KEYS = {
    "kit_spec",
    "id",
    "display_name",
    "service",
    "service_title",
    "kind",
    "instructions",
    "notice",
    "targets",
    "log_level_env",
    "extra_secrets",
    "minimum_biorouter_version",
    "tools",
}
_TARGET_KEYS = {
    "name",
    "title",
    "base_url",
    "base_url_env",
    "host_pattern",
    "credential",
    "get_routes",
    "read_post_routes",
    "write_routes",
    "headers",
    "env_query",
    "max_response_bytes",
    "timeout_s",
    "documentation",
    "examples",
    "allow_private_network",
    "min_interval_s",
    "download_hosts",
    "download_folder_env",
}
_CREDENTIAL_KEYS = {"env", "scheme", "header_name", "value_prefix", "query_param", "username_env", "required"}
_WRITE_ROUTE_KEYS = {"method", "path", "query"}
_READ_ROUTE_KEYS = {"path", "query"}
_ENV_QUERY_KEYS = {"param", "env"}
_NOTICE_KEYS = {"status", "replacement", "replacement_id", "reason", "use_instead", "date"}
_EXTRA_SECRET_KEYS = {"env", "used_by"}


def parse_version(value: Any) -> Optional[tuple[int, int, int, tuple[Union[int, str], ...]]]:
    """A strict semantic version as a comparable key, or None when the value is not one.

    Only a string is read, whole: ``"1.95.0"``, ``"1.95.0-rc.1"`` and
    ``"1.95.0+build.7"`` parse; ``"v1.95.0"``, ``"1.95"``, ``"01.95.0"``,
    ``" 1.95.0"`` and anything that is not a string do not.
    """

    if not isinstance(value, str) or len(value) > MAX_VERSION_LENGTH:
        return None
    match = _SEMVER.fullmatch(value)
    if match is None:
        return None
    major, minor, patch, pre = match.groups()
    prerelease: tuple[Union[int, str], ...] = ()
    if pre is not None:
        prerelease = tuple(int(p) if p.isdigit() else p for p in pre.split("."))
    return int(major), int(minor), int(patch), prerelease


def version_at_least(version: tuple[int, int, int, tuple[Union[int, str], ...]], floor: tuple[int, int, int, tuple[Union[int, str], ...]]) -> bool:
    """Semantic Versioning precedence: whether ``version`` is ``floor`` or later."""

    return _precedence(version) >= _precedence(floor)


def _precedence(version: tuple[int, int, int, tuple[Union[int, str], ...]]) -> tuple[Any, ...]:
    major, minor, patch, prerelease = version
    if not prerelease:
        # A release ranks above every prerelease of the same version.
        return (major, minor, patch, 1, ())
    # Numeric identifiers rank below alphanumeric ones; a shorter list ranks lower
    # when the longer one starts with it, which tuple comparison already does.
    return (major, minor, patch, 0, tuple((0, p, "") if isinstance(p, int) else (1, 0, p) for p in prerelease))


@dataclass(frozen=True)
class Notice:
    """Why a sunset or tombstone release exists and what the person should use instead."""

    status: str
    reason: str
    use_instead: str
    replacement: str = ""
    replacement_id: str = ""
    date: str = ""

    def sentence(self, display_name: str) -> str:
        if self.status == "superseded_by":
            lead = f"{display_name} is now part of {self.replacement or self.replacement_id}"
            if self.replacement_id:
                lead += f" (BAAM id {self.replacement_id})"
            lead += ". This extension gets no further updates."
        else:
            when = f" on {self.date}" if self.date else ""
            lead = f"{display_name} was retired{when} and no longer calls any service."
        return f"{lead} Why: {self.reason} Use instead: {self.use_instead}"


@dataclass(frozen=True)
class AdapterSpec:
    id: str
    display_name: str
    service: str
    service_title: str
    kind: str
    instructions: str
    targets: tuple[Target, ...]
    notice: Optional[Notice]
    log_level_env: Optional[str]
    extra_secrets: tuple[tuple[str, str], ...] = ()
    minimum_biorouter_version: Optional[str] = None
    tools: str = "generic"

    @property
    def package(self) -> str:
        return self.id.replace("-", "_")

    @property
    def has_writes(self) -> bool:
        return any(t.has_writes for t in self.targets)

    @property
    def typed(self) -> bool:
        return self.tools == "typed"

    def tool_names(self) -> list[str]:
        """The tools the kit itself registers. A typed adapter adds its own to these."""

        if self.kind == "tombstone" or self.typed:
            return [f"{self.service}_status"]
        names = [f"{self.service}_status", f"{self.service}_get"]
        if self.has_writes:
            names.append(f"{self.service}_write")
        return names

    def environment_names(self) -> list[str]:
        names: list[str] = []
        for target in self.targets:
            names.extend(target.environment_names())
        return list(dict.fromkeys(names))

    def credential_envs(self) -> list[str]:
        return list(dict.fromkeys(t.credential.env for t in self.targets if t.credential))

    def secret_envs(self) -> list[str]:
        """Target credentials plus the declared extra secrets of typed tools."""

        return list(dict.fromkeys([*self.credential_envs(), *(env for env, _ in self.extra_secrets)]))


def _reject_unknown(kind: str, data: Mapping[str, Any], allowed: set[str]) -> None:
    unknown = sorted(set(data) - allowed)
    if unknown:
        raise SpecError(f"{kind} has unknown keys: {', '.join(unknown)}.")


def _text(data: Mapping[str, Any], key: str, *, required: bool = False, default: str = "") -> str:
    value = data.get(key, default)
    if value is None:
        value = default
    if not isinstance(value, str):
        raise SpecError(f"{key} must be text.")
    if required and not value.strip():
        raise SpecError(f"{key} is required.")
    return value


def _strings(data: Mapping[str, Any], key: str, default: tuple[str, ...] = ()) -> tuple[str, ...]:
    value = data.get(key)
    if value is None:
        return default
    if not isinstance(value, list) or not all(isinstance(v, str) for v in value):
        raise SpecError(f"{key} must be a list of text.")
    return tuple(value)


def _credential(data: Any, target: str) -> Optional[Credential]:
    if data is None:
        return None
    if not isinstance(data, Mapping):
        raise SpecError(f"{target}: credential must be an object.")
    _reject_unknown(f"{target}.credential", data, _CREDENTIAL_KEYS)
    required = data.get("required", True)
    if not isinstance(required, bool):
        raise SpecError(f"{target}: credential.required must be true or false.")
    return Credential(
        env=_text(data, "env", required=True),
        scheme=_text(data, "scheme", required=True),
        header_name=data.get("header_name"),
        value_prefix=_text(data, "value_prefix"),
        query_param=data.get("query_param"),
        username_env=data.get("username_env"),
        required=required,
    )


def _query_names(value: Any, where: str) -> tuple[str, ...]:
    if not isinstance(value, list) or not all(isinstance(v, str) for v in value):
        raise SpecError(f"{where}: query must be a list of query parameter names.")
    return tuple(value)


def _read_routes(
    data: Mapping[str, Any], key: str, name: str, *, typed: bool, default: tuple[str, ...]
) -> tuple[tuple[str, ...], list[tuple[str, tuple[str, ...]]]]:
    """A target's read routes, and the query lists the routes that carry one declare.

    An entry is a route pattern, or ``{"path": pattern, "query": [names]}``. In a
    typed adapter every entry names its query parameters (an empty list for none).
    """

    value = data.get(key)
    if value is None:
        if typed and key == "get_routes":
            raise SpecError(
                f"{name}: a typed adapter has no default get_routes. Declare each read route with the query "
                'parameters it accepts, for example [{"path": "/search", "query": ["q"]}], or [] for none.'
            )
        return default, []
    if not isinstance(value, list):
        raise SpecError(f"{name}: {key} must be a list.")
    patterns: list[str] = []
    lists: list[tuple[str, tuple[str, ...]]] = []
    for entry in value:
        if isinstance(entry, str):
            if typed:
                raise SpecError(
                    f"{name}: in a typed adapter every route in {key} names the query parameters it accepts: "
                    f'write {{"path": {json.dumps(entry)}, "query": [...]}}.'
                )
            patterns.append(entry)
            continue
        if not isinstance(entry, Mapping):
            raise SpecError(f"{name}: each {key} entry is a route pattern or an object with path and query.")
        _reject_unknown(f"{name}.{key}", entry, _READ_ROUTE_KEYS)
        path = entry.get("path")
        if not isinstance(path, str) or not path:
            raise SpecError(f"{name}: each {key} object names its path.")
        patterns.append(path)
        if "query" not in entry:
            if typed:
                raise SpecError(f"{name}: in a typed adapter the route {path} in {key} names the query parameters it accepts.")
            continue
        lists.append((path, _query_names(entry["query"], f"{name}.{key} {path}")))
    return tuple(patterns), lists


def _target(data: Any, *, typed: bool = False) -> Target:
    if not isinstance(data, Mapping):
        raise SpecError("Each target must be an object.")
    name = _text(data, "name", required=True)
    _reject_unknown(f"target {name}", data, _TARGET_KEYS)
    write_routes = []
    for route in data.get("write_routes") or []:
        if not isinstance(route, Mapping):
            raise SpecError(f"{name}: each write route is an object with method and path.")
        _reject_unknown(f"{name}.write_routes", route, _WRITE_ROUTE_KEYS)
        method = _text(route, "method", required=True).upper()
        pattern = _text(route, "path", required=True)
        query: Optional[tuple[str, ...]] = None
        if "query" in route:
            query = _query_names(route["query"], f"{name}.write_routes {method} {pattern}")
        elif typed:
            raise SpecError(
                f"{name}: in a typed adapter the write route {method} {pattern} names the query parameters it "
                'accepts ("query": [] for none).'
            )
        write_routes.append(WriteRoute(method=method, pattern=pattern, query=query))
    headers = data.get("headers") or {}
    if not isinstance(headers, Mapping) or not all(isinstance(k, str) and isinstance(v, str) for k, v in headers.items()):
        raise SpecError(f"{name}: headers must map names to text.")
    env_query = []
    for item in data.get("env_query") or []:
        if not isinstance(item, Mapping):
            raise SpecError(f"{name}: each env_query entry is an object with param and env.")
        _reject_unknown(f"{name}.env_query", item, _ENV_QUERY_KEYS)
        env_query.append((_text(item, "param", required=True), _text(item, "env", required=True)))
    max_bytes = data.get("max_response_bytes", DEFAULT_MAX_RESPONSE_BYTES)
    timeout = data.get("timeout_s", DEFAULT_TIMEOUT_S)
    if isinstance(max_bytes, bool) or not isinstance(max_bytes, int):
        raise SpecError(f"{name}: max_response_bytes must be a whole number.")
    if isinstance(timeout, bool) or not isinstance(timeout, (int, float)):
        raise SpecError(f"{name}: timeout_s must be a number.")
    allow_private = data.get("allow_private_network", False)
    if not isinstance(allow_private, bool):
        raise SpecError(f"{name}: allow_private_network must be true or false.")
    interval = data.get("min_interval_s", 0.0)
    if isinstance(interval, bool) or not isinstance(interval, (int, float)):
        raise SpecError(f"{name}: min_interval_s must be a number.")
    get_routes, get_lists = _read_routes(data, "get_routes", name, typed=typed, default=("/**",))
    read_post_routes, post_lists = _read_routes(data, "read_post_routes", name, typed=typed, default=())
    allowlist: dict[str, tuple[str, ...]] = {}
    for pattern, names in (*get_lists, *post_lists):
        if pattern in allowlist and allowlist[pattern] != names:
            raise SpecError(f"{name}: the route {pattern} is declared twice with different query lists.")
        allowlist[pattern] = names
    return Target(
        name=name,
        title=_text(data, "title"),
        base_url=_text(data, "base_url"),
        base_url_env=data.get("base_url_env"),
        host_pattern=data.get("host_pattern"),
        credential=_credential(data.get("credential"), name),
        get_routes=get_routes,
        read_post_routes=read_post_routes,
        write_routes=tuple(write_routes),
        headers=tuple(headers.items()),
        env_query=tuple(env_query),
        max_response_bytes=max_bytes,
        timeout_s=float(timeout),
        documentation=_text(data, "documentation"),
        examples=_strings(data, "examples"),
        query_allowlist=tuple(allowlist.items()),
        allow_private_network=allow_private,
        min_interval_s=float(interval),
        download_hosts=_strings(data, "download_hosts"),
        download_folder_env=data.get("download_folder_env"),
    )


def _notice(data: Any) -> Optional[Notice]:
    if data is None:
        return None
    if not isinstance(data, Mapping):
        raise SpecError("notice must be an object.")
    _reject_unknown("notice", data, _NOTICE_KEYS)
    status = _text(data, "status", required=True)
    if status not in NOTICE_STATUSES:
        raise SpecError(f"notice.status must be one of {', '.join(NOTICE_STATUSES)}.")
    notice = Notice(
        status=status,
        reason=_text(data, "reason", required=True),
        use_instead=_text(data, "use_instead", required=True),
        replacement=_text(data, "replacement"),
        replacement_id=_text(data, "replacement_id"),
        date=_text(data, "date"),
    )
    if status == "superseded_by" and not (notice.replacement or notice.replacement_id):
        raise SpecError("A superseded_by notice names its replacement.")
    return notice


def load_adapter_spec(source: Union[str, bytes, Mapping[str, Any]]) -> AdapterSpec:
    """Parse ``adapter.json`` text (or an already parsed object) into a validated spec."""

    data: Any = json.loads(source) if isinstance(source, (str, bytes)) else source
    if not isinstance(data, Mapping):
        raise SpecError("adapter.json must hold one object.")
    _reject_unknown("adapter.json", data, _TOP_KEYS)
    if data.get("kit_spec") != SPEC_VERSION:
        raise SpecError(f"adapter.json must declare kit_spec {SPEC_VERSION}.")
    adapter_id = _text(data, "id", required=True)
    if not _ID.fullmatch(adapter_id):
        raise SpecError("id must be lower case letters and digits, optionally joined by single hyphens.")
    service = _text(data, "service", required=True)
    if not _SERVICE.fullmatch(service):
        raise SpecError("service must be 2 to 31 lower case letters, digits or underscores, starting with a letter.")
    kind = _text(data, "kind", required=True)
    if kind not in KINDS:
        raise SpecError(f"kind must be one of {', '.join(KINDS)}.")
    log_level_env = data.get("log_level_env")
    if log_level_env is not None and (not isinstance(log_level_env, str) or not _ENV.fullmatch(log_level_env)):
        raise SpecError("log_level_env must be an upper case environment name.")
    tool_variant = data.get("tools", "generic")
    if tool_variant not in TOOL_VARIANTS:
        raise SpecError(f"tools must be one of {', '.join(TOOL_VARIANTS)}.")
    # Optional since kit 1.2.1: with none, the tools run whatever the host states.
    floor = data.get("minimum_biorouter_version")
    if floor is not None and parse_version(floor) is None:
        raise SpecError("minimum_biorouter_version must be a version such as 1.95.0, with no leading v or space.")
    raw_targets = data.get("targets") or []
    if not isinstance(raw_targets, list):
        raise SpecError("targets must be a list.")
    targets = tuple(_target(t, typed=tool_variant == "typed") for t in raw_targets)
    names = [t.name for t in targets]
    if len(set(names)) != len(names):
        raise SpecError("Target names must be unique.")
    notice = _notice(data.get("notice"))
    extra_secrets = []
    for item in data.get("extra_secrets") or []:
        if not isinstance(item, Mapping):
            raise SpecError("Each extra_secrets entry is an object with env and used_by.")
        _reject_unknown("extra_secrets", item, _EXTRA_SECRET_KEYS)
        env = _text(item, "env", required=True)
        if not _ENV.fullmatch(env):
            raise SpecError(f"extra_secrets env {env!r} must be an upper case environment name.")
        extra_secrets.append((env, _text(item, "used_by", required=True)))
    if kind == "adapter":
        if notice is not None:
            raise SpecError("An adapter has no notice. Use kind sunset or tombstone.")
        if not targets:
            raise SpecError("An adapter needs at least one target.")
    elif kind == "sunset":
        if notice is None or not targets:
            raise SpecError("A sunset release keeps its targets and carries a notice.")
    else:
        if notice is None:
            raise SpecError("A tombstone carries a notice.")
        if targets or extra_secrets:
            raise SpecError("A tombstone has no targets and holds no credentials.")
    return AdapterSpec(
        id=adapter_id,
        display_name=_text(data, "display_name", required=True),
        service=service,
        service_title=_text(data, "service_title", required=True),
        kind=kind,
        instructions=_text(data, "instructions"),
        targets=targets,
        notice=notice,
        log_level_env=log_level_env,
        extra_secrets=tuple(extra_secrets),
        minimum_biorouter_version=floor,
        tools=tool_variant,
    )


__all__ = [
    "AdapterSpec",
    "KINDS",
    "Notice",
    "SPEC_VERSION",
    "TOOL_VARIANTS",
    "load_adapter_spec",
    "parse_version",
    "version_at_least",
]
