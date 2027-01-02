//! Shared helpers for the first-request budget tests (step 0a of the agentic-layer campaign).
//!
//! Each test captures the first request a roster sends to its model: the system text and the
//! tools. This module scrubs what differs by machine (the scratch folder, the date), takes out
//! the shell text that depends on which shell a machine has (Developer's `shell_guidance(kind)`),
//! splits the system text into named blocks, counts every block and every tool with the o200k
//! tokenizer Biorouter itself uses, and compares the counts with
//! `crates/biorouter/tests/budget/first-request-ceilings.json`.
//!
//! The comparison is EQUALITY. A count above its ceiling fails ("grew by N"), a count below it
//! fails ("lower the ceiling to N"), a block with no ceiling fails, and a ceiling with no block
//! fails. So growth fails and every cut lowers a ceiling on purpose. The table always prints.
//! Ceilings are kept per roster and per OS family (`macos`, `linux`, `windows`), never per shell.
//!
//! Included by path from three crates (`biorouter`, `biorouter-cli`, `biorouter-server`), so it
//! uses only dependencies all three have.

#![allow(dead_code)]

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{json, Map, Value};

/// The ceilings file, from any of the three crates that include this module.
pub fn ceilings_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../biorouter/tests/budget/first-request-ceilings.json")
}

/// The OS family a ceiling section is kept for.
pub fn os_family() -> &'static str {
    std::env::consts::OS
}

/// The environment a roster may see besides what each test sets itself. Everything else in the
/// developer's or the runner's environment is cleared, so a count depends on the OS family and on
/// nothing else on the machine.
pub const PASSED_THROUGH: &[&str] = &["PATH", "SystemRoot", "WINDIR", "TMP", "TEMP", "TMPDIR"];

/// The marker the person's first message carries, so a capture can tell the chat's turn from any
/// other request (a title, a summary).
pub const FIRST_MESSAGE: &str = "first-request budget: reply with the single word ready";

// --- What the model was sent ---------------------------------------------------------------

/// The first request a roster sends: its system text and each tool as
/// `{name, description, parameters}`, the shape `the_settings_tools_fit_in_613_tokens` counts.
#[derive(Clone, Debug)]
pub struct FirstRequest {
    pub system: String,
    pub tools: Vec<Value>,
}

impl FirstRequest {
    pub fn new(system: impl Into<String>, tools: Vec<Value>) -> Self {
        Self {
            system: system.into(),
            tools,
        }
    }

    /// One tool in the counted shape.
    pub fn tool(name: &str, description: &str, parameters: Value) -> Value {
        json!({ "name": name, "description": description, "parameters": parameters })
    }

