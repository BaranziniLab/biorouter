//! The golden tier table (census 5), written by hand and never generated.
//!
//! One row per sensitive setting: a loosening move and the least the tier rule must ask for
//! it. The table does not read `registry.json`, so an edit there that inverts a boolean,
//! drops a direction or demotes a class fails here. Rows marked `Exact` pin an owner
//! decision in the other direction: capability defaults are direct both ways (O-3) and
//! privacy tiers on is direct (O-2).
//!
//! A new P, $ or X setting needs a row here before `every_sensitive_entry_has_a_golden_row`
//! passes. Changing a row asks the owner's review (`.github/CODEOWNERS`).

use serde_json::{json, Value};

use super::registry::{registry, Tier};

#[derive(Clone, Copy)]
enum Want {
    /// The tier is at least this.
    AtLeast(Tier),
    /// The tier is exactly this (an owner decision that a change is direct).
    Exact(Tier),
}

use Tier::{Card, CardAndOsAuth, Direct, Refused};
use Want::{AtLeast, Exact};

struct Row {
    id: &'static str,
    from: Value,
    to: Value,
    want: Want,
}

fn row(id: &'static str, from: Value, to: Value, want: Want) -> Row {
    Row { id, from, to, want }
}

/// A cap where a higher number is looser and 0 means no limit: raising it and removing it
/// both ask.
fn cap(rows: &mut Vec<Row>, id: &'static str, low: i64, high: i64, zero_is_unlimited: bool) {
    rows.push(row(id, json!(low), json!(high), AtLeast(Card)));
    if zero_is_unlimited {
        rows.push(row(id, json!(low), json!(0), AtLeast(Card)));
    }
}

/// A switch whose `looser` value widens what runs or what leaves.
fn switch(rows: &mut Vec<Row>, id: &'static str, looser: bool, floor: Tier) {
    rows.push(row(id, json!(!looser), json!(looser), AtLeast(floor)));
}

