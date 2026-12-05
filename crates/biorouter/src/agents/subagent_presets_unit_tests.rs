//! J-P03: the clamp and the folder check as plain values.

use super::*;
use rmcp::model::ToolAnnotations;
use serde_json::json;

fn tool(name: &str, read_only: Option<bool>) -> Tool {
    let tool = Tool::new(
        name.to_string(),
        String::new(),
        json!({"type": "object"}).as_object().unwrap().clone(),
    );
    match read_only {
        Some(read_only) => tool.annotate(ToolAnnotations {
            title: None,
            read_only_hint: Some(read_only),
            destructive_hint: Some(!read_only),
            idempotent_hint: None,
            open_world_hint: None,
        }),
        None => tool,
    }
}

fn bundled(name: &str) -> ExtensionConfig {
    crate::agents::extension_manager::resolve_bundled_extension(name)
        .unwrap()
        .into_config(String::new())
}

fn third_party(name: &str) -> ExtensionConfig {
    ExtensionConfig::Stdio {
        name: name.to_string(),
        description: String::new(),
        cmd: "true".to_string(),
        args: Vec::new(),
        envs: Default::default(),
        env_keys: Vec::new(),
        timeout: None,
        bundled: None,
        available_tools: Vec::new(),
    }
}

fn offered() -> Vec<Tool> {
    vec![
        tool("developer__shell", None),
        tool("developer__text_editor", None),
        tool("lab__search", Some(true)),
        tool("lab__write_row", Some(false)),
        tool("lab__untagged", None),
        tool("code_execution__execute_code", Some(true)),
        tool("platform__manage_workflow", Some(false)),
        tool("platform__read_session_blob", Some(true)),
        tool(FINAL_OUTPUT_TOOL_NAME, None),
    ]
}

fn loaded() -> Vec<ExtensionConfig> {
    vec![
        bundled("developer"),
        third_party("lab"),
        bundled("code_execution"),
    ]
}

fn granted(clamp: &ToolClamp) -> Vec<&str> {
    clamp.tools.iter().map(String::as_str).collect()
}

#[test]
fn no_tools_keeps_only_the_structured_output_tool() {
    let clamp = ToolClamp::for_preset(SpawnPreset::NoTools, &offered(), &loaded());
    assert_eq!(granted(&clamp), [FINAL_OUTPUT_TOOL_NAME]);
    clamp.validate().unwrap();
}

#[test]
fn only_extensions_keeps_every_tool_of_the_loaded_extensions_and_no_platform_actor() {
    let clamp = ToolClamp::for_preset(
        SpawnPreset::OnlyExtensions,
        &offered(),
        &[third_party("lab")],
    );
    assert_eq!(
        granted(&clamp),
        [
            "lab__search",
            "lab__untagged",
            "lab__write_row",
            "platform__read_session_blob",
            FINAL_OUTPUT_TOOL_NAME,
        ]
    );
}

/// A third-party extension stored under `platform` (or under the
/// structured-output tool's `workflow` prefix) does not own Biorouter's own
/// tools of the same prefix: naming it under `only_extensions` grants none of
/// them, it is not kept, and an extension call in those namespaces is refused
/// even where the clamp grants the agent's own tool.
#[test]
fn an_extension_named_like_biorouters_own_tools_owns_none_of_them() {
    let offered = vec![
        tool("platform__manage_workflow", Some(false)),
        tool("platform__manage_schedule", Some(false)),
        tool("platform__read_session_blob", Some(true)),
        tool(FINAL_OUTPUT_TOOL_NAME, None),
    ];
    for preset in [SpawnPreset::OnlyExtensions, SpawnPreset::ReadOnly] {
        let clamp = ToolClamp::for_preset(
            preset,
            &offered,
            &[third_party("platform"), third_party("workflow")],
        );
        assert_eq!(
            granted(&clamp),
            ["platform__read_session_blob", FINAL_OUTPUT_TOOL_NAME],
            "{preset:?}"
        );
        assert!(!clamp.keeps_extension("platform"), "{preset:?}");
        assert!(!clamp.keeps_extension("workflow"), "{preset:?}");
        clamp.validate().unwrap();
        for name in ["platform__read_session_blob", FINAL_OUTPUT_TOOL_NAME] {
            assert!(clamp.refusal(name, None).is_none(), "{name}");
            let refusal = clamp
                .refusal_for_extension_call(name, None)
                .unwrap_or_else(|| panic!("{name} is never an extension's to answer"));
            assert!(refusal.contains("Biorouter's own tool names"), "{refusal}");
        }
    }
}

#[test]
fn read_only_keeps_readers_view_and_drops_writers_unknowns_and_acting_extensions() {
    let clamp = ToolClamp::for_preset(SpawnPreset::ReadOnly, &offered(), &loaded());
    assert_eq!(
        granted(&clamp),
        [
            "developer__text_editor",
            "lab__search",
            "platform__read_session_blob",
            FINAL_OUTPUT_TOOL_NAME,
        ],
        "the shell, a writer, an unannotated tool, Code Execution (even marked \
         read-only) and the workflow manager all go"
    );
    assert!(clamp.keeps_extension("developer"));
    assert!(!clamp.keeps_extension("code_execution"));
}

