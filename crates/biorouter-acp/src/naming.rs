use biorouter::session::{AcpOrigin, Session};
use regex::Regex;
use sacp::schema::{ContentBlock, InitializeRequest, Meta, NewSessionRequest, PromptRequest};
use std::sync::LazyLock;

const TITLE_LIMIT: usize = 80;

// Client-supplied labels are display text, never a channel for transport details.
static SENSITIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?ix)
        \b(?:bearer|basic\s+auth|authorization|cookie|credentials?|password|passwd|secret|token|api[\s_-]?key|private[\s_-]?key)\b
        |(?:^|[_-])(?:secret|token|password|api_key)(?:$|[_-])
        |\b(?:sk-|gh[pousr]_|github_pat_|xox[baprs]-|AKIA[A-Z0-9]{16})
        |[a-z0-9]{32,}
        |\b[a-z0-9_-]+\.(?:com|org|net|io|dev|json|txt|md|csv|py|rs|sh|log)\b
    ").unwrap()
});

static SETUP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:system|assistant|developer|instructions?|guidance|tools?|output|context|prompt|canvas|ignore|mcp|setup|question|use|follow|always|never|respond|answer)\b").unwrap()
});

fn automatic_label(input: &str, limit: usize) -> Option<String> {
    if input.len() > 4096 {
        return None;
    }
    let text = input.split_whitespace().collect::<Vec<_>>().join(" ");
    if !text
        .chars()
        .all(|c| c.is_alphanumeric() || " -_.,'’()?!？+&·:".contains(c))
        || SENSITIVE.is_match(&text)
    {
        return None;
    }
    let title = text.chars().take(limit).collect::<String>();
    title
        .chars()
        .any(char::is_alphanumeric)
        .then(|| title.trim_end().to_owned())
}

pub(crate) fn explicit_title(input: &str) -> Option<String> {
    static CONTROL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[[\p{Cc}\p{Cf}]&&[^\s]]").unwrap());
    if CONTROL.is_match(input) {
        return None;
    }
    let mut words = input.split_whitespace();
    let mut title = words.next()?.chars().take(TITLE_LIMIT).collect::<String>();
    for word in words {
        let remaining = TITLE_LIMIT - title.chars().count();
        if remaining < 2 {
            break;
        }
        title.push(' ');
        title.extend(word.chars().take(remaining - 1));
    }
    Some(title)
}

pub(crate) fn client_name(request: &InitializeRequest) -> String {
    request
        .client_info
        .as_ref()
        .and_then(|info| {
            info.title
                .as_deref()
                .into_iter()
                .chain([info.name.as_str()])
                .find_map(|label| automatic_label(label, 48))
        })
        .unwrap_or_else(|| "ACP".to_owned())
}

/// A failed lookup has not established that its input is a session ID.
/// Only repeat the date, allocated-store and ephemeral formats we issue.
pub(crate) fn displayable_session_id(id: &str) -> bool {
    static ISSUED_ID: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:[0-9]{8}|s[0-9a-f]{7}|e[0-9a-z]{7})_[1-9][0-9]{0,18}$").unwrap()
    });
    ISSUED_ID.is_match(id)
}

pub(crate) fn origin(client: &str, request: &NewSessionRequest) -> AcpOrigin {
    let project = request
        .meta
        .as_ref()
        .and_then(|m| m.get("org.biorouter/project"));
    let field = |key: &str| project?.get(key)?.as_str();
    // Reject invalid identifiers whole. Truncating them can merge unrelated projects.
    let project_id = field("id")
        .filter(|id| {
            id.len() <= 64
                && id.bytes().any(|b| b.is_ascii_alphanumeric())
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                && !SENSITIVE.is_match(id)
        })
        .map(str::to_owned);
    AcpOrigin {
        client: client.to_owned(),
        project_id,
        project_name: field("name").and_then(|name| automatic_label(name, 64)),
    }
}

pub(crate) fn fallback_title(client: &str, session: &Session) -> String {
    let created = session.created_at.format("%b %-d, %H:%M UTC");
    let suffix = session
        .id
        .rsplit_once('_')
        .and_then(|(_, n)| n.parse::<u64>().ok());
    match suffix {
        Some(number) => format!("{client} · {created} · {number}"),
        None => format!("{client} · {created}"),
    }
}

fn topic(meta: Option<&Meta>) -> Option<String> {
    let hint = meta?.get("org.biorouter/topic")?.as_str()?;
    let title = automatic_label(hint, TITLE_LIMIT)?;
    (!SETUP.is_match(hint) && !hint.trim().contains([':', '\n', '\r'])).then_some(title)
}

pub(crate) fn new_topic(request: &NewSessionRequest) -> Option<String> {
    topic(request.meta.as_ref())
}

