"""The tool shapes every kit adapter exposes, and the sunset and tombstone servers.

An adapter exposes:

* ``<svc>_status``: configuration and routes, never a value. Annotated read only.
* ``<svc>_get``: a read through ``safe_http``. Annotated read only, so Biorouter's
  Smart approval runs it without asking.
* ``<svc>_write``: a declared write. Annotated destructive. Whether Biorouter asks
  the person first depends on their permission mode: Manual and Smart approval
  ask unless the person chose Always allow for the tool, and Completely
  Autonomous, the default mode, runs it without asking. Registered only when some
  target declares a write route.

A typed adapter (``"tools": "typed"`` in adapter.json, kit 1.2.0) has no
``<svc>_get`` or ``<svc>_write``: only ``<svc>_status`` and the tools its author
registers with :func:`typed_tool`, each making the requests its code names.

When adapter.json declares a floor (``minimum_biorouter_version``), every tool of
an adapter or sunset release runs only for a Biorouter that states its version
in the tools/call ``_meta`` key ``biorouter-host-version`` at or above it. Older
Biorouter builds send no version, so they get "Update Biorouter to X or later".
With no floor declared (optional since kit 1.2.1), the tools run whatever the
host states.

There is no ``allow_mutation`` flag and no local command runner: what a tool may
do is decided by which tool it is, and the Developer shell is the one place a
command runs.

A sunset release keeps the three tools and adds its notice to the server
instructions, to every tool description and to the status report. A tombstone
has the status tool alone, reads no environment value and builds no HTTP client.
"""

# No "from __future__ import annotations" here: the tool signatures use Literal
# types built at run time from the spec, and FastMCP reads them as real objects.
import functools
import inspect
import json
import logging
from typing import Any, Callable, Literal, Optional, Union

from fastmcp import FastMCP
from fastmcp.exceptions import ToolError
from fastmcp.server.middleware import Middleware
from fastmcp.tools import ToolResult
from mcp.types import TextContent, ToolAnnotations
from pydantic import Field

from . import KIT_VERSION
from .safe_http import WRITE_METHODS, KitError, RequestRefused, NotConfigured, SafeHttpClient, SpecError, _tool_scope
from .spec import AdapterSpec, parse_version, version_at_least

JsonBody = Optional[Union[dict[str, Any], list[Any]]]
TIMEOUT_HELP = "Time limit in seconds. The default, and the most, is the target's own limit."

# The _meta key Biorouter sends its own version in on every tools/call (OP-P0-07).
HOST_VERSION_META = "biorouter-host-version"

WRITE_APPROVAL = (
    "Whether Biorouter asks the person first depends on their permission mode: Manual and Smart approval "
    "ask unless the person chose Always allow for this tool, and Completely Autonomous runs it without asking."
)


def _result(payload: Any) -> ToolResult:
    text = json.dumps(payload, indent=2, sort_keys=True, ensure_ascii=False, default=str)
    return ToolResult(content=[TextContent(type="text", text=text)])


def run_request(http: SafeHttpClient, action: Callable[[], Any]) -> ToolResult:
    """Run one request and turn every failure into a redacted ToolError.

    The ToolError is raised after the except block has finished, so it carries no
    chained exception whose text could hold a URL or a value. An unexpected
    exception is caught too: FastMCP would otherwise log its traceback and repeat
    its text to the model.
    """

    failure: Optional[str] = None
    level = logging.ERROR
    try:
        payload = action()
    except (RequestRefused, NotConfigured) as exc:
        failure, level = http.redact(str(exc)), logging.WARNING
    except KitError as exc:
        failure = http.redact(str(exc))
    except Exception as exc:  # a bug in the kit or the adapter: never let its text through unredacted
        failure = http.redact(f"The extension hit an internal error ({type(exc).__name__}). Nothing more is shown.")
    if failure is not None:
        raise ToolError(failure, log_level=level)
    return _result(payload)


_call = run_request


def host_refusal(spec: AdapterSpec, host_version: Any) -> Optional[str]:
    """Why this Biorouter may not run the spec's tools, or None when it may.

    A spec with no floor, and a tombstone, run for any host. Against a floor, a
    missing or unreadable version is refused without being repeated; a readable
    one older than the floor is named.
    """

    floor = spec.minimum_biorouter_version
    if spec.kind == "tombstone" or floor is None:
        return None
    sentence = f"Update Biorouter to {floor} or later to use {spec.display_name}."
    running = parse_version(host_version) if isinstance(host_version, str) else None
    wanted = parse_version(floor)
    if running is None or wanted is None:
        return sentence
    if version_at_least(running, wanted):
        return None
    return f"{sentence} You are running Biorouter {host_version}."


