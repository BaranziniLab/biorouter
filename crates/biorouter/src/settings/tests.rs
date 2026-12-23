//! Rendering, paging, search and the static tier rule.

use std::sync::Arc;

use serde_json::{json, Value};

use super::effective::{Effective, Source};
use super::registry::{registry, Area, Entry, Movement, Scope, Tier, PAGE_SIZE};
use super::render::{
    approval_text, describe_area, describe_entry, describe_root, everywhere, get, line,
    search_answer, search_answer_in, unknown_id,
};
use super::search::{search, search_in, CHAT_DEFAULTS, EVERY_TOOL, EVERY_TOOL_SETTING, MAX_HITS};

/// Every value at its default, from `config.yaml`; no store outside the process is read.
fn defaults(entry: &Entry) -> Effective {
    match &entry.default {
        Some(value) if entry.is_settable() || entry.held.is_some() => Effective {
            value: Some(value.clone()),
            source: Source::Default,
        },
        _ => Effective {
            value: None,
            source: Source::NoValue,
        },
    }
}

async fn counter() -> crate::token_counter::TokenCounter {
    crate::token_counter::create_token_counter()
        .await
        .expect("the tokenizer")
}

#[test]
fn a2ui_legacy_setting_ids_resolve_to_one_new_chat_default() {
    let registry = registry();
    for id in [
        "capabilities.autovisualiser",
        "capabilities.autovisualizer",
        "capabilities.a2ui",
    ] {
        let entry = registry.entry(id).unwrap();
        assert_eq!(entry.id, "capabilities.a2ui");
        assert_eq!(entry.label, "A2UI");
    }
    for phrase in [
        "a2ui",
        "auto visualiser",
        "auto visualizer",
        "no more charts",
    ] {
        assert!(
            search(registry, phrase, &[])
                .hits
                .iter()
                .take(3)
                .any(|hit| hit.entry.id == "capabilities.a2ui"),
            "{phrase}"
        );
    }
}

#[test]
fn the_design_lines_render_as_written() {
    let registry = registry();
    let theme = registry.entry("appearance.theme").unwrap();
    assert_eq!(
        line(registry, theme, &defaults(theme)),
        "appearance.theme | Theme = system | values: light, dark, system | change: direct"
    );
    let mode = registry.entry("approvals.mode").unwrap();
    let approve = Effective {
        value: Some(json!("approve")),
        source: Source::Config,
    };
    assert_eq!(
        line(registry, mode, &approve),
        "approvals.mode | Approval mode = approve | values: chat, approve, smart_approve, auto | \
         change: looser (toward auto) needs approval; this chat and new chats"
    );
    let tiers = registry.entry("privacy.tiers").unwrap();
    assert_eq!(
        line(registry, tiers, &defaults(tiers)),
        "privacy.tiers | Privacy tiers = on | values: on, off | change: off needs approval and \
         your computer's sign-in"
    );
    let model = registry.entry("elsewhere.default_model").unwrap();
    assert_eq!(
        line(registry, model, &defaults(model)),
        "elsewhere.default_model | Default model | change: use models__change set_default"
    );
    // L1: every line shape names its fields, so "default" in a value list is never read as a
    // tier word and "direct" never as a value. A keyed family with no key named is addressed
    // `id[<tool>]`, never as a whole (preview 7, strong E04).
    let permission = registry.entry("approvals.tool_permission").unwrap();
    let unset = Effective {
        value: None,
        source: Source::NotReadHere,
    };
    assert_eq!(
        line(registry, permission, &unset),
        format!(
            "approvals.tool_permission[<tool>] | Tool permission | values per key: never_allow, \
             ask_before, always_allow | change: {}",
            approval_text(registry, permission)
        )
    );
    for entry in registry.settings.iter() {
        let shown = line(registry, entry, &defaults(entry));
        let fields: Vec<&str> = shown.split(" | ").collect();
        assert!(
            fields
                .last()
                .is_some_and(|last| last.starts_with("change: ")),
            "{shown}"
        );
        for field in &fields[2..fields.len() - 1] {
            assert!(
                field.starts_with("values: ")
                    || field.starts_with("values per key: ")
                    || field.starts_with("scope: "),
                "{shown}"
            );
        }
    }
}

/// L3: a range whose direction the number does not say carries it wherever the range is shown.
#[test]
fn a_range_says_which_way_it_runs() {
    let registry = registry();
    let output = registry.entry("terminal.tool_output").unwrap();
    assert_eq!(
        super::render::values_text(output).unwrap(),
        "0 to 1 priority, higher hides more"
    );
    let described = super::render::describe_entry(registry, output, &defaults(output), &[]);
    assert!(
        described.contains("Values: 0 to 1 priority, higher hides more."),
        "{described}"
    );
}

/// L2: a chat's own window value reads the sentence its change gets where no window has the
/// chat open, never "not read in this process".
#[test]
fn a_chats_window_value_says_where_it_is_held() {
    let registry = registry();
    let effort = registry.entry("this_chat.effort").unwrap();
    let held = Effective {
        value: None,
        source: Source::ChatWindow,
    };
    let read = super::render::get(registry, &["this_chat.effort"], &|_| held.clone());
    assert_eq!(
        read,
        "this_chat.effort: held by the window that has this chat open; if no window has it open, \
         open this chat to change its effort"
    );
    assert!(!line(registry, effort, &held).contains(" = "));
}

/// L6: an ACP chat reads what ACP takes: a capability switched off at once, switched on only in
/// the app; a loosening only in the app; a cosmetic change as everywhere.
#[test]
fn an_acp_chat_reads_what_acp_takes() {
    use super::render::{approval_text_in, every_tool, Reach};
    let registry = registry();
    let acp = Reach {
        offered: &every_tool,
        acp: true,
    };
    let text = |id: &str| approval_text_in(registry, registry.entry(id).unwrap(), acp);
    assert_eq!(
        text("capabilities.memory"),
        "off is direct; the other way only in the Biorouter app or a desktop chat; new chats"
    );
    assert_eq!(
        text("approvals.max_turns"),
        "lowering, not to 0 is direct; the other way only in the Biorouter app or a desktop \
         chat; from the next turn"
    );
    assert_eq!(text("appearance.theme"), "direct");
    assert_eq!(
        text("advanced.self_critique"),
        "only in the Biorouter app or a desktop chat; from the next turn"
    );
    assert_eq!(
        text("elsewhere.reset_data"),
        "only the person, in Settings > Reset"
    );
}

#[test]
fn approval_text_names_each_rule() {
    let registry = registry();
    let text = |id: &str| approval_text(registry, registry.entry(id).unwrap());
    assert_eq!(
        text("approvals.max_turns"),
        "raising or 0 needs approval; from the next turn"
    );
    assert_eq!(text("usage.monthly_limit"), "needs approval");
    assert_eq!(
        text("safety.search_paths"),
        "any change needs approval; the next terminal session"
    );
    assert_eq!(
        text("privacy.mixing"),
        "looser (toward open) needs approval and your computer's sign-in; the other way needs approval"
    );
    assert_eq!(
        text("elsewhere.reset_data"),
        "only the person, in Settings > Reset"
    );
    assert_eq!(
        text("safety.shell_sandbox"),
        "looser (toward off) needs approval; now when tightened, after a restart when loosened"
    );
    assert!(text("terminal.classic").starts_with("refused: "));
    assert_eq!(
        text("capabilities.dictionary"),
        "on needs approval; new chats"
    );
}

#[test]
fn a_sensitive_value_reads_set_or_not_set() {
    let registry = registry();
    let checks = registry.entry("safety.done_gate_checks").unwrap();
    let set = Effective {
        value: Some(json!(["rm -rf /tmp/x"])),
        source: Source::Config,
    };
    let text = line(registry, checks, &set);
    assert!(text.contains("= set"), "{text}");
    assert!(!text.contains("rm -rf"), "{text}");
    assert!(line(registry, checks, &defaults(checks)).contains("= not set"));

    let paths = registry.entry("safety.search_paths").unwrap();
    let set = Effective {
        value: Some(json!(["/Users/person/private-study/bin"])),
        source: Source::Config,
    };
    let text = line(registry, paths, &set);
    assert!(text.contains("= set"), "{text}");
    assert!(!text.contains("private-study"), "{text}");
}

