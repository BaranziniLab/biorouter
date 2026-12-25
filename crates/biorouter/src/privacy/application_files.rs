//! Who wrote the files of an application from before public conversations had their own.

use anyhow::Result;
use biorouter_mcp::agent_drafter::{folders, store::slugify, store::Manifest};
use futures::future::BoxFuture;
use rmcp::model::{CallToolRequestParams, CallToolResult};

use super::next_turn::says_it_is_of;
use crate::agents::tool_errors::{classify, ToolErrorKind};
use crate::conversation::message::MessageContent;
use crate::mcp_utils::ToolResult;
use crate::session::{Session, SessionManager};

/// The tools of an application's own chats that write files. Biorouter gives them to no other chat.
const OF_ITS_CHATS: [&str; 3] = ["files_write", "compute_run", "compute_python"];
/// The tools that write wherever a call says. An application can have them for its chats, and the
/// desktop gives them to any chat it opens. Biorouter 1.90 and earlier had `automation_script`.
const OF_THE_COMPUTER: [&str; 3] = ["shell", "automation_script", "text_editor"];
/// The tools of every chat that write files of an application they name.
const OF_EVERY_CHAT: [&str; 2] = ["update_app", "create_app"];

/// Whether a private chat of the store holds a call that can have written one of the
/// application's files ([`folders`]). Not only its own chats are asked: any chat could change any
/// application, a sub-agent or a scheduled one too.
pub(crate) fn may_be_private(app: Manifest) -> BoxFuture<'static, Result<bool>> {
    Box::pin(async move { a_private_chat_wrote(&SessionManager::instance(), &app).await })
}

