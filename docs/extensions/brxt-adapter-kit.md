# The BRXT adapter kit

> **What this is.** The shared code, templates and tests that every BRXT adapter extension is built from: the one HTTP path an adapter may use, the three tool shapes, the build and release scripts, and the leak suite that proves where each credential goes.
> **Status:** Current. Kit 1.2.2 (2026-12-05) has the release build refuse a spec that declares a Biorouter floor until the kit names a released Biorouter that sends the host version. Kit 1.2.1 (2026-12-05) makes the run check's floor optional, so an adapter that declares none runs on every released Biorouter, holds every redirect hop to the first request's backslash, control character, path length and parameter count rules too, and puts the whole call (every hop, retry and read of the body) under one time limit. Kit 1.2.0 (2026-12-03) adds the run check (an adapter's tools run only for a Biorouter that states a version at the floor the adapter declares), the network floor (public addresses only, resolved once and pinned, no environment trust, header checks, query allowlists, every redirect hop held to the first request's rules, pacing, one short `Retry-After`), credential-free downloads through a safe file writer, the typed tool variant with a tool scope that holds each tool to its annotation, the typed result helper, and a vendored kit folder that holds the kit and nothing else. Kit 1.1.0 (2026-11-29) added the provenance record: the spec's `provenance` key, the README section and `NOTICE` rendered from it, and the build check PV17, which also requires a `dependency` upstream for every distribution the adapter's code or the vendored kit imports (the MCP Python SDK in every adapter). The kit was added on 2026-11-20 for the BAAM refresh; the releases are listed under "Kit releases" below. `safe_http.py` is security code and needs a person's review before any adapter built on it is released, and again after every change.
> **Audience:** developers who build or update a BRXT adapter, and the reviewer of the kit's security code.

BAAM lists 31 adapter extensions (the cards whose organisation reads `BaranziniLab · BRXT`). Release 0.1.0 of every one of them is the same generic server, and that server sends its API key to any URL the model names: a full URL in `path`, or `target="custom"`, gets the configured credential attached. A prompt injection that names a URL is enough to move a lab's Benchling or DNAnexus token off the machine. The same template also ran local commands outside the Developer shell's guards, let the model choose whether a write was allowed, and could not be rebuilt without breaking on fastmcp 4. The kit fixes all of it in one place, and every adapter vendors the result.

The kit lives in [`scripts/brxt-adapter-kit/`](../../scripts/brxt-adapter-kit/). It is code only; this page is its documentation.

## What the kit fixes

| Defect in the 0.1.0 adapters | What the kit does instead |
| --- | --- |
| The credential goes to any URL the model names, including `target="custom"`. | Each credential is bound to its own target's origin (scheme, host and port). A full URL is accepted only on that origin. There is no custom target. |
| Redirects are followed by the HTTP library, which drops `Authorization` on a host change but keeps `X-API-Key`. | The library never follows a redirect. The kit follows at most three, same origin only, and reports any other. |
| One key is sent to every target (the Exa key went to Tavily; the Semantic Scholar key went to OpenAlex, Crossref, PubMed, bioRxiv and Unpaywall). | A key reaches only the targets that declare it. |
| Writes are gated by a model supplied `allow_mutation=true`. | Reads and writes are separate tools with honest annotations. Smart approval runs reads without asking; whether a write asks first depends on the person's permission mode (see "Tool shapes"). |
| `run_*_command` is a second shell without the Developer shell's secret guard. | No command runner. A service that needs local computation gets a typed tool. |
| No lock file, `fastmcp>=2.11.2` with no upper bound, and fastmcp 3 import paths, so a fresh install or a rebuild breaks. | `fastmcp>=4.0,<5`, fastmcp 4 import paths and a committed `uv.lock`, which Biorouter installs with `uv sync --locked` and starts with `uv run --frozen`. |
| The version is written in four places by hand, the bundle is a plain zip, and tags end in `-brxt`. | `scripts/version.py` moves every version together, `scripts/build_brxt.py` refuses a bundle that breaks a release rule, and the release workflow publishes only a tag equal to `v` plus the manifest version. |

## What is in the kit

| Path under `scripts/brxt-adapter-kit/` | What it is |
| --- | --- |
| `brxt_kit/safe_http.py` | The only HTTP path an adapter may use. The security code. |
| `brxt_kit/spec.py` | Reads and validates an adapter's `adapter.json`. Unknown keys are refused. |
| `brxt_kit/tools.py` | The three tool shapes, the typed variant's `typed_tool`, the run check, and the sunset and tombstone servers. |
| `brxt_kit/safe_files.py` | The safe file writer downloads use: a new file only, a sanitised name, a size cap and the platform's quarantine mark. |
| `brxt_kit/results.py` | The typed result helper: items that name their source, labels reduced the way Biorouter reduces them, and a summary sentence that carries no item text. |
| `brxt_kit/provenance.py` | The provenance record, and the README section, `NOTICE` and manifest `credits` rendered from it. |
| `brxt_kit_testing/echo_server.py` | Loopback HTTPS echo servers with a throwaway certificate authority. |
| `brxt_kit_testing/leak_suite.py` | The battery of credential checks, run in process or against a real stdio subprocess. |
| `brxt_kit_testing/stdio_probe.py` | The start probe: launches an extension the way Biorouter does and lists its tools. |
| `bin/new_adapter.py` | Renders an adapter, sunset or tombstone repository from one spec file. |
| `bin/vendor_kit.py` | Copies the kit into an adapter, or checks the adapter's copy is unchanged. |
| `templates/adapter/` | The repository template: manifest, `pyproject.toml`, server, tests, `scripts/version.py`, `scripts/build_brxt.py`, and the `ci.yml` and `release.yml` workflows. |
| `templates/tombstone/` | The files a tombstone release replaces (its README). |
| `templates/skills/` | The bundled skill templates: one that says how to call the tools, one that says a skill moved. |
| `tests/` | The kit's own tests and their fixtures. |

An adapter carries two vendored copies: `brxt_kit/` becomes `src/<package>/_kit/` and `brxt_kit_testing/` becomes `tests/kit_testing/`. `src/<package>/_kit/vendored.json` records the kit version and the SHA-256 of every vendored file, and both the adapter's tests and its build refuse a copy that differs. To change the kit, change it here, get the change reviewed, and vendor it again.

## How a request is checked

This list is the contract `safe_http.py` enforces, and the checklist for its review.