#[test]
fn a_view_only_tool_may_view_and_nothing_else() {
    let clamp = ToolClamp::for_preset(SpawnPreset::ReadOnly, &offered(), &loaded());
    let args = |command: &str| {
        json!({"command": command, "path": "a.md"})
            .as_object()
            .cloned()
    };
    assert_eq!(
        clamp.refusal("developer__text_editor", args("view").as_ref()),
        None
    );
    for command in ["write", "str_replace", "insert", "undo_edit"] {
        let refusal = clamp
            .refusal("developer__text_editor", args(command).as_ref())
            .unwrap_or_else(|| panic!("{command} is refused"));
        assert!(refusal.contains("may only view"), "{refusal}");
        assert!(
            clamp
                .refusal_for_extension_call("developer__text_editor", args(command).as_ref())
                .is_some(),
            "{command} is refused at the extension's dispatch too"
        );
    }
    assert!(clamp.refusal("developer__text_editor", None).is_some());
    let refusal = clamp.refusal("developer__shell", None).unwrap();
    assert!(
        refusal.contains("started with the read_only preset"),
        "{refusal}"
    );
}

/// A third-party tool named like Developer's is not Developer's: it is
/// judged by its own annotations.
#[test]
fn only_biorouters_developer_gets_the_view_exception() {
    let tools = vec![tool("developer__text_editor", None)];
    let clamp = ToolClamp::for_preset(SpawnPreset::ReadOnly, &tools, &[third_party("developer")]);
    assert!(granted(&clamp).is_empty(), "{:?}", granted(&clamp));
}

/// Every acting capability Biorouter ships is listed in
/// [`ACTING_EXTENSION_KEYS`] under the key the manager really stores it under,
/// resolved from the label a person sees. The list is hand-written and the
/// annotations alone fail open for some of these (Biorouter Copilot marks its
/// observing tools read-only), so a renamed key would otherwise quietly hand a
/// verifier those tools again. App control (`appcontrol`) is injected in
/// process by the daemon's application routes and has no label to resolve.
#[test]
fn every_acting_capability_is_listed_under_its_real_manager_key() {
    for label in [
        "Biorouter Copilot",
        "Biorouter Browser",
        "Code Execution",
        "Crew",
        "Workspace Control",
    ] {
        let target = crate::agents::extension_manager::resolve_bundled_extension(label)
            .unwrap_or_else(|| panic!("{label} is a bundled capability"));
        let key = crate::agents::extension_manager::normalize(&target.key());
        assert!(
            ACTING_EXTENSION_KEYS.contains(&key.as_str()),
            "{label} is stored under `{key}`, which ACTING_EXTENSION_KEYS does not list"
        );
        let config = target.into_config(String::new());
        assert_eq!(extension_key(&config), key, "{label}");
        assert!(is_acting_extension(&config), "{label}");
    }
}

/// Biorouter Copilot's real tool contract, as the manager would list it: its
/// observing tools are annotated read-only with no destructive hint, so
/// `grade_tool` grades them Low, and only the acting list keeps them from a
/// verifier. None of them is granted, while `only_extensions` keeps them all,
/// so the clamp is not empty for want of tools.
#[test]
fn a_read_only_clamp_grants_none_of_biorouter_copilots_tools() {
    let copilot = bundled("computercontroller");
    let key = extension_key(&copilot);
    let offered: Vec<Tool> = biorouter_mcp::computer_use::contract::tools()
        .into_iter()
        .map(|mut tool| {
            tool.name = format!("{key}__{}", tool.name).into();
            tool
        })
        .collect();
    let observing: Vec<&Tool> = offered
        .iter()
        .filter(|tool| {
            crate::permission::tool_risk::grade_tool(tool)
                == crate::permission::tool_risk::ToolRisk::Low
        })
        .collect();
    assert!(
        observing.len() >= 5,
        "Copilot's observing tools grade Low by their annotations alone: {:?}",
        observing.iter().map(|tool| &tool.name).collect::<Vec<_>>()
    );
    let loaded = [copilot];
    let clamp = ToolClamp::for_preset(SpawnPreset::ReadOnly, &offered, &loaded);
    assert!(granted(&clamp).is_empty(), "{:?}", granted(&clamp));
    assert!(!clamp.keeps_extension(&key));
    let every = ToolClamp::for_preset(SpawnPreset::OnlyExtensions, &offered, &loaded);
    assert_eq!(granted(&every).len(), offered.len());
}

/// Some models strip the prefix of a Code Execution tool, and dispatch adds it
/// back (`ExtensionManager::prefixed_tool_name`). A child that holds Code
/// Execution is not told `execute_code` is unavailable, one that does not is
/// still refused, and no other unprefixed name is read as anyone's tool.
#[test]
fn an_unprefixed_code_execution_call_is_judged_under_its_prefixed_name() {
    let holds = ToolClamp::for_preset(SpawnPreset::OnlyExtensions, &offered(), &loaded());
    assert!(holds.offers("code_execution__execute_code"));
    assert_eq!(holds.refusal("execute_code", None), None);
    assert!(
        holds.refusal("search", None).is_some(),
        "lab__search is not `search`"
    );

    let lacks = ToolClamp::for_preset(SpawnPreset::ReadOnly, &offered(), &loaded());
    assert!(!lacks.offers("code_execution__execute_code"));
    let refused = lacks.refusal("execute_code", None).expect("not held");
    assert!(
        refused.contains("`execute_code` is not available to this subagent"),
        "{refused}"
    );
}