    /// From a Chat Completions request body: `messages[0].content` and `tools`.
    pub fn from_chat_completions(body: &Value) -> Result<Self, String> {
        let first = body["messages"]
            .get(0)
            .ok_or_else(|| "the request has no messages".to_string())?;
        let role = first["role"].as_str().unwrap_or_default();
        if role != "system" && role != "developer" {
            return Err(format!(
                "messages[0] is a {role} message, not the system text"
            ));
        }
        let system = match &first["content"] {
            Value::String(text) => text.clone(),
            Value::Array(parts) => parts
                .iter()
                .filter_map(|part| part["text"].as_str())
                .collect::<Vec<_>>()
                .join(""),
            other => return Err(format!("messages[0].content is not text: {other}")),
        };
        let tools = body["tools"]
            .as_array()
            .map(|tools| {
                tools
                    .iter()
                    .map(|tool| {
                        let function = tool.get("function").unwrap_or(tool);
                        json!({
                            "name": function["name"],
                            "description": function["description"],
                            "parameters": function["parameters"],
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self { system, tools })
    }
}

// --- Scrubbing what differs by machine -----------------------------------------------------

/// Replaces each spelling of a scratch folder with a placeholder, and the prompt's date
/// (`render_prompt_clock`, `%Y-%m-%d`) with `YYYY-MM-DD`.
#[derive(Clone, Debug, Default)]
pub struct Scrub {
    replacements: Vec<(String, String)>,
}

impl Scrub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every way `path` may be written in a prompt: as given, canonical (macOS `/private/var`,
    /// a Windows `\\?\` prefix), and with either separator on Windows.
    pub fn path(mut self, path: &Path, placeholder: &str) -> Self {
        let mut spellings = vec![path.to_string_lossy().into_owned()];
        if let Ok(canonical) = std::fs::canonicalize(path) {
            let canonical = canonical.to_string_lossy().into_owned();
            spellings.push(
                canonical
                    .strip_prefix(r"\\?\")
                    .unwrap_or(&canonical)
                    .to_string(),
            );
            spellings.push(canonical);
        }
        if cfg!(windows) {
            let more: Vec<String> = spellings
                .iter()
                .flat_map(|s| [s.replace('\\', "/"), s.replace('/', "\\")])
                .collect();
            spellings.extend(more);
        }
        for spelling in spellings {
            let spelling = spelling.trim_end_matches(['/', '\\']).to_string();
            if spelling.len() > 1 && !self.replacements.iter().any(|(s, _)| *s == spelling) {
                self.replacements.push((spelling, placeholder.to_string()));
            }
        }
        // Longest first, so a folder inside another is replaced before its parent.
        self.replacements
            .sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.0.cmp(&b.0)));
        self
    }

    pub fn text(&self, text: &str) -> String {
        let mut out = text.to_string();
        for (spelling, placeholder) in &self.replacements {
            out = out.replace(spelling.as_str(), placeholder);
        }
        scrub_dates(&out)
    }

    /// Every string inside a JSON value, keys included.
    pub fn value(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.text(text)),
            Value::Array(items) => Value::Array(items.iter().map(|v| self.value(v)).collect()),
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(k, v)| (self.text(k), self.value(v)))
                    .collect::<Map<String, Value>>(),
            ),
            other => other.clone(),
        }
    }

    pub fn request(&self, request: &FirstRequest) -> FirstRequest {
        FirstRequest {
            system: self.text(&request.system),
            tools: request.tools.iter().map(|tool| self.value(tool)).collect(),
        }
    }
}

