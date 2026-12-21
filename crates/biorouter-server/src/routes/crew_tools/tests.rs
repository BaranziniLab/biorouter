//! The person tools' machinery that needs no daemon: the action table, parameter checks,
//! `describe`, refusal words, the public narrowing of a snapshot and the context diff. What
//! needs a daemon (approvals, consent, the routes' own functions) is in the
//! `crew_tools_*` test binaries, which install the host in a process of their own.

use super::catalog::{self, Kind, ACTIONS};
use super::*;
use biorouter::crew::tool_host::{PersonTool, CHANGE_ACTIONS, READ_ACTIONS};
use biorouter::crew::SetupWorkspace;

/// Every action of both tools has exactly one entry, in the tools' own order, so a call can
/// never name an action the host does not know.
#[test]
fn the_table_names_every_action_once() {
    assert!(catalog::matches_the_tools());
    assert_eq!(ACTIONS.len(), READ_ACTIONS.len() + CHANGE_ACTIONS.len());
    for action in ACTIONS {
        assert_eq!(
            catalog::find(action.tool, action.name).map(|found| found.name),
            Some(action.name)
        );
    }
}

/// Every action AO-12 lists runs in a chat: none answers that it is not available yet.
#[test]
fn every_action_runs() {
    let missing: Vec<&str> = ACTIONS
        .iter()
        .filter(|action| action.run.is_none())
        .map(|action| action.name)
        .collect();
    assert!(missing.is_empty(), "no runner for {missing:?}");
}

/// `describe` answers every action with a schema whose example passes the action's own check.
#[test]
fn every_action_is_described_with_an_example_that_fits_it() {
    for action in ACTIONS {
        let described = catalog::describe(action);
        assert_eq!(described["action"], action.name);
        assert_eq!(described["tool"], action.tool.name());
        assert_eq!(described["params"]["type"], "object");
        assert_eq!(described["params"]["additionalProperties"], false);
        assert_eq!(described["available"], action.run.is_some());
        let example = &described["example"]["params"];
        assert!(example.is_object(), "{}: {}", action.name, action.example);
        catalog::check_params(action, example)
            .unwrap_or_else(|error| panic!("{}'s example: {error}", action.name));
        for param in action.params {
            assert!(!param.about.is_empty(), "{}.{}", action.name, param.name);
            assert!(
                !param.about.contains(['\u{2014}', '\u{2013}']),
                "{}.{}: no dashes in user-facing words",
                action.name,
                param.name
            );
        }
        assert!(
            !action.summary.contains(['\u{2014}', '\u{2013}']),
            "{}",
            action.name
        );
    }
}

#[test]
fn direct_crew_guidance_reserves_direct_approval_for_connect_and_send() {
    for name in CHANGE_ACTIONS {
        let action = catalog::find(PersonTool::Change, name).unwrap();
        let description = catalog::describe(action);
        let approval = description["approval"].as_str().unwrap();
        match action.name {
            "connect" => assert!(approval.contains("saved connection"), "{approval}"),
            "send" => assert!(
                approval.contains("exact text") && approval.contains("no files"),
                "{approval}"
            ),
            _ => {
                assert_eq!(approval, "every call waits for the person to allow it once");
                continue;
            }
        }
        assert!(
            approval.contains("direct request") && approval.contains("otherwise"),
            "{approval}"
        );
    }
}

/// What `describe` shows every user's model is a placeholder, never someone's account: a login
/// in an example is on `example.edu`, a home folder is `/home/you`, and no example carries a
/// person's name or a real server.
#[test]
fn every_example_uses_placeholders_not_a_real_account() {
    fn strings(value: &Value, found: &mut Vec<String>) {
        match value {
            Value::String(text) => found.push(text.clone()),
            Value::Array(items) => items.iter().for_each(|item| strings(item, found)),
            Value::Object(map) => map.values().for_each(|item| strings(item, found)),
            _ => {}
        }
    }
    for action in ACTIONS {
        let example: Value = serde_json::from_str(action.example).expect(action.name);
        let mut found = Vec::new();
        strings(&example, &mut found);
        for text in found {
            let lower = text.to_ascii_lowercase();
            for real in ["wanjun", "gbellucci", "leo", "ucsf.edu"] {
                assert!(!lower.contains(real), "{}: {text}", action.name);
            }
            if let Some((user, host)) = text.split_once('@') {
                if !user.is_empty() {
                    assert!(
                        host.ends_with(".example.edu"),
                        "{}: a login in an example is a placeholder: {text}",
                        action.name
                    );
                }
            }
            if let Some(home) = text.strip_prefix("/home/") {
                assert!(
                    home.starts_with("you/"),
                    "{}: a home folder in an example is a placeholder: {text}",
                    action.name
                );
            }
        }
    }
    let setup = catalog::find(PersonTool::Change, "setup").unwrap();
    assert!(setup.example.contains("you@hpc.example.edu"));
}

/// Every change card says where it goes the same way, workspace and server together, and shows
/// both in its payload, so two workspaces that each have a `#general` can't be told apart only
/// by guessing.
#[test]
fn a_change_card_names_its_workspace_and_server() {
    let card = Card::at("acct-lab", "leo.example.edu", |here| {
        format!("Post this in #general (Lab) in {here} as you")
    });
    assert_eq!(
        card.summary,
        "Post this in #general (Lab) in acct-lab on leo.example.edu as you"
    );
    assert_eq!(card.payload["workspace"], "acct-lab");
    assert_eq!(card.payload["server"], "leo.example.edu");
    assert_eq!(on_server("lab", "hpc"), "lab on hpc");
}

/// The read consent card is a heading and two sentences: what the chat may then read and that
/// changes still ask, and where the person takes it back, in this chat's Crew bar or with the
/// command that takes back exactly this consent.
#[test]
fn the_consent_card_says_what_it_allows_and_where_to_take_it_back() {
    let prompt = consent_prompt("acct-lab", "leo.example.edu", "20260924_2");
    let (heading, body) = prompt.split_once('\n').expect("a heading and a body");
    assert_eq!(heading, "Let this chat read acct-lab as you");
    assert!(!body.contains('\n'), "{body}");
    let sentences: Vec<&str> = body
        .split_inclusive(". ")
        .map(str::trim)
        .filter(|sentence| !sentence.is_empty())
        .collect();
    assert_eq!(sentences.len(), 2, "{sentences:?}");
    assert!(
        sentences[0].contains("acct-lab on leo.example.edu"),
        "{body}"
    );
    assert!(
        sentences[0].contains("the chat asks when a change needs your approval"),
        "{body}"
    );
    assert!(sentences[1].contains("this chat's Crew bar"), "{body}");
    assert!(
        sentences[1].ends_with("biorouter crew grants revoke 20260924_2 --reads."),
        "{body}"
    );
    assert!(!prompt.contains(['\u{2014}', '\u{2013}']), "{prompt}");
}

