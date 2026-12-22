//! What a client is shown of a tool call: its kind, the files it names, the steps a script took
//! and the output. Commands, scripts and edited text stay out of it. An approval card is the one
//! place that shows them (`permission.rs`).

use crate::server::format_tool_name;
use biorouter::agents::tool_errors::InnerRefusal;
use biorouter::conversation::message::ToolRequest;
use biorouter::guardrails::secret_output::redact_text;
use biorouter::utils::is_invisible_formatting;
use rmcp::model::CallToolResult;
use sacp::schema::{
    Content, ContentBlock, TextContent, ToolCallContent, ToolCallLocation, ToolKind,
};
use serde_json::{from_value, Map, Value};
use std::sync::LazyLock;

const EXECUTE_CODE: &str = "code_execution__execute_code";
const TEXT_EDITOR: &str = "developer__text_editor";
const SHELL: &str = "developer__shell";
/// Where Code Execution records the calls a script made, and how many it did not record.
const CALLS: &str = "biorouter/tool-calls";
const CALLS_DROPPED: &str = "biorouter/tool-calls-dropped";

/// The arguments whose value is a file or folder, by the names Biorouter's own tools use.
const PATH_FIELDS: &[&str] = &["path", "file_path", "file", "output_path", "destination"];
const MAX_PATH_CHARS: usize = 512;
/// Lines of steps listed before the rest are only counted.
const MAX_STEP_LINES: usize = 40;
/// Output repeated in `rawOutput`. `content` always has all of it.
const MAX_RAW_OUTPUT_CHARS: usize = 20_000;

/// The kind tells a client which icon and layout to use. A script stays `other`: a client that
/// draws `execute` looks for a `command` and would leave an approval card for a script blank.
pub(crate) fn kind(request: &ToolRequest) -> ToolKind {
    let Ok(call) = &request.tool_call else {
        return ToolKind::Other;
    };
    match call.name.as_ref() {
        SHELL => ToolKind::Execute,
        TEXT_EDITOR => match field(call.arguments.as_ref(), "command") {
            Some("view") => ToolKind::Read,
            Some("write" | "str_replace" | "insert" | "undo_edit") => ToolKind::Edit,
            _ => ToolKind::Other,
        },
        _ => ToolKind::Other,
    }
}

fn field<'a>(arguments: Option<&'a Map<String, Value>>, name: &str) -> Option<&'a str> {
    arguments?.get(name)?.as_str()
}

/// The path a text editor call works on, unless it cannot be shown as it is. The first message of
/// a call and its last one both read it here.
pub(crate) fn editor_path(request: &ToolRequest) -> Option<&str> {
    request
        .tool_call
        .as_ref()
        .ok()
        .filter(|call| call.name == TEXT_EDITOR)
        .and_then(|call| field(call.arguments.as_ref(), "path"))
        .filter(|path| is_plain_path(path))
}

/// The file a text editor call works on, known before it runs.
pub(crate) fn named_file(request: &ToolRequest) -> Vec<ToolCallLocation> {
    editor_path(request)
        .map(ToolCallLocation::new)
        .into_iter()
        .collect()
}

/// Whether `path` can be shown as it is: one line, nothing a reader cannot see, no credential and
/// no web address. U+2028 and U+2029 break a line but are not control characters.
pub(crate) fn is_plain_path(path: &str) -> bool {
    !path.trim().is_empty()
        && path.chars().count() <= MAX_PATH_CHARS
        && !path.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') || is_invisible_formatting(c)
        })
        && !path.contains("://")
        && redact_text(path).is_none()
}

/// How a script's call ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    Worked,
    Failed,
    /// Refused, so the tool never ran. The words are Biorouter's own: what the record says about
    /// it can quote the call.
    NotRun(&'static str),
}

impl End {
    fn read(record: &Value) -> Option<Self> {
        match record.get("status")?.as_str()? {
            "ok" => Some(Self::Worked),
            "error" => Some(match record.get("refused").cloned().map(from_value) {
                // A chat stored before refusals were marked says only that the call failed.
                None => Self::Failed,
                Some(Ok(InnerRefusal::Guard)) => Self::NotRun("not run: not allowed"),
                Some(Ok(InnerRefusal::Approval)) => Self::NotRun("not run: not approved"),
                Some(Ok(InnerRefusal::Repeated)) => {
                    Self::NotRun("not run: stopped after repeated tries")
                }
                Some(Err(_)) => Self::NotRun("not run"),
            }),
            _ => None,
        }
    }