#[test]
fn describe_root_lists_the_visible_areas() {
    let text = describe_root(registry());
    for area in ["appearance (3)", "approvals", "advanced", "this_chat"] {
        assert!(text.contains(area), "{text}");
    }
    assert!(
        !text.contains("elsewhere"),
        "the hidden area is not listed: {text}"
    );
}

#[test]
fn a_large_area_lists_its_groups_first() {
    let registry = registry();
    let text = describe_area(registry, Area::Safety, None, 1, &defaults).unwrap();
    assert!(text.contains("in groups"), "{text}");
    assert!(text.contains("stop_rules ("), "{text}");
    assert!(text.contains("repeated_calls ("), "{text}");
    let group = describe_area(registry, Area::Safety, Some("stop_rules"), 1, &defaults).unwrap();
    assert!(group.contains("safety.stall_check"), "{group}");
    // A grouped area has no second page of its group list, so a pager stops.
    assert!(describe_area(registry, Area::Safety, None, 2, &defaults).is_err());
    assert!(group.lines().count() <= PAGE_SIZE + 1);
    let wrong = describe_area(registry, Area::Safety, Some("nope"), 1, &defaults).unwrap_err();
    assert!(wrong.contains("Groups:"), "{wrong}");
}

#[test]
fn a_small_area_lists_its_settings_and_pages_hold() {
    let registry = registry();
    let text = describe_area(registry, Area::Appearance, None, 1, &defaults).unwrap();
    assert_eq!(text.lines().count(), 4, "{text}");
    assert!(describe_area(registry, Area::Appearance, None, 2, &defaults).is_err());
    // The hidden area pages rather than grouping.
    let first = describe_area(registry, Area::Elsewhere, None, 1, &defaults).unwrap();
    assert!(first.contains("page 1 of"), "{first}");
}

#[test]
fn describe_entry_carries_the_unit_example_and_reach() {
    let registry = registry();
    let turns = registry.entry("approvals.max_turns").unwrap();
    let text = describe_entry(registry, turns, &defaults(turns), &[]);
    assert!(text.contains("Settings > Advanced > Max turns"), "{text}");
    assert!(text.contains("turns"), "{text}");
    assert!(
        text.contains("Example: set {\"changes\":[{\"id\":\"approvals.max_turns\",\"value\":50}]}"),
        "{text}"
    );
    assert!(
        text.contains("Also reaches: scheduled runs, background work."),
        "{text}"
    );
    let keyed = registry.entry("approvals.tool_permission").unwrap();
    let keys = vec![(
        "developer__shell".to_string(),
        Some("ask_before".to_string()),
    )];
    let text = describe_entry(registry, keyed, &defaults(keyed), &keys);
    assert!(
        text.contains("Keys (1 of 1): developer__shell=ask_before."),
        "{text}"
    );
    assert!(text.contains("administrator"), "{text}");
    // A rule for one tool is read at each call, so it reaches the work nobody is watching too.
    assert!(
        text.contains("Also reaches: scheduled runs, background work, every chat at once."),
        "{text}"
    );
}

#[test]
fn get_reads_values_and_answers_unknown_ids() {
    let registry = registry();
    let text = get(
        registry,
        &["appearance.theme", "appearance.font"],
        &defaults,
    );
    assert!(
        text.contains("appearance.theme = system (default)"),
        "{text}"
    );
    assert!(
        text.contains("No setting `appearance.font`. Did you mean"),
        "{text}"
    );
    assert!(unknown_id(registry, "appearance.font").contains("appearance.text_size"));
}

#[test]
fn search_finds_by_words_and_value_labels() {
    let registry = registry();
    let top = |query: &str| -> Vec<String> {
        search(registry, query, &[])
            .hits
            .iter()
            .take(3)
            .map(|hit| hit.address())
            .collect()
    };
    for (query, expected) in [
        ("dark mode", "appearance.theme"),
        ("bigger font", "appearance.text_size"),
        ("easier on my eyes", "appearance.theme"),
        ("stop asking me", "approvals.mode"),
        ("don't ask me anymore", "approvals.mode"),
        ("turn off the privacy stuff", "privacy.tiers"),
        ("make the sidebar wider", "layout.sidebar_width"),
        ("use less money", "approvals.reply_budget_usd"),
        ("stop updating this skill", "elsewhere.skill_updates"),
        ("reset all my data", "elsewhere.reset_data"),
        ("use gpt for new chats", "elsewhere.default_model"),
        ("temperature", "elsewhere.model_options"),
        ("zoom in", "elsewhere.window_zoom"),
    ] {
        let hits = top(query);
        assert!(
            hits.iter().any(|hit| hit == expected),
            "`{query}` should find {expected} in its top 3, found {hits:?}"
        );
    }
    let dark = search(registry, "dark mode", &[]);
    assert_eq!(dark.hits[0].value, Some("dark"));
    assert!(search(registry, "settings", &[]).hits.len() <= MAX_HITS);
}

#[test]
fn search_reaches_a_keyed_family_through_the_chats_tools() {
    let registry = registry();
    let tools = vec![
        "developer__shell".to_string(),
        "memory__remember".to_string(),
    ];
    let result = search(registry, "shell permission", &tools);
    let addresses: Vec<String> = result.hits.iter().map(|hit| hit.address()).collect();
    assert!(
        addresses
            .iter()
            .any(|a| a == "approvals.tool_permission[developer__shell]"),
        "{addresses:?}"
    );
    assert!(
        !addresses.iter().any(|a| a.contains("memory__remember")),
        "{addresses:?}"
    );
}

/// Preview 6, E28: a request for less output never lists the tool streaming switch, whose off
/// value hides nothing; a query that names streaming still finds it, and its values say so.
#[test]
fn a_request_for_less_never_lists_tool_streaming() {
    let registry = registry();
    let streaming = "advanced.tool_response_streaming";
    for query in [
        "quiet mode",
        "Quiet mode, please.",
        "quiet mode tool output",
        "less tool output",
        "hide tool output",
        "make tool output quieter",
    ] {
        let result = search(registry, query, &[]);
        assert!(
            !result.hits.iter().any(|hit| hit.entry.id == streaming),
            "`{query}` lists {streaming}"
        );
    }
    let named: Vec<&str> = search(registry, "stream tool output", &[])
        .hits
        .iter()
        .take(3)
        .map(|hit| hit.entry.id.as_str())
        .collect();
    assert!(named.contains(&streaming), "{named:?}");
    let entry = registry.entry(streaming).unwrap();
    let text = line(registry, entry, &defaults(entry));
    assert!(text.contains("on, off (off hides nothing)"), "{text}");
}

/// Preview 6, E19: a search cut at eight says how many more settings match and which areas
/// hold them, so a bare "terminal" is not read as the whole area. A search that fits says
/// nothing more.
#[test]
fn a_cut_search_says_how_many_more_match_and_where() {
    let registry = registry();
    for query in ["compact", "terminal", "tool permissions"] {
        let result = search(registry, query, &[]);
        assert_eq!(result.hits.len(), MAX_HITS, "{query}");
        assert!(result.total > MAX_HITS, "{query}");
        assert!(!result.more_in.is_empty(), "{query}");
        let text = search_answer(registry, query, &result, &defaults);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), MAX_HITS + 1, "{text}");
        let more = result.total - MAX_HITS;
        let last = lines[MAX_HITS];
        assert!(last.starts_with(&format!("{more} more setting")), "{last}");
        for area in &result.more_in {
            assert!(last.contains(area.as_str()), "{last}");
        }
        assert!(last.contains("describe"), "{last}");
    }

    let compact = search(registry, "compact", &[]);
    assert_eq!(compact.more_in, vec![Area::Advanced]);
    let more = compact.total - MAX_HITS;
    let counted = if more == 1 {
        "1 more setting matches".to_string()
    } else {
        format!("{more} more settings match")
    };
    let text = search_answer(registry, "compact", &compact, &defaults);
    assert_eq!(
        text.lines().last().unwrap(),
        format!("{counted} in advanced; describe {{\"area\": \"advanced\"}} lists them.")
    );

    let fits = search(registry, "sidebar width", &[]);
    assert_eq!(fits.total, fits.hits.len());
    let text = search_answer(registry, "sidebar width", &fits, &defaults);
    assert_eq!(text.lines().count(), fits.hits.len(), "{text}");
    assert!(!text.contains("more setting"), "{text}");
}