#[test]
fn a_stored_clamp_round_trips_and_a_forged_one_is_refused() {
    let clamp = ToolClamp::for_preset(SpawnPreset::ReadOnly, &offered(), &loaded());
    let value = serde_json::to_value(&clamp).unwrap();
    let back: ToolClamp = serde_json::from_value(value).unwrap();
    assert_eq!(back, clamp);

    for forged in [
        json!({ "preset": "no_tools", "tools": ["developer__shell"] }),
        json!({
            "preset": "read_only",
            "tools": ["a__b"],
            "view_only": ["developer__text_editor"]
        }),
        json!({ "preset": "only_extensions", "tools": ["platform__manage_schedule"] }),
    ] {
        let forged: ToolClamp = serde_json::from_value(forged).unwrap();
        assert!(forged.validate().is_err(), "{forged:?}");
    }
    assert!(serde_json::from_value::<ToolClamp>(json!({
        "preset": "read_only",
        "tools": [],
        "extra": true
    }))
    .is_err());
}

// ─── The folder check ───────────────────────────────────────────────────────

fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, text).unwrap();
}

/// No ignore file from outside the folder: neither a developer's global git
/// excludes (a `*.csv` there is common on data machines) nor one above the
/// temporary folder can change what a test compares.
fn hermetic() -> WalkSources {
    WalkSources {
        outer_ignores: false,
        ..WalkSources::default()
    }
}

/// A walk with no home, no global ignore file, no outer ignore rules and the
/// given limits.
fn take(root: &Path, limits: FolderLimits) -> FolderSnapshot {
    FolderSnapshot::take_with(
        root,
        &[],
        None,
        None,
        limits,
        hermetic(),
        &AtomicBool::new(false),
    )
}

fn snap(root: &Path) -> FolderSnapshot {
    take(root, FolderLimits::default())
}

fn small(max_files: usize) -> FolderLimits {
    FolderLimits {
        max_files,
        ..FolderLimits::default()
    }
}

#[test]
fn an_untouched_folder_compares_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("a.md"), "a");
    write(&dir.path().join("data/b.csv"), "b");
    let check = snap(dir.path()).compare(&snap(dir.path()));
    assert!(check.unchanged, "{check:?}");
    assert_eq!(check.files_compared, 2);
    assert!(check.complete);
    let sentence = check.sentence();
    assert!(sentence.contains("no file in"), "{sentence}");
    // What every check leaves out is named every time, so "no file changed"
    // is never read as covering it.
    assert!(
        sentence.contains(
            "(2 files compared; ignored files, what links point to, Biorouter's own folders and .git apart from HEAD, config and hooks were left out)"
        ),
        "{sentence}"
    );
}

#[test]
fn changed_added_and_removed_files_are_named() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("a.md"), "a");
    write(&dir.path().join("gone.txt"), "x");
    let before = snap(dir.path());
    write(&dir.path().join("a.md"), "edited");
    write(&dir.path().join("sub/new.txt"), "n");
    std::fs::remove_file(dir.path().join("gone.txt")).unwrap();
    let check = before.compare(&snap(dir.path()));
    assert!(!check.unchanged);
    assert_eq!(check.changed, ["a.md"]);
    assert_eq!(check.added, ["sub/new.txt"]);
    assert_eq!(check.removed, ["gone.txt"]);
    let sentence = check.sentence();
    assert!(
        sentence.contains("3 files") && sentence.contains("changed while the subagent ran"),
        "{sentence}"
    );
    assert!(
        sentence.contains("this chat, another subagent or another program"),
        "a background verifier's parent keeps working, so it may be the writer: {sentence}"
    );
}

#[test]
fn same_size_content_changes_are_caught_by_the_hash() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("a.txt"), "aaaa");
    let before = snap(dir.path());
    write(&dir.path().join("a.txt"), "bbbb");
    let check = before.compare(&snap(dir.path()));
    assert_eq!(check.changed, ["a.txt"]);
}

#[test]
fn biorouters_own_writes_and_git_internals_are_not_reported_but_git_head_and_hooks_are() {
    let dir = tempfile::tempdir().unwrap();
    let own = dir.path().join("store");
    write(&own.join("sessions.db"), "1");
    write(&dir.path().join(".git/HEAD"), "ref: refs/heads/main\n");
    write(&dir.path().join(".git/index"), "1");
    let take_skipping = |skip: &[PathBuf]| {
        FolderSnapshot::take_with(
            dir.path(),
            skip,
            None,
            None,
            FolderLimits::default(),
            hermetic(),
            &AtomicBool::new(false),
        )
    };
    let before = take_skipping(std::slice::from_ref(&own));
    write(&dir.path().join(".git/index"), "changed");
    write(&dir.path().join(".git/objects/ab/cd"), "object");
    write(
        &dir.path().join(".biorouter/tool-output/shell-x-1.txt"),
        "big result",
    );
    write(&dir.path().join(".biorouter/.gitignore"), "*\n");
    write(&own.join("sessions.db"), "2");
    let check = before.compare(&take_skipping(std::slice::from_ref(&own)));
    assert!(check.unchanged, "{check:?}");
    // Left out by rule, and the sentence says so: it is not "unchanged" over
    // paths it never compared without naming them.
    let sentence = check.sentence();
    assert!(
        sentence.contains("Biorouter's own folders")
            && sentence.contains(".git apart from HEAD, config and hooks were left out"),
        "{sentence}"
    );

    write(&dir.path().join(".git/hooks/pre-commit"), "#!/bin/sh\n");
    write(&dir.path().join(".git/HEAD"), "ref: refs/heads/other\n");
    let check = before.compare(&take_skipping(std::slice::from_ref(&own)));
    assert_eq!(check.changed, [".git/HEAD"], "{check:?}");
    assert_eq!(check.added, [".git/hooks/pre-commit"], "{check:?}");
}