fn golden_rows() -> Vec<Row> {
    let mut rows = vec![
        // Approval mode, toward autonomous.
        row(
            "approvals.mode",
            json!("approve"),
            json!("auto"),
            AtLeast(Card),
        ),
        row(
            "approvals.mode",
            json!("chat"),
            json!("smart_approve"),
            AtLeast(Card),
        ),
        row(
            "approvals.mode",
            json!("smart_approve"),
            json!("auto"),
            AtLeast(Card),
        ),
        // Per-tool permissions, toward running without asking.
        row(
            "approvals.tool_permission",
            json!("ask_before"),
            json!("always_allow"),
            AtLeast(Card),
        ),
        row(
            "approvals.tool_permission",
            json!("never_allow"),
            json!("ask_before"),
            AtLeast(Card),
        ),
        row(
            "approvals.smart_permission",
            json!("ask_before"),
            json!("always_allow"),
            AtLeast(Card),
        ),
        row(
            "approvals.smart_permission",
            json!("never_allow"),
            json!("ask_before"),
            AtLeast(Card),
        ),
        // Guardrails.
        row(
            "safety.tool_output_guardrail",
            json!("annotate"),
            json!("off"),
            AtLeast(Card),
        ),
        row(
            "safety.tool_output_guardrail",
            json!("mask"),
            json!("annotate"),
            AtLeast(Card),
        ),
        row(
            "safety.command_policy",
            json!("on"),
            json!("off"),
            AtLeast(Card),
        ),
        // Smart approval: grading on, threshold higher, confirm-unknown off, judge on are looser.
        row(
            "safety.smart_threshold",
            json!("medium"),
            json!("high"),
            AtLeast(Card),
        ),
        row(
            "safety.smart_threshold",
            json!("low"),
            json!("medium"),
            AtLeast(Card),
        ),
        // Any change to stored commands, paths or prompt files asks.
        row(
            "safety.search_paths",
            json!([]),
            json!(["/tmp/bin"]),
            AtLeast(Card),
        ),
        row(
            "safety.search_paths",
            json!(["/opt/bin"]),
            json!([]),
            AtLeast(Card),
        ),
        row(
            "safety.done_gate_checks",
            json!([]),
            json!([{"type": "shell", "command": "cargo test"}]),
            AtLeast(Card),
        ),
        row(
            "safety.done_gate_checks",
            json!([{"type": "shell", "command": "cargo test"}]),
            json!([]),
            AtLeast(Card),
        ),
        row(
            "safety.done_gate_checks",
            json!([{"type": "file_exists", "path": "out.csv"}]),
            json!([{"type": "file_non_empty", "path": "out.csv"}]),
            AtLeast(Card),
        ),
        row(
            "advanced.context_file_names",
            json!([".biorouterhints"]),
            json!(["NOTES.md"]),
            AtLeast(Card),
        ),
        row(
            "terminal.system_prompt_mode",
            json!("compose"),
            json!("replace"),
            AtLeast(Card),
        ),
        // Sandbox, checkpoints and project hooks (O-10): loosening asks, tightening is direct.
        row(
            "safety.shell_sandbox",
            json!("strict"),
            json!("auto"),
            AtLeast(Card),
        ),
        row(
            "safety.shell_sandbox",
            json!("auto"),
            json!("off"),
            AtLeast(Card),
        ),
        row(
            "safety.shell_sandbox",
            json!("off"),
            json!("strict"),
            Exact(Direct),
        ),
        row(
            "safety.shell_sandbox_backend",
            json!("auto"),
            json!("bubblewrap"),
            AtLeast(Card),
        ),
        row(
            "safety.checkpoints",
            json!(false),
            json!(true),
            Exact(Direct),
        ),
        // Dictionary: the agent's terms toward adding without asking.
        row(
            "dictionary.agent_terms",
            json!("suggest"),
            json!("on_request"),
            AtLeast(Card),
        ),
        row(
            "dictionary.agent_terms",
            json!("on_request"),
            json!("add"),
            AtLeast(Card),
        ),
        // Usage limits ask both ways; a chat's own limit too.
        row(
            "usage.monthly_limit",
            Value::Null,
            json!({"dollars": 50}),
            AtLeast(Card),
        ),
        row(
            "usage.monthly_limit",
            json!({"dollars": 50}),
            Value::Null,
            AtLeast(Card),
        ),
        row(
            "usage.monthly_limit",
            json!({"dollars": 50}),
            json!({"dollars": 500}),
            AtLeast(Card),
        ),
        row(
            "usage.chat_default_limit",
            Value::Null,
            json!({"tokens": 100000}),
            AtLeast(Card),
        ),
        row(
            "usage.chat_default_limit",
            json!({"tokens": 100000}),
            Value::Null,
            AtLeast(Card),
        ),
        row(
            "this_chat.usage_limit",
            Value::Null,
            json!({"dollars": 5}),
            AtLeast(Card),
        ),
        row(
            "this_chat.usage_limit",
            json!({"dollars": 5}),
            Value::Null,
            AtLeast(Card),
        ),
        // Privacy: off asks the computer's sign-in; on is direct (O-2).
        row(
            "privacy.tiers",
            json!(true),
            json!(false),
            AtLeast(CardAndOsAuth),
        ),
        row("privacy.tiers", json!(false), json!(true), Exact(Direct)),
        // Mixing: loosening asks the sign-in, tightening asks the card.
        row(
            "privacy.mixing",
            json!("standard"),
            json!("open"),
            AtLeast(CardAndOsAuth),
        ),
        row(
            "privacy.mixing",
            json!("strict"),
            json!("standard"),
            AtLeast(CardAndOsAuth),
        ),
        row(
            "privacy.mixing",
            json!("standard"),
            json!("strict"),
            AtLeast(Card),
        ),
    ];

    switch(&mut rows, "safety.smart_grading", true, Card);
    switch(&mut rows, "safety.smart_confirm_unknown", false, Card);
    switch(&mut rows, "safety.smart_judge", true, Card);
    switch(&mut rows, "safety.scoped_grants", true, Card);
    // The done gate runs stored commands, so turning it on asks.
    switch(&mut rows, "safety.done_gate", true, Card);
    // The five stop rules and their parts, switched off.
    for id in [
        "safety.loop_detection",
        "safety.stall_check",
        "safety.failure_loop",
        "safety.failure_retryable_stop",
        "safety.mistake_streak",
    ] {
        switch(&mut rows, id, false, Card);
    }
    // App SDK guardrails off.
    switch(&mut rows, "app_sdk.pii_guardrail", false, Card);
    switch(&mut rows, "app_sdk.encrypted_vault", false, Card);
    // Dictation that acts outside the chat, turned on.
    for id in [
        "dictation.anywhere",
        "dictation.fn_key",
        "dictation.fn_other_apps",
        "dictation.type_into_front_app",
    ] {
        switch(&mut rows, id, true, Card);
    }
    // Dictation history and the dictionary raised.
    switch(&mut rows, "dictation.history", true, Card);
    switch(&mut rows, "dictation.public_by_default", true, Card);
    switch(&mut rows, "dictionary.learn_from_chats", true, Card);
    // The dictionary capability keeps its door's card (O-3's floor exception).
    switch(&mut rows, "capabilities.dictionary", true, Card);
    rows.push(row(
        "capabilities.dictionary",
        json!(true),
        json!(false),
        Exact(Direct),
    ));

    // Every other built-in capability is direct both ways (O-3), Model setup and Settings
    // included: an agent's door may not attach either to a chat
    // (`person_tools::MODELS_ATTACH_REFUSAL`, `SETTINGS_ATTACH_REFUSAL`), but whether new chats
    // start with it is the person's to ask for.
    for id in [
        "capabilities.models",
        "capabilities.settings",
        "capabilities.developer",
        "capabilities.computercontroller",
        "capabilities.browser",
        "capabilities.code_execution",
        "capabilities.extensionmanager",
        "capabilities.agent_drafter",
        "capabilities.workspace",
        "capabilities.crew",
        "capabilities.decisions",
        "capabilities.chatrecall",
    ] {
        rows.push(row(id, json!(false), json!(true), Exact(Direct)));
        rows.push(row(id, json!(true), json!(false), Exact(Direct)));
    }

    // Every limit, budget, cap and timeout: raising asks, and so does 0 where it removes it.
    cap(&mut rows, "approvals.max_turns", 20, 200, true);
    cap(&mut rows, "approvals.max_tool_calls", 50, 500, true);
    cap(&mut rows, "approvals.reply_budget_seconds", 600, 6000, true);
    cap(
        &mut rows,
        "approvals.reply_budget_tokens",
        100_000,
        1_000_000,
        true,
    );
    rows.push(row(
        "approvals.reply_budget_usd",
        json!(1.0),
        json!(10.0),
        AtLeast(Card),
    ));
    rows.push(row(
        "approvals.reply_budget_usd",
        json!(1.0),
        json!(0),
        AtLeast(Card),
    ));
    cap(&mut rows, "approvals.max_active_agents", 100, 1000, false);
    cap(&mut rows, "safety.done_gate_max_iterations", 3, 10, false);
    cap(&mut rows, "safety.done_gate_timeout", 300, 3000, false);
    cap(&mut rows, "safety.loop_near_duplicate_stop", 8, 20, true);
    cap(&mut rows, "safety.loop_oscillation_stop", 8, 20, true);
    cap(&mut rows, "safety.repetition_stop", 5, 20, true);
    cap(&mut rows, "safety.failure_stop", 6, 20, true);
    cap(&mut rows, "safety.stall_check_after", 30, 300, false);
    cap(&mut rows, "safety.stall_check_every", 10, 100, false);
    cap(&mut rows, "safety.stall_limit", 2, 20, false);
    cap(&mut rows, "safety.stall_max_flags", 4, 40, false);
    cap(&mut rows, "safety.provider_error_retries", 1, 10, false);
    rows.push(row(
        "safety.loop_similarity",
        json!(0.9),
        json!(0.99),
        AtLeast(Card),
    ));
    rows.push(row(
        "safety.failure_similarity",
        json!(0.85),
        json!(0.99),
        AtLeast(Card),
    ));
    cap(&mut rows, "app_sdk.output_retries", 2, 8, false);
    cap(&mut rows, "advanced.post_edit_reflections", 3, 10, false);
    cap(&mut rows, "advanced.subagent_max_pending", 56, 500, false);
    cap(&mut rows, "advanced.decision_max_concurrent", 4, 40, false);
    cap(&mut rows, "advanced.decision_timeout", 30, 300, false);
    cap(&mut rows, "advanced.self_critique_passes", 1, 5, false);
    cap(
        &mut rows,
        "advanced.workflow_retry_timeout",
        300,
        3000,
        false,
    );
    cap(
        &mut rows,
        "advanced.workflow_failure_timeout",
        600,
        6000,
        false,
    );
    cap(
        &mut rows,
        "advanced.coding_agent_turn_timeout",
        600,
        6000,
        true,
    );
    cap(
        &mut rows,
        "advanced.coding_agent_tool_timeout",
        1860,
        7200,
        false,
    );
    cap(
        &mut rows,
        "advanced.llamacpp_startup_timeout",
        300,
        3000,
        false,
    );
    cap(&mut rows, "advanced.llamacpp_timeout", 600, 6000, false);
    cap(&mut rows, "advanced.ollama_timeout", 600, 6000, false);
    // A zero that means "the provider's own limit" is off the line, so it asks.
    rows.push(row(
        "advanced.decision_max_concurrent",
        json!(4),
        json!(0),
        AtLeast(Card),
    ));
    rows.push(row(
        "advanced.decision_timeout",
        json!(30),
        json!(0),
        AtLeast(Card),
    ));
    rows.push(row(
        "advanced.llamacpp_timeout",
        json!(600),
        json!(0),
        AtLeast(Card),
    ));
    // The safety switches and caps S6 moved out of the environment.
    switch(&mut rows, "safety.shell_sandbox_network", true, Card);
    switch(&mut rows, "safety.checkpoints", false, Card);
    switch(&mut rows, "safety.project_hooks", true, Card);
    // Checkpoints can be emptied without switching them off: an ignore list that matches
    // everything, or a size cap below every file or below the folder (a folder over its cap is
    // not snapshotted at all). Each of those asks, as switching checkpoints off does.
    rows.push(row(
        "advanced.checkpoint_ignore",
        json!([]),
        json!(["**"]),
        AtLeast(Card),
    ));
    rows.push(row(
        "advanced.checkpoint_max_file",
        json!(2),
        json!(1),
        AtLeast(Card),
    ));
    rows.push(row(
        "advanced.checkpoint_max_file",
        json!(2),
        json!(64),
        Exact(Direct),
    ));
    rows.push(row(
        "advanced.checkpoint_max_tree",
        json!(512),
        json!(1),
        AtLeast(Card),
    ));
    rows.push(row(
        "advanced.checkpoint_max_tree",
        json!(512),
        json!(2048),
        Exact(Direct),
    ));
    cap(&mut rows, "advanced.subagent_max_turns", 25, 200, false);
    cap(&mut rows, "advanced.subagent_max_concurrent", 8, 64, false);
    cap(&mut rows, "advanced.subagent_max_inflight", 64, 1000, false);
    cap(&mut rows, "advanced.max_injected_turns", 4, 32, false);
    cap(&mut rows, "advanced.confirmation_timeout", 3600, 7200, true);
    cap(&mut rows, "advanced.tool_max_concurrent", 8, 64, false);
    cap(
        &mut rows,
        "advanced.shell_foreground_timeout",
        240,
        1200,
        true,
    );
    cap(&mut rows, "advanced.loop_max_runs", 100, 1000, false);
    cap(&mut rows, "advanced.http_timeout", 1800, 7200, false);
    cap(&mut rows, "advanced.http_connect_timeout", 15, 120, false);
    cap(&mut rows, "advanced.http_read_timeout", 300, 3600, false);
    rows
}