/// A `YYYY-MM-DD` within a day of today (local time or UTC, either side of midnight) is the
/// prompt clock; any other date is prompt text and stays.
fn scrub_dates(text: &str) -> String {
    let today = chrono::Local::now().date_naive();
    let clock = |window: &str| {
        looks_like_a_date(window.as_bytes())
            && chrono::NaiveDate::parse_from_str(window, "%Y-%m-%d")
                .is_ok_and(|date| (date - today).num_days().abs() <= 1)
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(ch) = rest.chars().next() {
        if rest.get(..10).is_some_and(clock) {
            out.push_str("YYYY-MM-DD");
            rest = rest.get(10..).unwrap_or_default();
        } else {
            out.push(ch);
            rest = rest.get(ch.len_utf8()..).unwrap_or_default();
        }
    }
    out
}

fn looks_like_a_date(window: &[u8]) -> bool {
    window.iter().enumerate().all(|(i, b)| match i {
        4 | 7 => *b == b'-',
        _ => b.is_ascii_digit(),
    })
}

// --- Shell text ----------------------------------------------------------------------------

/// The shell text for the shell a `shell:` fact line names: what `shell_guidance(kind)` writes,
/// given the fact line it reads the kind from. The first-request counts leave it out, so they do
/// not depend on which shell a machine has; a separate pure test budgets every kind.
pub type ShellGuidance = fn(fact_line: &str) -> Result<String, String>;

/// Developer's own `shell_guidance(kind)` (item B), for the kind the fact line names.
pub const SHELL_GUIDANCE: Option<ShellGuidance> = Some(developer_shell_guidance);

/// The shell guidance Developer writes for the shell a `shell:` fact line names. A fact line
/// that names no kind fails, so a changed fact line cannot leave its guidance counted.
pub fn developer_shell_guidance(fact_line: &str) -> Result<String, String> {
    let kind = biorouter_mcp::developer::shell::ShellKind::from_fact_line(fact_line)
        .ok_or_else(|| format!("`{fact_line}` names no kind of shell Developer knows"))?;
    Ok(biorouter_mcp::developer::rmcp_developer::shell_guidance(kind).to_string())
}

/// The block that carries Developer's instructions, and with them the shell text.
pub const DEVELOPER_INSTRUCTIONS: &str = "capability developer > Instructions";

/// Take the shell text out of `system`: the `shell:` fact line and every line of the guidance
/// for its kind. A prompt without the fact line FAILS rather than being counted whole, so the cut
/// can never silently miss; so does a guidance line the prompt does not carry.
pub fn take_out_shell_text(
    system: &str,
    guidance: Option<ShellGuidance>,
) -> Result<String, String> {
    let Some(guidance) = guidance else {
        return Ok(system.to_string());
    };
    let fact = system
        .lines()
        .find(|line| line.starts_with("shell:"))
        .ok_or_else(|| {
            "the prompt has no `shell:` fact line, so its shell text cannot be taken out; \
             the budget refuses to count the Developer block whole"
                .to_string()
        })?
        .to_string();
    let text = guidance(&fact)?;
    let mut lines: Vec<&str> = system.split('\n').collect();
    lines.retain(|line| *line != fact);
    for wanted in text.lines().filter(|line| !line.trim().is_empty()) {
        if wanted == fact {
            continue;
        }
        let before = lines.len();
        lines.retain(|line| *line != wanted);
        if lines.len() == before {
            return Err(format!(
                "the shell guidance for `{fact}` has a line the prompt does not carry: {wanted:?}"
            ));
        }
    }
    Ok(lines.join("\n"))
}

// --- Blocks --------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub name: String,
    pub text: String,
}

/// The anchors the system template writes (`prompts/system.md`, `system_tool_state.md`).
const TOOL_STATE: &str = "# Current Tool State";
const ENABLED: &str = "# Enabled Capabilities";
const LOADED: &str = "# Loaded Extensions";
/// The template's own text after the last capability (`system_tool_state.md`).
const CAPABILITY_NOTES: [&str; 5] = [
    "When the user asks about Biorouter or how to use one of its features",
    "Use memory for preferences.",
    "Use a knowledge base for facts and documents.",
    "Use Chat Recall to find past conversations.",
    "Pin working notes for this chat with `context`.",
];
/// The template's own text after the last extension.
const EXTENSION_MANAGER_LIST: [&str; 2] = [
    "The Extension Manager capability can do only",
    "Extension Manager operations are not available",
];

#[derive(Default)]
struct Blocks {
    done: Vec<Block>,
    name: String,
    lines: Vec<String>,
}

impl Blocks {
    fn start(&mut self, name: String) {
        self.flush();
        self.name = name;
    }

    fn push(&mut self, line: &str) {
        self.lines.push(line.to_string());
    }

    fn flush(&mut self) {
        let text = std::mem::take(&mut self.lines).join("\n");
        if text.trim().is_empty() {
            return;
        }
        let mut name = self.name.clone();
        let mut n = 2;
        while self.done.iter().any(|b| b.name == name) {
            name = format!("{} #{n}", self.name);
            n += 1;
        }
        self.done.push(Block { name, text });
    }

    fn finish(mut self) -> Vec<Block> {
        self.flush();
        self.done
    }
}