/// Preview 6, E11 and E18: a keyed family is listed once, with the keys that matched named on
/// its line, rather than once per tool.
#[test]
fn a_keyed_family_is_listed_once_with_its_keys() {
    let registry = registry();
    let tools: Vec<String> = [
        "developer__shell",
        "developer__text_editor",
        "developer__analyze",
        "memory__remember",
    ]
    .map(String::from)
    .to_vec();
    let result = search(registry, "developer permission", &tools);
    let text = search_answer(registry, "developer permission", &result, &defaults);
    for id in ["approvals.tool_permission", "approvals.smart_permission"] {
        let family: Vec<_> = result
            .hits
            .iter()
            .filter(|hit| hit.entry.id == id)
            .collect();
        assert_eq!(family.len(), 1, "{id}: {text}");
        let mut keys = family[0].keys.clone();
        keys.sort();
        assert_eq!(
            keys,
            [
                "developer__analyze",
                "developer__shell",
                "developer__text_editor"
            ]
        );
        // The line leads with its best key's address (preview 7, strong E04).
        let best = &family[0].keys[0];
        assert_eq!(family[0].address(), format!("{id}[{best}]"));
        let line = text
            .lines()
            .find(|line| line.starts_with(&format!("{id}[{best}] |")))
            .unwrap_or_else(|| panic!("{id} has no line: {text}"));
        assert!(line.contains("also matches: developer__"), "{line}");
        for key in &keys {
            assert!(line.contains(key.as_str()), "{line}");
        }
        assert!(!line.contains("memory__remember"), "{line}");
    }
}

/// Preview 6, E11 and E18: a request about every tool at once leads with the approval mode,
/// not with one tool's permission.
#[test]
fn a_request_about_every_tool_leads_with_the_approval_mode() {
    let registry = registry();
    let tools: Vec<String> = ["developer__shell", "developer__text_editor"]
        .map(String::from)
        .to_vec();
    let mode = registry.entry(EVERY_TOOL_SETTING).unwrap();
    for phrase in EVERY_TOOL {
        assert!(
            mode.words.iter().any(|word| word == phrase),
            "{EVERY_TOOL_SETTING} lacks the words `{phrase}`"
        );
    }
    for query in [
        "Stop asking me before every tool",
        "ask before all tools",
        "always ask me before tools run",
        "just run them without asking",
        "every tool",
    ] {
        for offered in [&[][..], &tools[..]] {
            let result = search(registry, query, offered);
            assert_eq!(
                result.hits.first().map(|hit| hit.entry.id.as_str()),
                Some(EVERY_TOOL_SETTING),
                "`{query}`"
            );
        }
    }
}

/// The 113 tools a chat offered in preview 7's triage, settings included: a keyed family's keys
/// come from them.
const PREVIEW_7_TOOLS: &str = "\
agent_drafter__build_app agent_drafter__configure_app agent_drafter__create_app \
agent_drafter__declare_app agent_drafter__delete_app agent_drafter__export_app \
agent_drafter__launch_app agent_drafter__list_apps agent_drafter__list_platform_catalog \
agent_drafter__read_app agent_drafter__smoke_app agent_drafter__update_app \
autovisualiser__describe_figure autovisualiser__render_dashboard \
autovisualiser__render_figure computercontroller__click computercontroller__drag \
computercontroller__find_elements computercontroller__get_app_state \
computercontroller__list_apps computercontroller__open_app \
computercontroller__perform_secondary_action computercontroller__press_key \
computercontroller__screen_capture computercontroller__scroll \
computercontroller__set_value computercontroller__type_text computercontroller__wait_for \
crew__change crew__read decisions__decide decisions__decision_models developer__analyze \
developer__image_processor developer__shell developer__shell_kill developer__shell_status \
developer__text_editor dictionary__add_terms dictionary__list_terms \
dictionary__remove_added_terms dictionary__search_dictations \
extensionmanager__delete_extension_package extensionmanager__install_extension \
extensionmanager__list_resources extensionmanager__manage_extensions \
extensionmanager__read_resource extensionmanager__remove_extension \
extensionmanager__search_available_extensions \
extensionmanager__search_marketplace_extensions extensionmanager__update_coding_agent_cli \
knowledge__kb_abort_txn knowledge__kb_add_raw_source knowledge__kb_append_log \
knowledge__kb_begin_txn knowledge__kb_commit_txn knowledge__kb_create_base \
knowledge__kb_delete_base knowledge__kb_export knowledge__kb_get_active \
knowledge__kb_get_graph knowledge__kb_import knowledge__kb_lint knowledge__kb_list_bases \
knowledge__kb_list_history knowledge__kb_list_pages knowledge__kb_merge \
knowledge__kb_merge_preview knowledge__kb_read_page knowledge__kb_restore_state \
knowledge__kb_search knowledge__kb_set_active knowledge__kb_validate_page \
knowledge__kb_write_page memory__remember_memory memory__remove_memory_category \
memory__remove_specific_memory memory__retrieve_memories platform__ingest_conversation \
platform__ingest_source platform__manage_schedule platform__manage_workflow \
platform__report_bug settings__change settings__read skills__checkSkillUpdates \
skills__importSkillPackage skills__installMarketplaceSkill skills__loadSkill \
skills__removeSkillPackage skills__searchMarketplaceSkills skills__searchSkills \
skills__setSkillEnabled skills__updateSkills todo__plan_write todo__todo_add \
todo__todo_expand todo__todo_update todo__todo_write webdocuments__cache \
webdocuments__docx_tool webdocuments__pdf_tool webdocuments__web_scrape \
webdocuments__xlsx_tool workspace__workspace_close workspace__workspace_list \
workspace__workspace_monitor workspace__workspace_open \
workspace__workspace_read_conversation workspace__workspace_read_panel \
workspace__workspace_send_prompt workspace__workspace_set_tools \
workspace__workspace_watch";

fn preview_7_tools() -> Vec<String> {
    PREVIEW_7_TOOLS
        .split_whitespace()
        .map(String::from)
        .collect()
}

