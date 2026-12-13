# Capabilities, extensions, skills, and MCP agents

> **What this is.** The end-user guide to built-in capabilities, installed MCP extensions, and reusable skills, including how to configure, install, and author them.
> **Status:** Current.
> **Audience:** end users.

Biorouter's capabilities ship with the product and may be enabled or disabled by the user. Extensions are installed MCP connectors that add tools; skills add procedural knowledge without adding tools. MCP — the [Model Context Protocol](https://github.com/modelcontextprotocol) — is the open standard extensions speak, so any compatible third-party server can become a Biorouter extension.

---

## Installed extensions (MCP connectors)

Extensions are add-ons based on MCP. Each extension is an MCP server that exposes a set of tools Biorouter can invoke. Biorouter automatically scans extensions for known malware before activating them.

## Built-in capabilities

These capabilities ship with Biorouter. Some are backed by bundled MCP servers and others run in the agent process; that implementation detail does not make them installed extensions.

| Capability | Description | Default state |
|---|---|---|
| **Developer** | File operations, shell commands, text editing, code search — essential for software development | Enabled |
| **Biorouter Copilot** | Native desktop observation and control after task approval | Enabled |
| **Web & Documents** | URL fetching, document utilities, file caching | Enabled |
| **Memory** | Remembers user preferences across sessions | Enabled |
| **Auto Visualiser** | Automatically generates data visualizations in conversations | Enabled |
| **Knowledge** | Personal, LLM-maintained knowledge bases backed by markdown and git history | Enabled |
| **Application Drafter** | Builds interactive applications and exports them as standalone projects | Enabled |

The table follows the current capability registry in
`ui/desktop/src/components/settings/capabilities/capabilities.ts`.

Additional in-process capabilities:

| Capability | Description | Default state |
|---|---|---|
| **Todo** | Manage task lists and track progress across sessions | Enabled |
| **Skills** | Load and use agent skills from skill directories | Enabled |
| **Extension Manager** | Discover, enable, and disable extensions during a session | Enabled |
| **Chat Recall** | Search conversation content across all session history | Disabled |
| **Code Execution** | Execute JavaScript in a sandboxed environment for tool discovery and calling | Enabled |
| **Workspace Control** | Work across conversations and delegate to visible subagents | Enabled |
| **Crew** | Lets a chat you connect with `/crew` read its Crew channels and post updates there. A chat has Crew tools only once you grant it access, and only Revoke ends that access. | Enabled |

### The Extensions page

Open **Extensions** in the sidebar to see every installed extension in two groups, **Enabled** and **Available**. Each row shows the extension's name, a **Public** or **Private** badge, and one line of description. For an extension you installed, that line also says where it came from: the Biorouter marketplace or a file. The switch on the right turns the extension on or off for new chats. Hover a row to reveal its **⋯** menu, or right-click the row, to **Configure…** it or **Remove…** it. Built-in extensions can be turned off and configured, but not removed.

Type in the filter at the top right (**Ctrl+F**, or **⌘F** on a Mac) to narrow the list. The **Add extension** button next to it opens a menu with three ways to add an extension: **Browse marketplace**, **Install from file (.brxt)** and **Custom extension…**.

### Adding an external extension

Any MCP server can be added as a Biorouter extension. Pick whichever of the three routes below fits how you work, since they write to the same configuration.

#### From the desktop app

1. Open the sidebar, then **Extensions** → **Add extension** → **Custom extension…**.
2. Enter a name, choose **Command** or **HTTP**, and give the command (or the endpoint URL). Add any environment variables or request headers the server needs.
3. Click **Add extension**.

A name Biorouter uses for one of its own capabilities, such as `crew`, `skills` or `todo`, is refused with a sentence that names the capability, and the dialog stays open so you can choose another name. Every way of adding an extension refuses it the same way, because Biorouter would never load an extension of yours under that name. The one exception is `models`: an extension of your own may use it, and Model setup is then not offered.

#### From the CLI

```bash
biorouter configure
# Select "Add Extension" > "Command-line Extension"
```

To add one for a single session — here, the GitHub MCP server:

```bash
biorouter session --with-extension "GITHUB_PERSONAL_ACCESS_TOKEN=<token> npx -y @modelcontextprotocol/server-github"
```

#### In the config file

Add an entry under `extensions:` in `~/.config/biorouter/config.yaml`:

```yaml
extensions:
  github:
    name: GitHub
    cmd: npx
    args: ["-y", "@modelcontextprotocol/server-github"]
    enabled: true
    envs:
      GITHUB_PERSONAL_ACCESS_TOKEN: "<your_token>"
    type: stdio
    timeout: 300
```

### Extension types

| Type | Description |
|---|---|
| `stdio` | Standard I/O process (most common — Node/Python MCP servers) |
| `builtin` | Bundled with the Biorouter MCP server binary |
| `platform` | Legacy config shape for a built-in capability that runs in the agent process |
| `streamable_http` | Remote server over HTTP |
| `inline_python` | Inline Python code executed via `uvx` |

### Managing extensions

| Action | Where |
|---|---|
| Toggle (desktop) | Sidebar → **Extensions** → toggle switch next to each extension |
| Toggle (CLI) | `biorouter configure` → **Toggle Extensions** |
| Remove (desktop) | Sidebar → **Extensions** → the row's **⋯** menu → **Remove…** |

The page groups extensions as **Enabled** and **Available**. When you switch one with the pointer, its switch changes at once and the row moves to the other group once the pointer leaves the list, so the rows never shift under your cursor. With the keyboard the row moves straight away and the focus follows it.

Extensions enabled dynamically during a session (via the Extension Manager) are only active for that session. To persist an extension across sessions, enable it through Settings or the config file.

### Installing from the BAAM marketplace

BAAM is the Biorouter agent, extension, and skill marketplace. Its catalog is the machine-readable [`landing/registry.json`](../../landing/registry.json), published at <https://biorouter.ucsf.edu/registry.json> and browsable at <https://biorouter.ucsf.edu/baam.html>. Biorouter reads that registry to list and one-click-install extensions (`.brxt` bundles) and skills (`.zip`), so the marketplace is the shortest path to a curated extension — reach for the manual steps above when you are adding something that is not in the catalog.

Marketplace installs never ask you for a file. **Extensions** → **Add extension** → **Browse marketplace**, then **Add** on an entry, downloads the bundle, shows you what it contains — name, version, publisher, privacy tier, tool and skill counts, and how many environment variables it needs — and then either installs it or opens a configuration form, depending on what its manifest declares. If the download or the bundle itself fails, the same screen offers **Retry** and **Back to marketplace**. An extension you already have shows **Configure**, which opens its credentials without reinstalling anything.

**Extensions** → **Add extension** → **Install from file (.brxt)** is the local route, and that one does take a file: drop a `.brxt` on the drop zone, or click it to choose one.

Both marketplace browsers, **Browse marketplace** on the **Extensions** page and on the **Skills** page, search word by word: a phrase such as `R scripting ggplot visualization` lists every entry that matches any of its words, best match first, ranked the way the agent's own marketplace search ranks them. Clear the search box to browse the whole catalog again.

If an extension needs an API key, passcode or token, Biorouter asks for it in its own dialog and stores it in your operating system's credential store. **Never type a credential into the chat** — it cannot configure anything from there, and it would be visible to every model that reads the conversation. The same is true of the command line: `biorouter extension install` prompts with echo off rather than taking a value as an argument. See [Installing an extension, and where its credentials go](installing-an-extension.md).

### Developing a custom extension

Extensions are standard MCP servers. You can write one in any language (Python, TypeScript, Rust, etc.) that implements the MCP protocol.