/// Split a system text into named blocks:
/// - `identity`: everything before `# Current Tool State` (or before the first heading);
/// - `tool state`: that heading through `# Enabled Capabilities`;
/// - `capability <name>` per `## <name>` section, and `capability <name> > <part>` for each of
///   its `### ` parts (such as `Interactive answers` and `Instructions`). Nothing inside an
///   `Instructions` part is split further, so headings in a capability's own text stay in it;
/// - `capability notes`: the template's own lines after the last capability;
/// - `Loaded Extensions`, `extension <name>` (and its parts), the `Extension Manager list`;
/// - after that, one block per `# ` and `## ` section, and one per top-level `- ` bullet in a
///   section (so a routing rule such as the figure line is its own block).
///
/// A prompt with no tool-state section (a subagent's) is split as that last part alone.
pub fn split_blocks(system: &str) -> Vec<Block> {
    let lines: Vec<&str> = system.split('\n').collect();
    let mut blocks = Blocks {
        name: "identity".to_string(),
        ..Blocks::default()
    };
    let at =
        |from: usize, heading: &str| (from..lines.len()).find(|&i| lines[i].trim_end() == heading);
    let mut rest = 0;
    if let Some(state) = at(0, TOOL_STATE) {
        for line in &lines[..state] {
            blocks.push(line);
        }
        blocks.start("tool state".to_string());
        let enabled = at(state, ENABLED).unwrap_or(state);
        let loaded = at(enabled, LOADED).unwrap_or(lines.len());
        for line in &lines[state..=enabled] {
            blocks.push(line);
        }
        sections_with_parts(
            &mut blocks,
            &lines[enabled + 1..loaded],
            "capability",
            (&CAPABILITY_NOTES, "capability notes"),
        );
        rest = loaded;
        if loaded < lines.len() {
            blocks.start("Loaded Extensions".to_string());
            blocks.push(lines[loaded]);
            let end = (loaded + 1..lines.len())
                .find(|&i| lines[i].starts_with("# "))
                .unwrap_or(lines.len());
            sections_with_parts(
                &mut blocks,
                &lines[loaded + 1..end],
                "extension",
                (&EXTENSION_MANAGER_LIST, "Extension Manager list"),
            );
            rest = end;
        }
    }
    sections_and_bullets(&mut blocks, &lines[rest..]);
    blocks.finish()
}

/// Capability or extension sections. A `## <key>` line starts a section (a key is lowercase
/// letters, digits, `_` and `-`, the shape every capability and extension name has); any other
/// `## ` line starts one too, except inside an `Instructions` part, which is always a section's
/// last and keeps the headings of its own text. A `### ` line outside instructions starts a part.
/// The first line starting with one of `tail.0` starts the block `tail.1`, which runs to the end
/// of the region: the template's own text after the last section.
fn sections_with_parts(blocks: &mut Blocks, lines: &[&str], kind: &str, tail: (&[&str], &str)) {
    let mut section: Option<String> = None;
    let mut in_instructions = false;
    let mut in_tail = false;
    for line in lines {
        if !in_tail && tail.0.iter().any(|anchor| line.starts_with(anchor)) {
            in_tail = true;
            blocks.start(tail.1.to_string());
        } else if in_tail {
            // Everything after the anchor is the template's own text.
        } else if let Some(name) = line
            .strip_prefix("## ")
            .map(str::trim)
            .filter(|name| !in_instructions || is_a_key(name))
        {
            blocks.start(format!("{kind} {name}"));
            section = Some(name.to_string());
            in_instructions = false;
        } else if let (Some(part), Some(section), false) =
            (line.strip_prefix("### "), &section, in_instructions)
        {
            let part = part.trim();
            blocks.start(format!("{kind} {section} > {part}"));
            in_instructions = part == "Instructions";
        }
        blocks.push(line);
    }
}