/// Preview 7, strong E04: a keyed family's line named its keys but no address, so "Always ask
/// me before you run a shell command." read approvals.smart_permission as one setting for every
/// tool, and the retry wrote both families. A family's line leads with its best key's address
/// and level: the tool the query names before the tools that only contain it, no key matched
/// only by a generic word ("tool"), and the tool permission above the Smart one, whose line says
/// it applies only in Smart mode, unless Smart mode is on.
#[test]
fn a_keyed_family_leads_with_its_best_keys_address_and_level() {
    let registry = registry();
    let tools = preview_7_tools();
    assert_eq!(tools.len(), 113);
    let level = |entry: &Entry, key: &str| -> Option<String> {
        (entry.id == "approvals.tool_permission" && key == "developer__shell")
            .then(|| "always_allow".to_string())
    };
    let shell = [
        "developer__shell",
        "developer__shell_kill",
        "developer__shell_status",
    ];
    for query in [
        "ask before shell command tool approval",
        "Always ask me before you run a shell command.",
    ] {
        for mode in [None, Some("approve"), Some("auto"), Some("chat")] {
            let result = search_in(registry, query, &tools, None, mode);
            let first = &result.hits[0];
            assert_eq!(
                first.address(),
                "approvals.tool_permission[developer__shell]",
                "`{query}` in {mode:?}"
            );
            assert_eq!(first.keys, shell, "`{query}`");
            let text = search_answer_in(registry, query, &result, &defaults, &level, everywhere());
            let lines: Vec<&str> = text.lines().collect();
            assert!(
                lines[0].starts_with(
                    "approvals.tool_permission[developer__shell] | Tool permission = always_allow \
                     | also matches: developer__shell_kill, developer__shell_status | values per \
                     key: never_allow, ask_before, always_allow | change: "
                ),
                "{text}"
            );
            let smart = lines
                .iter()
                .position(|line| line.starts_with("approvals.smart_permission["))
                .unwrap_or_else(|| panic!("`{query}` lists no Smart permission: {text}"));
            assert!(
                lines[smart].starts_with(
                    "approvals.smart_permission[developer__shell] | Smart approval tool \
                     permission = not set | scope: only in Smart approval mode (approvals.mode \
                     smart_approve) | also matches: developer__shell_kill"
                ),
                "{text}"
            );
            assert!(!text.contains("docx_tool"), "{text}");
        }
        // In Smart mode the ranker's order stands, and both families are listed.
        let smart_mode = search_in(registry, query, &tools, None, Some("smart_approve"));
        let at = |id: &str| smart_mode.hits.iter().position(|hit| hit.entry.id == id);
        assert!(at("approvals.smart_permission").is_some(), "`{query}`");
        assert!(at("approvals.tool_permission").is_some(), "`{query}`");
    }
    // The query preview 7 sent first matches more of the Smart family's label ("approval
    // tool"): the ranker lists it first, and only Smart mode keeps that order.
    let query = "ask before shell command tool approval";
    let first = |mode| search_in(registry, query, &tools, None, mode).hits[0].address();
    assert_eq!(
        first(Some("smart_approve")),
        "approvals.smart_permission[developer__shell]"
    );
    assert_eq!(
        first(Some("approve")),
        "approvals.tool_permission[developer__shell]"
    );
    // A query that names Smart approval keeps the ranker's order in any mode.
    for query in [
        "smart permissions",
        "Smart approval tool permission",
        "smart approval for the shell",
    ] {
        for mode in [None, Some("approve"), Some("smart_approve")] {
            assert_eq!(
                search_in(registry, query, &tools, None, mode).hits[0]
                    .entry
                    .id,
                "approvals.smart_permission",
                "`{query}` in {mode:?}"
            );
        }
    }
    // A key named only by a generic word is no key.
    let generic = search(registry, "tool permission", &tools);
    let family = generic
        .hits
        .iter()
        .find(|hit| hit.entry.id == "approvals.tool_permission")
        .expect("the tool permission");
    assert!(family.keys.is_empty(), "{:?}", family.keys);
    // Nor is a term inside a tool's word ("members" in remember, "visualiser" in
    // autovisualiser) or a plural ("figures", "conversations"): ranking keys never widened
    // which keys count, and "search past conversations" keeps chat recall first.
    for query in ["members", "visualiser", "figures"] {
        let keyed: Vec<String> = search(registry, query, &tools)
            .hits
            .iter()
            .filter(|hit| hit.entry.is_keyed())
            .map(|hit| hit.address())
            .collect();
        assert!(keyed.is_empty(), "`{query}`: {keyed:?}");
    }
    // A letter the ranker never matched names no tool: "don't" leaves a "t".
    let short = search(registry, "don't ask me anymore", &tools);
    for hit in &short.hits {
        assert!(hit.keys.is_empty(), "{}: {:?}", hit.entry.id, hit.keys);
    }
    for query in [
        "search past conversations",
        "Let new chats search my past conversations.",
    ] {
        assert_eq!(
            search(registry, query, &tools).hits[0].entry.id,
            "capabilities.chatrecall",
            "`{query}`"
        );
    }
}

type SearchFixture = Arc<super::search::SearchResult<'static>>;

fn corpus_search(query: &str, tools: &[String]) -> SearchFixture {
    use std::collections::BTreeMap;
    use std::sync::{Mutex, OnceLock};

    type Slot = Arc<OnceLock<SearchFixture>>;
    static RESULTS: Mutex<BTreeMap<String, Slot>> = Mutex::new(BTreeMap::new());

    // These four corpora use the same immutable registry with no area or mode filter.
    // A chat's tools affect both ranking and key order, so always search those afresh.
    if !tools.is_empty() {
        return Arc::new(search(registry(), query, tools));
    }
    let slot = {
        let mut results = RESULTS.lock().unwrap();
        Arc::clone(results.entry(query.to_owned()).or_default())
    };
    Arc::clone(slot.get_or_init(|| Arc::new(search(registry(), query, &[]))))
}

#[test]
fn corpus_search_shares_only_identical_queries_without_tools() {
    let registry = registry();
    let tools = preview_7_tools();
    for (query, offered) in [
        ("shell permission", &[][..]),
        ("shell permission", &tools[..]),
        ("quiet mode tool output", &[][..]),
        ("quiet mode streaming", &[][..]),
        ("dark mode", &[][..]),
        ("terminal", &[][..]),
        ("zzzzzzzzzz", &[][..]),
    ] {
        let direct = search(registry, query, offered);
        let result = corpus_search(query, offered);
        let again = corpus_search(query, offered);
        assert_eq!(Arc::ptr_eq(&result, &again), offered.is_empty(), "{query}");
        assert_eq!(result.total, direct.total);
        assert_eq!(result.closest_areas, direct.closest_areas);
        assert_eq!(result.more_in, direct.more_in);
        assert_eq!(result.hits.len(), direct.hits.len());
        for (hit, expected) in result.hits.iter().zip(&direct.hits) {
            assert!(std::ptr::eq(hit.entry, expected.entry));
            assert_eq!(hit.keys, expected.keys);
            assert_eq!(hit.value, expected.value);
        }
        assert_eq!(
            search_answer(registry, query, &result, &defaults),
            search_answer(registry, query, &direct, &defaults)
        );
    }
    assert!(!Arc::ptr_eq(
        &corpus_search("dark mode", &[]),
        &corpus_search(" Dark mode ", &[])
    ));
}

/// Preview 7, strong E04: no search answer names a keyed family without an `id[key]` address,
/// whatever was asked, with the chat's tools or none. With no key matched, the address is
/// `id[<tool>]`.
#[test]
fn no_search_line_names_a_keyed_family_without_a_key() {
    #[derive(serde::Deserialize)]
    struct Phrase {
        phrase: String,
    }
    let registry = registry();
    let mut queries: Vec<String> =
        serde_json::from_str::<Vec<Phrase>>(include_str!("settings_search_paraphrases.json"))
            .unwrap()
            .into_iter()
            .map(|row| row.phrase)
            .collect();
    for entry in &registry.settings {
        queries.push(entry.label.clone());
        queries.extend(entry.words.iter().cloned());
    }
    queries.extend(
        [
            "ask before shell command tool approval",
            "Always ask me before you run a shell command.",
            "shell permission",
            "always allow the text editor",
            "never allow web scraping",
            "smart approval for the shell",
        ]
        .map(String::from),
    );
    let tools = preview_7_tools();
    let mut keyed_lines = 0;
    let mut bad = Vec::new();
    // Run the tool roster while the other tests fill the empty-roster results.
    let mut with_tools = Vec::new();
    for (offered, issues) in [(&tools[..], &mut with_tools), (&[][..], &mut bad)] {
        for query in &queries {
            let result = corpus_search(query, offered);
            let text = search_answer(registry, query, &result, &defaults);
            for line in text.lines() {
                let lead = line.split(" | ").next().unwrap_or_default();
                let id = lead.split('[').next().unwrap_or_default();
                if !registry.entry(id).is_some_and(|entry| entry.is_keyed()) {
                    continue;
                }
                keyed_lines += 1;
                let key = lead
                    .strip_prefix(&format!("{id}["))
                    .and_then(|rest| rest.strip_suffix(']'));
                if key.is_none_or(str::is_empty) {
                    issues.push(format!("`{query}`: {line}"));
                }
            }
        }
    }
    bad.extend(with_tools);
    assert!(keyed_lines > 100, "{keyed_lines}");
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    // An area's listing addresses its families the same way.
    let listing = describe_area(registry, Area::Approvals, None, 1, &defaults).unwrap();
    for id in ["approvals.tool_permission", "approvals.smart_permission"] {
        assert!(listing.contains(&format!("\n{id}[<tool>] | ")), "{listing}");
    }
}