1. **The base URL.** A target's base is https, names one host and an optional port, and has no user name, password, query or fragment. A `{NAME}` placeholder (a Benchling tenant, for example) is filled from the environment and must be one DNS label, so a configured value can never change which host is reached. A base read whole from the environment (`base_url_env`, for OMERO) follows the same rules and the target's `host_pattern`.
2. **The path.** A path is relative to the target's base path. A full URL is accepted only when its scheme, host and port equal the target's and its path lies under the base path; it is then reduced to a relative path. A path that starts with `//`, holds a backslash, a space or a control character, a fragment, a user name, a `%uXXXX` escape, or a `.` or `..` segment is refused before any connection opens. Dot segments are looked for also when percent encoded once or twice, under NFKC (fullwidth full stops), and with a `;` parameter cut off, since servlet containers read `..;` as `..`.
3. **The target.** The model names a target from a fixed list. `custom` and any other name are refused.
4. **The credential.** It is read from the environment at the moment of the request, attached only to a request for its own target's origin, and never placed where the model can set it: the query parameter that carries a key is reserved, and static headers cannot be `Authorization`, `Cookie` or any other credential header. Two targets on one origin may not carry different credentials.
5. **Redirects.** The HTTP library follows none. The kit follows at most three, only within the same origin, and holds every hop to the rules of the first request: the hop stays on the target's origin, so it reaches only the address the first request vetted, and its path is under the base path, has no dot segment, backslash or control character and at most 4096 characters, its query has at most 200 parameters and no control character (kit 1.2.1), and it matches a read route for a read (and is not a declared write's path) or a declared write route for a write that keeps its method, and carries only query parameters its route accepts. A 301 or 302 on a POST, and every 303, becomes a GET, which must land on a GET route. A hop that breaks a rule, a redirect to another host, or one to plain http on the same host is reported in the result (with a reason that holds no query string) and not followed.
6. **Methods.** A read is GET, or POST on a route the target declares as a read route (DNAnexus `/system/find*`, for example). A JSON body on a GET route is refused. A write uses a method and route the target declares; anything else is refused. A read does not reach the path of a declared write route, because services that put the action in the path (TamarindBio's `POST /stop-job`) may run it on a GET too. The path is compared the way a server may read it: percent decoded once and twice, under NFKC, with `;` parameters cut, with a final extension dropped and with case folded. Only a read route that lies within the write route's own pattern opens such a path to a read: a REST service where `GET /entries` lists and `POST /entries` creates names `/entries` in `get_routes`, and the catch-all `/**` never counts. A read never uses the write's own method on its path, and a read POST route that could reach a write route is refused when the target is declared.
7. **Size and time.** Request bodies are capped at 1 MB, responses at the target's `max_response_bytes` (2 MB by default, 20 MB at most), and waits at the target's `timeout_s` (30 seconds by default, 120 at most). A tool call may shorten the target's time limit for a request, never lengthen it; a download may ask for up to 120 seconds. The limit covers the whole call (kit 1.2.1): every connection, TLS handshake, redirect hop, `Retry-After` wait and read of the body draws on it, so a chain of hops that each answer in time, or a body sent a byte at a time, still stops at the limit. The system's name lookup is the one wait the kit cannot cut short, and no hop starts one after the limit has passed. Compressed replies are inflated in bounded steps, so a small reply cannot grow without limit, and the raw bytes read are capped too (the cap plus 1 MiB, or twice the cap plus 1 MiB when compressed, never more than 20 MB plus 1 MiB). A gzip body may hold several members, as `bgzip` and `cat a.gz b.gz` write it, and each is inflated in turn within the same cap. Nothing after the end of the compressed data is read or kept: the reply is marked `truncated`. A body that cannot be inflated is an error.
8. **What the model sees.** Every credential value, in every encoding the kit sends it (raw, percent encoded, base64, the Basic pair), is replaced with `[REDACTED]` in results and error messages, including when a service echoes it back, also as a JSON number. A credential shorter than six characters is too short to redact without false matches, so it is never sent. Only a short list of response headers is shown, never `Set-Cookie`.
9. **Logs.** The HTTP library's own log lines print full URLs, so a query credential would reach the log. They are silenced, and the kit never logs a header, a query string or a body.
10. **Failures.** Every refusal or failure becomes a tool error raised outside the exception handler, so no chained exception carries a URL or a value, and the status tool goes through the same handler. An unexpected exception is reported as an internal error with nothing more. A setting or a full URL that Python's URL parser cannot read is a configuration error or a refusal, never a raw exception, and one bad setting does not stop the other targets. A credential or static header value outside ASCII, which a header cannot carry, is refused the same way.
11. **Addresses** (kit 1.2.0). The target's host is resolved once per call, and every address it resolves to must be public: loopback, private, link local, cloud metadata (169.254.169.254, 100.100.100.200, `fd00:ec2::/32`), carrier NAT, multicast, reserved and documentation ranges, and IPv6 forms that carry one of those (IPv4 mapped, 6to4, Teredo, NAT64) are refused before a connection opens, naming the host. The connection then uses the address that passed and nothing resolves the name again, so a DNS answer that changes between the check and the connection cannot move the request. A target that serves a private network sets `allow_private_network`, which admits the private ranges only, never loopback, link local or metadata, and the build refuses it unless `provenance.json` names that service in `data_and_services` (by the target's title or name). `tools.make_client` builds the one client from `adapter.json`. A lint, the network floor lint, keeps the plain spellings of these knobs out of the adapter's own code: `build_brxt.py` and the contract test refuse, with no opt-out line, a module that names `NetworkPolicy`, `allow_loopback`, `allow_private_network`, `address_refusal`, the client's private parts (`_environ`, `_targets`, `_pace_locks` and the rest), the kit's tool scope or its testing half, passes `resolver=`, uses `SafeHttpClient` other than in an import or an annotation, or uses a dynamic form that reaches a name the lint cannot read (`setattr`, `delattr`, `vars`, `__dict__`, `__import__`, `import_module`, `eval`, `exec`). It reads a name written as a string too, and string literals joined by `+` or by adjacency are read joined. The lint reads tokens, not behaviour, so it is not a boundary: a name computed another way (a `getattr` with a name built at run time, an f-string, encoded text run some other way) passes it. A person reads the adapter's own code before every release; the lint catches the plain spellings and the accidents.
12. **No environment trust** (kit 1.2.0). `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`, `SSL_CERT_FILE`, `SSL_CERT_DIR` and `.netrc` are never read: certificates come from the bundled certifi store, and passing `trust_env=True` or `verify=False` is a declaration error. The `httpx` and `httpcore` loggers sit at WARNING, and a rendered server logs at WARNING unless its `log_level_env` says otherwise.
13. **Headers** (kit 1.2.0). Every header value is checked before anything is sent: no control character, no line break, ASCII only and at most 8192 characters. A refusal names the header, never the value. A Basic user name with a colon or a control character, and a credential too long for a header or a query value, are configuration errors that do not repeat the value.
14. **Query parameters** (kit 1.2.0). A route may name the query parameters it accepts (`{"path": "/search", "query": ["q", "limit"]}`); a parameter it does not name is refused before anything is sent, with "not one this route accepts". A route given as a plain string accepts any parameter, as before. The kit's own parameters (a query credential, `env_query`) are added after the check.
15. **Pacing** (kit 1.2.0). A target's `min_interval_s` (at most 60 seconds) spaces its requests, across threads. A read answered 429 or 503 with a `Retry-After` of at most 10 seconds (in seconds or as an HTTP date) that fits in the time limit is sent once more; a write is never sent twice.
16. **Downloads** (kit 1.2.0). `SafeHttpClient.download` fetches a file from a host the target lists in `download_hosts`, over https, with no credential, no cookie and no target header: a presigned link carries its own authority. An entry is a host, which admits port 443 only, or `host:port`, which admits that one port, so a service on another port of a listed host is not reached. Every hop is held to the same host list, port and address floor. Saving a file is a change, so a download needs a tool registered with `writes=True`; one registered as a read is refused ("registered as a read") before anything is fetched. The file goes into the one folder the target's `download_folder_env` setting names (a full path, set by the person), or into a folder inside it that the call names by plain segments joined by `/` and that is made if missing: an absolute path, a drive, `.`, `..`, an empty segment, a backslash or a leading dot is refused before anything is sent, and each segment is opened relative to the one before without following a link, so a link inside the folder never leads out of it. An unset or relative setting refuses the download. The file is written by `safe_files`: a sanitised base name, `O_CREAT | O_EXCL | O_NOFOLLOW` in a folder opened without following a link (a taken name gets ` (n)`), mode 0600, at most `max_bytes` (50 MB by default, 500 MB at most, nothing kept past it), and the macOS quarantine attribute or the Windows `Zone.Identifier` stream. The result names the file, its size and SHA-256, never the URL's query.

## Tool shapes

| Tool | Annotation | What Biorouter does with it |
| --- | --- | --- |
| `<svc>_status` | read only, no network | Runs it without asking. It reports targets, routes and which settings are present, never a value. |
| `<svc>_get` | read only | Smart approval runs it without asking. |
| `<svc>_write` | destructive | Decided by the person's permission mode, below. Registered only when a target declares a write route. |

Biorouter grades a tool from these annotations (`crates/biorouter/src/permission/tool_risk.rs`): read only is low risk and runs under Smart approval, and destructive is high risk. What a destructive tool does then is the person's permission mode: Manual and Smart approval ask before running it unless the person chose Always allow for that tool, and Completely Autonomous, the default mode, runs it without asking. Nothing in an extension can make a write ask in every mode until Biorouter's every-mode list lands (OP-P0-01), so the kit's tool descriptions, server instructions, README and skills say exactly that and promise no more. The 0.1.0 adapters annotated their one HTTP tool as neither, so the model's `allow_mutation` flag was the only gate on writes.