fn is_a_key(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// `# ` and `## ` sections, each top-level `- ` bullet its own block (with its indented
/// continuation lines), and the text after a list its own block.
fn sections_and_bullets(blocks: &mut Blocks, lines: &[&str]) {
    let mut h1: Option<String> = None;
    let mut section = String::new();
    let mut in_bullet = false;
    let under = |section: &str, name: String| {
        if section.is_empty() {
            name
        } else {
            format!("{section} > {name}")
        }
    };
    for line in lines {
        if let Some(title) = line.strip_prefix("# ") {
            let title = title.trim().to_string();
            blocks.start(title.clone());
            section = title.clone();
            h1 = Some(title);
            in_bullet = false;
        } else if let Some(title) = line.strip_prefix("## ") {
            section = match &h1 {
                Some(h1) => format!("{h1} > {}", title.trim()),
                None => title.trim().to_string(),
            };
            blocks.start(section.clone());
            in_bullet = false;
        } else if let Some(bullet) = line.strip_prefix("- ") {
            let words: Vec<&str> = bullet.split_whitespace().take(6).collect();
            blocks.start(under(&section, format!("- {}", words.join(" "))));
            in_bullet = true;
        } else if in_bullet && !line.trim().is_empty() && !line.starts_with([' ', '\t']) {
            blocks.start(under(&section, "text".to_string()));
            in_bullet = false;
        }
        blocks.push(line);
    }
}

// --- Counting ------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Measured {
    pub roster: String,
    pub os: String,
    pub total: usize,
    pub system: usize,
    pub tools: usize,
    pub tool_count: usize,
    pub blocks: Vec<(String, usize)>,
    pub per_tool: Vec<(String, usize)>,
}

impl Measured {
    /// The ceiling section this measurement would pass against.
    pub fn section(&self) -> Value {
        let named = |pairs: &[(String, usize)]| -> Map<String, Value> {
            pairs
                .iter()
                .map(|(name, n)| (name.clone(), json!(n)))
                .collect()
        };
        json!({
            "total": self.total,
            "system": self.system,
            "tools": self.tools,
            "tool_count": self.tool_count,
            "blocks": named(&self.blocks),
            "per_tool": named(&self.per_tool),
        })
    }
}

/// Count `request`, already scrubbed: the system text without its shell text, each block, and
/// each tool as compact JSON. The total is the system text plus every tool.
pub async fn measure(
    roster: &str,
    request: &FirstRequest,
    guidance: Option<ShellGuidance>,
) -> Result<Measured, String> {
    let counter = biorouter::token_counter::create_token_counter().await?;
    let system = take_out_shell_text(&request.system, guidance)?;
    let blocks: Vec<(String, usize)> = split_blocks(&system)
        .into_iter()
        .map(|block| {
            let n = counter.count_tokens(&block.text);
            (block.name, n)
        })
        .collect();
    let mut per_tool: Vec<(String, usize)> = Vec::new();
    for tool in &request.tools {
        let base = tool["name"].as_str().unwrap_or("(unnamed)").to_string();
        let mut name = base.clone();
        let mut n = 2;
        while per_tool.iter().any(|(seen, _)| *seen == name) {
            name = format!("{base} #{n}");
            n += 1;
        }
        let text = serde_json::to_string(tool).map_err(|e| e.to_string())?;
        per_tool.push((name, counter.count_tokens(&text)));
    }
    let system_tokens = counter.count_tokens(&system);
    let tools: usize = per_tool.iter().map(|(_, n)| n).sum();
    Ok(Measured {
        roster: roster.to_string(),
        os: os_family().to_string(),
        total: system_tokens + tools,
        system: system_tokens,
        tools,
        tool_count: per_tool.len(),
        blocks,
        per_tool,
    })
}

// --- Comparing -----------------------------------------------------------------------------

fn differs(what: &str, measured: usize, ceiling: usize) -> Option<String> {
    use std::cmp::Ordering::*;
    match measured.cmp(&ceiling) {
        Equal => None,
        Greater => Some(format!(
            "{what} grew by {} (ceiling {ceiling}, measured {measured})",
            measured - ceiling
        )),
        Less => Some(format!(
            "{what} fell by {}: lower the ceiling to {measured} (ceiling {ceiling})",
            ceiling - measured
        )),
    }
}