#[test]
fn parameters_are_held_to_the_table() {
    let setup = catalog::find(PersonTool::Change, "setup").unwrap();
    assert!(catalog::check_params(setup, &json!({"server": "a@b"})).is_ok());
    let unknown = catalog::check_params(setup, &json!({"sever": "a@b"})).unwrap_err();
    assert!(unknown.contains("takes no parameter sever"), "{unknown}");
    assert!(unknown.contains("describe"), "{unknown}");
    let wrong = catalog::check_params(setup, &json!({"keep_older": "yes"})).unwrap_err();
    assert!(wrong.contains("true or false"), "{wrong}");
    let rename = catalog::find(PersonTool::Change, "workspace_rename").unwrap();
    let missing = catalog::check_params(rename, &json!({})).unwrap_err();
    assert!(missing.contains("needs name"), "{missing}");
    assert!(catalog::check_params(rename, &json!({"name": null})).is_err());
    let access = catalog::find(PersonTool::Change, "connections_set_access").unwrap();
    assert!(catalog::check_params(access, &json!({"access": "root"})).is_err());
    assert!(catalog::check_params(access, &json!({"access": "full"})).is_ok());
    assert!(catalog::check_params(access, &json!([])).is_err());
    let start = catalog::find(PersonTool::Change, "setup").unwrap();
    assert!(catalog::check_params(start, &json!({"start_workspaces": ["a", 1]})).is_err());
    assert!(matches!(
        start
            .params
            .iter()
            .find(|param| param.name == "start_workspaces")
            .unwrap()
            .kind,
        Kind::Texts
    ));
}

/// A refusal carries its code and, where the person has to act, the step (AO-12, "Signing in
/// stays the person's"). No step ever asks for a secret in the chat.
#[test]
fn a_refusal_names_its_code_and_the_person_s_step() {
    let text = refusal_text(
        Some("crew_ssh_auth_required"),
        "Signing in to leo needs a password.",
        Some("lab"),
    );
    assert!(text.contains("(code: crew_ssh_auth_required)"), "{text}");
    assert!(
        text.contains("biorouter crew auth --connection lab"),
        "{text}"
    );
    for code in [
        "crew_ssh_host_key_unknown",
        "crew_ssh_host_key_changed",
        "crew_credential_store_unavailable",
        "crew_device_key_missing",
        "crew_device_not_recognized",
    ] {
        let step = next_step(code, None).expect(code);
        assert!(!step.to_lowercase().contains("tell me"), "{step}");
    }
    assert!(next_step("crew_ssh_host_key_unknown", None)
        .unwrap()
        .contains("never accepts"));
    assert!(next_step("crew_credential_store_unavailable", None)
        .unwrap()
        .contains("biorouter crew credentials unlock"));
    assert_eq!(refusal_text(None, "Plain. ", None), "Plain.");
}

/// A public call is shown the person's channels that are not protected, the public-safe
/// channels they may join, invitations to teams and to channels it is shown, and references the
/// workspace does not restrict in channels it is shown. What is withheld is counted, and each
/// list's `totals` count is lowered by it, so the resolver reads the narrowed view as whole
/// exactly when the person's own list was whole.
#[test]
fn a_public_call_sees_no_protected_channel() {
    let snapshot = json!({
        "workspace": {"name": "lab", "mode": "public"},
        "channels": [{"id": "c1", "name": "general"}, {"id": "c2", "name": "patients"}],
        "invitations": [
            {"kind": "channel", "target_id": "c2"},
            {"kind": "team", "target_id": "t1"}
        ],
        "protected_channel_ids": ["c2"],
    });
    let scope = ContentScope {
        public_only: true,
        protected_channels: ["c2".to_owned()].into(),
        ..ContentScope::default()
    };
    let visible = public_snapshot(&snapshot, &scope);
    assert_eq!(
        visible["channels"],
        json!([{"id": "c1", "name": "general"}])
    );
    assert_eq!(
        visible["invitations"],
        json!([{"kind": "team", "target_id": "t1"}])
    );
    assert_eq!(
        visible["withheld"],
        json!({"channels": 1, "invitations": 1})
    );
    assert!(visible.get("protected_channel_ids").is_none());
    assert!(visible.get("totals").is_none(), "no count is invented");

    // An open workspace, with counts, what the person may join, an invitation to a channel
    // the person is not in, and references.
    let open = json!({
        "workspace": {"name": "lab", "mode": "public"},
        "channels": [{"id": "c1", "name": "general"}, {"id": "c2", "name": "patients"}],
        "joinable_channels": [
            {"id": "c3", "name": "field-notes", "classification": "public_safe"},
            {"id": "c4", "name": "secret-notes", "classification": "restricted"},
            {"id": "c5", "name": "unsaid"},
        ],
        "invitations": [
            {"kind": "channel", "target_id": "c1"},
            {"kind": "channel", "target_id": "c3"},
            {"kind": "channel", "target_id": "c9", "target_name": "cohort-review"},
            {"kind": "team", "target_id": "t1"},
        ],
        "references": [
            {"id": "r1", "channel_id": "c1", "restricted": false, "label": "plot.png"},
            {"id": "r2", "channel_id": "c1", "restricted": true, "label": "mrns.csv"},
            {"id": "r3", "channel_id": "c2", "restricted": false, "label": "notes.txt"},
            {"id": "r4", "channel_id": "c1", "label": "unmarked.txt"},
        ],
        "protected_channel_ids": ["c2"],
        "totals": {
            "teams": 1, "channels": 2, "joinable_channels": 3, "invitations": 4,
            "references": 4, "runs": 0,
        },
    });
    let visible = public_snapshot(&open, &scope);
    let ids = |key: &str| -> Vec<String> {
        visible[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                entry["id"]
                    .as_str()
                    .or_else(|| entry["target_id"].as_str())
                    .unwrap()
                    .to_owned()
            })
            .collect()
    };
    assert_eq!(ids("channels"), ["c1"]);
    assert_eq!(ids("joinable_channels"), ["c3"]);
    assert_eq!(ids("invitations"), ["c1", "c3", "t1"]);
    assert_eq!(ids("references"), ["r1"]);
    assert_eq!(
        visible["withheld"],
        json!({"channels": 1, "joinable_channels": 2, "invitations": 1, "references": 3})
    );
    assert_eq!(
        visible["totals"],
        json!({
            "teams": 1, "channels": 1, "joinable_channels": 1, "invitations": 3,
            "references": 1, "runs": 0,
        })
    );
    for withheld in [
        "patients",
        "secret-notes",
        "unsaid",
        "cohort-review",
        "mrns",
        "notes.txt",
    ] {
        assert!(
            !visible.to_string().contains(withheld),
            "{withheld}: {visible}"
        );
    }
    // A snapshot that left channels out keeps saying so once narrowed: listed 1 of 2.
    let mut partial = open.clone();
    partial["totals"]["channels"] = json!(3);
    assert_eq!(public_snapshot(&partial, &scope)["totals"]["channels"], 2);
    // A private call's view, totals included, is the snapshot as it came.
    assert_eq!(public_snapshot(&open, &ContentScope::default()), open);
    // A workspace that does not say which channels are protected shows none to a public call.
    let unknown = ContentScope {
        public_only: true,
        all_protected: true,
        ..ContentScope::default()
    };
    assert_eq!(public_snapshot(&snapshot, &unknown)["channels"], json!([]));
    // A private call sees it all.
    assert_eq!(
        public_snapshot(&snapshot, &ContentScope::default()),
        snapshot
    );
}