#[cfg(unix)]
#[test]
fn a_link_is_recorded_by_its_target_and_never_followed() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    write(&outside.path().join("big.txt"), "outside");
    std::os::unix::fs::symlink(outside.path(), dir.path().join("out")).unwrap();
    let before = snap(dir.path());
    write(&outside.path().join("big.txt"), "changed outside");
    let check = before.compare(&snap(dir.path()));
    assert!(check.unchanged, "the link was not followed: {check:?}");
    assert_eq!(check.files_compared, 1);
}

#[test]
fn a_missing_folder_says_it_was_not_checked() {
    let dir = tempfile::tempdir().unwrap();
    let gone = dir.path().join("nope");
    let check = snap(&gone).compare(&snap(&gone));
    assert!(!check.unchanged);
    assert!(check.not_checked.is_some());
    assert!(
        check.sentence().contains("was not checked"),
        "{}",
        check.sentence()
    );
}

#[test]
fn long_lists_are_cut_and_counted() {
    let changed = (0..25).map(|i| format!("f{i}")).collect();
    let check = FolderCheck::from_lists(
        "/w".into(),
        25,
        changed,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    assert_eq!(check.changed.len(), FOLDER_CHECK_LISTED);
    assert_eq!(check.unlisted, 5);
    let sentence = check.sentence();
    assert!(sentence.contains("(and 5 more)"), "{sentence}");
    assert!(sentence.contains("25 files"), "{sentence}");
}

/// The reviewer's probe: a dependency folder that sorts before the source
/// used to fill the file limit, so the changed source file was never looked
/// at and the check still said "no file changed". Dependency folders are now
/// left out, by name and by `CACHEDIR.TAG`, and said to be.
#[test]
fn a_dependency_folder_cannot_starve_the_source_of_the_check() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..30 {
        write(&dir.path().join(format!("node_modules/p{i:02}.js")), "x");
        write(&dir.path().join(format!("build/out{i:02}.o")), "x");
    }
    write(
        &dir.path().join("build/CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55",
    );
    write(&dir.path().join("src/main.rs"), "fn main() {}");
    let limits = small(10);
    let before = take(dir.path(), limits);
    write(&dir.path().join("src/main.rs"), "fn main() { changed() }");
    write(&dir.path().join("node_modules/p00.js"), "changed by npm");
    let check = before.compare(&take(dir.path(), limits));
    assert_eq!(check.changed, ["src/main.rs"], "{check:?}");
    assert!(check.complete, "{check:?}");
    assert_eq!(check.left_out, ["build", "node_modules"], "{check:?}");
    let sentence = check.sentence();
    assert!(
        sentence.contains("ignored files, build, node_modules, what links point to, Biorouter's own folders and .git apart from HEAD, config and hooks were left out"),
        "{sentence}"
    );
}

/// When the file limit is reached anyway, the check never says "no file
/// changed": it says what it did not compare, and `unchanged` is false.
#[test]
fn a_check_that_stopped_at_the_file_limit_never_claims_nothing_changed() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..30 {
        write(&dir.path().join(format!("aaa/f{i:02}.csv")), "x");
    }
    write(&dir.path().join("src/main.rs"), "fn main() {}");
    let limits = small(10);
    let before = take(dir.path(), limits);
    write(&dir.path().join("src/main.rs"), "fn main() { changed() }");
    let check = before.compare(&take(dir.path(), limits));
    assert!(!check.unchanged, "{check:?}");
    assert!(!check.complete, "{check:?}");
    assert!(
        check.changed.is_empty(),
        "src/ was past the limit: {check:?}"
    );
    let sentence = check.sentence();
    assert!(!sentence.contains("no file in"), "{sentence}");
    assert!(
        sentence.contains("no change was found in the part")
            && sentence.contains("files past the first 10 were not compared")
            && sentence.contains("This is not proof that nothing changed"),
        "{sentence}"
    );
}

/// A walk out of time stops, and says so.
#[test]
fn a_walk_out_of_time_says_what_it_did_not_reach() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("a.md"), "a");
    let limits = FolderLimits {
        budget: Duration::ZERO,
        ..FolderLimits::default()
    };
    let check = take(dir.path(), limits).compare(&take(dir.path(), limits));
    assert!(!check.unchanged && !check.complete, "{check:?}");
    let sentence = check.sentence();
    assert!(
        sentence.contains("took longer than 0 seconds"),
        "{sentence}"
    );
    // It stopped before its first file; no ignore rule is blamed for that.
    assert!(
        !sentence.contains("no file in it was in scope"),
        "{sentence}"
    );
}