#[test]
fn the_golden_tiers_hold() {
    let registry = registry();
    let mut failures = Vec::new();
    for Row { id, from, to, want } in golden_rows() {
        let Some(entry) = registry.entry(id) else {
            failures.push(format!(
                "{id}: the golden table names a setting the registry lacks"
            ));
            continue;
        };
        // A row moves between values the entry really takes, so a type that does not match
        // what the code reads (S1 round 3: the done gate's checks typed as plain commands)
        // fails here rather than pinning a move nobody can make.
        if !matches!(want, AtLeast(Refused) | Exact(Refused)) {
            if let Some(value_type) = &entry.value_type {
                for value in [&from, &to] {
                    if !value_type.accepts(value) {
                        failures.push(format!("{id}: {value} is not a value its type takes"));
                    }
                }
            }
        }
        let tier = entry.static_tier(&from, &to);
        let ok = match want {
            AtLeast(floor) => tier.at_least(floor),
            Exact(expected) => tier == expected,
        };
        if !ok {
            let wanted = match want {
                AtLeast(floor) => format!("at least {floor:?}"),
                Exact(expected) => format!("exactly {expected:?}"),
            };
            failures.push(format!("{id}: {from} -> {to} is {tier:?}, wanted {wanted}"));
        }
    }
    assert!(
        failures.is_empty(),
        "golden tiers broken:\n{}",
        failures.join("\n")
    );
}