pub(crate) fn prompt_title(request: &PromptRequest) -> Option<String> {
    if let Some(title) = topic(request.meta.as_ref()) {
        return Some(title);
    }
    // Multiple blocks or annotated text may include client-provided context.
    let [ContentBlock::Text(block)] = request.prompt.as_slice() else {
        return None;
    };
    let text = block.text.trim();
    let question = text.strip_suffix(['?', '？'])?;
    if block.annotations.is_some()
        || block.meta.is_some()
        || text.len() > 512
        || question.contains(['?', '？', '!', '.', ':', '\n', '\r', '\u{2028}', '\u{2029}'])
        || SETUP.is_match(question)
    {
        return None;
    }
    automatic_label(text, TITLE_LIMIT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sacp::schema::{Implementation, ProtocolVersion, TextContent};
    use serde_json::json;

    fn prompt(text: &str) -> PromptRequest {
        PromptRequest::new(
            sacp::schema::SessionId::new("1"),
            vec![ContentBlock::Text(TextContent::new(text))],
        )
    }

    #[test]
    fn client_label_prefers_display_name_and_falls_back_safely() {
        let request = InitializeRequest::new(ProtocolVersion::V1);
        assert_eq!(client_name(&request), "ACP");
        let client = Implementation::new("explorer", "1.0");
        assert_eq!(
            client_name(
                &request
                    .clone()
                    .client_info(client.clone().title(" SPOKE   Explorer "))
            ),
            "SPOKE Explorer"
        );
        assert_eq!(
            client_name(&request.client_info(client.title("/Users/me/app"))),
            "explorer"
        );
    }

    #[test]
    fn fallback_uses_creation_time_and_distinguishes_simultaneous_sessions() {
        let mut session = Session {
            id: "20261212_42".into(),
            created_at: "2026-12-12T20:31:04Z".parse().unwrap(),
            ..Session::default()
        };
        let title = fallback_title("Explorer", &session);
        assert_eq!(title, "Explorer · Dec 12, 20:31 UTC · 42");
        session.updated_at = "2026-12-13T04:12:00Z".parse().unwrap();
        assert_eq!(fallback_title("Explorer", &session), title);
        session.id = "20261212_43".into();
        assert_ne!(fallback_title("Explorer", &session), title);
    }

    #[test]
    fn only_named_project_fields_identify_graphs_in_the_same_directory() {
        let request = |id: &str| {
            serde_json::from_value::<NewSessionRequest>(json!({
                "cwd": "/Users/me/private", "mcpServers": [],
                "_meta": {
                    "org.biorouter/project": {"id": id, "name": " Graph  A ", "token":"hidden"},
                    "org.biorouter/topic": " BRCA1   associations "
                }
            }))
            .unwrap()
        };
        let first = request("graph-a");
        let graph = origin("Explorer", &first);
        assert_eq!(graph.project_id.as_deref(), Some("graph-a"));
        assert_eq!(graph.project_name.as_deref(), Some("Graph A"));
        assert_eq!(new_topic(&first).as_deref(), Some("BRCA1 associations"));
        assert_ne!(
            graph.project_id,
            origin("Explorer", &request("graph-b")).project_id
        );
        assert_eq!(origin("Explorer", &request("a/b")).project_id, None);
        assert_eq!(
            origin("Explorer", &NewSessionRequest::new("/Users/me/private")).project_name,
            None
        );
    }

    #[test]
    fn topic_wins_and_local_questions_require_a_clear_boundary() {
        let mut request = prompt("What  binds BRCA1?");
        assert_eq!(prompt_title(&request).as_deref(), Some("What binds BRCA1?"));
        request
            .prompt
            .push(ContentBlock::Text(TextContent::new("More context")));
        assert_eq!(prompt_title(&request), None);
        request.meta = Some(
            json!({"org.biorouter/topic": "Binding partners"})
                .as_object()
                .unwrap()
                .clone(),
        );
        assert_eq!(prompt_title(&request).as_deref(), Some("Binding partners"));
        for text in [
            "Use this graph. What binds BRCA1?",
            "Use the database to find BRCA1?",
            "Guidance\nWhat binds BRCA1?",
            "Context: What binds BRCA1?",
            "Tool output from graph?",
            "What is in /Users/me?",
            "What is the API_KEY abc?",
            "Can you use sk-example1234?",
            "What is at https://example.com?",
            "Continue",
        ] {
            assert_eq!(prompt_title(&prompt(text)), None, "{text}");
        }
    }

    #[test]
    fn automatic_topics_reject_sensitive_or_invisible_values() {
        for text in [
            "  \n ",
            "\u{200b}",
            "C:\\private",
            "Bearer abc",
            "token=abc",
            "abc\u{202e}",
        ] {
            let mut request = NewSessionRequest::new("/work");
            request.meta = Some(Meta::from_iter([(
                "org.biorouter/topic".into(),
                json!(text),
            )]));
            assert_eq!(new_topic(&request), None);
        }
    }

    #[test]
    fn explicit_titles_accept_punctuation_and_require_visible_text() {
        for text in ["BRCA1 / TP53", "token costs", "🌐 – 今日"] {
            assert_eq!(explicit_title(text).as_deref(), Some(text));
        }
        for text in ["  \n ", "\u{200b}", "abc\u{202e}", "A\0B"] {
            assert_eq!(explicit_title(text), None);
        }
        assert_eq!(explicit_title(" α\t β\n"), Some("α β".to_string()));
        assert_eq!(explicit_title(&"猫".repeat(100)), Some("猫".repeat(80)));
    }
}