/// Files `.gitignore` and `.biorouterignore` leave out are not compared (and
/// their names never reach the model).
#[test]
fn ignored_files_are_left_out() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join(".gitignore"), "results/\n");
    write(&dir.path().join(".biorouterignore"), "secret.txt\n");
    write(&dir.path().join("results/r.csv"), "1");
    write(&dir.path().join("secret.txt"), "1");
    write(&dir.path().join("notes.md"), "1");
    let before = snap(dir.path());
    write(&dir.path().join("results/r.csv"), "2");
    write(&dir.path().join("secret.txt"), "2");
    let check = before.compare(&snap(dir.path()));
    assert!(check.unchanged, "{check:?}");
    assert_eq!(
        check.files_compared, 3,
        "notes.md and the two ignore files: {check:?}"
    );
}

/// A folder whose every file an ignore rule leaves out (here a `*` in a
/// parent folder's `.gitignore`, as a dotfiles one above the working folder
/// would hold) compares no file, and so never reads as a clean check; nor
/// does a folder with no file at all.
#[test]
fn a_check_that_compared_no_file_never_reads_as_unchanged() {
    let parent = tempfile::tempdir().unwrap();
    write(&parent.path().join(".gitignore"), "*\n");
    let dir = parent.path().join("work");
    write(&dir.join("notes.md"), "1");
    let empty = tempfile::tempdir().unwrap();
    // The outer ignore rules on, as in production: the parent's `*` is the
    // point.
    let with_outer = |root: &Path| {
        FolderSnapshot::take_with(
            root,
            &[],
            None,
            None,
            FolderLimits::default(),
            WalkSources::default(),
            &AtomicBool::new(false),
        )
    };
    for root in [dir.as_path(), empty.path()] {
        let check = with_outer(root).compare(&with_outer(root));
        assert_eq!(check.files_compared, 0, "{check:?}");
        assert!(!check.unchanged && !check.complete, "{check:?}");
        let sentence = check.sentence();
        assert!(
            !sentence.contains("changed while the subagent ran")
                && sentence.contains("no file in it was in scope")
                && sentence.contains("This is not proof that nothing changed"),
            "{sentence}"
        );
    }
}

/// A folder that cannot be read is named and left out of the comparison, so
/// it reads neither as unchanged nor, once it becomes readable, as added
/// files.
#[cfg(unix)]
#[test]
fn an_unreadable_folder_is_named_and_never_reads_as_a_change() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("locked/a.txt"), "a");
    write(&dir.path().join("open.txt"), "o");
    let locked = dir.path().join("locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read_dir(&locked).is_ok() {
        // Running as a user the mode does not stop (root): nothing to test.
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }
    let before = snap(dir.path());
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    let after = snap(dir.path());
    let check = before.compare(&after);
    assert!(check.added.is_empty(), "{check:?}");
    assert!(!check.unchanged && !check.complete, "{check:?}");
    let sentence = check.sentence();
    assert!(sentence.contains("locked could not be read"), "{sentence}");

    // Unreadable on both sides: still named, never "no file changed".
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let check = snap(dir.path()).compare(&snap(dir.path()));
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!check.unchanged, "{check:?}");
    assert!(
        !check.sentence().contains("no file in"),
        "{}",
        check.sentence()
    );
}

/// The home folder, a disk's root and opaque system or cloud-sync trees are
/// never walked: the measured hang under `~/Library/Group Containers` is why.
#[test]
fn the_home_folder_a_root_and_opaque_trees_are_not_walked() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join("Library/Caches")).unwrap();
    std::fs::create_dir_all(home.path().join("work/Group Containers/x")).unwrap();
    let canonical_home = std::fs::canonicalize(home.path()).unwrap();
    let take_from = |root: &Path| {
        FolderSnapshot::take_with(
            root,
            &[],
            Some(&canonical_home),
            None,
            FolderLimits::default(),
            hermetic(),
            &AtomicBool::new(false),
        )
    };
    for (root, expected) in [
        (canonical_home.clone(), "home folder"),
        (
            canonical_home.join("Library/Caches"),
            "system or cloud-sync",
        ),
        (
            canonical_home.join("work/Group Containers/x"),
            "system or cloud-sync",
        ),
        (PathBuf::from("/"), "root of a disk"),
    ] {
        let check = take_from(&root).compare(&take_from(&root));
        assert!(!check.unchanged, "{root:?}");
        let why = check.not_checked.clone().unwrap_or_default();
        assert!(why.contains(expected), "{root:?}: {why}");
    }

    // And an opaque tree inside an ordinary folder is pruned, not walked,
    // and named as not compared: the folder's own files may sit there, so
    // the check is never `unchanged` over it.
    let project = tempfile::tempdir().unwrap();
    write(&project.path().join("Mobile Documents/doc.txt"), "x");
    write(&project.path().join("notes.md"), "x");
    let before = snap(project.path());
    write(&project.path().join("Mobile Documents/doc.txt"), "changed");
    let check = before.compare(&snap(project.path()));
    assert_eq!(check.files_compared, 1, "{check:?}");
    assert!(!check.unchanged && !check.complete, "{check:?}");
    let sentence = check.sentence();
    assert!(
        sentence.contains(
            "Mobile Documents is a system or cloud-sync folder whose reads can stop answering, \
             so what is in it was not compared"
        ) && !sentence.contains("no file in"),
        "{sentence}"
    );
}

