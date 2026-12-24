//! The census of what changes an agent's approval mode, and of what judges its
//! tool calls from outside the reply loop.
//!
//! `Agent::set_mode` is the one door: it sets the chat's `ModeCell` and tells
//! Biorouter Copilot and the Biorouter Browser, which revoke their grants on a
//! move to Chat. Anything that set the cell without the door would leave them
//! acting in a chat that refuses every tool, so shipped code may call
//! `ModeCell::replace_mode` only inside `Agent::set_mode`, and every shipped
//! call of a `set_mode` (the agent's, Copilot's, the Browser's) has a row
//! saying why it is there. Test code is not counted: a test may set a cell
//! directly to watch a judge follow it.
//!
//! The judges an agent hands its calls to outside the reply loop (the
//! coding-agent bridge's grant, a Code Execution script's call judge) follow a
//! change only while they hold the agent's `ModeHandle`. Each shipped
//! construction of one has a row, and a row built from an agent must pass that
//! agent's handle; the behaviour is pinned by
//! `a_mode_change_made_while_a_bridged_turn_runs_reaches_its_next_call` and
//! `a_mode_change_made_while_a_script_runs_reaches_its_next_call`.

use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;

use super::census_source_tests::{
    enclosing_rust_fn, line_of, repository_root, shipped_rust_sources, RustSource,
};

struct Site {
    file: &'static str,
    function: &'static str,
    /// Why this call is there, in a sentence a person can check.
    why: &'static str,
}

/// The only shipped callers of `ModeCell::replace_mode`.
const CELL_WRITERS: &[Site] = &[Site {
    file: "crates/biorouter/src/agents/agent.rs",
    function: "set_mode",
    why: "the door: sets the chat's cell, then tells Copilot and the Browser",
}];

/// Every shipped call of a `set_mode`.
const MODE_DOORS: &[Site] = &[
    Site {
        file: "crates/biorouter/src/agents/agent.rs",
        function: "set_mode",
        why: "the door tells Biorouter Copilot and the Biorouter Browser the chat's new mode",
    },
    Site {
        file: "crates/biorouter/src/agents/agent.rs",
        function: "with_extension_policy",
        why: "a new agent tells its own Copilot and Browser the mode it was built with; no \
              running chat changes",
    },
    Site {
        file: "crates/biorouter-cli/src/session/mod.rs",
        function: "handle_biorouter_mode",
        why: "the classic terminal's `/mode` applies to its own session through the door",
    },
    Site {
        file: "crates/biorouter-cli/src/session/mod.rs",
        function: "follow_settings_mode",
        why: "an approval mode the settings capability applied in this terminal chat moves \
              the chat at its next prompt or event (decision O-4); other sessions keep theirs",
    },
    Site {
        file: "crates/biorouter-server/src/routes/settings_tools/mod.rs",
        function: "set_chat_mode",
        why: "an approval mode the settings capability applied moves the calling chat at once \
              (decision O-4); other open chats keep theirs",
    },
    Site {
        file: "crates/biorouter-acp/src/server.rs",
        function: "agent_for_turn",
        why: "an idle ACP chat closed its agent; the one its next turn builds takes the mode \
              the chat had, before it runs anything",
    },
];

/// Every shipped construction of a judge of an agent's calls outside the reply
/// loop. `from_agent` rows must pass the agent's live handle.
struct Judge {
    site: Site,
    from_agent: bool,
}

const JUDGES: &[Judge] = &[
    Judge {
        site: Site {
            file: "crates/biorouter/src/agents/agent.rs",
            function: "create_coding_agent_bridge_lease",
            why: "a Claude Code or Codex chat's bridge grant, for the turn it serves",
        },
        from_agent: true,
    },
    Judge {
        site: Site {
            file: "crates/biorouter/src/agents/agent.rs",
            function: "script_call_gate",
            why: "the one judge of an agent's Code Execution scripts, for an `execute_code` \
                  call and for a direct background job",
        },
        from_agent: true,
    },
    Judge {
        site: Site {
            file: "crates/biorouter/src/providers/tool_turn.rs",
            function: "run_bridged",
            why: "a workflow's own bridged turn (a knowledge macro, a scheduled workflow); it \
                  has no agent and its mode is fixed by the workflow",
        },
        from_agent: false,
    },
];

/// One shipped call: its line number, that line's text, and the source from
/// the call to its first `;`.
struct Call {
    line: usize,
    text: String,
    statement: String,
}

