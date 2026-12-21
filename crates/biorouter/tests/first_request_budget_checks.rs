//! Self-checks for the first-request budget (`budget_support`), and the ceilings file's shape.
//!
//! Pure and fast: a synthetic prompt shaped like the system template, measured and compared with a
//! ceiling made from its own measurement. Growing one block by one word must fail ("grew by"),
//! shrinking it must fail ("lower the ceiling"), and so must a block with no ceiling and a ceiling
//! with no block; a prompt without its `shell:` fact line must fail rather than be counted whole.

biorouter::sandbox_this_test_binary!();

mod budget_support;

use biorouter_mcp::developer::shell::ShellKind;
use budget_support::{
    compare, measure, split_blocks, take_out_shell_text, FirstRequest, Measured, Scrub,
    ShellGuidance,
};
use serde_json::{json, Value};

/// A prompt shaped like `system.md` with `system_tool_state.md`: identity, the tool state, two
/// capabilities (one with an interactive part and instructions whose own headings must stay in
/// them), the template's notes, the extensions, and the sections after with their bullets.
const PROMPT: &str = "You are a general-purpose AI agent called Biorouter.

The current date and time is 2001-01-01.

# Current Tool State

Capabilities are tool surfaces shipped with Biorouter.

# Enabled Capabilities

## alpha

### Interactive answers
Lead with the finding in plain text.
### Instructions
Alpha draws charts.
## Style
Muted colors.
## Ready-made kinds
Bars and lines.

## beta

### Instructions
Beta keeps a list.
# Beta capability
## Adding an item
Call add.

When the user asks about Biorouter or how to use one of its features, load the skill.

# Loaded Extensions

Only the extensions listed here are available for this turn.

No third-party extensions are loaded for this turn.

The Extension Manager capability can do only what this turn's effective roster allows:
- discover installed extensions and their exact names.
Mentioning or recommending an extension is not permission to change its state or packages.

# Tool Routing

- File and system basics belong to the Developer capability.
- A figure, chart or plot the person asks to see goes in your answer,
  drawn with the figure tools.

Route carefully.

# Response Guidelines

- Be concise.

## Biorouter Copilot

Copilot works the desktop.

operating system: macos
shell: /bin/bash
";

fn request(system: &str) -> FirstRequest {
    FirstRequest::new(
        system,
        vec![
            FirstRequest::tool("alpha__draw", "Draw a chart.", json!({"type": "object"})),
            FirstRequest::tool(
                "beta__add",
                "Add an item.",
                json!({"type": "object", "properties": {"item": {"type": "string"}}}),
            ),
        ],
    )
}

async fn measured(system: &str) -> Measured {
    measure("synthetic", &request(system), None).await.unwrap()
}

fn block<'a>(measured: &'a Measured, name: &str) -> &'a usize {
    &measured
        .blocks
        .iter()
        .find(|(block, _)| block == name)
        .unwrap_or_else(|| panic!("no block {name:?} in {:?}", measured.blocks))
        .1
}

#[test]
fn the_template_splits_into_named_blocks() {
    let names: Vec<String> = split_blocks(PROMPT).into_iter().map(|b| b.name).collect();
    assert_eq!(
        names,
        [
            "identity",
            "tool state",
            "capability alpha",
            "capability alpha > Interactive answers",
            "capability alpha > Instructions",
            "capability beta",
            "capability beta > Instructions",
            "capability notes",
            "Loaded Extensions",
            "Extension Manager list",
            "Tool Routing",
            "Tool Routing > - File and system basics belong to",
            "Tool Routing > - A figure, chart or plot the",
            "Tool Routing > text",
            "Response Guidelines",
            "Response Guidelines > - Be concise.",
            "Response Guidelines > Biorouter Copilot",
        ],
    );
    // The blocks are the whole prompt: nothing is dropped and nothing counted twice.
    let joined: Vec<String> = split_blocks(PROMPT).into_iter().map(|b| b.text).collect();
    assert_eq!(
        joined.join("\n").split_whitespace().collect::<Vec<_>>(),
        PROMPT.split_whitespace().collect::<Vec<_>>()
    );
}