fn compare_named(
    kind: &str,
    measured: &[(String, usize)],
    ceilings: Option<&Value>,
) -> Vec<String> {
    let mut failures = Vec::new();
    let empty = Map::new();
    let ceilings = ceilings.and_then(Value::as_object).unwrap_or(&empty);
    for (name, n) in measured {
        match ceilings.get(name).and_then(Value::as_u64) {
            None => failures.push(format!(
                "{kind} {name:?} has no ceiling (measured {n}): add it"
            )),
            Some(ceiling) => {
                failures.extend(differs(&format!("{kind} {name:?}"), *n, ceiling as usize))
            }
        }
    }
    let seen: HashSet<&str> = measured.iter().map(|(name, _)| name.as_str()).collect();
    for (name, ceiling) in ceilings {
        if !seen.contains(name.as_str()) {
            failures.push(format!(
                "the ceiling for {kind} {name:?} ({ceiling}) has no {kind}: delete it"
            ));
        }
    }
    failures
}

/// Every way `measured` differs from `ceiling` (one roster's section for this OS family).
pub fn compare(measured: &Measured, ceiling: Option<&Value>) -> Vec<String> {
    let Some(ceiling) = ceiling else {
        return vec![format!(
            "no {} ceilings for roster {:?}: commit the measured section printed below",
            measured.os, measured.roster
        )];
    };
    let mut failures = Vec::new();
    for (what, n) in [
        ("total", measured.total),
        ("system", measured.system),
        ("tools", measured.tools),
        ("tool_count", measured.tool_count),
    ] {
        match ceiling[what].as_u64() {
            Some(c) => failures.extend(differs(what, n, c as usize)),
            None => failures.push(format!("the ceiling section has no {what}")),
        }
    }
    failures.extend(compare_named(
        "block",
        &measured.blocks,
        ceiling.get("blocks"),
    ));
    failures.extend(compare_named(
        "tool",
        &measured.per_tool,
        ceiling.get("per_tool"),
    ));
    failures
}

/// The table, measured beside the ceiling.
pub fn table(measured: &Measured, ceiling: Option<&Value>) -> String {
    let pick = |group: &str, name: &str| {
        ceiling
            .and_then(|c| c.get(group))
            .and_then(|g| g.get(name))
            .and_then(Value::as_u64)
    };
    let top = |name: &str| ceiling.and_then(|c| c.get(name)).and_then(Value::as_u64);
    let cell = |n: usize, c: Option<u64>| match c {
        Some(c) if c as usize == n => format!("{n:>7} {c:>7}"),
        Some(c) => format!("{n:>7} {c:>7} {:+}", n as i64 - c as i64),
        None => format!("{n:>7}       -"),
    };
    let mut out = format!(
        "first-request budget, roster {}, {}\n{:<64} {:>7} {:>7}\n",
        measured.roster, measured.os, "", "tokens", "ceiling"
    );
    for (name, n) in [
        ("total", measured.total),
        ("system", measured.system),
        ("tools", measured.tools),
        ("tool_count", measured.tool_count),
    ] {
        out.push_str(&format!("{name:<64} {}\n", cell(n, top(name))));
    }
    for (name, n) in &measured.blocks {
        out.push_str(&format!(
            "{:<64} {}\n",
            clip(&format!("block {name}")),
            cell(*n, pick("blocks", name))
        ));
    }
    for (name, n) in &measured.per_tool {
        out.push_str(&format!(
            "{:<64} {}\n",
            clip(&format!("tool {name}")),
            cell(*n, pick("per_tool", name))
        ));
    }
    out
}

fn clip(name: &str) -> String {
    if name.chars().count() <= 64 {
        name.to_string()
    } else {
        format!("{}...", name.chars().take(61).collect::<String>())
    }
}

/// Measure `request` (already scrubbed), print its table, and fail on any difference from the
/// ceilings committed for this roster and OS family. On a failure the measured section is
/// printed and written under the build's test scratch, ready to commit.
pub async fn check(roster: &str, request: &FirstRequest) {
    check_each(&[(roster, request.clone())]).await;
}