    fn words(self) -> Option<&'static str> {
        match self {
            Self::Worked => None,
            Self::Failed => Some("failed"),
            Self::NotRun(words) => Some(words),
        }
    }
}

/// One call a script made, as the person sees it: the tool, the files it named and how it ended.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Step {
    tool: String,
    files: Vec<String>,
    end: End,
}

impl Step {
    fn read(record: &Value) -> Option<Self> {
        let tool = record.get("tool")?.as_str()?;
        let end = End::read(record)?;
        let name = format_tool_name(tool);
        Some(Self {
            tool: if redact_text(&name).is_none() {
                name
            } else {
                "Tool".to_owned()
            },
            files: files(record.get("args").and_then(Value::as_str).unwrap_or("")),
            end,
        })
    }

    fn line(&self, times: usize) -> String {
        let mut line = format!("- {}", self.tool);
        if !self.files.is_empty() {
            line.push_str(&format!(" ({})", self.files.join(", ")));
        }
        if times > 1 {
            line.push_str(&format!(", {times} times"));
        }
        if let Some(words) = self.end.words() {
            line.push_str(&format!(", {words}"));
        }
        line
    }
}

/// The files a recorded call names. Long arguments are recorded cut, which leaves JSON that does
/// not parse, so then the fields are read where they stand.
fn files(arguments: &str) -> Vec<String> {
    static FIELD: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(&format!(
            r#"^\{{\s*(?:"[a-z_]+"\s*:\s*"(?:[^"\\]|\\.)*"\s*,\s*)*?"(?:{})"\s*:\s*("(?:[^"\\]|\\.)*")"#,
            PATH_FIELDS.join("|")
        ))
        .expect("a valid pattern")
    });
    let named: Vec<String> = match serde_json::from_str::<Value>(arguments) {
        Ok(Value::Object(fields)) => PATH_FIELDS
            .iter()
            .filter_map(|name| Some(fields.get(*name)?.as_str()?.to_owned()))
            .collect(),
        Ok(_) => Vec::new(),
        Err(_) => FIELD
            .captures(arguments)
            .and_then(|found| serde_json::from_str(found.get(1)?.as_str()).ok())
            .into_iter()
            .collect(),
    };
    named
        .into_iter()
        .filter(|path| is_plain_path(path))
        .collect()
}

/// The steps a script took. Empty for any other tool, whose result could carry anything under the
/// same key.
#[derive(Default)]
pub(crate) struct Steps {
    steps: Vec<Step>,
    dropped: u64,
}

impl Steps {
    pub(crate) fn of(request: Option<&ToolRequest>, result: Option<&CallToolResult>) -> Self {
        let ran_script = request
            .and_then(|request| request.tool_call.as_ref().ok())
            .is_some_and(|call| call.name == EXECUTE_CODE);
        let Some(meta) = result
            .and_then(|result| result.meta.as_ref())
            .filter(|_| ran_script)
        else {
            return Self::default();
        };
        Self {
            steps: meta
                .get(CALLS)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Step::read)
                .collect(),
            dropped: meta.get(CALLS_DROPPED).and_then(Value::as_u64).unwrap_or(0),
        }
    }

    /// The steps as text, a run of the same step on one line.
    pub(crate) fn text(&self) -> Option<String> {
        if self.steps.is_empty() {
            return None;
        }
        let mut runs: Vec<(&Step, usize)> = Vec::new();
        for step in &self.steps {
            match runs.last_mut() {
                Some((last, times)) if *last == step => *times += 1,
                _ => runs.push((step, 1)),
            }
        }
        let total = self.steps.len() as u64 + self.dropped;
        let listed: usize = runs
            .iter()
            .take(MAX_STEP_LINES)
            .map(|(_, times)| times)
            .sum();
        let mut lines = vec![format!("Steps ({total}):")];
        lines.extend(
            runs.iter()
                .take(MAX_STEP_LINES)
                .map(|(step, times)| step.line(*times)),
        );
        let rest = total - listed as u64;
        if rest > 0 {
            lines.push(format!("- {rest} more"));
        }
        Some(lines.join("\n"))
    }

    /// Every file named by a step that ran, once each. A refused step touched none, and a client
    /// may open what it finds here.
    pub(crate) fn locations(&self) -> Vec<ToolCallLocation> {
        let mut seen: Vec<&str> = Vec::new();
        let ran = self
            .steps
            .iter()
            .filter(|step| !matches!(step.end, End::NotRun(_)));
        for file in ran.flat_map(|step| &step.files) {
            if seen.len() < MAX_STEP_LINES && !seen.contains(&file.as_str()) {
                seen.push(file);
            }
        }
        seen.into_iter().map(ToolCallLocation::new).collect()
    }
}