#[test]
fn capability_notes_do_not_belong_to_the_last_capability_without_skill_load() {
    for notes in [
        "Use memory for preferences. Use a knowledge base for facts and documents.",
        "Use a knowledge base for facts and documents.",
        "Use Chat Recall to find past conversations.",
        "Pin working notes for this chat with `context`.",
    ] {
        let prompt = PROMPT.replace(
            "When the user asks about Biorouter or how to use one of its features, load the skill.",
            notes,
        );
        let blocks = split_blocks(&prompt);
        let instructions = blocks
            .iter()
            .find(|block| block.name == "capability beta > Instructions")
            .unwrap();
        assert!(!instructions.text.contains(notes));

        let capability_notes = blocks
            .iter()
            .find(|block| block.name == "capability notes")
            .unwrap();
        assert_eq!(capability_notes.text.trim(), notes);
    }
}

#[tokio::test]
async fn an_unchanged_prompt_matches_its_own_ceiling() {
    let base = measured(PROMPT).await;
    assert_eq!(compare(&base, Some(&base.section())), Vec::<String>::new());
    assert_eq!(base.tool_count, 2);
    assert_eq!(base.total, base.system + base.tools);
}

#[tokio::test]
async fn one_word_more_in_one_block_fails_as_growth() {
    let base = measured(PROMPT).await;
    let grown = measured(&PROMPT.replace("Beta keeps a list.", "Beta keeps a long list.")).await;
    assert!(
        block(&grown, "capability beta > Instructions")
            > block(&base, "capability beta > Instructions")
    );
    let failures = compare(&grown, Some(&base.section()));
    assert!(
        failures
            .iter()
            .any(|f| f.starts_with("block \"capability beta > Instructions\" grew by")),
        "{failures:#?}"
    );
    assert!(
        failures.iter().any(|f| f.starts_with("total grew by")),
        "{failures:#?}"
    );
}

#[tokio::test]
async fn one_word_less_in_one_block_fails_until_the_ceiling_is_lowered() {
    let base = measured(PROMPT).await;
    let cut = measured(&PROMPT.replace("Beta keeps a list.", "Beta keeps list.")).await;
    let failures = compare(&cut, Some(&base.section()));
    assert!(
        failures.iter().any(
            |f| f.starts_with("block \"capability beta > Instructions\" fell by")
                && f.contains("lower the ceiling to")
        ),
        "{failures:#?}"
    );
    assert!(
        failures.iter().any(|f| f.starts_with("total fell by")),
        "{failures:#?}"
    );
}

#[tokio::test]
async fn a_tool_that_grows_or_shrinks_fails_both_ways() {
    let base = measured(PROMPT).await;
    let mut longer = request(PROMPT);
    longer.tools[0]["description"] = json!("Draw a bar chart.");
    let grown = measure("synthetic", &longer, None).await.unwrap();
    let failures = compare(&grown, Some(&base.section()));
    assert!(
        failures
            .iter()
            .any(|f| f.starts_with("tool \"alpha__draw\" grew by")),
        "{failures:#?}"
    );
    let shorter = compare(&base, Some(&grown.section()));
    assert!(
        shorter
            .iter()
            .any(|f| f.starts_with("tool \"alpha__draw\" fell by")),
        "{shorter:#?}"
    );
}

#[tokio::test]
async fn a_block_without_a_ceiling_and_a_ceiling_without_a_block_both_fail() {
    let base = measured(PROMPT).await;
    let added = measured(&PROMPT.replace(
        "## beta\n",
        "## gamma\n\n### Instructions\nGamma is new.\n\n## beta\n",
    ))
    .await;
    let failures = compare(&added, Some(&base.section()));
    assert!(
        failures
            .iter()
            .any(|f| f.starts_with("block \"capability gamma\" has no ceiling")),
        "{failures:#?}"
    );
    let removed = compare(&base, Some(&added.section()));
    assert!(
        removed.iter().any(
            |f| f.starts_with("the ceiling for block \"capability gamma\"")
                && f.ends_with("delete it")
        ),
        "{removed:#?}"
    );
    let mut one_tool = request(PROMPT);
    one_tool.tools.pop();
    let fewer = measure("synthetic", &one_tool, None).await.unwrap();
    let failures = compare(&fewer, Some(&base.section()));
    assert!(
        failures.iter().any(|f| f.starts_with("tool_count fell by")),
        "{failures:#?}"
    );
    assert!(
        failures
            .iter()
            .any(|f| f.starts_with("the ceiling for tool \"beta__add\"")),
        "{failures:#?}"
    );
}