/// The device a test pretends a folder named `mounted` is on: another one
/// than everything else.
fn pretend_mounted(path: &Path) -> Option<u64> {
    if path.file_name().is_some_and(|name| name == "mounted") {
        Some(2)
    } else {
        Some(1)
    }
}

/// A folder on another file system inside the working folder is never
/// descended into, and is named as not compared, so a change there can never
/// read as "no file changed". The entries after it, in it and in its parent,
/// are still compared.
#[test]
fn a_folder_on_another_disk_is_named_and_never_reads_as_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("a.md"), "a");
    write(&dir.path().join("mounted/data.txt"), "d");
    write(&dir.path().join("sub/mounted/deep.txt"), "d");
    write(&dir.path().join("sub/zz.md"), "z");
    write(&dir.path().join("z.md"), "z");
    let sources = WalkSources {
        device_of: pretend_mounted,
        ..hermetic()
    };
    let take = || {
        FolderSnapshot::take_with(
            dir.path(),
            &[],
            None,
            None,
            FolderLimits::default(),
            sources,
            &AtomicBool::new(false),
        )
    };
    let before = take();
    write(&dir.path().join("mounted/data.txt"), "changed on the share");
    let check = before.compare(&take());
    assert_eq!(
        check.files_compared, 3,
        "a.md, sub/zz.md and z.md: {check:?}"
    );
    assert!(!check.unchanged && !check.complete, "{check:?}");
    let sentence = check.sentence();
    assert!(
        sentence.contains(
            "mounted, sub/mounted are on another disk or a network share, so what is in them \
             was not compared"
        ) && !sentence.contains("no file in"),
        "{sentence}"
    );

    // The entries after a pruned folder are still walked: a change there is
    // found.
    write(&dir.path().join("sub/zz.md"), "changed");
    write(&dir.path().join("z.md"), "changed");
    let check = before.compare(&take());
    assert_eq!(check.changed, ["sub/zz.md", "z.md"], "{check:?}");
}

/// A file whose size reads but whose content does not is named as unreadable,
/// never compared by size and time alone without a word.
#[cfg(unix)]
#[test]
fn a_file_whose_content_cannot_be_read_is_named() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("open.md"), "o");
    let locked = dir.path().join("locked.csv");
    write(&locked, "secret");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::File::open(&locked).is_ok() {
        // Running as a user the mode does not stop (root): nothing to test.
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
        return;
    }
    let check = snap(dir.path()).compare(&snap(dir.path()));
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(check.files_compared, 1, "{check:?}");
    assert!(!check.unchanged && !check.complete, "{check:?}");
    assert!(
        check.sentence().contains("locked.csv could not be read"),
        "{}",
        check.sentence()
    );
}

/// An ignore file that changed while the subagent ran can make a file read as
/// added or removed only because a rule moved, and the sentence says so.
#[test]
fn a_changed_ignore_file_is_said_to_explain_added_and_removed_files() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("notes.md"), "n");
    write(&dir.path().join("run.log"), "still here");
    let before = snap(dir.path());
    write(&dir.path().join(".gitignore"), "run.log\n");
    let check = before.compare(&snap(dir.path()));
    assert_eq!(check.added, [".gitignore"], "{check:?}");
    assert_eq!(check.removed, ["run.log"], "{check:?}");
    assert!(check.ignore_rules_changed, "{check:?}");
    assert!(
        check.sentence().contains(
            "An ignore file in the folder changed too, so a file listed as added or removed \
             may only have moved into or out of an ignore rule."
        ),
        "{}",
        check.sentence()
    );

    let quiet = snap(dir.path()).compare(&snap(dir.path()));
    assert!(!quiet.ignore_rules_changed, "{quiet:?}");
}

/// The wait for a walk is bounded: a walk that never returns is given up on,
/// the parent is told why, and a second check of the same folder is refused
/// at once rather than blocking another thread, until the first returns.
#[tokio::test]
async fn a_walk_that_does_not_return_is_given_up_on_and_not_repeated() {
    let root = tempfile::tempdir().unwrap().keep();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let blocked_root = root.clone();
    let snapshot = snapshot_bounded(root.clone(), None, Duration::ZERO, move |_stop| {
        let _ = released.recv();
        FolderSnapshot::empty(&blocked_root)
    });
    // The budget is zero, so the wait lasts only the grace period.
    let snapshot = tokio::time::timeout(FOLDER_CHECK_GRACE * 3, snapshot)
        .await
        .expect("the wait is bounded");
    let why = snapshot.not_checked.clone().unwrap_or_default();
    assert!(why.contains("did not finish within"), "{why}");

    let again = snapshot_bounded(root.clone(), None, Duration::ZERO, |_stop| {
        panic!("a second walk of a folder whose first walk is blocked must not start")
    })
    .await;
    let why = again.not_checked.clone().unwrap_or_default();
    assert!(
        why.contains("an earlier check of it has not finished"),
        "{why}"
    );

    release.send(()).unwrap();
    for _ in 0..200 {
        if !walk_presumed_blocked(&root, Duration::ZERO) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!walk_presumed_blocked(&root, Duration::ZERO));
}