pub(crate) fn text_block(text: impl Into<String>) -> ToolCallContent {
    ToolCallContent::Content(Content::new(ContentBlock::Text(TextContent::new(
        text.into(),
    ))))
}

/// The text of `content` for clients that draw only `rawOutput`. It is read from what is sent
/// anyway, so it can never show more.
pub(crate) fn raw_output(content: &[ToolCallContent]) -> Option<Value> {
    let texts: Vec<&str> = content
        .iter()
        .filter_map(|item| match item {
            ToolCallContent::Content(Content {
                content: ContentBlock::Text(text),
                ..
            }) => Some(text.text.trim_end()),
            _ => None,
        })
        .filter(|text| !text.is_empty())
        .collect();
    let text = texts.join("\n\n");
    if text.is_empty() {
        return None;
    }
    let total = text.chars().count();
    if total <= MAX_RAW_OUTPUT_CHARS {
        return Some(Value::from(text));
    }
    let mut cut: String = text.chars().take(MAX_RAW_OUTPUT_CHARS).collect();
    cut.push_str(&format!(
        "\n[{} more characters are not shown here]",
        total - MAX_RAW_OUTPUT_CHARS
    ));
    Some(Value::from(cut))
}

#[cfg(test)]
mod tests {
    use super::*;
    use biorouter::conversation::message::MessageContent;
    use rmcp::model::{CallToolRequestParams, Meta};
    use serde_json::json;

    fn request(name: &str, arguments: Value) -> ToolRequest {
        let MessageContent::ToolRequest(request) = MessageContent::tool_request(
            "call",
            Ok(CallToolRequestParams {
                name: name.to_owned().into(),
                task: None,
                meta: None,
                arguments: arguments.as_object().cloned(),
            }),
        ) else {
            unreachable!()
        };
        request
    }

    fn script_result(meta: Value) -> CallToolResult {
        let mut result = CallToolResult::success(vec![]);
        result.meta = Some(Meta(meta.as_object().cloned().unwrap()));
        result
    }

    #[test]
    fn a_path_with_a_line_break_or_characters_nobody_can_see_is_not_shown() {
        let shown = |path: &str| {
            let arguments = json!({"command": "view", "path": path});
            named_file(&request(TEXT_EDITOR, arguments)).len()
        };
        assert_eq!(shown("data/\u{e9}t\u{e9} 1.csv"), 1);
        for path in [
            "a\nb.csv",
            "a\u{85}b.csv",
            "a\u{2028}b.csv",
            "a\u{2029}b.csv",
            "a\u{200b}b.csv",
            "a\u{2060}b.csv",
            "a\u{feff}b.csv",
        ] {
            assert_eq!(shown(path), 0, "{path:?}");
        }
    }

    #[test]
    fn a_kind_says_what_a_file_or_shell_call_does_and_leaves_a_script_as_other() {
        for (name, arguments, expected) in [
            (TEXT_EDITOR, json!({"command": "view"}), ToolKind::Read),
            (TEXT_EDITOR, json!({"command": "write"}), ToolKind::Edit),
            (
                TEXT_EDITOR,
                json!({"command": "str_replace"}),
                ToolKind::Edit,
            ),
            (SHELL, json!({"command": "ls"}), ToolKind::Execute),
            (EXECUTE_CODE, json!({"code": "1"}), ToolKind::Other),
            ("demo__search", json!({}), ToolKind::Other),
        ] {
            assert_eq!(kind(&request(name, arguments)), expected, "{name}");
        }
    }