/// [`check`] for several rosters one test captures: every roster is measured and its table
/// printed before the test fails, so one run prints every section that needs committing.
pub async fn check_each(rosters: &[(&str, FirstRequest)]) {
    let mut failures = Vec::new();
    for (roster, request) in rosters {
        failures.extend(differences(roster, request).await);
    }
    if !failures.is_empty() {
        panic!("{}", failures.join("\n\n"));
    }
}

/// What [`check`] fails with for one roster, or `None` when it matches its ceilings.
async fn differences(roster: &str, request: &FirstRequest) -> Option<String> {
    // Only a prompt that carries Developer's instructions carries shell text (a subagent's has
    // none); one that does must carry its `shell:` line, or `take_out_shell_text` fails.
    let carries_developer = split_blocks(&request.system)
        .iter()
        .any(|block| block.name == DEVELOPER_INSTRUCTIONS);
    let guidance = SHELL_GUIDANCE.filter(|_| carries_developer);
    let measured = measure(roster, request, guidance)
        .await
        .unwrap_or_else(|e| panic!("roster {roster}: {e}"));
    let path = ceilings_path();
    let ceilings: Value = serde_json::from_str(
        &std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("reading {}: {e}", path.display())),
    )
    .unwrap_or_else(|e| panic!("{} is not JSON: {e}", path.display()));
    let ceiling = ceilings["rosters"][roster].get(os_family());
    eprintln!("{}", table(&measured, ceiling));
    let failures = compare(&measured, ceiling);
    if failures.is_empty() {
        return None;
    }
    let section = serde_json::to_string_pretty(&measured.section()).unwrap();
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("first-request-budget");
    let written = std::fs::create_dir_all(&out)
        .and_then(|_| {
            let file = out.join(format!("{roster}.{}.json", os_family()));
            std::fs::write(&file, &section).map(|_| file)
        })
        .map(|file| format!("written to {}", file.display()))
        .unwrap_or_else(|e| format!("not written: {e}"));
    Some(format!(
        "the first request of roster {roster} on {} differs from {}:\n  {}\n\n\
         Measured section for rosters.{roster}.{} ({written}):\n{section}",
        os_family(),
        path.display(),
        failures.join("\n  "),
        os_family(),
    ))
}

// --- A fake model on loopback --------------------------------------------------------------

/// A Chat Completions endpoint on 127.0.0.1 that records every request and answers each with
/// "ready" (an event stream when the request streams).
pub struct FakeModel {
    pub endpoint: String,
    requests: Arc<Mutex<Vec<Value>>>,
    stop: tokio_util::sync::CancellationToken,
    server: Option<tokio::task::JoinHandle<()>>,
}