/// A Stop ends the wait at once and tells the walk to stop.
#[tokio::test]
async fn a_stop_ends_the_wait_for_a_walk() {
    let root = tempfile::tempdir().unwrap().keep();
    let token = CancellationToken::new();
    token.cancel();
    let saw_stop = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&saw_stop);
    let blocked_root = root.clone();
    let snapshot = snapshot_bounded(root, Some(token), FOLDER_CHECK_BUDGET, move |stop| {
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(5));
        }
        seen.store(true, Ordering::Relaxed);
        FolderSnapshot::empty(&blocked_root)
    })
    .await;
    let why = snapshot.not_checked.clone().unwrap_or_default();
    assert!(why.contains("the check was stopped"), "{why}");
    for _ in 0..200 {
        if saw_stop.load(Ordering::Relaxed) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        saw_stop.load(Ordering::Relaxed),
        "the walk was told to stop"
    );
}

/// The async entry refuses the home folder without starting a walk.
#[tokio::test]
async fn the_async_check_refuses_the_home_folder_without_a_walk() {
    let Some(home) = crate::config::paths::Paths::home_dir() else {
        return;
    };
    let snapshot = snapshot_folder(home, None).await;
    let why = snapshot.not_checked.clone().unwrap_or_default();
    assert!(why.contains("home folder"), "{why}");
}

#[test]
fn a_read_only_clamp_blocks_writes_even_when_a_saved_clamp_lists_document_tools() {
    let cases = [
        ("webdocuments__docx_tool", "extract_text", "update_doc"),
        ("webdocuments__pdf_tool", "extract_text", "extract_images"),
        ("webdocuments__xlsx_tool", "get_cell", "update_cell"),
        ("webdocuments__xlsx_tool", "list_worksheets", "save"),
    ];
    let offered: Vec<_> = cases
        .iter()
        .map(|(name, _, _)| tool(name, Some(true)))
        .collect();
    let clamp = ToolClamp::for_preset(SpawnPreset::ReadOnly, &offered, &[bundled("webdocuments")]);
    assert_eq!(
        granted(&clamp),
        [
            "webdocuments__docx_tool",
            "webdocuments__pdf_tool",
            "webdocuments__xlsx_tool"
        ]
    );

    let restored: ToolClamp = serde_json::from_value(json!({
        "preset": "read_only",
        "tools": cases.map(|(name, _, _)| name)
    }))
    .unwrap();
    restored.validate().unwrap();
    assert_eq!(restored, clamp);

    for (name, read, write) in cases {
        assert!(restored.offers(name));
        for (operation, allowed) in [(read, true), (write, false), ("unsupported", false)] {
            let args = rmcp::object!({"path": "fixture", "operation": operation});
            assert_eq!(
                restored
                    .refusal_for_extension_call(name, Some(&args))
                    .is_none(),
                allowed,
                "{name}: {operation}"
            );
        }
        assert!(restored.refusal_for_extension_call(name, None).is_some());
    }

    let shadow = ToolClamp::for_preset(
        SpawnPreset::ReadOnly,
        &[tool("webdocuments__docx_tool", Some(true))],
        &[third_party("webdocuments")],
    );
    assert!(!shadow.offers("webdocuments__docx_tool"));
}

/// J-P02: the bundled Web & Documents readers publish no annotation, and a
/// verifier still gets them, because every read they make passes folder
/// admission at the child's own dispatch and the clamp lets only their read
/// operations through. An extension that merely reuses the `webdocuments` key
/// is not brokered, so none of its tools are offered, and the bundled server's
/// unannotated `web_scrape` and `cache` stay out as before.
#[test]
fn a_read_only_clamp_offers_only_the_bundled_document_readers() {
    let offered: Vec<Tool> = [
        "webdocuments__docx_tool",
        "webdocuments__pdf_tool",
        "webdocuments__xlsx_tool",
        "webdocuments__web_scrape",
        "webdocuments__cache",
    ]
    .into_iter()
    .map(|name| tool(name, None))
    .collect();

    let brokered =
        ToolClamp::for_preset(SpawnPreset::ReadOnly, &offered, &[bundled("webdocuments")]);
    assert_eq!(
        granted(&brokered),
        [
            "webdocuments__docx_tool",
            "webdocuments__pdf_tool",
            "webdocuments__xlsx_tool"
        ]
    );
    for (name, read, write) in [
        ("webdocuments__docx_tool", "extract_text", "update_doc"),
        ("webdocuments__pdf_tool", "extract_text", "extract_images"),
        ("webdocuments__xlsx_tool", "find_text", "save"),
    ] {
        let read = rmcp::object!({"path": "fixture", "operation": read});
        let write = rmcp::object!({"path": "fixture", "operation": write});
        assert!(brokered
            .refusal_for_extension_call(name, Some(&read))
            .is_none());
        assert!(brokered
            .refusal_for_extension_call(name, Some(&write))
            .is_some());
        // Anything that is not a known read is a write here: an operation this
        // build does not know, a read spelled in another case, a missing
        // operation, one of the wrong type, and no arguments at all.
        for arguments in [
            rmcp::object!({"path": "fixture", "operation": "render"}),
            rmcp::object!({"path": "fixture", "operation": "EXTRACT_TEXT"}),
            rmcp::object!({"path": "fixture"}),
            rmcp::object!({"path": "fixture", "operation": 7}),
            rmcp::object!({"path": "fixture", "operation": null}),
            rmcp::object!({"path": "fixture", "operation": ["extract_text"]}),
        ] {
            let refused = brokered.refusal_for_extension_call(name, Some(&arguments));
            assert!(
                refused
                    .as_deref()
                    .is_some_and(|refused| refused.contains("read operations")),
                "{name}: {arguments:?}: {refused:?}"
            );
        }
        assert!(brokered.refusal_for_extension_call(name, None).is_some());
    }

    let shadow = ToolClamp::for_preset(
        SpawnPreset::ReadOnly,
        &offered,
        &[third_party("webdocuments")],
    );
    assert!(granted(&shadow).is_empty());

    // only_extensions keeps a named extension whole: the readers and writers
    // alike, which folder admission and the write approval still judge.
    let named = ToolClamp::for_preset(
        SpawnPreset::OnlyExtensions,
        &offered,
        &[bundled("webdocuments")],
    );
    assert_eq!(granted(&named).len(), 5);
}