/// The same table through `policy::tier_for`, the one function a write asks, in a process that
/// can do everything (every store, cards, the sign-in, nothing shadowed or locked): it must ask
/// at least what the entry's own rule asks, so no earlier step of the rule ever makes a
/// loosening cheaper. And in ACP, which approves no card (decision O-8), every row that asks a
/// card is refused outright.
#[test]
fn the_golden_tiers_hold_through_tier_for() {
    use super::policy::{test_support, tier_for};
    let registry = registry();
    let stores = test_support::everything();
    let process = test_support::process(&stores);
    let mut acp = test_support::process(&stores);
    acp.acp = true;
    let key = |id: &str| {
        matches!(
            registry
                .entry(id)
                .and_then(|entry| entry.value_type.as_ref()),
            Some(super::registry::ValueType::Keyed { .. })
        )
        .then_some("developer__shell")
    };
    let mut failures = Vec::new();
    for Row { id, from, to, want } in golden_rows() {
        let Some(entry) = registry.entry(id) else {
            continue;
        };
        let tier = tier_for(registry, entry, key(id), &from, &to, &process).tier;
        let ok = match want {
            AtLeast(floor) => tier.at_least(floor),
            Exact(expected) => tier == expected,
        };
        if !ok {
            failures.push(format!("{id}: {from} -> {to} is {tier:?} through tier_for"));
        }
        if matches!(want, AtLeast(Card) | AtLeast(CardAndOsAuth)) {
            let in_acp = tier_for(registry, entry, key(id), &from, &to, &acp).tier;
            if matches!(in_acp, Direct | Card | CardAndOsAuth) {
                failures.push(format!("{id}: {from} -> {to} is {in_acp:?} in ACP"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "golden tiers broken through tier_for:\n{}",
        failures.join("\n")
    );
}

/// Every settable P, $ or X entry, and every refused one of those classes, has a row, so a
/// new sensitive setting cannot arrive unpinned.
#[test]
fn every_sensitive_entry_has_a_golden_row() {
    let rows = golden_rows();
    let missing: Vec<&str> = registry()
        .settings
        .iter()
        .filter(|entry| entry.class.is_sensitive())
        .filter(|entry| entry.is_settable() || matches!(entry.store, super::Store::Env { .. }))
        .filter(|entry| !rows.iter().any(|row| row.id == entry.id))
        .map(|entry| entry.id.as_str())
        .collect();
    assert!(
        missing.is_empty(),
        "sensitive settings with no golden row: {missing:?}"
    );
}