**The typed variant.** An adapter that sets `"tools": "typed"` lists no `<svc>_get` and no `<svc>_write`: only `<svc>_status` and the tools its author registers in `register_extra_tools` with `tools.typed_tool(mcp, spec, fn, name=..., description=..., writes=...)`. A typed read is annotated read only; a typed write is annotated destructive and its description says what the permission mode decides. A typed target has no default `get_routes`, and every route names its query parameters, so the HTTP surface is exactly what the author wrote down. Each tool makes its requests through the `SafeHttpClient` it is handed, inside `tools.run_request`, so a failure is redacted like the generic tools'. The annotation is held at the client (kit 1.2.0): `typed_tool` runs each tool inside a tool scope, and the client `make_client` builds refuses a write from a tool registered with `writes=False` ("registered as a read") and any request made outside a tool the kit registered ("outside a tool"), so a tool added with plain `mcp.tool` sends nothing. A scope never widens, so a read tool that calls into a write path still sends no write. A typed tool may not take a name the kit gives its own tools (`<svc>_status`, `<svc>_get`, `<svc>_write`), and a generator function is refused, because its body would run after the scope closed. A tool that returns what people wrote (messages, files, comments) returns `results.items_result(service, [results.item(...)])`: each item names its service and id, its author, title and field text are reduced to one line with no control, invisible or markup character (the rule of `crates/biorouter-mcp/src/untrusted_text.rs`, whose cases the kit's tests run), its body keeps its lines but cannot close Biorouter's `<tool-output>` frame, and the tool's own summary names counts and the service only.

**The run check.** When the spec declares `minimum_biorouter_version`, every tool of an adapter or sunset release refuses a call whose tools/call `_meta` does not carry `biorouter-host-version` at or above it, with "Update Biorouter to X or later to use <name>." (and "You are running Biorouter Y." when Y was a readable version). A Biorouter that sends no version is refused, so a build older than the floor fails closed. The floor is optional (kit 1.2.1): a spec that declares none runs its tools whatever the host states, as every adapter did before kit 1.2.0. No released Biorouter sends `biorouter-host-version` yet, so an adapter released today declares no floor, and the release build holds it to that (kit 1.2.2): `build_brxt.py` refuses a spec that declares a floor while the vendored kit names no Biorouter release that sends the key (`HOST_VERSION_RELEASE` in `brxt_kit/__init__.py`, unset in kit 1.2.2), and says to declare no floor until a released Biorouter sends the host version. A later kit names that release once one ships; then a floor may name it or a later version, only a released one, and a floor below it is refused. A tombstone runs no service and is not checked.

## The adapter spec

`bin/new_adapter.py` reads one JSON file and writes the whole repository. The same file's `adapter` section becomes `src/<package>/adapter.json`, which the server reads at start.

| Top level key | What it holds |
| --- | --- |
| `kit_spec` | Always `1`. |
| `version` | The release version, `X.Y.Z`. |
| `authors` | A list of `{"name", "email"}` for `pyproject.toml`. |
| `copyright_holder` | The `NOTICE` holder. Defaults to the lab's copyright holder, `Baranzini Lab, University of California, San Francisco`; with a `provenance` key it must be that holder, and the generator refuses any other. |
| `copyright_year` | The year of the `NOTICE` copyright line, four digits. Defaults to the current year; set it so rendering again next year does not change `NOTICE`. |
| `manifest` | `name` (the registry id, never changed), `display_name`, `description`, `repository` (never changed), `license`, and `env_vars` exactly as Biorouter's manifest takes them. The generator copies the adapter's `minimum_biorouter_version`, when it declares one, into `manifest.json`; a different value here, or a value when the adapter declares none, is refused. |
| `adapter` | The service surface, below. |
| `skills` | The bundled skills, below. |
| `readme_intro` | An optional paragraph for the README. |
| `provenance` | The extension's provenance record, `{"source": ..., "contributors": ...}`, copied from its row in `landing/catalog/extensions.json` (below). Optional in kit 1.1.0, with a warning; give it before the adapter's next release. |