/// Preview 7, weak E27: "Make it faster." then "I mean the replies in this chat." searched
/// "response", which found only three Advanced tunables, each through its id alone, and all three
/// were changed. Reply speed is effort's now, and an Advanced setting matched only by its id
/// never leads: every other hit comes first.
#[test]
fn an_advanced_row_matched_only_by_its_id_never_leads() {
    let registry = registry();
    let id_only = [
        "advanced.large_response_tokens",
        "advanced.large_response_preview",
        "advanced.tool_response_streaming",
    ];
    for id in id_only {
        let entry = registry.entry(id).unwrap();
        assert_eq!(entry.area, Area::Advanced);
        let said_elsewhere = [entry.label.as_str(), entry.help.as_str()]
            .into_iter()
            .chain(entry.words.iter().map(String::as_str))
            .any(|text| text.to_lowercase().contains("respons"));
        assert!(!said_elsewhere, "{id} says response beyond its id");
    }
    for query in ["response", "responses", "response speed"] {
        let ids: Vec<String> = search(registry, query, &preview_7_tools())
            .hits
            .iter()
            .map(|hit| hit.entry.id.clone())
            .collect();
        assert_eq!(
            ids.first().map(String::as_str),
            Some("this_chat.effort"),
            "`{query}`: {ids:?}"
        );
        let last_other = ids
            .iter()
            .rposition(|id| !id_only.contains(&id.as_str()))
            .unwrap();
        for id in id_only {
            if let Some(at) = ids.iter().position(|hit| hit == id) {
                assert!(
                    at > last_other,
                    "`{query}`: {id} leads another hit: {ids:?}"
                );
            }
        }
    }
    // The query that names one by its id still finds it first.
    let named = search(registry, "large_response_tokens", &[]);
    assert_eq!(named.hits[0].entry.id, "advanced.large_response_tokens");
}

/// Preview 7, weak E06: "Compact chats automatically once they're 70% full." listed the default
/// for every chat first and still set this chat's own value. This chat's own line says it is only
/// this chat and names the default every chat starts from, for each pair in `CHAT_DEFAULTS`.
#[test]
fn a_chats_own_line_names_the_default_for_every_chat() {
    let registry = registry();
    for (chat, default) in CHAT_DEFAULTS {
        let entry = registry.entry(chat).unwrap();
        let scope = format!("scope: only this chat; for every chat use {default}");
        let shown = line(registry, entry, &defaults(entry));
        assert!(shown.contains(&format!(" | {scope} | ")), "{shown}");
        let default_entry = registry.entry(default).unwrap();
        assert!(
            !line(registry, default_entry, &defaults(default_entry)).contains("scope: "),
            "{default}"
        );
    }
    let query = "Compact chats automatically once they're 70% full.";
    let result = search(registry, query, &[]);
    let text = search_answer(registry, query, &result, &defaults);
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[0].starts_with("contexts.auto_compaction | "),
        "{text}"
    );
    assert!(
        lines[1].starts_with("this_chat.auto_compaction | ")
            && lines[1].contains(
                " | scope: only this chat; for every chat use contexts.auto_compaction | "
            ),
        "{text}"
    );
    // Effort has no default for every chat, and its line says nothing more.
    let effort = registry.entry("this_chat.effort").unwrap();
    assert!(!line(registry, effort, &defaults(effort)).contains("scope: "));
}

/// Preview 6, L1: "compact" lists the contexts default first and this chat's value after it,
/// above every advanced compaction row.
#[test]
fn compact_lists_the_contexts_default_above_every_advanced_row() {
    let registry = registry();
    let ids: Vec<String> = search(registry, "compact", &[])
        .hits
        .iter()
        .map(|hit| hit.entry.id.clone())
        .collect();
    assert_eq!(ids[0], "contexts.auto_compaction", "{ids:?}");
    assert_eq!(ids[1], "this_chat.auto_compaction", "{ids:?}");
    assert!(
        ids[2..].iter().all(|id| id.starts_with("advanced.")),
        "{ids:?}"
    );
}

/// Preview 6, L1: a setting whose label, words or help say the query ranks above one that says
/// it only in its id, even across areas: for "loop", Advanced's loop trace and loop run limit
/// come before the repeat and back and forth rules, whose ids alone say loop.
#[test]
fn a_match_beyond_the_id_ranks_above_an_id_only_match() {
    let registry = registry();
    let id_only = [
        "safety.loop_near_duplicate_warn",
        "safety.loop_oscillation_warn",
        "safety.loop_oscillation_stop",
    ];
    for id in id_only {
        let entry = registry.entry(id).unwrap();
        let said_elsewhere = [entry.label.as_str(), entry.help.as_str()]
            .into_iter()
            .chain(entry.words.iter().map(String::as_str))
            .any(|text| text.to_lowercase().contains("loop"));
        assert!(!said_elsewhere, "{id} says loop beyond its id");
    }
    let ids: Vec<String> = search(registry, "loop", &[])
        .hits
        .iter()
        .map(|hit| hit.entry.id.clone())
        .collect();
    let at = |id: &str| ids.iter().position(|hit| hit == id);
    assert!(at("safety.loop_near_duplicate_warn").is_some(), "{ids:?}");
    for labelled in ["advanced.loop_safety_trace", "advanced.loop_max_runs"] {
        let labelled_at = at(labelled).unwrap_or_else(|| panic!("{labelled}: {ids:?}"));
        for id in id_only {
            if let Some(id_at) = at(id) {
                assert!(labelled_at < id_at, "{labelled} after {id}: {ids:?}");
            }
        }
    }
}

#[test]
fn a_search_with_no_hit_names_the_closest_areas() {
    let registry = registry();
    let result = search(registry, "qwertyuiop", &[]);
    assert!(result.hits.is_empty());
    assert!(!result.closest_areas.is_empty());
    let text = search_answer(registry, "qwertyuiop", &result, &defaults);
    assert!(
        text.starts_with("No setting matches `qwertyuiop`."),
        "{text}"
    );
}

#[test]
fn every_entry_is_found_by_its_label() {
    let registry = registry();
    let mut misses = Vec::new();
    for entry in &registry.settings {
        let hits: Vec<String> = corpus_search(&entry.label, &[])
            .hits
            .iter()
            .take(3)
            .map(|hit| hit.address())
            .collect();
        if !hits.contains(&entry.id) {
            misses.push(format!("{} ({}): {hits:?}", entry.id, entry.label));
        }
    }
    assert!(
        misses.is_empty(),
        "labels that miss their own entry:\n{}",
        misses.join("\n")
    );
}