#[test]
fn the_context_diff_keeps_common_lines_as_context() {
    let ToolPreview::FileEdit {
        lines,
        added,
        removed,
        ..
    } = document_diff("workspace context", "a\nb\nc", "a\nB\nc\nd")
    else {
        panic!("a diff");
    };
    let kinds: Vec<(ToolPreviewLineKind, &str)> = lines
        .iter()
        .map(|line| (line.kind.clone(), line.text.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [
            (ToolPreviewLineKind::Context, "a"),
            (ToolPreviewLineKind::Added, "B"),
            (ToolPreviewLineKind::Removed, "b"),
            (ToolPreviewLineKind::Context, "c"),
            (ToolPreviewLineKind::Added, "d"),
        ]
    );
    assert_eq!((added, removed), (2, 1));
}

/// A public call reads only channels the snapshot lists that are not protected: a channel
/// given by an ID beyond a list cut short is withheld, since whether it is protected can't be
/// read there. A private call's reach is the person's.
#[test]
fn a_public_call_reads_only_channels_the_snapshot_lists() {
    let snapshot = json!({
        "channels": [{"id": "c1", "name": "general"}, {"id": "c2", "name": "patients"}],
        "joinable_channels": [
            {"id": "c3", "classification": "public_safe"},
            {"id": "c4", "classification": "restricted"},
        ],
    });
    let scope = ContentScope {
        public_only: true,
        protected_channels: ["c2".to_owned()].into(),
        listed_channels: listed_channels(&snapshot),
        ..ContentScope::default()
    };
    assert!(scope.channel_allowed("c1"));
    assert!(!scope.channel_allowed("c2"), "protected");
    assert!(
        scope.channel_allowed("c3"),
        "a public-safe channel they may join"
    );
    assert!(
        !scope.channel_allowed("c4"),
        "a restricted one they may join"
    );
    assert!(
        !scope.channel_allowed("c9"),
        "a channel the snapshot does not list"
    );
    assert!(ContentScope::default().channel_allowed("c9"));
}

/// An approval allowed and then stopped says the chat was stopped, never that the approval was
/// allowed and nothing changed.
#[test]
fn an_allowed_approval_that_was_stopped_says_so() {
    use biorouter::permission::Permission;
    let stopped = not_approved(&UserActionOutcome::Approved {
        permission: Permission::AllowOnce,
    });
    assert_eq!(stopped.to_string(), STOPPED_BEFORE_IT_RAN);
    assert!(!stopped.to_string().contains("was allowed"));
    let declined = not_approved(&UserActionOutcome::Denied {
        permission: Permission::DenyOnce,
    });
    assert_eq!(
        declined.to_string(),
        "The person declined. Nothing was changed."
    );
    let expired = not_approved(&UserActionOutcome::TimedOut);
    assert!(
        expired
            .to_string()
            .starts_with("Nothing was changed: the approval expired"),
        "{expired}"
    );
}

/// A refusal that names things from a workspace carries the read's scope, so the host raises
/// the chat before it returns; one that names nothing carries none.
#[test]
fn a_refusal_that_names_things_carries_the_read_s_scope() {
    let scope = ContentScope {
        raise: true,
        institutions: ["ucsf".to_owned()].into(),
        ..ContentScope::default()
    };
    let named = naming(said(Some("unknown_name"), "Did you mean #methods?"), &scope);
    let found = named.downcast_ref::<Said>().expect("still a Said");
    assert_eq!(found.code, Some("unknown_name"));
    assert!(found.names_from.as_ref().is_some_and(|scope| scope.raise));
    assert!(said(None, "plain")
        .downcast_ref::<Said>()
        .is_some_and(|said| said.names_from.is_none()));
    // Anything else is passed on as it is.
    let other = naming(anyhow::anyhow!("broker"), &scope);
    assert!(other.downcast_ref::<Said>().is_none());
}

fn resolved(id: &str, label: &str) -> Resolved {
    Resolved {
        id: id.to_owned(),
        label: label.to_owned(),
        username: None,
    }
}

/// A direct add refused part way names the person and channels only to a call that may be
/// shown names from the workspace, and then only as content; any other call is told how many.
#[test]
fn a_direct_add_refused_part_way_names_nothing_to_a_call_that_may_not_read() {
    let person = resolved("p-bob", "Bob Lee (@bob)");
    let channels = [
        resolved("c-1", "#methods"),
        resolved("c-2", "#patients"),
        resolved("c-3", "#cohort"),
    ];
    let reason = anyhow::anyhow!("You can't add people to that channel.");
    let withheld = super::channels::stopped_adding(None, &person, &channels, 1, &reason);
    let text = withheld.to_string();
    assert_eq!(
        text,
        "Added them to 1 of the 3 channels, then one was refused: You can't add people to that channel."
    );
    for name in ["Bob", "bob", "#methods", "#patients"] {
        assert!(!text.contains(name), "{name}: {text}");
    }
    let scope = ContentScope {
        raise: true,
        ..ContentScope::default()
    };
    let named = super::channels::stopped_adding(Some(&scope), &person, &channels, 1, &reason);
    assert!(
        named
            .to_string()
            .starts_with("Added Bob Lee (@bob) to #methods, then stopped at #patients"),
        "{named}"
    );
    assert!(named
        .downcast_ref::<Said>()
        .is_some_and(|said| said.names_from.is_some()));
}

/// A grant's labels go to a call only under a scope that may name things from the workspace;
/// to a public call, only for channels it may read.
#[test]
fn a_grant_s_labels_follow_what_the_call_may_read() {
    let labels = json!({
        "you": "Alice Chen (@alice)",
        "workspace": "lab",
        "destination": {"channel_id": "c1", "label": "#general", "team": "Analysis Lab"},
        "sources": [
            {"channel_id": "c1", "label": "#general"},
            {"channel_id": "c2", "label": "#patients"},
        ],
    });
    assert_eq!(super::workspace::grant_labels(&labels, None), Value::Null);
    let private = ContentScope {
        raise: true,
        ..ContentScope::default()
    };
    assert_eq!(
        super::workspace::grant_labels(&labels, Some(&private)),
        labels
    );
    let public = ContentScope {
        public_only: true,
        protected_channels: ["c2".to_owned()].into(),
        listed_channels: ["c1".to_owned(), "c2".to_owned()].into(),
        ..ContentScope::default()
    };
    let kept = super::workspace::grant_labels(&labels, Some(&public));
    assert_eq!(
        kept["sources"],
        json!([{"channel_id": "c1", "label": "#general"}])
    );
    assert!(!kept.to_string().contains("patients"), "{kept}");
    let protected_destination = ContentScope {
        protected_channels: ["c1".to_owned()].into(),
        ..public
    };
    assert_eq!(
        super::workspace::grant_labels(&labels, Some(&protected_destination)),
        Value::Null
    );
}

fn listed_workspace(name: &str, version: &str, binary_current: bool) -> SetupWorkspace {
    use biorouter::crew::{SetupThisComputer, SetupWorkspaceRole, SetupWorkspaceState};
    SetupWorkspace {
        workspace_id: format!("{name}-id"),
        name: Some(name.to_owned()),
        role: SetupWorkspaceRole::Host,
        host_uid: Some(1000),
        host_username: Some("alice".to_owned()),
        socket_path: None,
        workspace_key_fingerprint: Some("AAAA BBBB CCCC DDDD".to_owned()),
        mode: Some(ClusterMode::Private),
        institution_id: Some("ucsf".to_owned()),
        state: SetupWorkspaceState::Running,
        version: Some(version.to_owned()),
        binary_current: Some(binary_current),
        state_dir: Some("~/.local/share/biorouter-crew/lab".to_owned()),
        found_by: None,
        invitation: Some("brcrew1:fixture".to_owned()),
        error: None,
        others_connected: Some(0),
        saved_connection_id: None,
        this_computer: SetupThisComputer::NotSaved,
    }
}

/// A setup's card names the workspaces it will restart, and who is connected, even when the
/// listing it reads was taken before the setup installs this app's program: then every hosted
/// workspace running an older Crew is one it restarts, though the listing found each on the
/// program installed at the time.
#[test]
fn a_setup_card_names_what_it_restarts_after_installing() {
    use super::setup::{planned_restarts, RestartsAsked};
    let mut lab = listed_workspace("lab", "1.94.0", true);
    lab.others_connected = Some(3);
    let quiet = listed_workspace("quiet", "1.94.0", true);
    let mut unknown = listed_workspace("old-lab", "1.93.0", true);
    unknown.others_connected = None;
    let newer = listed_workspace("newer", "1.96.0", true);
    let listing = [lab, quiet, unknown, newer];

    let lines = planned_restarts(Some(&listing), Some("1.95.0"), &RestartsAsked::default());
    assert_eq!(
        lines,
        [
            "It leaves lab running the older Crew: 3 other people are connected.",
            "It restarts quiet, which nobody else is connected to.",
            "It leaves old-lab running the older Crew: other people may be connected.",
        ],
        "{lines:?}"
    );
    let forced = planned_restarts(
        Some(&listing),
        Some("1.95.0"),
        &RestartsAsked {
            all: Some(true),
            ..RestartsAsked::default()
        },
    );
    assert!(
        forced[0].starts_with("It restarts lab: 3 other people are connected"),
        "{forced:?}"
    );
    assert_eq!(
        forced[2],
        "It restarts old-lab: other people may be connected, and their running agent commands will stop.",
        "{forced:?}"
    );
    // Who is connected is said in the CLI's and the desktop's words: a count of other people,
    // or that other people may be connected.
    for line in lines.iter().chain(&forced) {
        assert!(!line.contains("can't say"), "{line}");
    }
    // Nothing installed: only what the listing found on an older program.
    assert!(planned_restarts(Some(&listing), None, &RestartsAsked::default()).is_empty());
    for line in lines.iter().chain(&forced) {
        assert!(!line.contains(['\u{2014}', '\u{2013}']), "{line}");
    }
}

/// `restart_workspace_ids` is the person's consent for exactly the workspaces it names: the
/// card says each named one restarts even with others connected, while one not named is left
/// running, and with `restart_workspaces` false only the named ones restart. A workspace kept
/// outside Crew's own folder is never said to restart, as setup never restarts it.
#[test]
fn a_setup_card_restarts_the_workspaces_the_person_named() {
    use super::setup::{planned_restarts, RestartsAsked};
    let mut lab = listed_workspace("lab", "1.94.0", false);
    lab.others_connected = Some(3);
    let mut busy = listed_workspace("busy", "1.94.0", false);
    busy.others_connected = Some(2);
    let mut elsewhere = listed_workspace("elsewhere", "1.94.0", false);
    elsewhere.others_connected = Some(0);
    elsewhere.state_dir = None;
    let listing = [lab, busy, elsewhere];
    let named = ["LAB-ID".to_owned()];

    let lines = planned_restarts(
        Some(&listing),
        None,
        &RestartsAsked {
            named: &named,
            ..RestartsAsked::default()
        },
    );
    assert_eq!(
        lines,
        [
            "It restarts lab: 3 other people are connected, and their running agent commands will stop.",
            "It leaves busy running the older Crew: 2 other people are connected.",
        ],
        "{lines:?}"
    );
    let only_named = planned_restarts(
        Some(&listing),
        None,
        &RestartsAsked {
            all: Some(false),
            named: &named,
            ..RestartsAsked::default()
        },
    );
    assert_eq!(
        only_named,
        [
            "It restarts lab: 3 other people are connected, and their running agent commands will stop.",
            "It restarts no other workspace; any other running an older Crew is only reported.",
        ],
        "{only_named:?}"
    );
    let none = planned_restarts(
        Some(&listing),
        None,
        &RestartsAsked {
            all: Some(false),
            ..RestartsAsked::default()
        },
    );
    assert_eq!(
        none,
        ["It restarts no workspace; any running an older Crew are only reported."]
    );
}

/// A start ID is said by the name of the workspace the setup would start: one the account hosts
/// with that ID. Another account's entry presenting the same ID and a name of its choosing is
/// never what the card names, and when the account's own entries for the ID are two workspaces
/// (their host UID or key fingerprint differ), the card says the ID rather than pick a name.
#[test]
fn a_start_is_named_by_the_workspace_it_starts_not_by_its_id_alone() {
    use super::setup::{planned_restarts, RestartsAsked};
    use biorouter::crew::{SetupWorkspaceRole, SetupWorkspaceState};
    let id = "3f2a9c1e-77b0-4d4e-8a11-0000000d00aa".to_owned();
    let stopped = |name: &str, role: SetupWorkspaceRole, fingerprint: &str| {
        let mut workspace = listed_workspace(name, "1.95.0", true);
        workspace.workspace_id = id.clone();
        workspace.role = role;
        workspace.state = SetupWorkspaceState::Stopped;
        workspace.binary_current = None;
        workspace.workspace_key_fingerprint = Some(fingerprint.to_owned());
        workspace
    };
    let start = [id.clone()];
    let asked = RestartsAsked {
        start: &start,
        ..RestartsAsked::default()
    };
    let copy = stopped("payroll", SetupWorkspaceRole::Member, "EEEE EEEE EEEE EEEE");
    let ours = stopped("lab", SetupWorkspaceRole::Host, "AAAA BBBB CCCC DDDD");
    // The copy listed first: an ID-only lookup named it.
    let listing = [copy.clone(), ours.clone()];
    assert_eq!(
        planned_restarts(Some(&listing), None, &asked),
        ["It starts lab."]
    );
    let only_the_copy = [copy];
    assert_eq!(
        planned_restarts(Some(&only_the_copy), None, &asked),
        [format!("It starts the workspace {}.", start[0])]
    );
    let mut twin = stopped("lab-old", SetupWorkspaceRole::Host, "1111 2222 3333 4444");
    twin.host_uid = Some(1000);
    let two_of_ours = [ours.clone(), twin];
    assert_eq!(
        planned_restarts(Some(&two_of_ours), None, &asked),
        [format!("It starts the workspace {}.", start[0])]
    );
    // The same workspace listed twice is still one.
    let listed_twice = [ours.clone(), ours];
    assert_eq!(
        planned_restarts(Some(&listed_twice), None, &asked),
        ["It starts lab."]
    );
}

fn saved(name: &str, ssh_target: &str) -> Connection {
    serde_json::from_value(json!({
        "id": format!("{name}-id"), "name": name, "ssh_target": ssh_target, "port": null,
        "identity_file": null, "proxy_jump": null, "socket_path": "/tmp/crew.sock",
        "owner_uid": 1000, "workspace_id": "lab-id", "workspace_public_key": "00",
        "cluster_connection_id": "cluster", "mode": "private", "policy_epoch": 1,
        "status": "connected", "last_error": null, "device_id": "11", "public_key": "22",
    }))
    .expect("a saved connection")
}

#[test]
fn a_direct_crew_request_pins_the_account_workspace_and_message() {
    use super::direct_request::{
        bind_saved_intent, connect_intent, resolved_send_intent, send_intent,
    };
    use biorouter::permission::direct_request::Intent;

    let mut original = saved("lab", "alice@leo");
    original.workspace_public_key =
        "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a".into();
    let channel = "96a79cfc-578d-4f5a-b032-3b533453fc7c";
    let send = |channel: &str| Intent::Send {
        connection: "lab".to_owned(),
        channel: channel.to_owned(),
        text: " ready ".to_owned(),
    };
    let bound = bind_saved_intent(send(channel), std::slice::from_ref(&original));
    assert!(bound.is_some());
    assert!(bound == send_intent(&original, channel, " ready "));
    assert!(bound != send_intent(&original, channel, "ready"));
    assert!(bound != send_intent(&original, "ed02edec-e0da-4b35-a38f-a5dd1f1f11a8", " ready "));
    let named = bind_saved_intent(send("general"), std::slice::from_ref(&original));
    assert!(named.is_some());
    let mut snapshot = json!({
        "workspace": {"id": original.workspace_id, "mode":"private"},
        "channels": [{"id": channel, "name": "general", "classification":"restricted"}],
        "totals": {"channels": 1},
    });
    assert!(named == resolved_send_intent(&original, &snapshot, "#general", channel, " ready "));
    assert!(resolved_send_intent(&original, &snapshot, "#General", channel, " ready ").is_none());
    snapshot["channels"].as_array_mut().unwrap().push(json!({
        "id": "ed02edec-e0da-4b35-a38f-a5dd1f1f11a8",
        "name": "general",
    }));
    snapshot["totals"]["channels"] = json!(2);
    assert!(resolved_send_intent(&original, &snapshot, "#general", channel, " ready ").is_none());

    let mut changed = original.clone();
    changed.status = "disconnected".to_owned();
    changed.last_error = Some("connection dropped".to_owned());
    assert!(connect_intent(&original) == connect_intent(&changed));
    changed.ssh_target = "bob@leo".to_owned();
    assert!(connect_intent(&original) != connect_intent(&changed));
    assert!(bound != send_intent(&changed, channel, " ready "));
    changed.name = original.name.clone();
    changed.id = "other-id".to_owned();
    assert!(bind_saved_intent(send(channel), &[original, changed]).is_none());
}

#[test]
fn a_direct_crew_request_needs_a_listed_channel_and_known_privacy() {
    use super::direct_request::resolved_send_intent;

    let mut connection = saved("lab", "alice@leo");
    connection.workspace_public_key =
        "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a".into();
    let channel = "96a79cfc-578d-4f5a-b032-3b533453fc7c";
    let hidden = "ed02edec-e0da-4b35-a38f-a5dd1f1f11a8";
    let mut snapshot = json!({
        "workspace": {"id": connection.workspace_id, "mode": "private"},
        "channels": [{"id": channel, "name": "general", "classification": "restricted"}],
        "totals": {"channels": 2},
    });
    let direct = |view: &Value, typed, resolved| {
        resolved_send_intent(&connection, view, typed, resolved, "ready").is_some()
    };
    // A UUID can resolve even when the workspace only lists its first page of channels.
    assert!(!direct(&snapshot, hidden, hidden));
    assert!(direct(&snapshot, channel, channel));
    assert!(!direct(&snapshot, "#general", channel));

    snapshot["totals"]["channels"] = json!(1);
    assert!(direct(&snapshot, "#general", channel));
    for selector in [channel, "#general"] {
        for unknown in [Value::Null, json!("unknown")] {
            let mut missing_mode = snapshot.clone();
            missing_mode["workspace"]["mode"] = unknown.clone();
            assert!(!direct(&missing_mode, selector, channel));
            let mut unclassified = snapshot.clone();
            unclassified["channels"][0]["classification"] = unknown;
            assert!(!direct(&unclassified, selector, channel));
        }
    }

    let mut conflicting = snapshot["channels"][0].clone();
    conflicting["name"] = json!("elsewhere");
    conflicting["classification"] = json!("public_safe");
    snapshot["channels"]
        .as_array_mut()
        .unwrap()
        .push(conflicting);
    snapshot["totals"]["channels"] = json!(2);
    assert!(!direct(&snapshot, channel, channel));
    assert!(!direct(&snapshot, "#general", channel));
}

#[test]
fn an_unnamed_direct_crew_request_needs_exactly_one_verified_saved_connection() {
    use super::direct_request::{bind_saved_intent, connect_intent, send_intent};
    use biorouter::permission::direct_request::Intent;

    let unverified = saved("lab", "alice@leo");
    let mut verified = unverified.clone();
    verified.workspace_public_key =
        "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a".into();
    let mut other = verified.clone();
    other.name = "other".to_owned();
    other.id = "other-id".to_owned();

    let connection = connect_intent(&verified).expect("verified saved connection");
    let send = send_intent(&verified, "general", "ready").expect("verified saved connection");
    for (text, expected) in [
        ("launch Crew", connection),
        ("send “ready” to #general on Crew", send),
    ] {
        let parsed = Intent::parse(text).expect("explicit request without a connection name");
        assert!(bind_saved_intent(parsed.clone(), &[]).is_none());
        assert!(bind_saved_intent(parsed.clone(), std::slice::from_ref(&unverified)).is_none());
        assert!(bind_saved_intent(parsed.clone(), &[verified.clone(), other.clone()]).is_none());
        assert!(bind_saved_intent(parsed, std::slice::from_ref(&verified)) == Some(expected));
    }
}

/// Opening a workspace this computer already saved under another login says so on its card
/// and names that connection, rather than naming the checked login and its role.
#[test]
fn an_open_through_another_login_s_connection_says_so() {
    use super::setup::open_card;
    let entry = listed_workspace("lab", "1.95.0", true);
    let fresh = open_card(&entry, "wanjun@leo", None, None);
    assert!(fresh
        .lines
        .iter()
        .any(|line| line == "You join it as its host."));

    let other = saved("lab-gb", "gbellucci@leo");
    let reused = open_card(&entry, "wanjun@leo", Some("full"), Some(&other));
    assert!(
        reused.lines.iter().any(|line| line
            == "It uses the connection already saved on this computer as lab-gb, which signs in as gbellucci@leo, not wanjun@leo."),
        "{:?}",
        reused.lines
    );
    assert!(
        !reused
            .lines
            .iter()
            .any(|line| line.starts_with("You join it as")),
        "{:?}",
        reused.lines
    );
    assert_eq!(reused.payload["connection"], "lab-gb");
    assert!(
        reused
            .lines
            .iter()
            .any(|line| line.starts_with("Agents get full access")
                && line.contains("on gbellucci@leo")),
        "agent access is set on the connection the open uses: {:?}",
        reused.lines
    );

    let same = saved("lab", "wanjun@leo");
    let kept = open_card(&entry, "wanjun@leo", None, Some(&same));
    assert!(kept
        .lines
        .iter()
        .any(|line| line == "It uses the connection already saved for it on this computer."));
    assert!(kept
        .lines
        .iter()
        .any(|line| line == "You join it as its host."));
}

/// The sentence a full-access card adds for a host, in the words the CLI and the desktop use for
/// one (W2).
const HOSTING_LAB: &str = "You host lab from this account, so your agent can also read the workspace's own files on the server, including channels you're not in. It can also act as the host of lab.";

/// What every full-access card says (W1), word for word as the CLI and the desktop say it.
const FULL_ACCESS_IS_YOU: &str = "Crew treats anything running as your account as you, so your agent can also add a computer to your account and post in Crew as you, with no agent mark.";

/// Every full-access card says W1 in the CLI's and the desktop's exact words, after what full
/// access lets agents do, and the host's sentence (W2) right after it on the host's account.
#[test]
fn full_access_is_said_in_the_words_every_surface_uses() {
    use super::setup::open_card;
    assert_eq!(super::setup::FULL_ACCESS_IS_YOU, FULL_ACCESS_IS_YOU);
    let hosted = listed_workspace("lab", "1.95.0", true);
    let card = open_card(&hosted, "alice@leo", Some("full"), None);
    let at = card
        .lines
        .iter()
        .position(|line| line.starts_with("Agents get full access"))
        .expect("an access line");
    assert_eq!(
        card.lines[at],
        format!("Agents get full access: they can run any command as you on alice@leo, read and change any file your account can, and use the network. {FULL_ACCESS_IS_YOU}")
    );
    assert_eq!(
        card.lines.get(at + 1).map(String::as_str),
        Some(HOSTING_LAB)
    );
    for line in &card.lines {
        assert!(!line.contains(['\u{2014}', '\u{2013}']), "{line}");
    }
}

/// Whether the account hosts a saved connection's workspace is asked of the person's own
/// snapshot for at most [`HOST_LOOKUP_WAIT`](super::setup::HOST_LOOKUP_WAIT), the CLI's
/// listing wait, so a wedged workspace can't hold the card back. One that doesn't answer in
/// time, fails or can't say adds no host sentence: the card says W1 alone, claiming neither.
#[tokio::test]
async fn the_host_s_sentence_waits_only_so_long_for_the_snapshot() {
    use super::setup::{hosting_within, HOST_LOOKUP_WAIT};
    use std::time::{Duration, Instant};
    assert!(HOST_LOOKUP_WAIT <= Duration::from_secs(10));
    let host = json!({
        "actor": {"id": "p-alice"},
        "workspace": {"host_principal_id": "p-alice"},
    });
    let member = json!({
        "actor": {"id": "p-bob"},
        "workspace": {"host_principal_id": "p-alice"},
    });
    let wait = Duration::from_millis(50);
    let ready = |snapshot: Value| async move { Ok::<Value, anyhow::Error>(snapshot) };
    assert_eq!(
        hosting_within(wait, ready(host.clone()), Some("full"), "lab")
            .await
            .as_deref(),
        Some(HOSTING_LAB)
    );
    assert_eq!(
        hosting_within(wait, ready(host.clone()), Some("folder"), "lab").await,
        None
    );
    assert_eq!(
        hosting_within(wait, ready(member), Some("full"), "lab").await,
        None
    );
    assert_eq!(
        hosting_within(wait, ready(json!({})), Some("full"), "lab").await,
        None
    );
    let failed = async { Err::<Value, _>(anyhow::anyhow!("the workspace refused")) };
    assert_eq!(
        hosting_within(wait, failed, Some("full"), "lab").await,
        None
    );
    // A workspace that never answers: the card goes on at the wait, without the sentence.
    let started = Instant::now();
    let wedged = std::future::pending::<Result<Value>>();
    assert_eq!(
        hosting_within(wait, wedged, Some("full"), "lab").await,
        None
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    // One slower than the wait is not waited for either, though it would say host.
    let slow = async move {
        tokio::time::sleep(Duration::from_secs(30)).await;
        Ok::<Value, anyhow::Error>(host)
    };
    let started = Instant::now();
    assert_eq!(hosting_within(wait, slow, Some("full"), "lab").await, None);
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// A task given full server access runs as the account, so its card says W1 after what the
/// task can do there, and W2 when the account hosts the workspace. A task with a work folder or
/// none says neither.
#[test]
fn a_task_with_full_access_says_what_full_access_is() {
    use super::tasks::access_lines;
    let mut connection = saved("lab", "alice@leo");
    connection.remote_root = Some("/home/you/crew-work/lab".into());
    connection.remote_access = biorouter::crew::RemoteAccess::Full;
    let full = format!("With a private model it can run any command as you on leo, and read and change any file your account can. {FULL_ACCESS_IS_YOU}");
    assert_eq!(
        access_lines(&connection, "leo", "lab", true),
        [full.clone(), HOSTING_LAB.to_owned()]
    );
    assert_eq!(access_lines(&connection, "leo", "lab", false), [full]);

    connection.remote_access = biorouter::crew::RemoteAccess::Folder;
    assert_eq!(
        access_lines(&connection, "leo", "lab", true),
        ["With a private model it can run commands in its work folder on leo, confined to that folder."]
    );
    connection.remote_root = None;
    assert_eq!(
        access_lines(&connection, "leo", "lab", true),
        ["It can't work on leo."]
    );
}

/// What `describe` says is chat text, so a person's machine is a "computer" in it (C1). Only
/// the protocol's own names keep "device": a device code or key, and the parameter and action
/// names a call uses (`this_device`, `profile_devices`).
#[test]
fn the_catalog_says_computer_not_device() {
    let words = |text: &str| -> Vec<String> {
        text.split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    for action in ACTIONS {
        let texts = std::iter::once(action.summary).chain(action.params.iter().map(|p| p.about));
        for text in texts {
            let said = words(text);
            for (at, word) in said.iter().enumerate() {
                if word == "device" || word == "devices" {
                    let next = said.get(at + 1).map(String::as_str);
                    assert!(
                        matches!(next, Some("code" | "codes" | "key" | "keys" | "id")),
                        "{}: {text}",
                        action.name
                    );
                }
            }
        }
    }
}

/// A Crew too old to list the workspaces says so with the command line's command; a chat is told
/// its own action instead, in the note and in the stage that repeats it. The code stays, and a
/// note that names no command is left as the daemon wrote it.
#[test]
fn a_crew_too_old_to_list_names_the_chat_s_action() {
    use biorouter::crew::{
        SetupIntent, SetupServer, SetupStage, SetupStageName, SetupStageState,
        SetupWorkspacesUnlisted,
    };
    let cli = "Crew 1.93.0 in your account on leo.ucsf.edu is too old to list workspaces. Update it with biorouter crew setup --server wanjun@leo.ucsf.edu.";
    let status = |note: &str, unlisted| SetupStatus {
        job_id: "job-1".into(),
        intent: SetupIntent::Check,
        state: SetupState::Finished,
        stage: SetupStageName::Done,
        stages: vec![SetupStage {
            name: SetupStageName::Workspaces,
            state: SetupStageState::Skipped,
            detail: Some(note.to_owned()),
        }],
        server: SetupServer {
            login: "wanjun@leo.ucsf.edu".into(),
            ..SetupServer::default()
        },
        installed: None,
        artifact: None,
        workspaces: Vec::new(),
        workspaces_scan: None,
        workspaces_note: Some(note.to_owned()),
        workspaces_unlisted: Some(unlisted),
        outcome: None,
        error: None,
    };
    let chat = format!(
        "Crew 1.93.0 in your account on leo.ucsf.edu is too old to list workspaces. {}",
        super::UPDATE_TO_LIST
    );
    assert_eq!(
        super::UPDATE_TO_LIST,
        "Update it with crew__change action setup, which then lists them."
    );
    let answer = job_answer(&status(cli, SetupWorkspacesUnlisted::TooOld), false);
    assert_eq!(answer["workspaces_note"], chat.as_str());
    assert_eq!(answer["stages"][0]["detail"], chat.as_str());
    assert_eq!(answer["workspaces_unlisted"], "too_old");
    assert!(!answer.to_string().contains("biorouter crew"), "{answer}");

    // Nothing to update to: the daemon says only why, and that is kept.
    let said = "Crew 1.99.0 in your account on leo.ucsf.edu is too old to list workspaces.";
    let kept = job_answer(&status(said, SetupWorkspacesUnlisted::TooOld), false);
    assert_eq!(kept["workspaces_note"], said);
    // Another reason is the daemon's own words.
    let missing = "Crew isn't installed in your account on leo.ucsf.edu, so Biorouter can't look for workspaces there.";
    let other = job_answer(
        &status(missing, SetupWorkspacesUnlisted::NotInstalled),
        false,
    );
    assert_eq!(other["workspaces_note"], missing);
}

/// Full access for the account that hosts the workspace is host authority: anything running as
/// the account is the host. An open's card says so after its access line, whoever's
/// connection it joins through, and only then: never for a member, nor for less than full
/// access.
#[test]
fn full_access_on_a_hosted_workspace_says_agents_can_act_as_its_host() {
    use super::setup::{hosting_line, open_card};
    use biorouter::crew::SetupWorkspaceRole;
    assert_eq!(
        hosting_line(Some("full"), "lab").as_deref(),
        Some(HOSTING_LAB)
    );
    assert_eq!(hosting_line(Some("folder"), "lab"), None);
    assert_eq!(hosting_line(None, "lab"), None);

    let hosted = listed_workspace("lab", "1.95.0", true);
    let full = open_card(&hosted, "alice@leo", Some("full"), None);
    let at = full
        .lines
        .iter()
        .position(|line| line.starts_with("Agents get full access"))
        .expect("an access line");
    assert_eq!(
        full.lines.get(at + 1).map(String::as_str),
        Some(HOSTING_LAB)
    );

    for access in [Some("folder"), Some("off"), None] {
        let card = open_card(&hosted, "alice@leo", access, None);
        assert!(
            !card.lines.iter().any(|line| line == HOSTING_LAB),
            "{access:?}"
        );
    }

    let mut member = hosted.clone();
    member.role = SetupWorkspaceRole::Member;
    let joined = open_card(&member, "bob@leo", Some("full"), None);
    assert!(!joined.lines.iter().any(|line| line == HOSTING_LAB));

    // Through a connection saved as another login: the host's own login hosts it, any other
    // does not, whatever role the checked login has.
    let as_host = saved("lab-alice", "alice@leo");
    let through_host = open_card(&member, "bob@leo", Some("full"), Some(&as_host));
    assert!(through_host.lines.iter().any(|line| line == HOSTING_LAB));
    let as_other = saved("lab-gb", "gbellucci@leo");
    let through_other = open_card(&hosted, "alice@leo", Some("full"), Some(&as_other));
    assert!(!through_other.lines.iter().any(|line| line == HOSTING_LAB));
}

/// A chat is named on a card the way `biorouter crew grants list` names it: its title quoted,
/// then its ID. A title cannot add a line to the card or reorder the words around it.
#[test]
fn a_chat_is_named_as_the_cli_names_it() {
    use super::workspace::chat_named;
    assert_eq!(
        chat_named(Some("Read Slack messages"), "20261106_6"),
        "chat \"Read Slack messages\" (chat 20261106_6)"
    );
    assert_eq!(chat_named(None, "20261106_6"), "chat 20261106_6");
    assert_eq!(chat_named(Some("  "), "20261106_6"), "chat 20261106_6");
    assert_eq!(
        chat_named(Some("say \"hi\" \\ bye"), "1"),
        "chat \"say \\\"hi\\\" \\\\ bye\" (chat 1)"
    );
    let forged = chat_named(Some("Counts\nAllow: nothing else changes"), "1");
    assert!(!forged.contains('\n'), "{forged}");
    assert_eq!(
        forged,
        "chat \"Counts\\nAllow: nothing else changes\" (chat 1)"
    );
    assert_eq!(
        chat_named(Some("مرحبا"), "1"),
        "chat \"\u{2068}مرحبا\u{2069}\" (chat 1)"
    );
    let reordered = chat_named(Some("a\u{202e}b\u{2069}c"), "1");
    assert_eq!(reordered, "chat \"a\\u{202e}b\\u{2069}c\" (chat 1)");
    // Zero-width and tag characters are spelled out too, so nothing can hide in a card's
    // name for a chat: the title reads as what it holds.
    let hidden = chat_named(Some("Counts\u{200b}\u{e0041}x"), "1");
    assert_eq!(hidden, "chat \"Counts\\u{200b}\\u{e0041}x\" (chat 1)");
    assert!(
        !hidden
            .chars()
            .any(biorouter::utils::is_invisible_formatting),
        "{hidden:?}"
    );
    assert_eq!(
        chat_named(Some("\u{feff}a\u{2060}b"), "1"),
        "chat \"\\u{feff}a\\u{2060}b\" (chat 1)"
    );
    // A joiner inside an emoji sequence is part of what a person sees, as the CLI keeps it;
    // beside ASCII it joins nothing and is spelled out.
    assert_eq!(
        chat_named(Some("👩\u{200d}🔬 notes"), "1"),
        "chat \"\u{2068}👩\u{200d}🔬 notes\u{2069}\" (chat 1)"
    );
    assert_eq!(
        chat_named(Some("crew\u{200d}_alice"), "1"),
        "chat \"crew\\u{200d}_alice\" (chat 1)"
    );
}

/// The desktop's account copy deck, where the canonical words of Keys live.
fn account_copy_deck() -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../ui/desktop/src/components/crew/account/copy.ts");
    std::fs::read_to_string(&path).expect("the desktop's account copy deck")
}

/// The card for removing a computer warns first in the desktop's words for it (AO-5), byte for
/// byte. Reading the desktop's copy deck is the only place both halves are visible at once.
#[test]
fn removing_a_computer_warns_in_the_desktop_s_words() {
    use super::workspace::SSH_ACCESS_FIRST;
    assert!(
        account_copy_deck().contains(&format!("sshWarning:\n    '{SSH_ACCESS_FIRST}',")),
        "{SSH_ACCESS_FIRST}"
    );
    assert!(!SSH_ACCESS_FIRST.contains(['\u{2014}', '\u{2013}']));
}

/// Removing this computer says what follows in the desktop's words (`deviceCopy.thisFollows`)
/// up to its button, which a chat cannot press: the way back is named both as the chat's
/// `rejoin` and as the desktop's button for it (`rejoinCopy.action`).
#[test]
fn removing_this_computer_says_what_follows_as_the_desktop_does() {
    use super::workspace::THIS_COMPUTER_STOPS;
    let deck = account_copy_deck();
    let follows =
        "This computer stops reaching the workspace until you choose Add this computer again.";
    assert!(
        deck.contains(&format!("thisFollows:\n    '{follows}',")),
        "{follows}"
    );
    let (shared, button) = follows.split_once("choose ").unwrap();
    assert!(
        THIS_COMPUTER_STOPS.starts_with(shared),
        "{THIS_COMPUTER_STOPS}"
    );
    let button = button.trim_end_matches('.');
    assert!(deck.contains(&format!("action: '{button}',")), "{button}");
    assert!(
        THIS_COMPUTER_STOPS.contains(&format!("choose {button} in Crew")),
        "{THIS_COMPUTER_STOPS}"
    );
    assert!(THIS_COMPUTER_STOPS.contains("rejoin"));
    assert!(catalog::find(PersonTool::Change, "rejoin").is_some());
    assert!(!THIS_COMPUTER_STOPS.contains(['\u{2014}', '\u{2013}']));
}

/// `profile_devices` says how each computer was added in the CLI's and the desktop's words,
/// never the raw code: a value this build does not know is left out. Everything else about a
/// computer is kept as the workspace listed it.
#[test]
fn profile_devices_words_how_each_computer_was_added() {
    use super::workspace::worded_devices;
    let listed = json!([
        {"fingerprint": "AAAA AAAA AAAA AAAA", "added_via": "account", "added_at": 5, "this_device": true},
        {"fingerprint": "BBBB BBBB BBBB BBBB", "added_via": "bootstrap", "added_at": 1},
        {"fingerprint": "CCCC CCCC CCCC CCCC", "added_via": "token"},
        {"fingerprint": "DDDD DDDD DDDD DDDD", "added_via": "invitation_code"},
        {"fingerprint": "EEEE EEEE EEEE EEEE", "added_via": "something_new"},
        {"fingerprint": "FFFF FFFF FFFF FFFF", "added_via": null, "added_at": null},
    ]);
    assert_eq!(
        worded_devices(&listed),
        json!([
            {"fingerprint": "AAAA AAAA AAAA AAAA", "added_via": "by signing in to the server", "added_at": 5, "this_device": true},
            {"fingerprint": "BBBB BBBB BBBB BBBB", "added_via": "when the workspace was created", "added_at": 1},
            {"fingerprint": "CCCC CCCC CCCC CCCC", "added_via": "with an invitation token"},
            {"fingerprint": "DDDD DDDD DDDD DDDD", "added_via": "with an invitation"},
            {"fingerprint": "EEEE EEEE EEEE EEEE"},
            {"fingerprint": "FFFF FFFF FFFF FFFF", "added_at": null},
        ])
    );
    // What is not a list, as an older server's snapshot without devices, is kept as it is.
    assert_eq!(worded_devices(&Value::Null), Value::Null);
    let deck = account_copy_deck();
    for device in worded_devices(&listed).as_array().unwrap() {
        if let Some(words) = device["added_via"].as_str() {
            assert!(deck.contains(&format!(": '{words}',")), "{words}");
        }
    }
}