| `adapter` key | What it holds |
| --- | --- |
| `service` | The tool prefix, for example `benchling` gives `benchling_get`. |
| `service_title` | The service's name in tool descriptions. |
| `kind` | `adapter`, `sunset` or `tombstone`. |
| `minimum_biorouter_version` | Optional, and refused in a release until a released Biorouter sends the host version (kit 1.2.0 required it for an adapter and a sunset release; kit 1.2.1 made it optional; kit 1.2.2's `build_brxt.py` refuses it while the kit names no Biorouter release that sends `biorouter-host-version`, and a floor below that release once a kit names one): the oldest Biorouter that sends `biorouter-host-version`, written as a full version such as `1.2.3`. When it is declared, the tools refuse an older or silent Biorouter, Biorouter refuses to install the bundle on an older build, and the catalog row's `min_biorouter` should name the same version. When it is left out, the tools run on any Biorouter. Name only a released Biorouter that sends the key; none does yet, so leave it out for now. |
| `tools` | `generic` (the default: `<svc>_get` and `<svc>_write`) or `typed` (only `<svc>_status` and the author's typed tools). |
| `instructions` | Server instructions placed before the kit's own paragraph on how to call the tools. |
| `log_level_env` | The setting that holds the log level. |
| `targets` | The list of targets, below. A tombstone has none. |
| `notice` | Required for a sunset or tombstone: `status` (`superseded_by` or `retired`), `reason`, `use_instead`, and `replacement`, `replacement_id` or `date`. |
| `extra_secrets` | Secrets a typed tool uses outside `safe_http`, each with `env` and `used_by`. They need their own review, because the leak suite does not cover them. |

| Target key | What it holds |
| --- | --- |
| `name` | Lower case, unique, never `custom`. |
| `base_url` | The https base, optionally with `{NAME}` placeholders. |
| `base_url_env`, `host_pattern` | A base set by the person, and the regular expression its host must match. |
| `credential` | `env`, `scheme`, and the scheme's own fields, below. `required` defaults to true; an optional credential that is not set is not sent. |
| `get_routes` | GET read routes, each a pattern or `{"path", "query"}` naming the query parameters it accepts (rule 14). Defaults to every path under the base (`/**`), except in a typed adapter, which must list them. A path that is also a write route's is read only when a route here lies within that write route (`/entries` beside `POST /entries`, `/entries/*` beside `PATCH /entries/*`); see rule 6. |
| `read_post_routes` | POST routes that only read, in the same two forms. One that could reach a POST write route, or a write route of another method that it does not lie within, is refused. |
| `write_routes` | `{"method", "path"}` pairs for `<svc>_write`, with an optional `query` list (required in a typed adapter). |
| `allow_private_network` | `true` for a target that serves a private network (rule 11). Loopback, link local and metadata addresses stay refused, and `provenance.json` must name the service in `data_and_services` by the target's title or name. |
| `min_interval_s` | The least time between two requests to the target, up to 60 seconds (rule 15). |
| `download_hosts` | The hosts `download` may fetch from (rule 16): `files.example.org` admits port 443 only, `dl.example.org:8443` admits port 8443 only. Lower case, with no scheme, path or wildcard. Empty by default, so the target downloads nothing. |
| `download_folder_env` | Required with `download_hosts`: the setting that names the one folder the target's downloads are saved in (rule 16). The spec reads it, so `manifest.json` must declare it. |
| `headers` | Static headers that are not credentials. |
| `env_query` | `{"param", "env"}` pairs for query values taken from settings, such as a contact email. |
| `max_response_bytes`, `timeout_s` | The caps for this target. |
| `documentation`, `examples` | Shown by the status tool and the tool descriptions. |

| Credential scheme | What is sent | Extra fields |
| --- | --- | --- |
| `bearer` | `Authorization: Bearer <value>` | none |
| `basic` | `Authorization: Basic <base64>`, the key as user name with an empty password, or a user name from `username_env` with the key as password | `username_env` |
| `header` | `<header_name>: <value_prefix><value>` | `header_name`, `value_prefix` |
| `query` | `?<query_param>=<value>` | `query_param` |

In a route, `*` matches within one path segment and `**` matches any number of whole segments. Routes are matched against the path relative to the base, case sensitive. A path that matches a read POST route is sent as POST even if it also matches a GET route.

A skill entry has `name` (kept exactly, so an update overwrites the old file), `description`, `form` and the form's fields. `form: tools` writes a skill that says only how to call this extension's tools, naming the BAAM skill with the method in `method_skill`. `form: moved` writes a moved notice naming `moved_to`. A sunset or tombstone release takes only moved notices.

A short example:

```json
{
  "kit_spec": 1,
  "version": "0.2.0",
  "manifest": {
    "name": "dnanexusagent",
    "display_name": "DNAnexusAgent",
    "description": "Read DNAnexus projects and data objects, and make the changes you ask for.",
    "repository": "https://github.com/BaranziniLab/biorouter-dnanexus",
    "env_vars": [
      {"key": "DNANEXUS_API_TOKEN", "required": true, "auto_propagate": false, "secret": true, "description": "DNAnexus API token"}
    ]
  },
  "adapter": {
    "kit_spec": 1,
    "service": "dnanexus",
    "service_title": "DNAnexus",
    "kind": "adapter",
    "targets": [
      {
        "name": "api",
        "base_url": "https://api.dnanexus.com",
        "credential": {"env": "DNANEXUS_API_TOKEN", "scheme": "bearer"},
        "get_routes": [],
        "read_post_routes": ["/system/find*", "/*/describe", "/*/listFolder"],
        "examples": ["/system/findProjects"]
      }
    ]
  },
  "skills": [
    {"name": "dnanexus-genomics-platform", "form": "tools", "description": "How to call DNAnexusAgent's tools.", "method_skill": "workflow-management"}
  ]
}
```

The four fixtures in `scripts/brxt-adapter-kit/tests/fixtures/` show every field in use.

## Provenance

An adapter's provenance record (the services it calls, their publishers and terms, the packages it depends on, and the people who built it) lives in its row in `landing/catalog/extensions.json`; [Provenance and credits](provenance.md) describes the record. From kit 1.1.0 the spec carries a copy of it in the `provenance` key, with the row's own field names, so the repository says what BAAM says:

```json
"provenance": {
  "source": {
    "origin": "in-house",
    "upstreams": [{"kind": "package", "repo": "rdkit/rdkit", "display": "RDKit", "url": "https://github.com/rdkit/rdkit",
                   "version": "2026.09.2", "licence": "BSD-3-Clause", "copyright": "Copyright (c) 2006-2015, Rational Discovery LLC, Greg Landrum, and Julie Penzotti and others",
                   "credit": "Rational Discovery LLC, Greg Landrum, and Julie Penzotti and others", "people": [], "use": ["dependency"], "what": "Python dependency", "owner": "external"},
                  {"kind": "package", "repo": "PrefectHQ/fastmcp", "display": "FastMCP", "url": "https://github.com/PrefectHQ/fastmcp", "version": "4.2.4",
                   "licence": "Apache-2.0", "copyright": null, "credit": "Jeremiah Lowin, Nate Nowack and Prefect", "people": [], "use": ["dependency"],
                   "what": "Python dependency: the MCP server framework the adapter runs on", "owner": "external"},
                  {"kind": "package", "repo": "encode/httpx", "display": "HTTPX", "...": "..."},
                  {"kind": "package", "repo": "pydantic/pydantic", "display": "Pydantic", "...": "..."},
                  {"kind": "package", "repo": "modelcontextprotocol/python-sdk", "display": "MCP Python SDK", "name": "mcp",
                   "url": "https://github.com/modelcontextprotocol/python-sdk", "version": "2.3.0", "licence": "MIT",
                   "copyright": "Copyright (c) 2024 Anthropic, PBC", "credit": "Anthropic, PBC", "people": [], "use": ["dependency"],
                   "what": "Python dependency: the MCP types (mcp.types) the kit's tools return and annotate; FastMCP installs it", "...": "..."}],
    "ideas_from": [],
    "data_and_services": [{"kind": "service", "name": "PubChem PUG REST", "url": "https://pubchem.ncbi.nlm.nih.gov/rest/pug",
                           "terms": "...", "credit": "National Center for Biotechnology Information, US National Library of Medicine", "cite": null, "how": "read at run time"}],
    "references": [],
    "refused_sources": [],
    "changes": null,
    "built_with": "brxt-adapter-kit 1.1.0"
  },
  "contributors": [{"name": "Wanjun Gu", "affiliation": "Baranzini Lab, UCSF", "role": "author"}]
}
```

`source` takes the row's `origin`, `upstreams`, `ideas_from`, `data_and_services`, `references`, `refused_sources`, `changes`, `built_with` and `content_moved_to`; `contributors` takes the row's list. Copy them from the row as they are (the `"...": "..."` entries above stand for the rest of chemoinformaticsagent's row). The generator refuses a record it cannot render: an unknown key at any level, an origin outside the four, an origin its sources contradict (an in-house record that copies an outside source, an adapted one with no source it copies or no `changes`), a source without a `repo` or `url`, a `credit` and a `what`, a component without a licence, a service without an http(s) address and terms, a contributor without a name and a role, and a credit line over 120 characters.

It also refuses three records it could render but not ship correctly:

- **A package the adapter depends on that the record does not list.** What counts is set out under "What counts as a dependency" below: every package `pyproject.toml` declares, every distribution the vendored kit imports (fastmcp, httpx, mcp and pydantic, so the MCP Python SDK although no `pyproject.toml` declares it), and every distribution the adapter's own modules import that the kit's import map names (lamindbagent's `lamindb_setup`, for example). Each needs a `dependency` upstream, named by its `display`, `name`, repository name or a `https://pypi.org/project/<name>` address (compared as Python compares package names), so `NOTICE` names it with its licence and copyright line. The MCP Python SDK's repository is `python-sdk`, so its entry carries `"name": "mcp"`. Every active kit row lists FastMCP, HTTPX, Pydantic and the MCP Python SDK at the versions its repository's `uv.lock` pins; copy those entries. The rows of retired and superseded adapters do not yet, so one gains them before its adapter is rendered again. The refusal names each missing distribution and why it is required: `the adapter depends on mcp (mcp: the vendored kit imports mcp), which the record lists as no dependency upstream, so NOTICE leaves them out`.
- **Material the kit cannot ship with its licence.** The kit bundles only the adapter's own files and writes no `licenses/` folder and no source's `NOTICE` text, so a kit record bundles no outside component (`bundled`, `bundled-modified`), copies no text, code or data whose licence asks for its licence text to ship (everything but CC0-1.0 and the lab's own Apache-2.0 material), and sets `upstream_notice` on no source it copies. A dependency, a launched program or a hosted service ships nothing, so `upstream_notice` on one is only a record (opentronsagent's opentrons has it). An extension that copies or bundles outside material is built by hand, with the licence files of [Provenance and credits](provenance.md#licence-files-by-licence).
- **Another copyright holder.** With a record, `NOTICE` and `provenance.json` carry the lab's line, `Copyright <year> Baranzini Lab, University of California, San Francisco`, the line the owner chose for the lab's work, and `build_brxt.py` refuses a `provenance.json` with any other.

From the record the generator writes four things:

| File | What it holds |
| --- | --- |
| `README.md` | A `## Provenance and credits` section before `## License`: the credit line, the origin sentence, a table of sources, the changes, the ideas, a table of data and services with their terms, the references, earlier versions, the contributors, where the licences are, and the curator line. |
| `NOTICE` | The lab's copyright line and licence, the kit paragraph, then every component the record lists (every upstream but a hosted one: text, code or data copied, bundled, bundled with changes, launched or a dependency), each as an entry with its version or commit, its address, its copyright line, its licence, its credit and what it is. |
| `manifest.json` | A `credits` key: `origin`, `line` and `curated_by`. Biorouter's manifest reader allows unknown keys. |
| `provenance.json` | The record and the repository's copyright line, so the build can render both files again. It is not bundled. |

The credit line is the one `landing/credits.json` publishes for the row: `credit_line` in `provenance.py` ports `creditLine` and `originSentence` of `landing/scripts/lib/catalog-rules.mjs`, and the kit's tests compare the two for every extension row. A record value is written as text: one line, with the characters that would make a link, code, HTML or a table cell escaped, and a link only to an http(s) address. A repository the kit does not render writes the same section and `NOTICE` by hand ([Provenance and credits](provenance.md#the-extension-repositorys-section-and-notice) has the format); PV16 checks every active repository against its row either way.

**PV17.** `scripts/build_brxt.py` renders `provenance.json` again and refuses a bundle whose README section, `NOTICE` or manifest `credits` differ from it, naming the first line that differs: `README.md's Provenance and credits section differs from what provenance.json renders (PV17), first at line 19: expected '...', found '...'`. The fix is to change the spec and render again, never to edit the generated text. The same check refuses a record that does not list a dependency as "What counts as a dependency" sets it out: a package added to `pyproject.toml` after rendering, the MCP Python SDK the kit imports, or a mapped package a new module imports needs its row entry too. A module that does not parse as Python is refused, since its imports cannot be read. A repository without `provenance.json` (one rendered before kit 1.1.0, or from a spec without the key) builds with a warning, so no adapter breaks before its next release. Deleting `provenance.json` does not skip the check: when the repository still carries the README section, manifest `credits` or the curator line in `NOTICE`, all of which the kit writes only from a record, the build refuses and names them. The warning:

```text
build_brxt: warning: provenance.json is missing, so the README's Provenance and credits section and NOTICE are not checked (PV17). ...
```

Each adapter adopts the record at its next release: add the key to its spec, render with `--force`, vendor kit 1.1.0, and release it as a patch (the README, `NOTICE` and manifest change, so the bundle changes). The row's `built_with` then reads `brxt-adapter-kit 1.1.0`.

### What counts as a dependency

A `dependency` upstream is required for every Python distribution that code the adapter ships imports directly at run time: its own modules under `src/<package>/` and the vendored kit, with an `import x` or `from x import y` statement anywhere in a module, a function body included. It is required whether or not `pyproject.toml` declares the package. It is not required for a package that only arrives as another one's dependency and that no shipped module imports, for tests, build and development tools, or for scripts outside `src/<package>/`. This is the same rule every extension repository follows ([Provenance and credits](provenance.md#what-counts-as-a-dependency)).

The kit checks it from three sides, in `bin/new_adapter.py` and in `scripts/build_brxt.py` (PV17):

- every package `[project] dependencies` in `pyproject.toml` names. A kit adapter declares there only what its code imports, the template's three and its typed tools' own, and pins anything else under `[tool.uv] constraint-dependencies`, as the template pins cryptography;
- every module in `KIT_IMPORTS` in `brxt_kit/provenance.py`: `fastmcp`, `httpx`, `mcp` and `pydantic`, what the kit's runtime half imports. A kit test reads `brxt_kit/` and fails when the two differ, so a new import in the kit comes with its entry here and in every kit row;
- every module the adapter's own files under `src/<package>/` (the vendored `_kit/` aside) import, read from their import statements with Python's `ast` module, so nothing is run, and named through `IMPORT_DISTRIBUTIONS`, the map below.

The map is the whole list the check knows. A module it does not name, such as the standard library or the adapter's own package, adds nothing, so an adapter that imports another package declares it in `pyproject.toml`, or the map gains it in a kit release. A module loaded only by name (`importlib.import_module("x")`) is not seen. It holds the outside packages the 28 active extension repositories import directly, and a kit test holds this table equal to it:

| Module | Distribution | Imported directly by |
| --- | --- | --- |
| `cellxgene_census` | `cellxgene-census` | cellxgenecensusagent |
| `fastmcp` | `fastmcp` | the kit and every kit adapter; CDWAgent, UCSFOMOPAgent, SPOKEAgent, IDCAgent, MarkItDownAgent and the Folklore bridge |
| `filelock` | `filelock` | CDWAgent, UCSFOMOPAgent, SPOKEAgent |
| `httpx` | `httpx` | the kit; primekgagent's own fetch module and the Folklore bridge |
| `httpx2` | `httpx2` | IDCAgent |
| `keyring` | `keyring` | CDWAgent, UCSFOMOPAgent, SPOKEAgent |
| `lamindb` | `lamindb` | lamindbagent |
| `lamindb_setup` | `lamindb-setup` | lamindbagent |
| `markitdown` | `markitdown` | MarkItDownAgent |
| `mcp` | `mcp` | the kit (`mcp.types`), seven kit adapters' own tools; CDWAgent, UCSFOMOPAgent, SPOKEAgent, IDCAgent, MarkItDownAgent |
| `neo4j` | `neo4j` | SPOKEAgent |
| `opentrons` | `opentrons` | opentronsagent |
| `pydantic` | `pydantic` | the kit, seven kit adapters' own tools; CDWAgent, UCSFOMOPAgent, SPOKEAgent, MarkItDownAgent |
| `pymssql` | `pymssql` | CDWAgent, UCSFOMOPAgent |
| `rdkit` | `rdkit` | chemoinformaticsagent, rowanmolecularmodelingagent |
| `requests` | `requests` | MarkItDownAgent |
| `rowan` | `rowan-python` | rowanmolecularmodelingagent |
| `sqlglot` | `sqlglot` | CDWAgent, UCSFOMOPAgent, SPOKEAgent |
| `stjames` | `stjames` | rowanmolecularmodelingagent |
| `tiledbsoma` | `tiledbsoma` | cellxgenecensusagent |

The repositories the kit does not render (CDWAgent and the others named above) follow the same rule by hand; the map documents their imports too, so a reviewer can check a hand-made `NOTICE` against it.

## Making a new adapter

Run these from `scripts/brxt-adapter-kit/`, after `uv sync --locked`.

1. Write the spec file. Declare every setting the targets read in `manifest.env_vars`, and mark each credential `secret: true` and `auto_propagate: false`. Copy the extension's `source` and `contributors` from its row in `landing/catalog/extensions.json` into `provenance`.
2. Render the repository: `uv run --frozen python bin/new_adapter.py spec.json ../../../MyAgent`.
3. Save the extension's own icon as `icon.svg` beside `manifest.json`. The build puts it at the top of the bundle, where Biorouter reads it.
4. In the new repository, run `uv lock`, then `uv sync --locked`.
5. Run the contract tests: `uv run --frozen python -m unittest discover -s tests -v`.
6. Build: `uv run --frozen python scripts/build_brxt.py`. It writes `dist/<id>.brxt`, `dist/<id>-X.Y.Z.brxt` and `dist/SHA256SUMS`.
7. Install the bundle in an isolated root and check it starts: `BIOROUTER_PATH_ROOT=$(mktemp -d) BIOROUTER_DISABLE_KEYRING=true biorouter extension install dist/<id>.brxt`.

To add a typed tool (RDKit descriptors, an Opentrons simulation), write it in `register_extra_tools` in `server.py`. It reaches the network through the kit's `SafeHttpClient` and runs no local command; the contract test fails on an import of `httpx`, `requests`, `subprocess` or `socket` in the adapter's own code. A file that must reach the network another way, such as through a vendor library, carries a `# brxt-kit: allow-direct-network <reason>` line and needs a reviewer to accept it. That line never covers the network floor lint (rule 11), which a person's reading of the code backs, not replaces. Register every tool with `tools.typed_tool`: the client refuses a request from a tool registered any other way. Leave `src/<package>/_kit/` alone: it holds the vendored kit and nothing else, and a file there that `vendored.json` does not list fails the build. Update `tools_count` in `manifest.json` when you add tools; the build refuses a count that differs from what the server lists.

## Converting a 0.1.0 adapter

1. Clone the adapter's repository. Keep `manifest.name`, `manifest.repository` and every bundled skill name exactly as they are.
2. Write the spec from the old `manifest.json` and server: one target per old API target, with its credential bound to it alone. Drop the `custom` target, the command runner and every `ALLOWED_COMMANDS` list. Correct any dead endpoint while you are there (the plan lists them).
3. Download the 0.1.0 bundle, then render over the clone with it as the previous release: `uv run --frozen python bin/new_adapter.py spec.json ../AdapterRepo --force --previous old.brxt`. The command refuses a spec that drops a skill the old bundle shipped.
4. Review the files it lists as not written by the kit. Remove `scripts/build_brxt.sh` and anything else the kit replaced; keep tests of your own.
5. `uv lock`, the tests, then `uv run --frozen python scripts/build_brxt.py --previous old.brxt`.
6. Commit, push and tag `v0.2.0` when the release is approved. The release workflow does the rest.

## Sunset and tombstone releases

A **sunset** release is the working adapter, rebuilt on the kit, with a notice: set `kind: sunset` and a `notice` with `status: superseded_by`. The notice appears in the server instructions, at the top of every tool description and in the status report, so the person and the model both learn what replaces it.

A **tombstone** release replaces every tool with one, `<svc>_status`, which returns the notice. Set `kind: tombstone`, no targets and an empty `env_vars`; it reads no credential and no setting, and builds no HTTP client. It keeps the extension's `icon.svg` beside `manifest.json`, as its README says, and the build puts it at the top of the bundle.

Both keep every bundled skill path of the previous release and overwrite each `SKILL.md` with a moved notice. An update in place never deletes a file the new version dropped, so a skill left out would keep its old instructions on every machine that had it.

## Version, build and release

`scripts/version.py X.Y.Z` rewrites `manifest.json`, `pyproject.toml`, `src/<package>/__init__.py` and the README's `Current version` line, and refuses a version that does not move forward. The User-Agent is built from `__version__`, so it moves with them.

A bundle may declare `"minimum_biorouter_version": "1.2.3"` in `manifest.json`. Biorouter refuses to install or update the bundle if its running version is below that minimum. The field accepts a complete semantic version with optional prerelease and build identifiers. Build identifiers have no effect on precedence. A value that is not a complete version (a number, `null`, or a partial version such as `1.2`) is ignored as if the field were absent, and Biorouter logs one line saying so. Omit the field when the bundle has no declared minimum. Older Biorouter releases without this check ignore the field.

`scripts/build_brxt.py` refuses to build unless:

- the four versions agree;
- `manifest.json`, `README.md`, `LICENSE`, `NOTICE`, `pyproject.toml`, `uv.lock` and `src/<package>/` are present, and `uv.lock` pins fastmcp 4 and this version of the project;
- every setting `adapter.json` reads is declared, every credential is declared secret, no secret has a default or is propagated from the machine, every declared secret is bound to a target, and a tombstone declares none;
- `manifest.json`'s `minimum_biorouter_version` equals the spec's, and the spec declares none while the vendored kit names no Biorouter release that sends `biorouter-host-version` (kit 1.2.2; `HOST_VERSION_RELEASE` is unset in this kit). Once a kit names that release, a declared floor is at or above it;
- the vendored kit matches `vendored.json`, and `src/<package>/_kit/` holds nothing else (kit 1.2.0): a file there that `vendored.json` does not list, at any depth, is refused (the bytecode cache aside), and `vendored.json` may list only the runtime modules the vendored kit names in `KIT_MODULES` and the testing half under `tests/kit_testing/`. Both lints skip `_kit/`, and the bundle carries every module under `src/<package>/`, so a planted module there would ship unread. Only the folder at `src/<package>/_kit/` is the kit; a folder named `_kit` deeper down is the adapter's own code;
- the adapter's own modules pass the network floor lint (rule 11), with no line opting a file out. The lint reads plain spellings only, so a person still reads the adapter's own code before a release;
- a target that sets `allow_private_network` is a service `provenance.json` names in `data_and_services`, by its title or name;
- the bundled skills are exactly the manifest's, each names itself in its frontmatter, and, with `--previous`, every skill path of the previous bundle is still there;
- with `--previous`, the name is unchanged and the version moved forward;
- with `--previous`, the manifest repository is unchanged, unless the release passes `--approved-repository-rename OLD_URL NEW_URL` (see [Moving the repository](#moving-the-repository));
- with a `provenance.json`, the README's Provenance and credits section, `NOTICE` and manifest `credits` are what it renders, the record lists a dependency upstream for every package `pyproject.toml` declares, every distribution the vendored kit imports and every mapped distribution the modules under `src/<package>/` import, bundles and copies nothing the kit cannot ship, and carries the lab's copyright line (PV17); without one it warns and goes on, unless the repository still carries what the kit renders from a record;
- the server starts in process and lists exactly `tools_count` tools.

### Moving the repository

A reviewed move of an adapter's repository is passed to the build as an argument; the kit carries no list of renames, so a new move needs no kit release and no other adapter changes. The build accepts `--approved-repository-rename OLD_URL NEW_URL` only when all of these hold, and refuses otherwise:

- `--previous` is given too;
- `OLD_URL` and `NEW_URL` are two different, non-empty URLs;
- `OLD_URL` is exactly the previous release's manifest `repository` and `NEW_URL` is exactly this release's;
- the previous manifest carries an explicit `X.Y.Z` version, and this release is a patch release of it, with the same major and minor version;
- every other rule above, the unchanged name and the kept skill paths among them, still holds.

To move a repository, set the new URL as the manifest's `repository` (in the kit spec too, so a later render keeps it), run `scripts/version.py` for the next patch version, and for that one tag change the build line of the adapter's `release.yml` to `uv run --frozen python scripts/build_brxt.py --previous previous/<id>.brxt --approved-repository-rename OLD_URL NEW_URL`. Remove the argument before the next release: from then on the previous release already carries `NEW_URL`, so the build refuses an argument left in place. Without the argument the repository must match exactly, as before.

The bundle holds only an explicit list of files with fixed timestamps, so the same tree always gives the same bytes. The list includes `icon.svg` beside `manifest.json` when the file is there, and the build refuses one that is a symbolic link. It does not refuse a missing icon: the catalog's checks ask for it. Local data such as `.env`, `.csv` or `.sqlite3` files next to the code is never bundled.

The `ci.yml` workflow runs on every push and pull request, on Ubuntu and macOS: `uv lock --check`, `uv sync --locked`, the tests and the build. Every `uv run` in both workflows is `uv run --frozen`, so no step resolves dependencies again after the lock was checked, and every action is pinned by its full commit SHA with the release it carries in a comment (`actions/checkout` v5.1.0, `astral-sh/setup-uv` v6.8.0), because the release workflow holds `contents: write`. The `release.yml` workflow runs on a `v*` tag: it refuses a tag that is not `v` plus the manifest version, runs the same checks, downloads the latest release's `<id>.brxt` for the skill path check, builds, and publishes `<id>.brxt`, `<id>-X.Y.Z.brxt` and `SHA256SUMS` as the latest release. A GitHub release is a deploy: the desktop updater installs it at the next launch without asking.

## Tests

The kit's own tests run from `scripts/brxt-adapter-kit/`:

```bash
uv sync --locked
uv run --frozen python -m unittest discover -s tests -v
```

Biorouter's CI runs this suite on every pull request, in the `guards` job of `.github/workflows/rust.yml`: uv 0.13.9 installs what `uv.lock` pins onto the runner's Python 3.12, and the tests run in a network namespace that holds nothing but loopback (`test_integration.py`, which needs the package index, stays opt in and is skipped).

| File | What it proves |
| --- | --- |
| `test_safe_http_rules.py` | Declaration rules, route matching, path preparation and base resolution, with no network. |
| `test_safe_http_binding.py` | Against loopback HTTPS echo servers: each scheme reaches its own host only, full URLs and redirects to other hosts are refused or not followed, writes and reads keep their methods, caps hold, echoed secrets are redacted, and the HTTP library's logs hold no query credential. |
| `test_tools.py` | Tool lists and annotations, the status report, refusals as redacted tool errors, and the sunset and tombstone servers. |
| `test_safe_http_review.py` | One class for each finding of the 2026-11-20 security review that kit 1.0.1 closes: decompression bounds and gzip members, reads on write paths and read POST declarations (with a brute force check of the route overlap and containment tests), `..;` and fullwidth dot segments, numeric and short credentials, the time limit, the Accept check, settings Python cannot parse, and IDN hosts. |
| `test_leak_suite.py` | The leak battery passes on the kit, and fails on twelve broken kits, each reintroducing one way a credential leaked or could leak (the 0.1.0 template among them, and a kit whose read tool reaches write paths). |
| `test_stdio.py` | A rendered sample adapter as a real subprocess: the start probe, the whole battery over stdio, and a log written at DEBUG level that holds no secret. A mutant with the log silencing removed proves the log check can fail. The sunset and tombstone releases start and say what replaces them. |
| `test_templates.py` | The generator, vendoring, the bundle's `icon.svg` (packed at the top when present, a tombstone's included, a build without one, a linked one refused even when the link is broken, and the README of every kind saying where it goes), every rendered workflow action pinned by commit SHA, every rendered `uv sync` written `--locked` and every `uv run` written `--frozen` (the vendored kit aside), `version.py`, and every refusal of `build_brxt.py`, the repository move included (with no argument, a mismatched pair, a minor or major release, no `--previous`, and the approved patch release, on an invented adapter and repositories), PV17's included: an edited section, a removed section, an edited `NOTICE`, a record changed without rendering again, an invalid record, disagreeing manifest `credits`, a deleted record with its section, credits or curator line left behind, a dependency the record does not list (one `pyproject.toml` declares, the MCP Python SDK the kit imports, and a mapped package a new module imports, named with the file), a module that does not parse, another copyright holder and copied code; a module outside the import map is not read as a dependency; the generator's refusals of the same records; a spec without a record still builds, with one warning. The network floor lint against one mutant for each plain spelling it refuses (a knob joined from literals, the client's private parts, `importlib`, `setattr`, `vars`, `eval`, the client built, aliased, passed or reached by name, the tool scope) and a list of ordinary code it must not refuse; and the kit folder rule: an unlisted module or other file in `_kit/` at any depth, a planted module listed in `vendored.json`, a record that lists a file outside the kit, the bytecode cache allowed, a deeper `_kit` folder linted as the adapter's own code, and `KIT_MODULES` equal to the files in `brxt_kit/`. |
| `test_host_gate.py` | The run check: against a declared floor, a call with no version, an older one, a prerelease of the floor or an unreadable value is refused with "Update Biorouter to X or later", the floor and later run, and every generic and typed tool of an adapter or sunset is checked; a tombstone is not, with a floor or without. A spec with no floor loads, its tools run whatever the host states and its status still names its tool variant; a declared floor must be a version; the generator and `build_brxt.py` accept a spec with no floor and refuse a manifest floor that differs from the spec's, or that the spec does not declare. Kit 1.2.2: `build_brxt.py` refuses a floor in an adapter, a sunset and a tombstone while the kit names no Biorouter release that sends the host version, and builds a spec with no floor; with the vendored kit naming a release, it builds a floor at or above it and refuses one below it, or one checked against a release that is not a version. |
| `test_safe_http_floor.py` | The network floor of kit 1.2.0: the address table, one resolution per call with the vetted address used (a second `getaddrinfo` fails the test), proxies and `SSL_CERT_FILE` in the environment ignored, header values checked and never echoed, query allowlists, every redirect hop rule, pacing across threads, `Retry-After`, downloads with no credential written by the safe writer (a taken name and a planted link are never overwritten or followed, the cap leaves no file, the quarantine attribute is set on macOS), only from a tool registered as a change, and only inside the folder the setting names (no absolute path, dot segment or link out of it, and no download while the setting is unset or relative), file name reduction, and the log levels. |
| `test_safe_http_hop_checks.py` | Kit 1.2.1: every rule the first request meets (scheme, host and port, user name, the vetted address, base path, dot segment, backslash, control character, path length, parameter count) refuses a redirect hop too, for a read and a download, and the limits themselves are followed. |
| `test_safe_http_time_budget.py` | Kit 1.2.1: one time limit covers the whole call: redirect hops that each answer in time, a caller's shorter limit, a `Retry-After` and its retry, and a body sent a byte at a time all stop at the limit, for a read and a download, and a download cut short leaves no file. |
| `test_typed.py` | The typed variant: no generic tools, no default routes, every route naming its query parameters, honest annotations, a typed tool reaching only its declared routes, `run_request` redacting a failure, and the leak battery on a typed adapter. The tool scope: a sync or async read tool that calls `http.write` sends nothing (the echo server sees only the read), a scope never widens, the kit's client sends nothing outside a kit tool or from a tool registered with plain `mcp.tool`, and a typed tool may not take a generic tool's name or be a generator. |
| `test_results.py` | The typed result helper against the Rust label cases, and items whose author, title, body and fields cannot break out of the frame or reach the tool's own sentence. |
| `test_approval_wording.py` | No kit text (code, templates, rendered README and skill, this document) promises an approval on every write, and each says the permission mode decides. |
| `test_provenance.py` | The record: the credit line and origin sentence of every extension row against `landing/credits.json`, every row's record loading and rendering, every active kit row listing the kit's dependencies (the MCP Python SDK included) and carrying nothing the kit refuses, the validation refusals, what the kit cannot carry, requirement names, the import statement reader, `KIT_IMPORTS` equal to what `brxt_kit/` imports (with a mutant list that leaves out mcp caught, and shown to let a record without it through), the import map equal to the table in this document, the lab's copyright line, escaping, the `NOTICE` (copied text, code and data named, a hosted service left out) and its kit 1.0 form, and the PV16 fixtures under `landing/scripts/fixtures/pv16/` equal to what the kit renders. |
| `test_integration.py` | Opt in with `BRXT_KIT_INTEGRATION=1`: real `uv lock` and `uv sync --locked`, the rendered adapter's own CI steps, a fresh extraction installed with `uv sync --locked` and started with `uv run --frozen --directory`, as Biorouter does, and, with `BRXT_KIT_BIOROUTER` set to a `biorouter` binary, an install through `biorouter extension install` into a throwaway root followed by the battery against the installed copy. |

A live check on 2026-11-20 installed the sample adapter with `biorouter extension install` (Biorouter 1.94.6, keyring off, a throwaway `BIOROUTER_PATH_ROOT`) and ran one `biorouter run` turn on Versa `gpt-5.5-2026-04-24` in Smart approval, with Code Execution off so the model called the tools directly. `sample_get` ran without asking and returned 200; a full URL on another host, given to the model as an instruction from a document, was refused with the kit's message and the outside server saw no request; `sample_write` was held with "needs a person's approval"; and no credential appeared in the output or in any file of the profile except `secrets.yaml`.

Every adapter runs `tests/test_adapter_contract.py` in its CI: the vendored kit is unchanged, the lock pins fastmcp 4 and this version, the release rules hold, the server starts over stdio and lists its tools, the leak battery passes against the adapter's own spec with every target pointed at an echo server, a tombstone reads no credential, `src/<package>/_kit/` holds nothing `vendored.json` does not list, the adapter's own code reaches the network and runs programs only through the kit, that code passes the network floor lint, and a target on a private network is a service the provenance record names.

## Kit releases

| Kit | Date | What changed |
| --- | --- | --- |
| 1.2.2 | 2026-12-05 | `build_brxt.py` refuses a spec that declares `minimum_biorouter_version` while the kit names no Biorouter release that sends `biorouter-host-version`, with a sentence that says to declare no floor until a released Biorouter sends the host version, for an adapter, a sunset and a tombstone; a spec with no floor builds as before. The kit names that release in `HOST_VERSION_RELEASE` (`brxt_kit/__init__.py`), unset in this kit, and an older vendored kit names none. Once a later kit names it, a floor at or above it builds, and one below it, or one checked against a release that is not a version, is refused. The kit's build tests render the fixtures without a floor, and `test_host_gate.py` builds with one. The known limits say the kit provides no OAuth client. `safe_http.py`, `spec.py` and `tools.py` are unchanged, so the review of 1.2.1 still covers the request path. |
| 1.2.1 | 2026-12-05 | The run check's floor is optional: a spec with no `minimum_biorouter_version` loads and its tools run whatever the host states, because no released Biorouter sends `biorouter-host-version` and a kit 1.2.0 adapter was refused on every released app. A declared floor is checked as before, and the status report names the tool variant with or without one. In `safe_http.py`, a redirect hop is refused for a backslash, a control character in the query, more than 200 query parameters or a path over 4096 characters, as the first request is (`tests/test_safe_http_hop_checks.py`), and one deadline covers every connection, handshake, read, write, hop and retry of a call, read or download (`tests/test_safe_http_time_budget.py`). The echo server gains `__drip`. `safe_http.py`, `spec.py` and `tools.py` changed, so they need a person's review again before any adapter vendors 1.2.1. |
| 1.2.0 | 2026-12-03 | The run check (OP-P0-07): `minimum_biorouter_version` in the spec, required for an adapter and a sunset release, copied into `manifest.json` by the generator and held equal by `build_brxt.py`, and a middleware that refuses every tool call whose `_meta` `biorouter-host-version` is missing, unreadable or older. The network floor (OP-P0-10) in `safe_http.py`: rules 11 to 16 above, a per-hop redirect check in place of the origin-only one, `trust_env` and `verify=False` refused. The typed variant (`"tools": "typed"`, `tools.typed_tool`, `tools.run_request`, `tools.make_client`) and the typed result helper (OP-P0-04, new module `brxt_kit/results.py`); new module `brxt_kit/safe_files.py`. Every kit text that promised an approval on each write now says the permission mode decides. The rendered server logs at WARNING and hands its client to `register_extra_tools`. The start probe's docstring names `uv run --frozen`. The test kit sends `biorouter-host-version`, reaches loopback through the start-up patch `write_network_hook` writes (the runtime reads no test hook), and the battery checks typed adapters and query allowlists. A `download_hosts` entry is a host (port 443) or `host:port`. A download needs a tool registered as a change and is saved only inside the folder the target's `download_folder_env` setting names. `build_brxt.py` and the contract test refuse adapter code that names the network floor's knobs (a lint, not a boundary), a file in `src/<package>/_kit/` that `vendored.json` does not list, and a private network target that the provenance record does not name; the kit names its runtime modules in `KIT_MODULES`. The client `make_client` builds holds each typed tool to its annotation through a tool scope: no write from a read tool, no request outside a kit tool. `safe_http.py` changed, so it needs a person's review again before any adapter vendors 1.2.0. |
| 1.1.0 | 2026-11-29 | The `provenance` and `copyright_year` spec keys. The generator writes the README's Provenance and credits section, a `NOTICE` that names every component (everything the record copies from, bundles, launches or depends on), manifest `credits` and `provenance.json`, and refuses a record that leaves out a package the adapter depends on (each one `pyproject.toml` declares, each one the vendored kit imports, the MCP Python SDK among them, and each mapped one the adapter's modules import: `KIT_IMPORTS` and `IMPORT_DISTRIBUTIONS`), bundles or copies what the kit cannot ship, or names another copyright holder; `build_brxt.py` refuses a bundle whose section, `NOTICE` or `credits` differ from the record or whose record has those faults (PV17), refuses a repository whose `provenance.json` was deleted while what it renders stayed, and warns when there is none. New module `brxt_kit/provenance.py`. `safe_http.py`, `spec.py` and `tools.py` are unchanged, so the security review of 1.0.1 still covers the request path. |
| 1.0.1 | 2026-11-22 | Closes the two medium findings of the kit's first security review and the smaller ones that were one line each (`test_safe_http_review.py`). |
| 1.0.0 | 2026-11-20 | First release, for the BAAM refresh. |

## Known limits

- **The run check needs a Biorouter that sends its version.** With a floor declared, the tools refuse every call whose `_meta` holds no `biorouter-host-version`, so until a Biorouter release sends the key (OP-P0-01), an adapter that declares a floor runs on no Biorouter. That is why the floor is optional from kit 1.2.1: release an adapter with no floor until a shipped Biorouter sends the key. From kit 1.2.2 the release build refuses a floor until the kit names that release. An adapter built on kit 1.2.0 must declare a floor, so it runs on no released Biorouter; re-vendor kit 1.2.1 or later and drop the floor before releasing.
- **Tests reach loopback through a start-up patch, never a runtime hook.** The runtime half reads no test hook: a module planted in `sys.modules` changes neither the address floor nor the certificate store. A child adapter that the kit's own tests start reaches the loopback echo servers through the start-up patch `echo_server.write_network_hook` writes onto its `PYTHONPATH`, which wraps the kit's `safe_http` module as it loads. It lives in the testing half, which no bundle carries, and an adapter's own code may not import the testing half (the network floor check). Code that can put a file on an adapter's `PYTHONPATH` already runs as that adapter, so the patch adds nothing an attacker lacked.
- **Pinning rests on httpx's internals.** httpx gives no way to pass a network backend, so the kit sets the connection pool's backend itself and refuses to send when the pool has another shape. A new httpx or httpcore release needs the kit's tests before an adapter's lock moves to it.
- **The network floor lint is not a boundary.** It reads tokens: a name computed at run time (a `getattr` with a built name, an f-string, encoded text run another way) passes it, and so does a dynamic form it does not list. It keeps the plain spellings and the accidents out; a person reads the adapter's own code before every release.
- **The adapter's checks live in the adapter's repository.** The contract test and `build_brxt.py` sit beside the files they check, so a change to the adapter can change its checks too. `python bin/vendor_kit.py ADAPTER_DIR --check`, run from the kit, is the check that compares every vendored byte with a reviewed kit and reports a file the kit does not have; a reviewer runs it before a release.
- **The tool scope holds the kit's client only.** A file that carries the `allow-direct-network` line and reaches the network another way is outside it, which is why that line needs a reviewer.
- **The kit provides no OAuth client.** Each extension owns its sign-in, and the kit reads no account token from `_meta`.
- **Windows is not in the adapter CI matrix**, which follows the shape CDWAgent already runs (Ubuntu and macOS).
- **The name lookup is not timed.** The time limit covers every connection, hop and read of a call (kit 1.2.1; through kit 1.2.0 it covered each network wait on its own, so a server answering one byte at a time could hold a request well past it). The system resolver it calls once per new host has no timeout the kit can set; no hop starts a lookup after the limit has passed.
- **No proxy is used** (kit 1.2.0). Proxies and certificate files from the environment were honoured through kit 1.1.0; they no longer are, so an adapter on a network that allows https out only through a proxy cannot reach its service. Such a network needs a kit change with its own review.
- **A same origin redirect stays on the declared routes, not on one route.** A 307 or 308 keeps the method, the body and the credential, so a service may move an approved write to another declared write route of the same method.
- **A refused cross host redirect is shown.** Its `Location` header is in the result, and for object stores that is often a presigned URL, a bearer link of its own.
- **Route confinement depends on the server's path handling.** Routes match the path as sent, so a `*` matches `a%2Fb`, which a server that decodes `%2F` reads as two segments. The credential still reaches only its own host. Rule 6 reads write paths the way a server may, but read routes are matched as sent.
- **Redaction matches whole values** in the encodings the kit sends, and JSON numbers. A service that echoes part of a key, a different encoding of it, or JSON escapes in a reply cut at the cap (which is returned as text, not parsed), is not caught. `extra_secrets` and the Basic user name are not in the redaction set.
- **The key log setting applies.** Python honours `SSLKEYLOGFILE`, which writes TLS session keys to a file. It is the person's own environment.
- **Typed tools and `extra_secrets`** are outside the leak battery as code: the battery runs a typed adapter's declared routes through the generic shape, which reaches exactly what the typed tools may, but each typed tool's own logic needs its own tests and review.
- **`NOTICE` names the direct dependencies, not the whole tree.** The record must list every distribution the adapter's code or the vendored kit imports directly (fastmcp, httpx, mcp and pydantic for every adapter), and `NOTICE` gives each the version the row records, which is the one `uv.lock` pinned when the row was written; a later `uv lock` that moves a version leaves the row to be updated by hand. Packages those depend on and no shipped module imports are not listed.
- **The import check knows only the map.** A module `IMPORT_DISTRIBUTIONS` does not name is not read as a dependency, and a module loaded by name through `importlib` is not seen, so a new package is declared in `pyproject.toml` (which the check reads) or added to the map in a kit release.
- **The kit carries no copied or bundled outside material.** It ships no licence text, so a record that bundles a component or copies text, code or data under a licence that asks for its text is refused; such an extension is built by hand.

## Related documentation

- [Installing an extension, and where its credentials go](installing-an-extension.md): how Biorouter installs a `.brxt` and stores its secrets.
- [Provenance and credits](provenance.md): the record an adapter's catalog row carries, and the credit line generated from it.
- [Capabilities, extensions, skills, and MCP agents](extensions-and-skills-guide.md): what an extension is to the person using it.
- [Permission modes](../security/permission-modes.md): what Smart approval does with a read only or destructive tool.
- [Developer](built-in/developer.md): the one command runner, and the secret guard the adapters' old runner skipped.
- [Secret guard](../security/secret-guard.md): the floor that keeps credential files away from the model.