def _request_host_version() -> Any:
    from fastmcp.server.dependencies import fastmcp_request_ctx

    request = fastmcp_request_ctx.get()
    meta = getattr(request, "meta", None) if request is not None else None
    if not isinstance(meta, dict):
        return None
    return meta.get(HOST_VERSION_META)


class HostGate(Middleware):
    """Refuses every tool call from a Biorouter older than the spec's floor, or one that states no version.

    A spec that declares no floor passes every call.
    """

    def __init__(self, spec: AdapterSpec) -> None:
        self._spec = spec

    async def on_call_tool(self, context: Any, call_next: Any) -> Any:
        refusal = host_refusal(self._spec, _request_host_version())
        if refusal is not None:
            raise ToolError(refusal, log_level=logging.WARNING)
        return await call_next(context)


def make_client(spec: AdapterSpec, version: str) -> SafeHttpClient:
    """The HTTP client a released adapter uses: its declared targets, its own user agent."""

    if not spec.targets:
        raise SpecError(f"{spec.display_name} declares no targets, so it has no HTTP client.")
    # Every request comes from a tool the kit registered, so the annotation
    # Biorouter grades a tool by is the kit's, never one an adapter wrote itself.
    return SafeHttpClient(spec.targets, user_agent=user_agent(spec, version), require_tool_scope=True)


def _is_async(fn: Callable[..., Any]) -> bool:
    return inspect.iscoroutinefunction(fn) or inspect.iscoroutinefunction(getattr(fn, "__call__", None))


def _scoped(fn: Callable[..., Any], kind: str, name: str) -> Callable[..., Any]:
    """``fn`` run inside the kit's tool scope, so its requests are held to what its annotation says.

    The wrapper keeps ``fn``'s signature and type hints (``functools.wraps``), so
    FastMCP builds the same argument schema. A generator is refused: its body
    would run after the wrapper returned, outside the scope.
    """

    if inspect.isgeneratorfunction(fn) or inspect.isasyncgenfunction(fn):
        raise SpecError(f"{name} is a generator. A typed tool returns its result; it does not yield it.")
    if _is_async(fn):

        @functools.wraps(fn)
        async def scoped_async(*args: Any, **kwargs: Any) -> Any:
            with _tool_scope(kind, name):
                return await fn(*args, **kwargs)

        return scoped_async

    @functools.wraps(fn)
    def scoped(*args: Any, **kwargs: Any) -> Any:
        with _tool_scope(kind, name):
            result = fn(*args, **kwargs)
        if inspect.isawaitable(result) or inspect.isgenerator(result):
            close = getattr(result, "close", None)
            if callable(close):
                close()
            raise SpecError(f"{name} returned something that runs later. Declare it with async def, or return its result.")
        return result

    return scoped


def typed_tool(
    mcp: FastMCP,
    spec: AdapterSpec,
    fn: Callable[..., Any],
    *,
    name: str,
    description: str,
    writes: bool = False,
) -> Callable[..., Any]:
    """Register a typed tool with annotations that match what it does.

    A read is annotated read only. A tool that changes data (``writes=True``) is
    annotated destructive and its description says what the permission mode
    decides. The function should make its requests through ``safe_http`` and wrap
    them in :func:`run_request`, so a failure is redacted.

    The annotation is held to what the tool does: the function runs inside the
    kit's tool scope, so a read (``writes=False``) that calls ``write()`` is
    refused before anything is sent. The names ``<svc>_status``, ``<svc>_get``
    and ``<svc>_write`` are the kit's own and are refused here. The function is
    returned unchanged.
    """

    if spec.kind == "tombstone":
        raise SpecError("A tombstone has no tools besides its status.")
    if not isinstance(name, str) or not name.startswith(f"{spec.service}_") or len(name) > 64 or not name.replace("_", "").isalnum() or not name.isascii() or name != name.lower():
        raise SpecError(f"A typed tool name must start with {spec.service}_ and use lowercase letters, digits and _.")
    if name in {f"{spec.service}_{suffix}" for suffix in ("status", "get", "write")}:
        raise SpecError(f"{name} is a name the kit gives its own tools. Name the typed tool for what it does.")
    if not isinstance(description, str) or not description.strip():
        raise SpecError(f"{name} needs a description.")
    if not isinstance(writes, bool):
        raise SpecError("writes must be true or false.")
    text = description.strip()
    if writes:
        text += f"\n\nThis tool changes data on {spec.service_title}. {WRITE_APPROVAL}"
    mcp.tool(
        _scoped(fn, "write" if writes else "read", name),
        name=name,
        description=_description(spec, text),
        output_schema=None,
        annotations=ToolAnnotations(
            title=name,
            readOnlyHint=not writes,
            destructiveHint=writes,
            idempotentHint=not writes,
            openWorldHint=True,
        ),
    )
    return fn