impl FakeModel {
    pub async fn start() -> Self {
        use axum::response::IntoResponse;
        let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
        let captured = requests.clone();
        let router = axum::Router::new().route(
            "/v1/chat/completions",
            axum::routing::post(move |axum::Json(request): axum::Json<Value>| {
                let captured = captured.clone();
                async move {
                    captured.lock().unwrap().push(request.clone());
                    let message = json!({"role": "assistant", "content": "ready"});
                    let usage =
                        json!({"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2});
                    if request["stream"] == true {
                        let chunk = json!({
                            "id": "budget", "object": "chat.completion.chunk", "created": 1,
                            "model": "gpt-4o",
                            "choices": [{"index": 0, "delta": message, "finish_reason": "stop"}],
                            "usage": usage,
                        });
                        (
                            [("content-type", "text/event-stream")],
                            format!("data: {chunk}\n\ndata: [DONE]\n\n"),
                        )
                            .into_response()
                    } else {
                        axum::Json(json!({
                            "id": "budget", "object": "chat.completion", "created": 1,
                            "model": "gpt-4o",
                            "choices": [{"index": 0, "message": message, "finish_reason": "stop"}],
                            "usage": usage,
                        }))
                        .into_response()
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let stop = tokio_util::sync::CancellationToken::new();
        let server_stop = stop.clone();
        let server = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(server_stop.cancelled_owned())
                .await
                .unwrap();
        });
        Self {
            endpoint,
            requests,
            stop,
            server: Some(server),
        }
    }

    pub fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }

    /// The chat's first turn: the first request that offers tools and carries
    /// [`FIRST_MESSAGE`] in a user message.
    pub fn first_turn(&self) -> Option<Value> {
        self.turns().into_iter().next()
    }

    /// Every such turn, in the order they arrived: one per chat when each chat sends
    /// [`FIRST_MESSAGE`] once.
    pub fn turns(&self) -> Vec<Value> {
        self.requests()
            .into_iter()
            .filter(|request| {
                request["tools"]
                    .as_array()
                    .is_some_and(|tools| !tools.is_empty())
                    && request["messages"].as_array().is_some_and(|messages| {
                        messages.iter().any(|message| {
                            message["role"] == "user"
                                && message["content"].to_string().contains(FIRST_MESSAGE)
                        })
                    })
            })
            .collect()
    }

    pub async fn stop(mut self) {
        self.stop.cancel();
        if let Some(server) = self.server.take() {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), server).await;
        }
    }
}

// --- A roster's environment ----------------------------------------------------------------

/// Clear this process's environment to [`PASSED_THROUGH`] plus what a test harness needs, and
/// point the home and platform folders at `home`. For the in-process rosters (desktop, subagent),
/// which would otherwise read the developer's shell: a provider key there adds a provider to a
/// tool description, and a `BIOROUTER_*` variable can change a roster. Call it from a `#[ctor]`,
/// before `main` and before anything reads the environment.
pub fn isolate_this_process(home: &Path) {
    const HARNESS_PREFIXES: &[&str] = &["CARGO", "RUST", "NEXTEST", "LLVM_PROFILE", "__CF"];
    const KEEP: &[&str] = &["BIOROUTER_PATH_ROOT"];
    let keep = |key: &str| {
        PASSED_THROUGH
            .iter()
            .chain(KEEP)
            .any(|kept| kept.eq_ignore_ascii_case(key))
            || HARNESS_PREFIXES
                .iter()
                .any(|prefix| key.to_ascii_uppercase().starts_with(prefix))
    };
    let names: Vec<_> = std::env::vars_os().map(|(key, _)| key).collect();
    for key in names {
        if !keep(&key.to_string_lossy()) {
            std::env::remove_var(&key);
        }
    }
    for (key, value) in home_environment(home) {
        std::env::set_var(key, value);
    }
}

/// The home and platform folders under `home`, the keyring off, and on Unix a fixed shell.
pub fn home_environment(home: &Path) -> BTreeMap<&'static str, PathBuf> {
    let mut env = BTreeMap::new();
    env.insert("HOME", home.to_path_buf());
    env.insert("USERPROFILE", home.to_path_buf());
    env.insert("APPDATA", home.join("AppData").join("Roaming"));
    env.insert("LOCALAPPDATA", home.join("AppData").join("Local"));
    env.insert("XDG_CONFIG_HOME", home.join(".config"));
    env.insert("XDG_DATA_HOME", home.join(".local").join("share"));
    env.insert("XDG_STATE_HOME", home.join(".local").join("state"));
    env.insert("XDG_CACHE_HOME", home.join(".cache"));
    env.insert("BIOROUTER_DISABLE_KEYRING", PathBuf::from("true"));
    // No decision model, whatever this machine's own Ollama has pulled: with one, the spawn
    // tool also offers `monitors`. Port 9 answers nobody.
    env.insert("OLLAMA_HOST", PathBuf::from("http://127.0.0.1:9"));
    if cfg!(unix) {
        env.insert("SHELL", PathBuf::from("/bin/bash"));
    }
    env
}