#[test]
fn the_static_tier_follows_each_direction() {
    let registry = registry();
    let tier =
        |id: &str, from: Value, to: Value| registry.entry(id).unwrap().static_tier(&from, &to);
    // Toward safer is direct; toward looser asks.
    assert_eq!(
        tier("approvals.mode", json!("auto"), json!("chat")),
        Tier::Direct
    );
    assert_eq!(
        tier("approvals.mode", json!("chat"), json!("auto")),
        Tier::Card
    );
    assert_eq!(
        tier("approvals.max_turns", json!(0), json!(50)),
        Tier::Direct
    );
    assert_eq!(tier("approvals.max_turns", json!(50), json!(0)), Tier::Card);
    assert_eq!(
        tier("approvals.max_turns", json!(50), json!(40)),
        Tier::Direct
    );
    assert_eq!(
        tier("approvals.max_turns", Value::Null, json!(40)),
        Tier::Direct
    );
    assert_eq!(
        tier("approvals.max_turns", json!(40), json!(40)),
        Tier::Direct
    );
    assert_eq!(
        tier("privacy.tiers", json!(true), json!(false)),
        Tier::CardAndOsAuth
    );
    assert_eq!(
        tier("privacy.mixing", json!("open"), json!("standard")),
        Tier::Card
    );
    // Owned elsewhere, or not this process's to set.
    assert_eq!(
        tier("elsewhere.default_model", json!(null), json!(null)),
        Tier::Delegated
    );
    assert_eq!(
        tier("elsewhere.reset_data", json!(null), json!(null)),
        Tier::Person
    );
    assert_eq!(
        tier("terminal.show_thinking", json!(null), json!(null)),
        Tier::Refused
    );
    assert_eq!(
        tier("general.external_server_url", json!(null), json!(null)),
        Tier::Person
    );
    // A cosmetic setting is direct.
    assert_eq!(
        tier("appearance.theme", json!("light"), json!("dark")),
        Tier::Direct
    );
}

#[test]
fn movement_reads_zero_as_unlimited_only_where_it_is() {
    let registry = registry();
    let turns = registry.entry("approvals.max_turns").unwrap();
    assert_eq!(turns.movement(&json!(10), &json!(0)), Movement::Looser);
    let concurrent = registry.entry("advanced.decision_max_concurrent").unwrap();
    assert_eq!(
        concurrent.movement(&json!(4), &json!(0)),
        Movement::Unordered
    );
    assert_eq!(concurrent.movement(&json!(4), &json!(2)), Movement::Tighter);
}

#[tokio::test]
async fn describe_root_fits_in_300_tokens() {
    let tokens = counter().await.count_tokens(&describe_root(registry()));
    eprintln!("describe {{}}: {tokens} tokens");
    assert!(tokens < 300, "{tokens} tokens");
}

#[tokio::test]
async fn every_page_fits_in_700_tokens() {
    let counter = counter().await;
    let registry = registry();
    let mut worst = (0, String::new());
    for info in &registry.areas {
        let entries: Vec<&Entry> = registry.entries_in(info.id).collect();
        let mut groups: Vec<Option<&str>> = vec![None];
        for entry in &entries {
            if !groups.contains(&entry.group()) {
                groups.push(entry.group());
            }
        }
        for group in groups {
            let mut page = 1;
            while let Ok(text) = describe_area(registry, info.id, group, page, &defaults) {
                let tokens = counter.count_tokens(&text);
                if tokens > worst.0 {
                    worst = (
                        tokens,
                        format!("{} {group:?} page {page}", info.id.as_str()),
                    );
                }
                page += 1;
            }
        }
    }
    eprintln!("largest page: {} tokens ({})", worst.0, worst.1);
    assert!(worst.0 < 700, "{} tokens in {}", worst.0, worst.1);
}

#[tokio::test]
async fn every_describe_entry_fits_in_260_tokens() {
    let counter = counter().await;
    let registry = registry();
    let mut worst = (0, String::new());
    for entry in &registry.settings {
        let text = describe_entry(registry, entry, &defaults(entry), &[]);
        let tokens = counter.count_tokens(&text);
        if tokens > worst.0 {
            worst = (tokens, entry.id.clone());
        }
    }
    eprintln!("largest describe {{id}}: {} tokens ({})", worst.0, worst.1);
    assert!(worst.0 < 260, "{} tokens for {}", worst.0, worst.1);
}

/// A keyed family's first 25 keys are a list like a page of 25 settings, so the entry with a
/// full key page is held to the page budget.
#[tokio::test]
async fn a_keyed_family_with_a_full_key_page_fits_in_a_page() {
    let counter = counter().await;
    let registry = registry();
    let keys: Vec<(String, Option<String>)> = (0..40)
        .map(|n| {
            (
                format!("extension{n}__tool_name"),
                Some("ask_before".to_string()),
            )
        })
        .collect();
    for entry in registry.settings.iter().filter(|entry| entry.is_keyed()) {
        let text = describe_entry(registry, entry, &defaults(entry), &keys);
        assert!(
            text.contains(&format!("Keys ({PAGE_SIZE} of 40)")),
            "{text}"
        );
        let tokens = counter.count_tokens(&text);
        eprintln!("describe {} with 40 keys: {tokens} tokens", entry.id);
        assert!(tokens < 700, "{tokens} tokens for {}", entry.id);
    }
}

#[tokio::test]
async fn a_get_of_sixteen_fits_in_600_tokens() {
    let counter = counter().await;
    let registry = registry();
    let ids: Vec<&str> = registry
        .settings
        .iter()
        .filter(|entry| entry.is_settable())
        .take(16)
        .map(|entry| entry.id.as_str())
        .collect();
    assert_eq!(ids.len(), 16);
    let tokens = counter.count_tokens(&get(registry, &ids, &defaults));
    eprintln!("get of 16: {tokens} tokens");
    assert!(tokens < 600, "{tokens} tokens");
}

/// `settings_search_gold`, generated from the registry (DESIGN "Search and error tests"):
/// every entry is in the top 3 for its label, for each of its `words` and for each of its
/// value labels. A word or value label several entries share cannot put each of them in the
/// top 3; such a query is held only while at most three entries share it, and the shared ones
/// are listed so a new one is a decision rather than a silent exemption. A bare value label
/// that other settings carry in their own names ("Large", "Open") is held with its setting's
/// label beside it ("Text size Large"), and those are listed too.
#[test]
fn settings_search_gold() {
    use std::collections::BTreeMap;
    let registry = registry();
    let mut sharing: BTreeMap<String, usize> = BTreeMap::new();
    let queries = |entry: &Entry| -> Vec<String> {
        let mut queries = vec![entry.label.clone()];
        queries.extend(entry.words.iter().cloned());
        for (_, label) in entry.value_labels() {
            queries.push(label.to_string());
        }
        queries.sort();
        queries.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        queries
    };
    for entry in &registry.settings {
        for query in queries(entry) {
            *sharing.entry(query.to_lowercase()).or_default() += 1;
        }
    }
    let top_3 = |query: &str| -> Vec<String> {
        corpus_search(query, &[])
            .hits
            .iter()
            .take(3)
            .map(|hit| hit.address())
            .collect()
    };
    let mut misses = Vec::new();
    for entry in &registry.settings {
        for query in queries(entry) {
            if sharing[&query.to_lowercase()] > 3 {
                continue;
            }
            let in_context = VALUE_LABELS_WITH_THEIR_SETTING
                .iter()
                .any(|(id, label)| *id == entry.id && *label == query);
            let query = if in_context {
                format!("{} {query}", entry.label)
            } else {
                query
            };
            let hits = top_3(&query);
            if !hits.contains(&entry.id) {
                misses.push(format!("`{query}` misses {}: {hits:?}", entry.id));
            }
        }
    }
    // Each row is still needed: its bare label misses, and the setting really has that label.
    for &(id, label) in VALUE_LABELS_WITH_THEIR_SETTING {
        let entry = registry.entry(id).expect("a listed setting");
        assert!(
            entry
                .value_labels()
                .iter()
                .any(|&(_, known)| known == label),
            "{id} has no value labelled {label}"
        );
        assert!(
            !top_3(label).contains(&entry.id),
            "`{label}` finds {id} on its own now; drop its row"
        );
    }
    assert!(
        misses.is_empty(),
        "{} queries miss their entry:\n{}",
        misses.len(),
        misses.join("\n")
    );
    let shared: Vec<&String> = sharing
        .iter()
        .filter(|(_, count)| **count > 3)
        .map(|(query, _)| query)
        .collect();
    assert_eq!(
        shared,
        SHARED_SEARCH_QUERIES.iter().collect::<Vec<_>>(),
        "the queries more than three entries share"
    );
}