def user_agent(spec: AdapterSpec, version: str) -> str:
    return f"BioRouter-{spec.id}/{version} (brxt-adapter-kit {KIT_VERSION})"


def server_instructions(spec: AdapterSpec) -> str:
    svc = spec.service
    parts: list[str] = []
    if spec.notice is not None:
        parts.append(spec.notice.sentence(spec.display_name))
    if spec.kind == "tombstone":
        parts.append(f"Call {svc}_status to show the person this notice. This extension holds no credentials.")
        return "\n\n".join(parts)
    if spec.instructions.strip():
        parts.append(spec.instructions.strip())
    if spec.typed:
        parts.append(
            f"Start with {svc}_status to see which {spec.service_title} targets are configured. Each other tool "
            "makes the requests its description names. A tool marked as changing data is one the person's "
            f"permission mode governs. {WRITE_APPROVAL} Credentials are attached by the extension, never appear "
            "in tool arguments, and are sent only to the host they belong to."
        )
        return "\n\n".join(parts)
    how = (
        f"Start with {svc}_status to see which {spec.service_title} targets are configured. "
        f"{svc}_get reads from a target; Biorouter runs reads without asking in Smart approval. "
    )
    if spec.has_writes:
        how += f"{svc}_write changes data on the service. {WRITE_APPROVAL} "
    how += (
        "Pass a path relative to the target's base URL. A full URL is accepted only on the target's own host. "
        "Credentials are attached by the extension, never appear in tool arguments, and are sent only to the "
        "host they belong to."
    )
    parts.append(how)
    return "\n\n".join(parts)


def _description(spec: AdapterSpec, text: str) -> str:
    if spec.kind == "sunset" and spec.notice is not None:
        return f"Sunset notice: {spec.notice.sentence(spec.display_name)}\n\n{text}"
    return text


def _target_lines(spec: AdapterSpec, *, writes: bool) -> str:
    lines = []
    for target in spec.targets:
        if writes:
            if not target.write_routes:
                continue
            routes = "; ".join(f"{r.method} {r.pattern}" for r in target.write_routes)
        else:
            routes = ", ".join(f"GET {p}" for p in target.get_routes)
            if target.read_post_routes:
                routes += "; POST (read) " + ", ".join(target.read_post_routes)
        title = f" ({target.title})" if target.title else ""
        example = f" Example: {target.examples[0]}" if target.examples and not writes else ""
        lines.append(f"- {target.name}{title}: {routes}.{example}")
    return "\n".join(lines)


def _status_payload(spec: AdapterSpec, version: str, client: Optional[SafeHttpClient]) -> dict[str, Any]:
    payload: dict[str, Any] = {
        "extension": spec.id,
        "display_name": spec.display_name,
        "service": spec.service_title,
        "version": version,
        "kit_version": KIT_VERSION,
        "kind": spec.kind,
    }
    if spec.minimum_biorouter_version is not None:
        payload["minimum_biorouter_version"] = spec.minimum_biorouter_version
    if spec.kind != "tombstone" or spec.minimum_biorouter_version is not None:
        # An adapter or sunset names its tool variant with or without a floor; a
        # tombstone only when it declares one, as in kit 1.2.0.
        payload["tool_variant"] = spec.tools
    if spec.notice is not None:
        payload["notice"] = {
            "status": spec.notice.status,
            "message": spec.notice.sentence(spec.display_name),
            "replacement": spec.notice.replacement,
            "replacement_id": spec.notice.replacement_id,
            "reason": spec.notice.reason,
            "use_instead": spec.notice.use_instead,
        }
    if client is not None:
        payload["targets"] = client.describe()
        payload["tools"] = spec.tool_names()
        if spec.extra_secrets:
            environ = client.env()
            payload["extra_secrets"] = [
                {"env": env, "used_by": used_by, "present": bool((environ.get(env) or "").strip())}
                for env, used_by in spec.extra_secrets
            ]
    return payload