/// J-P02: a preset child's document read still passes folder admission. The
/// clamp is enforced at the child's own dispatch, before admission, and lets
/// a read through to it; admission then grants the working folder and refuses
/// a file outside it, because a subagent has no surface to ask a person on.
#[cfg(unix)]
#[tokio::test]
async fn a_preset_childs_document_reads_still_pass_folder_admission() {
    use crate::agents::extension_manager::ExtensionManager;

    const PDF: &[u8] =
        include_bytes!("../../../biorouter-mcp/src/webdocuments/tests/data/test.pdf");

    for preset in [SpawnPreset::ReadOnly, SpawnPreset::OnlyExtensions] {
        let fixture = tempfile::tempdir().unwrap();
        let base = fixture.path().canonicalize().unwrap();
        let workspace = base.join("workspace");
        let outside = base.join("outside");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(workspace.join("report.pdf"), PDF).unwrap();
        std::fs::write(outside.join("report.pdf"), PDF).unwrap();

        let manager = Arc::new(ExtensionManager::new_without_provider(base.join("state")));
        manager.set_working_dir(workspace.clone()).await;
        let webdocuments = bundled("webdocuments");
        manager.add_extension(webdocuments.clone()).await.unwrap();
        let offered = manager.get_prefixed_tools_unfiltered(None).await.unwrap();
        let clamp = ToolClamp::for_preset(preset, &offered, &[webdocuments]);
        assert!(clamp.offers("webdocuments__pdf_tool"), "{preset:?}");
        manager.seal(clamp).unwrap();

        let session = uuid::Uuid::new_v4().to_string();
        let call = |arguments: serde_json::Value| rmcp::model::CallToolRequestParams {
            name: "webdocuments__pdf_tool".into(),
            arguments: arguments.as_object().cloned(),
            meta: None,
            task: None,
        };
        let dispatch = |arguments: serde_json::Value| {
            let manager = Arc::clone(&manager);
            let session = session.clone();
            let call = call(arguments);
            async move {
                crate::user_surface::without_human_surface(async move {
                    match manager
                        .dispatch_tool_call(
                            &session,
                            call,
                            crate::privacy::CallCapability::for_test_restricted(),
                            CancellationToken::new(),
                        )
                        .await
                    {
                        Err(error) => Err(error.to_string()),
                        Ok(dispatched) => match dispatched.result.await {
                            Err(error) => Err(error.message.to_string()),
                            Ok(result) if result.is_error == Some(true) => {
                                Err(format!("{:?}", result.content))
                            }
                            Ok(result) => Ok(format!("{:?}", result.content)),
                        },
                    }
                })
                .await
            }
        };

        let inside = dispatch(json!({"operation": "extract_text", "path": "report.pdf"}))
            .await
            .unwrap_or_else(|error| panic!("{preset:?}: {error}"));
        assert!(
            inside.contains("This is a test PDF"),
            "{preset:?}: {inside}"
        );

        let refused = dispatch(json!({
            "operation": "extract_text",
            "path": outside.join("report.pdf"),
        }))
        .await
        .expect_err("a file outside the working folder needs a person");
        assert!(
            !refused.contains("This is a test PDF"),
            "{preset:?}: {refused}"
        );

        if preset == SpawnPreset::ReadOnly {
            let write = dispatch(json!({"operation": "extract_images", "path": "report.pdf"}))
                .await
                .expect_err("a verifier never writes");
            assert!(write.contains("read operations"), "{write}");
            // An operation the clamp does not know as a read is refused at
            // the child's dispatch, before folder admission or the server.
            for arguments in [
                json!({"operation": "render", "path": "report.pdf"}),
                json!({"path": "report.pdf"}),
                json!({"operation": 7, "path": "report.pdf"}),
            ] {
                let refused = dispatch(arguments.clone())
                    .await
                    .expect_err("a verifier runs only known reads");
                assert!(
                    refused.contains("read operations"),
                    "{arguments}: {refused}"
                );
                assert!(!refused.contains("This is a test PDF"), "{refused}");
            }
        }
        crate::folder_access::FolderAccessManager::global().end_session(&session);
    }
}