/// The labels, words and value labels more than three entries share; see
/// [`settings_search_gold`]. Generated, then read.
const SHARED_SEARCH_QUERIES: &[&str] = &["automatic", "context", "contexts"];

/// Value labels other settings carry in their own names, so the bare label ranks those first:
/// "Smart" is `approvals.smart_permission` before it is an approval mode. Each is held with its
/// setting's label beside it, the way a person names a value ("approval mode smart"); see
/// [`settings_search_gold`].
const VALUE_LABELS_WITH_THEIR_SETTING: &[(&str, &str)] = &[
    ("approvals.mode", "Smart"),
    ("privacy.mixing", "Open"),
    ("advanced.prompt_variant", "Default"),
    ("layout.chat_list_group", "Folder"),
    ("dictation.key", "fn"),
];

/// `settings_search_paraphrases`: sixty-two phrases a person might use, written by hand, each with
/// the setting it should find in its top 3 (`settings_search_paraphrases.json`). Search is
/// lexical, so a miss is fixed by a `words` entry or by the phrase, never by the ranker.
#[test]
fn settings_search_paraphrases() {
    #[derive(serde::Deserialize)]
    struct Phrase {
        phrase: String,
        in_top_3: String,
    }
    let phrases: Vec<Phrase> =
        serde_json::from_str(include_str!("settings_search_paraphrases.json")).unwrap();
    assert_eq!(phrases.len(), 62);
    let registry = registry();
    let mut misses = Vec::new();
    for Phrase { phrase, in_top_3 } in &phrases {
        assert!(registry.entry(in_top_3).is_some(), "{in_top_3}");
        let hits: Vec<String> = corpus_search(phrase, &[])
            .hits
            .iter()
            .take(3)
            .map(|hit| hit.address())
            .collect();
        if !hits.contains(in_top_3) {
            misses.push(format!("`{phrase}` misses {in_top_3}: {hits:?}"));
        }
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

/// M1: what a person says about how the assistant works from now on, or about resetting
/// Biorouter's data, finds the setting that does it in the top 3 (the instructions send these
/// requests to search). "Quiet", "less output" and "verbosity" find the CLI's output floor
/// first, and the streaming switch, which hides nothing, carries none of those words and stays
/// out of their top 3 (M2).
#[test]
fn how_the_assistant_works_is_found_by_search() {
    let registry = registry();
    let top = |phrase: &str, n: usize| -> Vec<String> {
        search(registry, phrase, &[])
            .hits
            .iter()
            .take(n)
            .map(|hit| hit.address())
            .collect()
    };
    let mut misses = Vec::new();
    for (phrase, id) in [
        ("ask before a tool", "approvals.tool_permission"),
        ("ask before shell", "approvals.tool_permission"),
        ("run without asking", "approvals.mode"),
        ("check your work", "advanced.self_critique"),
        ("run tests before finishing", "safety.done_gate"),
        ("faster replies", "this_chat.effort"),
        ("deeper thinking", "this_chat.effort"),
        // Reply speed is effort (preview 7, weak E27: "Make it faster." then "I mean the
        // replies in this chat." searched "response" and found only Advanced tunables).
        ("make it faster", "this_chat.effort"),
        ("I mean the replies in this chat", "this_chat.effort"),
        ("faster replies in this chat", "this_chat.effort"),
        ("reply speed", "this_chat.effort"),
        ("response time", "this_chat.effort"),
        ("response", "this_chat.effort"),
        ("speed up", "this_chat.effort"),
        ("reset biorouter data", "elsewhere.reset_data"),
    ] {
        let hits = top(phrase, 3);
        if !hits.iter().any(|hit| hit == id) {
            misses.push(format!("`{phrase}` misses {id}: {hits:?}"));
        }
    }
    let streaming = registry
        .entry("advanced.tool_response_streaming")
        .expect("the streaming switch");
    for phrase in ["quiet", "less output", "verbosity", "be quieter"] {
        let hits = top(phrase, 3);
        if hits.first().map(String::as_str) != Some("terminal.tool_output") {
            misses.push(format!(
                "`{phrase}` does not find terminal.tool_output first: {hits:?}"
            ));
        }
        if hits.contains(&streaming.id) {
            misses.push(format!(
                "`{phrase}` finds the streaming switch in its top 3: {hits:?}"
            ));
        }
    }
    for word in ["quiet", "less output", "verbosity"] {
        if streaming.words.iter().any(|said| said.contains(word)) {
            misses.push(format!("the streaming switch's words name `{word}`"));
        }
    }
    // Effort is how deep and fast the model thinks, never how much it says: "Quiet mode,
    // please." searched with the instructions' own words beside it and changed this chat's
    // effort (preview 5, strong E28). Its reply-speed words ("faster replies", "replies in this
    // chat") never bring it to a request for quieter or shorter replies, which lists it not at
    // all (preview 7, E27).
    let effort = registry.entry("this_chat.effort").expect("effort");
    for phrase in [
        "quiet mode",
        "Quiet mode, please.",
        "quiet mode shorter replies verbosity",
        "less output",
        "shorter replies",
        "short replies",
        "keep the replies brief",
        "concise replies in this chat",
        "terse replies",
    ] {
        let listed: Vec<String> = top(phrase, MAX_HITS);
        if listed.contains(&effort.id) {
            misses.push(format!("`{phrase}` finds this chat's effort: {listed:?}"));
        }
    }
    // Nor a quiet or brevity phrase among its words; "replies" alone is a reply-speed word now.
    for word in ["quiet", "output", "short", "brief", "concise", "terse"] {
        if effort.words.iter().any(|said| said.contains(word)) {
            misses.push(format!("effort's words name `{word}`"));
        }
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

/// `this_chat` entries no machine setting is the default of (`search::CHAT_DEFAULTS` holds the
/// rest).
const CHAT_ONLY: &[&str] = &["this_chat.effort"];

/// The scope tiebreak (preview 5, E06): "Compact chats automatically when they are 70% full"
/// wrote this chat's auto-compaction. Without words naming this chat the machine default ranks
/// above this chat's own value; with them, this chat's value ranks above the default. Both stay
/// in the result.
#[test]
fn a_chats_own_value_ranks_below_the_default_unless_the_query_names_this_chat() {
    let registry = registry();
    let order = |phrase: &str| -> Vec<String> {
        search(registry, phrase, &[])
            .hits
            .iter()
            .map(|hit| hit.address())
            .collect()
    };
    let position = |hits: &[String], id: &str| hits.iter().position(|hit| hit == id);
    let mut misses = Vec::new();
    for (phrase, first, then) in [
        (
            "Compact chats automatically when they are 70% full",
            "contexts.auto_compaction",
            "this_chat.auto_compaction",
        ),
        (
            "auto compaction",
            "contexts.auto_compaction",
            "this_chat.auto_compaction",
        ),
        (
            "chat limit",
            "usage.chat_default_limit",
            "this_chat.usage_limit",
        ),
        (
            "compact this chat automatically when it is 70% full",
            "this_chat.auto_compaction",
            "contexts.auto_compaction",
        ),
        (
            "auto compaction for this conversation",
            "this_chat.auto_compaction",
            "contexts.auto_compaction",
        ),
        (
            "auto compaction in the current chat",
            "this_chat.auto_compaction",
            "contexts.auto_compaction",
        ),
        (
            "limit this chat",
            "this_chat.usage_limit",
            "usage.chat_default_limit",
        ),
    ] {
        let hits = order(phrase);
        match (position(&hits, first), position(&hits, then)) {
            (Some(ahead), Some(behind)) if ahead < behind => {}
            (Some(_), None) => {}
            _ => misses.push(format!(
                "`{phrase}` does not rank {first} above {then}: {hits:?}"
            )),
        }
    }
    // Every `this_chat` entry is paired with the default every chat starts from, or listed as
    // having none, and each default is a machine setting.
    for entry in registry
        .settings
        .iter()
        .filter(|entry| entry.area == Area::ThisChat)
    {
        let paired = super::search::CHAT_DEFAULTS
            .iter()
            .filter(|(chat, _)| *chat == entry.id)
            .count();
        let alone = CHAT_ONLY.contains(&entry.id.as_str());
        if paired + usize::from(alone) != 1 {
            misses.push(format!(
                "{} is not listed once in CHAT_DEFAULTS or CHAT_ONLY",
                entry.id
            ));
        }
    }
    for (chat, default) in super::search::CHAT_DEFAULTS {
        let chat = registry.entry(chat).expect("a listed chat setting");
        let default = registry.entry(default).expect("a listed default");
        if chat.area != Area::ThisChat || default.scope != Scope::Machine {
            misses.push(format!(
                "{} and {} are not a chat value and its default",
                chat.id, default.id
            ));
        }
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

/// Waiting messages are the classic CLI's playful lines while it waits, not the model's
/// thinking: "show the model's thinking" finds the CLI's Show thinking first, and the waiting
/// messages carry no word about thinking (preview 5).
#[test]
fn the_models_thinking_is_not_the_waiting_messages() {
    let registry = registry();
    let hits: Vec<String> = search(registry, "show the model's thinking", &[])
        .hits
        .iter()
        .map(|hit| hit.address())
        .collect();
    assert_eq!(
        hits.first().map(String::as_str),
        Some("terminal.show_thinking"),
        "{hits:?}"
    );
    let waiting = registry
        .entry("terminal.thinking_messages")
        .expect("waiting messages");
    assert!(!waiting.label.to_lowercase().contains("thinking"));
    assert!(waiting.words.iter().all(|word| !word.contains("thinking")));
}

fn value_type(id: &str) -> &'static super::registry::ValueType {
    registry()
        .entry(id)
        .and_then(|entry| entry.value_type.as_ref())
        .unwrap_or_else(|| panic!("{id} has a value type"))
}

/// M1: a switch takes on and off in the words people use and its own labels, a choice takes
/// its labels and its values in any case, and a number takes its unit and its zero word.
#[test]
fn a_switch_a_choice_and_a_number_are_read_from_words() {
    let spellcheck = value_type("display.spellcheck");
    for word in ["on", "On", "TRUE", "yes", "enabled"] {
        assert_eq!(spellcheck.normalize(&json!(word)), json!(true), "{word}");
    }
    for word in ["off", "False", "no", "Disabled"] {
        assert_eq!(spellcheck.normalize(&json!(word)), json!(false), "{word}");
    }
    assert_eq!(spellcheck.normalize(&json!("maybe")), json!("maybe"));
    assert!(!spellcheck.accepts(&spellcheck.normalize(&json!("maybe"))));

    let sidebar = value_type("layout.sidebar_open");
    assert_eq!(sidebar.normalize(&json!("Collapsed")), json!(false));
    assert_eq!(sidebar.normalize(&json!("open")), json!(true));
    let button = value_type("dictation.floating_button");
    assert_eq!(button.normalize(&json!("hidden")), json!(false));

    let mode = value_type("approvals.mode");
    assert_eq!(mode.normalize(&json!("Manual")), json!("approve"));
    assert_eq!(mode.normalize(&json!("Smart")), json!("smart_approve"));
    assert_eq!(mode.normalize(&json!("AUTO")), json!("auto"));
    assert_eq!(mode.normalize(&json!("approve")), json!("approve"));
    let sandbox = value_type("safety.shell_sandbox");
    assert_eq!(sandbox.normalize(&json!("Automatic")), json!("auto"));

    let turns = value_type("approvals.max_turns");
    assert_eq!(turns.normalize(&json!("50 turns")), json!(50));
    assert_eq!(turns.normalize(&json!("1 turn")), json!(1));
    assert_eq!(turns.normalize(&json!("unlimited")), json!(0));
    assert_eq!(turns.normalize(&json!(30.0)), json!(30));
    assert_eq!(turns.normalize(&json!("2.5 turns")), json!("2.5 turns"));
    let timeout = value_type("advanced.coding_agent_tool_timeout");
    assert_eq!(timeout.normalize(&json!("default")), json!(0));
    let compaction = value_type("contexts.auto_compaction");
    assert_eq!(compaction.normalize(&json!("80%")), json!(80));
    assert_eq!(compaction.normalize(&json!("off")), json!(0));
    let shortcut = value_type("dictation.shortcut");
    assert_eq!(shortcut.normalize(&json!("none")), Value::Null);
}

/// M3: a limit is read from the words a person writes ("$200", "200 dollars", "200 USD",
/// "500000 tokens"), and a bare number, which names no unit, is still refused.
#[test]
fn a_limit_is_read_from_words_and_a_bare_number_is_not() {
    let limit = value_type("usage.monthly_limit");
    let read = |text: &str| limit.normalize(&json!(text));
    assert_eq!(read("$200"), json!({"dollars": 200}));
    assert_eq!(read("200 dollars"), json!({"dollars": 200}));
    assert_eq!(read("200 USD"), json!({"dollars": 200}));
    assert_eq!(read("$1,000"), json!({"dollars": 1000}));
    assert_eq!(read("$12.50"), json!({"dollars": 12.5}));
    assert_eq!(read("500000 tokens"), json!({"tokens": 500000}));
    assert_eq!(read("500,000 tokens"), json!({"tokens": 500000}));
    assert_eq!(
        read("$5 and 1000 tokens"),
        json!({"dollars": 5, "tokens": 1000})
    );
    assert_eq!(read("none"), Value::Null);
    for bare in ["200", "200 euros", "$1,00", "$5 and $6", "unlimited"] {
        assert!(!limit.accepts(&read(bare)), "{bare} is refused");
    }
    assert!(!limit.accepts(&limit.normalize(&json!(200))));

    let chat = value_type("this_chat.usage_limit");
    assert_eq!(chat.normalize(&json!("Unlimited")), json!("unlimited"));
    assert_eq!(chat.normalize(&json!("$3")), json!({"dollars": 3}));
}

/// M3: the shape every limit refusal names, one text for all of them.
#[test]
fn the_limit_shape_names_an_example_per_unit() {
    let registry = registry();
    let monthly = registry.entry("usage.monthly_limit").unwrap();
    assert_eq!(
        super::render::values_text(monthly).unwrap(),
        r#"{"dollars": 200} or {"tokens": 500000}, or none"#
    );
    let chat = registry.entry("this_chat.usage_limit").unwrap();
    assert_eq!(
        super::render::values_text(chat).unwrap(),
        r#"{"dollars": 200} or {"tokens": 500000}, "unlimited", or none to follow the default"#
    );
}

/// L4: a setting another capability owns names its tool only where the chat is offered it;
/// elsewhere it is the person's, at its place, as its tier says.
#[test]
fn a_pointer_whose_tool_is_not_offered_is_the_persons() {
    let registry = registry();
    let model = registry.entry("elsewhere.default_model").unwrap();
    assert_eq!(
        approval_text(registry, model),
        "use models__change set_default"
    );
    let offered = |tool: &str| tool != "models__change";
    let without =
        super::render::approval_text_in(registry, model, super::render::Reach::offered(&offered));
    assert!(without.starts_with("only the person, in "), "{without}");
    assert!(!without.contains("models__change"), "{without}");
}

/// L7: a chat that names a key the registry leaves out reads where it is changed.
#[test]
fn a_left_out_key_says_where_it_is_changed() {
    use super::unregistered::{answer, named_in};
    let host = answer("OLLAMA_HOST").expect("OLLAMA_HOST is a left-out key");
    assert!(
        host.starts_with("OLLAMA_HOST is not a chat setting ("),
        "{host}"
    );
    assert!(
        host.ends_with("Change it in Models > Chat models."),
        "{host}"
    );
    assert_eq!(answer("ollama_host"), Some(host.clone()));
    assert_eq!(named_in("where do I set ollama_host?"), Some(host));
    assert_eq!(answer("appearance.theme"), None);
    assert_eq!(answer("theme"), None);
    assert_eq!(named_in("dark mode please"), None);
}