#[tokio::test]
async fn a_roster_with_no_ceilings_for_this_os_fails() {
    let base = measured(PROMPT).await;
    let failures = compare(&base, None);
    assert_eq!(failures.len(), 1);
    assert!(
        failures[0].contains("commit the measured section"),
        "{failures:#?}"
    );
}

/// A stand-in for `shell_guidance(kind)`: two lines for bash, an error for a kind it lacks.
fn guidance(fact: &str) -> Result<String, String> {
    match fact {
        "shell: /bin/bash" => Ok("Always quote paths.\nPrefer rg.".to_string()),
        other => Err(format!("no guidance for {other:?}")),
    }
}

const WITH_GUIDANCE: Option<ShellGuidance> = Some(guidance);

#[test]
fn a_prompt_without_its_shell_fact_line_fails_rather_than_counting_the_block_whole() {
    let without = PROMPT.replace("shell: /bin/bash\n", "");
    let error = take_out_shell_text(&without, WITH_GUIDANCE).unwrap_err();
    assert!(error.contains("no `shell:` fact line"), "{error}");
    // With no guidance yet (before item B), nothing is taken out.
    assert_eq!(take_out_shell_text(&without, None).unwrap(), without);
}

#[test]
fn the_shell_text_of_the_named_kind_is_taken_out_and_must_all_be_there() {
    let with = PROMPT.replace(
        "shell: /bin/bash\n",
        "shell: /bin/bash\nAlways quote paths.\nPrefer rg.\n",
    );
    assert_eq!(
        take_out_shell_text(&with, WITH_GUIDANCE).unwrap(),
        PROMPT.replace("shell: /bin/bash\n", "")
    );
    let missing_a_line = PROMPT.replace("shell: /bin/bash\n", "shell: /bin/bash\nPrefer rg.\n");
    let error = take_out_shell_text(&missing_a_line, WITH_GUIDANCE).unwrap_err();
    assert!(error.contains("Always quote paths."), "{error}");
}

#[tokio::test]
async fn a_measurement_with_shell_guidance_fails_when_the_fact_line_is_missing() {
    let without = request(&PROMPT.replace("shell: /bin/bash\n", ""));
    assert!(measure("synthetic", &without, WITH_GUIDANCE).await.is_err());
}

#[test]
fn the_scratch_folder_and_todays_date_are_scrubbed_and_nothing_else() {
    let scratch = tempfile::tempdir().unwrap();
    let canonical = std::fs::canonicalize(scratch.path()).unwrap();
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let text = format!(
        "current directory: {}/work\nalso {}/work\nThe current date and time is {today}.\nreleased 2001-01-01",
        scratch.path().display(),
        canonical.display(),
    );
    let scrubbed = Scrub::new().path(scratch.path(), "<root>").text(&text);
    assert_eq!(
        scrubbed,
        "current directory: <root>/work\nalso <root>/work\nThe current date and time is YYYY-MM-DD.\nreleased 2001-01-01"
    );
}

#[test]
fn a_chat_completions_body_reads_as_its_system_text_and_tools() {
    let body = json!({
        "messages": [
            {"role": "system", "content": "system text"},
            {"role": "user", "content": "hello"},
        ],
        "tools": [{"type": "function", "function": {
            "name": "a__b", "description": "d", "parameters": {"type": "object"}
        }}],
    });
    let request = FirstRequest::from_chat_completions(&body).unwrap();
    assert_eq!(request.system, "system text");
    assert_eq!(
        request.tools,
        vec![json!({"name": "a__b", "description": "d", "parameters": {"type": "object"}})]
    );
    let parts = json!({"messages": [{"role": "developer", "content": [
        {"type": "text", "text": "one "}, {"type": "text", "text": "two"}
    ]}]});
    assert_eq!(
        FirstRequest::from_chat_completions(&parts).unwrap().system,
        "one two"
    );
    let no_system = json!({"messages": [{"role": "user", "content": "hello"}]});
    assert!(FirstRequest::from_chat_completions(&no_system).is_err());
}