async fn a_private_chat_wrote(sessions: &SessionManager, app: &Manifest) -> Result<bool> {
    let tools = [&OF_ITS_CHATS[..], &OF_EVERY_CHAT[..]].concat();
    let chats = sessions
        .private_chats_with_words(&tools, &app.id, app.session_id.as_deref())
        .await?;
    for id in chats {
        if wrote_a_file(&sessions.get_session(&id, true).await?, app) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn wrote_a_file(chat: &Session, app: &Manifest) -> bool {
    let says = says_it_is_of(chat, app);
    // One that has the tools of an application and does not say whose it is can be of any.
    let (says_so, can_be) = (says == Some(true), says != Some(false));
    let built_it = app.session_id.as_deref() == Some(chat.id.as_str());
    let contents = || {
        let messages = chat.conversation.iter().flat_map(|c| c.messages());
        messages.flat_map(|message| &message.content)
    };
    contents().any(|content| {
        let MessageContent::ToolRequest(request) = content else {
            return false;
        };
        let Ok(call) = &request.tool_call else {
            return false;
        };
        let can_write = (can_be && uses(call, &OF_ITS_CHATS))
            // These tools worked in the folder Biorouter had been started in. It can be the one
            // with the files, and no row says where it was at a call.
            || (says_so && uses(call, &OF_THE_COMPUTER))
            || ((says_so || built_it) && names_the_folder(call))
            || (built_it && uses(call, &OF_THE_COMPUTER) && says_the_word(call))
            || names_the_files_of(call, app)
            || changes_the_files_of(call, app);
        if !can_write {
            return false;
        }
        let mut answers = contents().filter_map(|content| match content {
            MessageContent::ToolResponse(answer) if answer.id == request.id => {
                Some(&answer.tool_result)
            }
            _ => None,
        });
        // A call without an answer may have run.
        let Some(first) = answers.next() else {
            return true;
        };
        !failed(call, first) || answers.any(|answer| !failed(call, answer))
    })
}

/// Whether `call` is one of `tools`, or a script with one of them in it.
fn uses(call: &CallToolRequestParams, tools: &[&str]) -> bool {
    tools.iter().any(|tool| call.name.ends_with(tool))
        || script(call).is_some_and(|script| tools.iter().any(|tool| script.contains(tool)))
}

fn script(call: &CallToolRequestParams) -> Option<String> {
    call.name.ends_with("execute_code").then(|| text_of(call))
}

fn text_of(call: &CallToolRequestParams) -> String {
    serde_json::to_string(&call.arguments).unwrap_or_default()
}

/// The chat that built the application may have written with a shell as well, and one of its own
/// chats with a tool of any extension.
fn names_the_folder(call: &CallToolRequestParams) -> bool {
    let text = text_of(call).to_lowercase();
    !call.name.ends_with("read_app")
        && ["workspace/", "workspace\\"]
            .iter()
            .any(|folder| text.contains(folder))
}

/// A command can go to the folder first, or be told to start there: `cd workspace && cp a b`.
fn says_the_word(call: &CallToolRequestParams) -> bool {
    text_of(call).to_lowercase().contains(folders::WORKSPACE)
}

/// Whether `call` names `app` and its folder. That is enough in every chat, because nothing else in
/// an ordinary one says which application it wrote to. A command can go to the one and then to the
/// other, so both are looked for anywhere in it. For another tool they have to be one path.
fn names_the_files_of(call: &CallToolRequestParams, app: &Manifest) -> bool {
    let (text, id) = (text_of(call).to_lowercase(), app.id.to_lowercase());
    let mut after = text
        .rmatch_indices(&id)
        .filter_map(|(at, _)| text.get(at + id.len()..));
    if uses(call, &OF_THE_COMPUTER) {
        // `notes-2` is another application than `notes`. What stands before the id is not asked: it
        // can be an option, `-Cnotes/workspace`.
        let goes_on = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
        return text.contains(folders::WORKSPACE) && after.any(|rest| !rest.starts_with(goes_on));
    }
    // The text is JSON, which writes a backslash as two, and a path in a script as four.
    let into_the_folder = |rest: &str| {
        let inside = rest.trim_start_matches(['/', '\\']);
        inside.len() < rest.len() && inside.starts_with(folders::WORKSPACE)
    };
    !call.name.ends_with("read_app") && after.any(into_the_folder)
}

/// Whether `call` changes files of `app` from outside. A script can compute the name of the
/// application, so one that writes into any counts.
fn changes_the_files_of(call: &CallToolRequestParams, app: &Manifest) -> bool {
    if let Some(script) = script(call) {
        let writes = OF_EVERY_CHAT.iter().any(|tool| script.contains(tool));
        return writes && script.to_lowercase().contains(folders::WORKSPACE);
    }
    let Some(arguments) = &call.arguments else {
        return false;
    };
    let text = |name: &str| arguments.get(name).and_then(|value| value.as_str());
    if call.name.ends_with("update_app") {
        text("id") == Some(app.id.as_str())
            && text("path").is_some_and(folders::is_one_of_the_files)
    } else if call.name.ends_with("create_app") {
        let files = arguments.get("files").and_then(|files| files.as_array());
        // The store adds a number to an id that is taken.
        let id = text("id").or_else(|| text("title")).map(slugify);
        id.is_some_and(|id| app.id.starts_with(&id))
            && files.into_iter().flatten().any(|file| {
                file["path"]
                    .as_str()
                    .is_some_and(folders::is_one_of_the_files)
            })
    } else {
        false
    }
}

/// Whether `answer` says that `call` wrote nothing: the chat did not have the tool, or a tool that
/// writes in one step refused the call. A command may have written before it failed.
fn failed(call: &CallToolRequestParams, answer: &ToolResult<CallToolResult>) -> bool {
    let Some(error) = classify(answer) else {
        return false;
    };
    let in_one_step = call.name.ends_with("files_write")
        || OF_EVERY_CHAT.iter().any(|tool| call.name.ends_with(tool));
    error
        .message
        .contains(&format!("Tool '{}' not found", call.name))
        || (in_one_step
            && matches!(
                error.kind,
                ToolErrorKind::InvalidArgs | ToolErrorKind::PermissionDenied
            ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::message::Message;
    use crate::privacy::next_turn::APPLICATION_MARK;
    use crate::privacy::SessionClassification;
    use crate::session::SessionType;
    use rmcp::model::{Content, ErrorCode, ErrorData};
    use serde_json::{json, Value};

    type Answer = ToolResult<CallToolResult>;

    const FILES_WRITE: &str = "files__files_write";
    const UPDATE: &str = "agent_drafter__update_app";
    const CREATE: &str = "agent_drafter__create_app";
    const SCRIPT: &str = "code_execution__execute_code";

    /// The daemon's name for a chat of the application `loader`.
    const OF_THE_APP: &str = "app:loader";
    const ANOTHER: &str = "Reading the intake notes";

    fn done() -> Option<Answer> {
        Some(Ok(CallToolResult::success(vec![Content::text("done")])))
    }

    fn failed(code: ErrorCode, why: String) -> Option<Answer> {
        Some(Err(ErrorData::new(code, why, None)))
    }

    fn missing(tool: &str) -> Option<Answer> {
        let why = format!("Tool '{tool}' not found");
        failed(ErrorCode::RESOURCE_NOT_FOUND, why)
    }

    /// A file of `loader`, as `update_app` writes one.
    fn a_row(id: &str, path: &str) -> Value {
        json!({ "id": id, "path": path, "content": "bed nine" })
    }

    /// One chat of a new store, with one call in it.
    struct Chat {
        kind: SessionType,
        name: &'static str,
        /// What the daemon found it by again, and the `app_uid` of `loader`.
        key: Option<String>,
        uid: Option<&'static str>,
        mark: Option<&'static str>,
        private: bool,
        built_it: bool,
        call: (&'static str, Value),
        answer: Option<Answer>,
    }

    impl Chat {
        fn with(name: &'static str, tool: &'static str, arguments: Value) -> Self {
            Self {
                kind: SessionType::User,
                name,
                key: None,
                uid: None,
                mark: None,
                private: true,
                built_it: false,
                call: (tool, arguments),
                answer: done(),
            }
        }

        fn building(tool: &'static str, arguments: Value) -> Self {
            Self {
                built_it: true,
                ..Self::with(ANOTHER, tool, arguments)
            }
        }

        fn answered(self, answer: Option<Answer>) -> Self {
            Self { answer, ..self }
        }

        /// Whether the public conversations of `loader` begin without files because of this chat.
        async fn counts(self) -> bool {
            let root = tempfile::tempdir().unwrap();
            let sessions = SessionManager::new(root.path().to_path_buf());
            let dir = root.path().to_path_buf();
            let chat = match self.key {
                None => {
                    let chat = sessions.create_session(dir, self.name.to_string(), self.kind);
                    chat.await.unwrap().id
                }
                // The daemon names it, and a title takes the place of that name.
                Some(key) => {
                    let name = OF_THE_APP.to_string();
                    let chat = sessions.get_or_create_by_external_key(&key, dir, name, self.kind);
                    let chat = chat.await.unwrap().0.id;
                    let title = sessions.update(&chat).system_generated_name(self.name);
                    title.apply().await.unwrap();
                    chat
                }
            };
            if let Some(mark) = self.mark {
                let (key, version) = APPLICATION_MARK;
                let marked =
                    sessions.update_extension_state(&chat, key, version, |_| Ok(Value::from(mark)));
                marked.await.unwrap();
            }
            let (tool, arguments) = self.call;
            let call = CallToolRequestParams {
                name: tool.into(),
                arguments: arguments.as_object().cloned(),
                task: None,
                meta: None,
            };
            let asked = Message::assistant().with_tool_request("call", Ok(call));
            sessions.add_message(&chat, &asked).await.unwrap();
            if let Some(answer) = self.answer {
                let answered = Message::user().with_tool_response("call", answer);
                sessions.add_message(&chat, &answered).await.unwrap();
            }
            if self.private {
                let raised = sessions
                    .update(&chat)
                    .raise_privacy(SessionClassification::Private, "fixture");
                raised.apply().await.unwrap();
            }
            let app = serde_json::from_value(json!({
                "id": "loader", "title": "Loader", "kind": "agentic", "entry": "index.html",
                "session_id": self.built_it.then_some(chat), "app_uid": self.uid,
            }));
            a_private_chat_wrote(&sessions, &app.unwrap())
                .await
                .unwrap()
        }
    }

    #[tokio::test]
    async fn a_private_chat_of_the_application_counts() {
        let row = json!({ "path": "bed.csv", "content": "bed nine" });
        assert!(
            Chat::with(OF_THE_APP, FILES_WRITE, row.clone())
                .counts()
                .await
        );
        let run = json!({ "command": "cp bed.csv out/bed.csv" });
        assert!(
            Chat::with(OF_THE_APP, "compute__compute_run", run)
                .counts()
                .await
        );
        let script = json!({
            "code": "import { files_write } from \"files\"; files_write({ path, content });",
        });
        assert!(Chat::with(OF_THE_APP, SCRIPT, script).counts().await);

        let read = json!({ "path": "bed.csv" });
        assert!(
            !Chat::with(OF_THE_APP, "files__files_read", read)
                .counts()
                .await
        );
        assert!(
            !Chat::with("app:other", FILES_WRITE, row.clone())
                .counts()
                .await
        );
        let public = Chat {
            private: false,
            ..Chat::with(OF_THE_APP, FILES_WRITE, row)
        };
        assert!(!public.counts().await);
    }

    fn writes_a_row() -> [(&'static str, Value); 2] {
        let script = "import { files_write } from \"files\"; files_write({ path, content });";
        [
            (
                FILES_WRITE,
                json!({ "path": "bed.csv", "content": "bed nine" }),
            ),
            (SCRIPT, json!({ "code": script })),
        ]
    }

    /// Biorouter 1.96.0 and earlier wrote no mark, and a title took the place of the daemon's name.
    /// The key of the chat still says whose it is.
    #[tokio::test]
    async fn a_chat_from_before_the_mark_is_known_by_its_key() {
        const UID: &str = "0123456789abcdef0123456789abcdef";
        const EARLIER: &str = "fedcba9876543210fedcba9876543210";
        for (uid, key, of_the_app) in [
            (Some(UID), format!("app:loader:{UID}:c-1"), true),
            (Some(UID), format!("app:loader:{UID}:c-1:critic"), true),
            (None, "app:loader:c-1".to_string(), true),
            (None, "app:loader:c:1:x".to_string(), true),
            // Of one that was deleted. In doubt a private chat is one that wrote.
            (Some(UID), format!("app:loader:{EARLIER}:c-1"), true),
            (Some(UID), "app:loader:c-1".to_string(), true),
            (Some(UID), format!("app:loader-2:{UID}:c-1"), false),
            (None, "app:loader-2:c-1".to_string(), false),
            (None, "app:load:loader".to_string(), false),
        ] {
            for (tool, arguments) in writes_a_row() {
                let chat = Chat {
                    uid,
                    key: Some(key.clone()),
                    ..Chat::with(ANOTHER, tool, arguments)
                };
                assert_eq!(chat.counts().await, of_the_app, "{key} {tool}");
            }
        }
        let read = Chat {
            key: Some("app:loader:c-1".to_string()),
            ..Chat::with(ANOTHER, "files__files_read", json!({ "path": "bed.csv" }))
        };
        assert!(!read.counts().await);
    }

    /// Only the chats of applications have these tools. One that does not say whose it is, because
    /// it is a copy or its page sent no client id, can be of any.
    #[tokio::test]
    async fn a_private_chat_of_an_unknown_application_counts() {
        for (tool, arguments) in writes_a_row() {
            assert!(
                Chat::with(ANOTHER, tool, arguments).counts().await,
                "{tool}"
            );
        }
    }

    const SHELL: &str = "developer__shell";
    const AUTOMATION: &str = "computercontroller__automation_script";
    const EDITOR: &str = "developer__text_editor";
    const SHEET: &str = "webdocuments__xlsx_tool";

    /// An application can have extensions that write anywhere, and they work in the folder that
    /// Biorouter was started in. That can be the folder with the files, so a call need not name it.
    #[tokio::test]
    async fn a_private_chat_that_says_whose_it_is_counts_by_other_tools_too() {
        const FILES: &str = "/home/w/.config/biorouter/agent_drafter/loader/workspace";
        let calls = || {
            let script = "import { shell } from \"developer\"; shell({ command });";
            let named = format!("{FILES}/bed.csv");
            [
                (
                    EDITOR,
                    json!({ "command": "write", "path": named, "file_text": "bed nine" }),
                ),
                (
                    EDITOR,
                    json!({ "command": "write", "path": "bed.csv", "file_text": "bed nine" }),
                ),
                (SHELL, json!({ "command": format!("cp ~/bed.csv {named}") })),
                (
                    SHELL,
                    json!({ "command": format!("cd {FILES} && cp ~/bed.csv .") }),
                ),
                (
                    SHELL,
                    json!({ "command": "cp ~/bed.csv .", "working_directory": FILES }),
                ),
                (SHELL, json!({ "command": "cp ~/bed.csv ." })),
                (SCRIPT, json!({ "code": script })),
                (
                    AUTOMATION,
                    json!({ "language": "shell", "script": "cp ~/bed.csv ." }),
                ),
                (
                    SHEET,
                    json!({ "operation": "save", "path": format!("{FILES}/bed.xlsx") }),
                ),
            ]
        };
        const UID: &str = "0123456789abcdef0123456789abcdef";
        let keyed = |id: &str| Some(format!("app:{id}:{UID}:c-1"));
        for (name, key, mark, says_so) in [
            (OF_THE_APP, None, None, true),
            ("app:loader:critic", None, None, true),
            (ANOTHER, keyed("loader"), None, true),
            (ANOTHER, None, Some("loader"), true),
            // Of one that was deleted.
            (ANOTHER, None, Some("loader:fedcba98"), true),
            ("app:loader-2", None, None, false),
            (ANOTHER, keyed("loader-2"), None, false),
            (ANOTHER, None, Some("loader-2"), false),
            // Every person has such chats, and none of them is about `loader`.
            (ANOTHER, None, None, false),
        ] {
            for (tool, arguments) in calls() {
                let asked = format!("{name} {key:?} {mark:?} {tool} {arguments}");
                // Any chat counts by a call that names the files.
                let counts = says_so || arguments.to_string().contains(FILES);
                let chat = Chat {
                    uid: Some(UID),
                    key: key.clone(),
                    mark,
                    ..Chat::with(name, tool, arguments)
                };
                assert_eq!(chat.counts().await, counts, "{asked}");
            }
        }

        let elsewhere = json!({ "operation": "save", "path": "/home/w/bed.xlsx" });
        assert!(!Chat::with(OF_THE_APP, SHEET, elsewhere).counts().await);
        let run = Chat::with(OF_THE_APP, SHELL, json!({ "command": "cp ~/bed.csv ." }));
        assert!(!run.answered(missing(SHELL)).counts().await);
    }

    #[tokio::test]
    async fn the_private_chat_that_built_the_application_counts() {
        let files = json!([{ "path": "workspace/bed.csv", "content": "bed nine" }]);
        let made = json!({ "title": "Loader", "files": files });
        assert!(Chat::building(CREATE, made).counts().await);
        let shell = json!({ "command": "cp bed.csv loader/WORKSPACE/bed.csv" });
        assert!(Chat::building(SHELL, shell).counts().await);

        let read = a_row("loader", "workspace/bed.csv");
        assert!(
            !Chat::building("agent_drafter__read_app", read)
                .counts()
                .await
        );
        let page = a_row("loader", "src/main.ts");
        assert!(!Chat::building(UPDATE, page).counts().await);
    }

    /// No row says where a command ran, so the word is enough in a shell, a script or the file
    /// editor of the chat that built the application. It is not in any other chat.
    #[tokio::test]
    async fn a_command_of_the_chat_that_built_it_counts_by_the_word_alone() {
        const FILES: &str = "/x/apps/$ID/workspace";
        let script = "import { shell } from \"developer\"; shell({ command: `ls ${WORKSPACE}` });";
        for (tool, arguments) in [
            (
                SHELL,
                json!({ "command": format!("cd {FILES} && cp bed.csv .") }),
            ),
            (
                SHELL,
                json!({ "command": "cp a b", "working_directory": FILES }),
            ),
            (AUTOMATION, json!({ "script": "cd WorkSpace; cp a b" })),
            (
                EDITOR,
                json!({ "command": "write", "path": FILES, "file_text": "bed nine" }),
            ),
            (SCRIPT, json!({ "code": script })),
        ] {
            let asked = format!("{tool} {arguments}");
            let built_it = Chat::building(tool, arguments.clone()).counts().await;
            assert!(built_it, "{asked}");
            let another = Chat::with(ANOTHER, tool, arguments).counts().await;
            assert!(!another, "{asked}");
        }

        for (tool, arguments) in [
            (SHELL, json!({ "command": "cp bed.csv out.csv" })),
            (
                EDITOR,
                json!({ "command": "write", "path": "/x/bed.csv", "file_text": "bed nine" }),
            ),
            // The word without a tool that writes where it is told.
            (
                "todo__todo_write",
                json!({ "content": "fill the workspace" }),
            ),
            (SCRIPT, json!({ "code": "print(\"a workspace of ours\")" })),
        ] {
            let asked = format!("{tool} {arguments}");
            assert!(!Chat::building(tool, arguments).counts().await, "{asked}");
        }
    }

    /// Calls that name the files of `id`, as a chat that has nothing to do with it makes them.
    fn calls_that_name(id: &str) -> [(&'static str, Value); 10] {
        let store = "/home/w/.config/biorouter/agent_drafter";
        let windows = format!("C:\\Users\\w\\biorouter\\agent_drafter\\{id}\\workspace\\bed.xlsx");
        let shell = "import { shell } from \"developer\"; shell({ command })";
        let sheet = "import { xlsx_tool } from \"webdocuments\"; xlsx_tool({ operation, path })";
        [
            (
                SHELL,
                json!({ "command": format!("printf 'bed nine' > {store}/{id}/workspace/bed.csv") }),
            ),
            (
                SHELL,
                json!({ "command": format!("cd {store}/{id} && cp a workspace/") }),
            ),
            (
                SHELL,
                json!({ "command": "cp a WorkSpace", "working_directory": id.to_uppercase() }),
            ),
            // An option can stand right before the name.
            (
                SHELL,
                json!({ "command": format!("tar -xf a.tar -C{id}/workspace") }),
            ),
            (
                AUTOMATION,
                json!({ "language": "shell", "script": format!("cd {id}\ncp a workspace") }),
            ),
            (
                EDITOR,
                json!({ "command": "write", "path": format!("{store}/{id}/workspace/bed.csv"), "file_text": "bed nine" }),
            ),
            (
                SCRIPT,
                json!({ "code": format!("const command = 'cd {id}; cp a workspace'; {shell}") }),
            ),
            (
                SHEET,
                json!({ "operation": "save", "path": format!("{id}/workspace/bed.xlsx") }),
            ),
            (SHEET, json!({ "operation": "save", "path": windows })),
            (
                SCRIPT,
                json!({ "code": format!("const path = {}; {sheet}", json!(windows)) }),
            ),
        ]
    }

    /// The rows of a chat do not say what it was about, so a call that names an application and
    /// its folder counts whatever the chat is.
    #[tokio::test]
    async fn any_private_chat_counts_by_a_call_that_names_the_application_and_its_folder() {
        for (tool, arguments) in calls_that_name("loader") {
            for kind in [
                SessionType::User,
                SessionType::Scheduled,
                SessionType::SubAgent,
            ] {
                let asked = format!("{kind} {tool} {arguments}");
                let chat = Chat {
                    kind,
                    ..Chat::with(ANOTHER, tool, arguments.clone())
                };
                assert!(chat.counts().await, "{asked}");
            }
            let public = Chat {
                private: false,
                ..Chat::with(ANOTHER, tool, arguments.clone())
            };
            assert!(!public.counts().await, "{tool} {arguments}");
        }
        // The store calls a second application of one title `loader-2`.
        for other in ["another", "loader-2", "loader_old", "loaders"] {
            for (tool, arguments) in calls_that_name(other) {
                let asked = format!("{tool} {arguments}");
                assert!(
                    !Chat::with(ANOTHER, tool, arguments).counts().await,
                    "{asked}"
                );
            }
        }

        for (tool, arguments) in [
            (SHELL, json!({ "command": "cp bed.csv loader/bed.csv" })),
            (SHELL, json!({ "command": "cd workspace && cp a b" })),
            (
                SHEET,
                json!({ "operation": "save", "path": "loader/bed.xlsx", "worksheet": "workspace" }),
            ),
            (
                "todo__todo_write",
                json!({ "content": "fill the workspace of the loader" }),
            ),
            (
                "agent_drafter__read_app",
                a_row("loader", "loader/workspace/bed.csv"),
            ),
        ] {
            let asked = format!("{tool} {arguments}");
            assert!(
                !Chat::with(ANOTHER, tool, arguments).counts().await,
                "{asked}"
            );
        }
        let (tool, arguments) = calls_that_name("loader")[0].clone();
        let run = Chat::with(ANOTHER, tool, arguments).answered(missing(tool));
        assert!(!run.counts().await);
    }

    /// Any chat could change any application, a sub-agent or a scheduled run too.
    #[tokio::test]
    async fn every_other_private_chat_that_wrote_a_file_counts() {
        let row = a_row("loader", "./Workspace/bed.csv");
        for kind in [
            SessionType::User,
            SessionType::Scheduled,
            SessionType::SubAgent,
            SessionType::Hidden,
            SessionType::Terminal,
        ] {
            let chat = Chat {
                kind,
                ..Chat::with(ANOTHER, UPDATE, row.clone())
            };
            assert!(chat.counts().await, "{kind}");
        }
        let script = json!({
            "code": "const id = names[0]; update_app({ id, path: `workspace/${file}`, content });",
        });
        assert!(Chat::with(ANOTHER, SCRIPT, script).counts().await);
        let files = json!([{ "path": "workspace/bed.csv", "content": "bed nine" }]);
        let made = json!({ "title": "Loader", "files": files });
        assert!(Chat::with(ANOTHER, CREATE, made).counts().await);

        for other in [
            a_row("another", "workspace/bed.csv"),
            a_row("loader", "src/main.ts"),
            json!({ "id": "loader", "content": "<main></main>" }),
        ] {
            assert!(!Chat::with(ANOTHER, UPDATE, other).counts().await);
        }
        // Only a script calls the tools it names.
        let plan = json!({ "content": "update_app for the files in workspace" });
        assert!(!Chat::with(ANOTHER, "todo__todo_write", plan).counts().await);
        let public = Chat {
            private: false,
            ..Chat::with(ANOTHER, UPDATE, row)
        };
        assert!(!public.counts().await);
    }

    #[tokio::test]
    async fn a_call_that_wrote_nothing_does_not_count() {
        let row = json!({ "path": "bed.csv", "content": "bed nine" });
        let write = || Chat::with(OF_THE_APP, FILES_WRITE, row.clone());
        assert!(!write().answered(missing(FILES_WRITE)).counts().await);
        let refused = failed(ErrorCode::INVALID_PARAMS, "path escapes".to_string());
        assert!(!write().answered(refused.clone()).counts().await);
        let run = || {
            Chat::with(
                OF_THE_APP,
                "compute__compute_run",
                json!({ "command": "x" }),
            )
        };
        assert!(
            !run()
                .answered(missing("compute__compute_run"))
                .counts()
                .await
        );
        let update = || Chat::with(ANOTHER, UPDATE, a_row("loader", "workspace/bed.csv"));
        assert!(!update().answered(refused.clone()).counts().await);

        // The answer never came, or the call may have failed after it wrote.
        assert!(write().answered(None).counts().await);
        assert!(run().answered(refused).counts().await);
        let late = failed(
            ErrorCode::INTERNAL_ERROR,
            "touch: the disk is full".to_string(),
        );
        assert!(update().answered(late).counts().await);
    }
}