type Calls = BTreeMap<(String, String), Vec<Call>>;

/// Shipped calls matching `pattern`, keyed by (file, enclosing function).
fn shipped_calls(sources: &[RustSource], pattern: &Regex) -> Calls {
    let mut found = Calls::new();
    for source in sources {
        let code = source.code();
        for hit in pattern.find_iter(&code) {
            let line = line_of(&code, hit.start());
            if source.test_only[line] {
                continue;
            }
            let rest = code.get(hit.start()..).unwrap_or("");
            let statement = rest.split(';').next().unwrap_or(rest).to_string();
            found
                .entry((source.rel.clone(), enclosing_rust_fn(&source.lines, line)))
                .or_default()
                .push(Call {
                    line: line + 1,
                    text: source.lines[line].clone(),
                    statement,
                });
        }
    }
    found
}

fn assert_matches_rows(what: &str, found: &Calls, rows: &[&Site]) {
    let listed: BTreeSet<(&str, &str)> = rows.iter().map(|r| (r.file, r.function)).collect();
    for row in rows {
        assert!(
            !row.why.trim().is_empty(),
            "{}::{} says nothing about why it is there",
            row.file,
            row.function
        );
    }
    let unlisted: Vec<String> = found
        .iter()
        .filter(|((file, function), _)| !listed.contains(&(file.as_str(), function.as_str())))
        .map(|((file, function), calls)| {
            let lines: Vec<usize> = calls.iter().map(|call| call.line).collect();
            format!("{file}:{lines:?} in fn {function}")
        })
        .collect();
    assert!(
        unlisted.is_empty(),
        "{what} has a shipped caller with no row in \
         crates/biorouter/src/config/biorouter_mode/door_census_tests.rs:\n  {}",
        unlisted.join("\n  ")
    );
    let stale: Vec<String> = listed
        .iter()
        .filter(|(file, function)| !found.contains_key(&(file.to_string(), function.to_string())))
        .map(|(file, function)| format!("{file} fn {function}"))
        .collect();
    assert!(
        stale.is_empty(),
        "these rows for {what} name a caller that is gone; remove or move each:\n  {}",
        stale.join("\n  ")
    );
}

#[test]
fn only_agent_set_mode_changes_an_agents_mode() {
    let root = repository_root();
    let sources = shipped_rust_sources(&root);

    let writers = shipped_calls(
        &sources,
        &Regex::new(r"(?:\.|::)\s*replace_mode\s*\(").unwrap(),
    );
    assert_matches_rows(
        "`ModeCell::replace_mode`",
        &writers,
        &CELL_WRITERS.iter().collect::<Vec<_>>(),
    );

    let doors = shipped_calls(&sources, &Regex::new(r"(?:\.|::)\s*set_mode\s*\(").unwrap());
    assert_matches_rows(
        "a `set_mode`",
        &doors,
        &MODE_DOORS.iter().collect::<Vec<_>>(),
    );

    // The door does all three things: a door that stopped telling Copilot or
    // the Browser would still be listed above.
    let door = &doors[&(
        "crates/biorouter/src/agents/agent.rs".to_string(),
        "set_mode".to_string(),
    )];
    for receiver in ["computer_use", "browser_use"] {
        assert!(
            door.iter()
                .any(|call| call.text.contains(&format!("{receiver}.set_mode("))),
            "`Agent::set_mode` no longer tells {receiver}"
        );
    }
}

#[test]
fn every_judge_of_an_agents_calls_holds_its_live_mode() {
    let root = repository_root();
    let sources = shipped_rust_sources(&root);
    let constructions = shipped_calls(
        &sources,
        &Regex::new(r"\b(?:ScriptCallGate|BridgeGrant)\s*::\s*new\s*\(").unwrap(),
    );
    assert_matches_rows(
        "a construction of `ScriptCallGate` or `BridgeGrant`",
        &constructions,
        &JUDGES.iter().map(|j| &j.site).collect::<Vec<_>>(),
    );
    for judge in JUDGES.iter().filter(|j| j.from_agent) {
        let calls = &constructions[&(judge.site.file.to_string(), judge.site.function.to_string())];
        for call in calls {
            assert!(
                call.statement.contains("biorouter_mode.handle()"),
                "{}:{} builds a judge of an agent's calls without the agent's live mode \
                 (`self.config.biorouter_mode.handle()`), so a mode change made while it \
                 runs would not reach its next call:\n{}",
                judge.site.file,
                call.line,
                call.statement
            );
        }
    }
}