/// The committed ceilings: every section has its four totals, its blocks and tools sum to them,
/// and the shell guidance table is empty until `shell_guidance(kind)` exists.
#[test]
fn the_ceilings_file_is_consistent() {
    let path = budget_support::ceilings_path();
    let ceilings: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let rosters = ceilings["rosters"].as_object().expect("a rosters table");
    assert!(!rosters.is_empty());
    for (roster, by_os) in rosters {
        for (os, section) in by_os.as_object().unwrap() {
            assert!(
                ["macos", "linux", "windows"].contains(&os.as_str()),
                "{roster}: {os} is not an OS family"
            );
            let number = |key: &str| {
                section[key]
                    .as_u64()
                    .unwrap_or_else(|| panic!("{roster}.{os} has no {key}"))
            };
            let tools: u64 = section["per_tool"]
                .as_object()
                .unwrap()
                .values()
                .map(|v| v.as_u64().unwrap())
                .sum();
            assert_eq!(
                tools,
                number("tools"),
                "{roster}.{os}: per_tool does not sum to tools"
            );
            assert_eq!(
                section["per_tool"].as_object().unwrap().len() as u64,
                number("tool_count"),
                "{roster}.{os}"
            );
            assert_eq!(
                number("total"),
                number("system") + number("tools"),
                "{roster}.{os}"
            );
            assert!(
                !section["blocks"].as_object().unwrap().is_empty(),
                "{roster}.{os}"
            );
        }
    }
    let shell = ceilings["shell_guidance"]
        .as_object()
        .expect("a shell_guidance table");
    if budget_support::SHELL_GUIDANCE.is_none() {
        assert!(
            shell.is_empty(),
            "shell guidance ceilings before shell_guidance(kind) exists"
        );
    } else {
        let kinds: Vec<String> = ShellKind::ALL.iter().map(|k| format!("{k:?}")).collect();
        let mut named: Vec<String> = shell.keys().cloned().collect();
        named.sort();
        let mut wanted = kinds.clone();
        wanted.sort();
        assert_eq!(
            named, wanted,
            "one shell_guidance ceiling per kind of shell"
        );
    }
}

/// The OS families whose ceilings every roster must carry: those a first-request test runs on.
/// CI runs these binaries on Linux in the `integration (ubuntu, N/3)` shards on every pull
/// request, and on macOS and Windows in their full suites (on `main`, nightly and on a pull
/// request labelled `ci:full`); the people who change the prompt run them on macOS. A roster
/// without its section fails there with "no <os> ceilings for roster", so this check catches it
/// on any machine before CI does, and [`every_os_with_ceilings_runs_the_budget_binaries_in_ci`]
/// keeps the list and the workflow in step.
const MEASURED_OS: [&str; 3] = ["macos", "linux", "windows"];

/// Every roster carries a section for each OS family in [`MEASURED_OS`].
#[test]
fn every_roster_has_ceilings_for_each_os_its_tests_run_on() {
    let path = budget_support::ceilings_path();
    let ceilings: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let rosters = ceilings["rosters"].as_object().expect("a rosters table");
    let missing: Vec<String> = rosters
        .iter()
        .flat_map(|(roster, by_os)| {
            MEASURED_OS
                .iter()
                .filter(|os| by_os.get(**os).is_none())
                .map(move |os| format!("rosters.{roster}.{os}"))
        })
        .collect();
    assert!(
        missing.is_empty(),
        "sections a first-request test needs are missing from {}: {missing:?}; run that \
         roster's test on the OS and commit the section it prints",
        path.display()
    );
}