def build_server(
    spec: AdapterSpec,
    *,
    version: str,
    client: Optional[SafeHttpClient] = None,
) -> FastMCP:
    """Build the FastMCP server for an adapter, sunset or tombstone spec.

    ``client`` is for tests (a client that trusts a test certificate); a released
    adapter passes none and the kit builds one from the spec.
    """

    mcp = FastMCP(spec.display_name, instructions=server_instructions(spec), version=version)
    svc = spec.service
    if spec.kind != "tombstone":
        mcp.add_middleware(HostGate(spec))

    if spec.kind == "tombstone":

        def tombstone_status() -> ToolResult:
            return _result(_status_payload(spec, version, None))

        mcp.tool(
            tombstone_status,
            name=f"{svc}_status",
            description=(
                f"Explain why {spec.display_name} was retired and what to use instead. "
                "Makes no network call and reads no credential."
            ),
            annotations=ToolAnnotations(
                title=f"{spec.display_name} retirement notice",
                readOnlyHint=True,
                destructiveHint=False,
                idempotentHint=True,
                openWorldHint=False,
            ),
        )
        return mcp

    http = client or make_client(spec, version)
    names = tuple(t.name for t in spec.targets)
    TargetName = Literal[names]  # type: ignore[valid-type]
    target_help = "Which declared target to call. There is no custom target."

    def status() -> ToolResult:
        with _tool_scope("read", f"{svc}_status"):
            return _call(http, lambda: _status_payload(spec, version, http))

    mcp.tool(
        status,
        name=f"{svc}_status",
        description=_description(
            spec,
            f"Report which {spec.service_title} targets are configured, their routes and which settings are "
            "present. Never shows a credential value and makes no network call.",
        ),
        annotations=ToolAnnotations(
            title=f"{spec.display_name} status",
            readOnlyHint=True,
            destructiveHint=False,
            idempotentHint=True,
            openWorldHint=False,
        ),
    )

    if spec.typed:
        # No generic read or write: the author registers typed tools with typed_tool().
        return mcp

    def get(
        target: TargetName = Field(description=target_help),  # type: ignore[valid-type]
        path: str = Field(description="Path relative to the target's base URL, for example /projects. A full URL is accepted only on the target's own host."),
        query: Optional[dict[str, Any]] = Field(default=None, description="Query parameters as names and values."),
        json_body: JsonBody = Field(default=None, description="JSON body, only for read routes that use POST."),
        accept: Optional[str] = Field(default=None, description="Response media type, default application/json."),
        timeout_s: Optional[float] = Field(default=None, ge=1.0, le=120.0, description=TIMEOUT_HELP),
    ) -> ToolResult:
        with _tool_scope("read", f"{svc}_get"):
            return _call(
                http,
                lambda: http.read(target, path, query=query, json_body=json_body, accept=accept, timeout_s=timeout_s),
            )

    mcp.tool(
        get,
        name=f"{svc}_get",
        description=_description(
            spec,
            f"Read from {spec.service_title}. Sends GET, or POST on the routes this extension declares as reads; "
            "never a method that changes data. Read routes:\n" + _target_lines(spec, writes=False),
        ),
        annotations=ToolAnnotations(
            title=f"Read from {spec.service_title}",
            readOnlyHint=True,
            destructiveHint=False,
            idempotentHint=True,
            openWorldHint=True,
        ),
    )

    if spec.has_writes:
        methods = tuple(sorted({r.method for t in spec.targets for r in t.write_routes}, key=WRITE_METHODS.index))
        Method = Literal[methods]  # type: ignore[valid-type]
        write_names = tuple(t.name for t in spec.targets if t.write_routes)
        WriteTarget = Literal[write_names]  # type: ignore[valid-type]

        def write(
            target: WriteTarget = Field(description=target_help),  # type: ignore[valid-type]
            method: Method = Field(description="HTTP method of a declared write route."),  # type: ignore[valid-type]
            path: str = Field(description="Path of a declared write route, relative to the target's base URL."),
            query: Optional[dict[str, Any]] = Field(default=None, description="Query parameters as names and values."),
            json_body: JsonBody = Field(default=None, description="JSON body to send."),
            timeout_s: Optional[float] = Field(default=None, ge=1.0, le=120.0, description=TIMEOUT_HELP),
        ) -> ToolResult:
            with _tool_scope("write", f"{svc}_write"):
                return _call(
                    http,
                    lambda: http.write(target, method, path, query=query, json_body=json_body, timeout_s=timeout_s),
                )

        mcp.tool(
            write,
            name=f"{svc}_write",
            description=_description(
                spec,
                f"Change data on {spec.service_title}. {WRITE_APPROVAL} Only these routes are accepted:\n"
                + _target_lines(spec, writes=True),
            ),
            annotations=ToolAnnotations(
                title=f"Change data on {spec.service_title}",
                readOnlyHint=False,
                destructiveHint=True,
                idempotentHint=False,
                openWorldHint=True,
            ),
        )

    return mcp


__all__ = [
    "HOST_VERSION_META",
    "HostGate",
    "build_server",
    "host_refusal",
    "make_client",
    "run_request",
    "server_instructions",
    "typed_tool",
    "user_agent",
]