- **Python:** `uvx mcp create my-extension`, or use the `mcp` Python SDK.
- **TypeScript:** use the `@modelcontextprotocol/sdk` npm package.
- **Reference:** the [MCP server quickstart](https://modelcontextprotocol.io/quickstart/server).

Once built, add it to Biorouter as a `stdio` or `streamable_http` extension.

#### Versioning and compatibility

Give each extension its own manifest version and release cycle, independent of Biorouter and the libraries it wraps. Document which protocol versions and capabilities the extension supports separately from its release version.

Use the negotiated MCP protocol version and the capabilities the connected peer actually advertises to decide which features can run. Keep supported features available when versions differ. If the protocol is incompatible, refuse the connection. If a feature's required capability is missing or unsupported, fail closed for that feature and preserve the existing permission scope.

Test the oldest supported peer and version mismatches in both directions. Verify that supported features still work and unavailable features fail without broadening permissions.

---

## Skills (reusable instruction sets)

Skills are reusable instruction sets that teach Biorouter how to perform specific workflows. Unlike extensions (which add tools), skills add domain expertise and procedural knowledge — checklists, deployment procedures, API guides, and the like.

The **Skills capability** must be enabled (it is by default) for skills to work.

### How skills work

When a session starts, Biorouter discovers all available skills and adds them to its context. During a session, Biorouter automatically loads a skill when your request clearly matches the skill's purpose. You can also invoke skills explicitly:

```text
Use the code-review skill to review this PR
Follow the new-service skill to set up the auth service
Apply the deployment skill
```

Ask Biorouter "What skills are available?" to see the loaded skill list.

### Where skills live

Biorouter checks all of these directories. Later directories take priority when the same skill name exists in more than one:

1. `~/.claude/skills/` — global, shared with Claude Desktop
2. `~/.config/agents/skills/` — global, portable across AI coding agents
3. `~/.config/biorouter/skills/` — global, Biorouter-specific
4. `./.claude/skills/` — project-level, shared with Claude Desktop
5. `./.biorouter/skills/` — project-level, Biorouter-specific
6. `./.agents/skills/` — project-level, portable across agents

Use global skills for workflows that apply across projects. Use project-level skills for procedures tied to a specific codebase.

### Creating a skill

Each skill lives in its own directory with a `SKILL.md` file:

```text
~/.config/agents/skills/
└── code-review/
    └── SKILL.md
```

`SKILL.md` requires a YAML frontmatter block with `name` and `description`, followed by the instructions:

```markdown
---
name: code-review
description: Comprehensive code review checklist for pull requests
---

# Code Review Checklist

## Functionality
- [ ] Code does what the PR description claims
- [ ] Edge cases are handled
- [ ] Error handling is appropriate

## Code Quality
- [ ] Follows project style guide
- [ ] No hardcoded values that should be configurable
- [ ] Functions are focused and well-named

## Testing
- [ ] New functionality has tests
- [ ] Tests are meaningful, not just for coverage
```

### Skills with supporting files

A skill directory can include helper scripts, templates, or config files:

```text
~/.config/agents/skills/
└── api-setup/
    ├── SKILL.md
    ├── setup.sh
    └── templates/
        └── config.template.json
```

Biorouter can access these supporting files when executing the skill, via the Developer capability's file tools.

### Best practices for skills

- Keep skills focused — one skill per workflow or domain.
- Write for clarity — use numbered steps and direct language.
- Include verification steps so Biorouter can confirm the workflow completed successfully.
- Split long skills into multiple focused skills rather than one large monolithic one.

---

## Connecting remote MCP agents

Biorouter supports connecting to any remote MCP server as an agent. MCP servers communicate over `stdio` (local process) or Streamable HTTP (remote service), and any server that implements the MCP specification is compatible with Biorouter.

### Capabilities people commonly connect

- **Databases** — PostgreSQL, SQLite, Supabase
- **Web** — Fetch, Brave Search, Browserbase (headless browser), Firecrawl
- **Files** — Google Drive, PDF reading
- **Communication** — Slack, GitHub, Asana
- **Visualization** — Auto Visualiser, Blender
- **Memory** — Knowledge Graph Memory, Chat Recall
- **Data / science** — custom science-domain MCP servers

For servers curated for Biorouter, start with the BAAM marketplace above. For the wider ecosystem, the [PulseMCP server directory](https://www.pulsemcp.com/servers) catalogs third-party MCP servers.

### Configuring a remote agent

In `~/.config/biorouter/config.yaml`:

```yaml
extensions:
  my-remote-agent:
    name: My Remote Agent
    url: https://my-mcp-server.example.com/mcp
    type: streamable_http
    enabled: true
    timeout: 300
```

Or for a single session, via the CLI:

```bash
biorouter session --with-streamable-http-extension "https://my-mcp-server.example.com/mcp"
```

## Related documentation

- [Developer capability reference](built-in/developer.md) — the default-enabled extension most sessions actually use
- [Skills platform extension reference](built-in/skills.md) — the mechanics behind the skill loading described above
- [Config file reference](../configuration/config-file-reference.md) — the full schema for the `extensions:` block shown above
- [Secret storage](../security/secret-storage.md) — where extension tokens such as `GITHUB_PERSONAL_ACCESS_TOKEN` are kept, and how to avoid plaintext
- [Slack posting investigation](slack-posting-investigation.md) — a worked example of choosing between a webhook and a third-party MCP extension