/// The shell text Developer writes for each kind of shell: the `shell:` fact line and the
/// guidance, counted for every kind on every OS, because the first-request counts leave it out.
/// Prints the table and fails on any difference from the `shell_guidance` ceilings.
#[tokio::test]
async fn every_kind_of_shell_has_its_text_budgeted() {
    let counter = biorouter::token_counter::create_token_counter()
        .await
        .unwrap();
    let path = budget_support::ceilings_path();
    let ceilings: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let mut measured = serde_json::Map::new();
    let mut failures = Vec::new();
    for kind in ShellKind::ALL {
        let fact = kind.fact_line(match kind {
            ShellKind::OtherUnix => "/usr/bin/nu",
            _ => "/bin/bash",
        });
        let guidance = budget_support::developer_shell_guidance(&fact).unwrap();
        let tokens = counter.count_tokens(&format!("{fact}\n{guidance}"));
        let name = format!("{kind:?}");
        let ceiling = ceilings["shell_guidance"][&name].as_u64();
        eprintln!("{name:<22} {tokens:>5}  ceiling {ceiling:?}");
        if ceiling != Some(tokens as u64) {
            failures.push(format!("{name}: measured {tokens}, ceiling {ceiling:?}"));
        }
        measured.insert(name, json!(tokens));
    }
    assert!(
        failures.is_empty(),
        "the shell text differs from {}:\n  {}\n\nMeasured shell_guidance table:\n{}",
        path.display(),
        failures.join("\n  "),
        serde_json::to_string_pretty(&Value::Object(measured)).unwrap()
    );
}

/// The first-request budget binaries: every `tests/first_request_budget*.rs` of every crate, so
/// a new one is held by the census below the day it lands.
fn budget_binaries() -> Vec<String> {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut names = Vec::new();
    for krate in std::fs::read_dir(&crates).unwrap() {
        let tests = krate.unwrap().path().join("tests");
        let Ok(entries) = std::fs::read_dir(&tests) else {
            continue;
        };
        for entry in entries {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            if let Some(stem) = name.strip_suffix(".rs") {
                if stem.starts_with("first_request_budget") {
                    names.push(stem.to_string());
                }
            }
        }
    }
    names.sort();
    names
}

/// The `run:` text of every step of one job in `rust.yml`.
fn job_runs<'a>(workflow: &'a serde_yaml::Value, job: &str) -> Vec<(&'a str, &'a str)> {
    workflow["jobs"][job]["steps"]
        .as_sequence()
        .unwrap_or_else(|| panic!("rust.yml has no job {job:?} with steps"))
        .iter()
        .filter_map(|step| {
            Some((
                step["name"].as_str().unwrap_or_default(),
                step["run"].as_str()?,
            ))
        })
        .collect()
}

/// Whether a command runs `binary` as an integration test (`--test <binary>`, whole word).
fn runs_test(command: &str, binary: &str) -> bool {
    let words: Vec<&str> = command.split_whitespace().collect();
    words
        .windows(2)
        .any(|pair| pair[0] == "--test" && pair[1] == binary)
}

/// Every OS family a ceiling section is required for is one CI runs the budget binaries on, so no
/// section is kept that nothing measures, and a roster that changes fails in CI on every OS it
/// has a section for. Linux: the ubuntu integration step runs every integration binary its
/// exclusion table does not name. macOS and Windows: a step of their test job names each binary
/// with `--test`.
#[test]
fn every_os_with_ceilings_runs_the_budget_binaries_in_ci() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/rust.yml");
    let workflow: serde_yaml::Value =
        serde_yaml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let binaries = budget_binaries();
    assert!(
        binaries.len() >= 4,
        "the four first-request budget binaries, found {binaries:?}"
    );
    for os in MEASURED_OS {
        let missing: Vec<&String> = match os {
            "linux" => {
                let runs = job_runs(&workflow, "integration");
                let (_, step) = runs
                    .iter()
                    .find(|(name, _)| *name == "cargo test (integration binaries, no network)")
                    .expect("the ubuntu integration step");
                let excluded = step
                    .split_once("excluded='")
                    .and_then(|(_, rest)| rest.split_once('\''))
                    .map(|(table, _)| table)
                    .expect("the integration step's exclusion table");
                binaries
                    .iter()
                    .filter(|binary| {
                        excluded
                            .lines()
                            .any(|line| line.split_whitespace().next() == Some(binary.as_str()))
                    })
                    .collect()
            }
            "macos" | "windows" => {
                let job = if os == "macos" {
                    "test-macos"
                } else {
                    "test-windows"
                };
                let runs = job_runs(&workflow, job);
                binaries
                    .iter()
                    .filter(|binary| !runs.iter().any(|(_, command)| runs_test(command, binary)))
                    .collect()
            }
            other => panic!("no CI job is known to run the budget on {other}"),
        };
        assert!(
            missing.is_empty(),
            "ceilings are kept for {os}, but {} does not run {missing:?} there",
            path.display()
        );
    }
}