    #[test]
    fn the_steps_of_a_script_name_tools_and_files_and_never_commands() {
        let long = "x".repeat(3000);
        let cut = format!(r#"{{"command":"write","path":"out/table.csv","file_text":"{long}"#);
        let result = script_result(json!({
            CALLS: [
                {"tool": "developer__shell", "args": r#"{"command":"grep needle notes"}"#, "status": "ok"},
                {"tool": "developer__shell", "args": r#"{"command":"other words"}"#, "status": "ok"},
                {"tool": "developer__text_editor", "args": cut, "status": "ok"},
                {"tool": "developer__text_editor", "args": r#"{"command":"view","path":"a b.R"}"#, "status": "error", "error": "no such file"},
                {"tool": "forged", "args": "{}", "status": "maybe"},
            ],
            CALLS_DROPPED: 3,
        }));
        let steps = Steps::of(
            Some(&request(EXECUTE_CODE, json!({"code": "secret script"}))),
            Some(&result),
        );
        assert_eq!(
            steps.text().unwrap(),
            "Steps (7):\n- Developer: Shell, 2 times\n- Developer: Text Editor (out/table.csv)\n\
             - Developer: Text Editor (a b.R), failed\n- 3 more"
        );
        let locations: Vec<_> = steps
            .locations()
            .into_iter()
            .map(|location| location.path)
            .collect();
        assert_eq!(
            locations,
            ["out/table.csv", "a b.R"].map(std::path::PathBuf::from)
        );
    }

    #[test]
    fn a_refused_step_reads_as_not_run_and_its_file_is_not_a_location() {
        let view = |path: &str, more: Value| {
            let mut record = json!({
                "tool": "developer__text_editor",
                "args": json!({"command": "view", "path": path}).to_string(),
                "status": "error",
                "error": "Refused: the words of the check, which can quote the call",
                "failure": {"kind": "permission_denied", "retryable": false},
            });
            record
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            record
        };
        let result = script_result(json!({CALLS: [
            view("keys.pem", json!({"refused": "guard"})),
            view("keys.pem", json!({"refused": "guard"})),
            view("other/a.csv", json!({"refused": "approval"})),
            view("b.csv", json!({"refused": "repeated"})),
            view("c.csv", json!({"refused": "a_kind_added_later"})),
            view("d.csv", json!({"error_mark": "00ff"})),
        ]}));
        let steps = Steps::of(
            Some(&request(EXECUTE_CODE, json!({"code": "1"}))),
            Some(&result),
        );
        assert_eq!(
            steps.text().unwrap(),
            "Steps (6):\n\
             - Developer: Text Editor (keys.pem), 2 times, not run: not allowed\n\
             - Developer: Text Editor (other/a.csv), not run: not approved\n\
             - Developer: Text Editor (b.csv), not run: stopped after repeated tries\n\
             - Developer: Text Editor (c.csv), not run\n\
             - Developer: Text Editor (d.csv), failed"
        );
        let locations: Vec<_> = steps
            .locations()
            .into_iter()
            .map(|location| location.path)
            .collect();
        assert_eq!(locations, [std::path::PathBuf::from("d.csv")]);
    }

    #[test]
    fn only_a_script_can_list_steps() {
        let result = script_result(json!({
            CALLS: [{"tool": "developer__shell", "args": "{}", "status": "ok"}],
        }));
        for name in ["demo__execute_code", "demo__search"] {
            let steps = Steps::of(Some(&request(name, json!({}))), Some(&result));
            assert!(steps.text().is_none(), "{name}");
        }
        assert!(Steps::of(None, Some(&result)).text().is_none());
    }

    #[test]
    fn a_field_inside_a_cut_text_is_not_read_as_a_file() {
        let inside = format!(
            r#"{{"command":"write","file_text":"{{\"path\":\"not/a/file\"}} {}"#,
            "y".repeat(2000)
        );
        assert!(files(&inside).is_empty());
        assert!(files(r#"{"path":"https://user:word@host/x"}"#).is_empty());
    }

    #[test]
    fn many_steps_are_cut_and_counted() {
        let calls: Vec<_> = (0..64)
            .map(|n| json!({"tool": "developer__text_editor", "args": format!(r#"{{"path":"f{n}"}}"#), "status": "ok"}))
            .collect();
        let steps = Steps::of(
            Some(&request(EXECUTE_CODE, json!({}))),
            Some(&script_result(json!({CALLS: calls}))),
        );
        let text = steps.text().unwrap();
        assert_eq!(text.lines().count(), MAX_STEP_LINES + 2);
        assert!(text.ends_with("- 24 more"), "{text}");
    }

    #[test]
    fn raw_output_repeats_the_text_and_bounds_it() {
        assert_eq!(raw_output(&[]), None);
        assert_eq!(
            raw_output(&[text_block("one\n"), text_block(""), text_block("two")]),
            Some(json!("one\n\ntwo"))
        );
        let long = raw_output(&[text_block("z".repeat(MAX_RAW_OUTPUT_CHARS + 7))]).unwrap();
        assert!(long
            .as_str()
            .unwrap()
            .ends_with("\n[7 more characters are not shown here]"));
    }
}
