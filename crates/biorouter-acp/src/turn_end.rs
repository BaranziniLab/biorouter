//! What a person is told when a turn ends without an answer. A turn that fails says why in its
//! own event, and ACP answers `end_turn` for it, so without these words the chat would look
//! finished.

use biorouter::agents::turn_abort::TurnAbortCode;
use biorouter::conversation::message::{Message, MessageContent};
use rmcp::model::Role;
use sacp::schema::{ContentBlock, ContentChunk, Meta, SessionUpdate, TextContent};
use serde_json::json;

const META_KEY: &str = "org.biorouter/turn-end";

/// `text` on lines of its own, between the parts of an answer.
pub(crate) fn line(text: &str) -> SessionUpdate {
    SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(
        format!("\n\n{}\n\n", text.trim()),
    ))))
}

/// What the client has been told in this turn, to say a failure once. A provider's failure comes
/// as a reply first and as the end of the turn after it, with the same words.
#[derive(Default)]
pub(crate) struct Said(String);

impl Said {
    pub(crate) fn hear(&mut self, message: &Message) {
        if message.role != Role::Assistant || !message.is_user_visible() {
            return;
        }
        for content in &message.content {
            match content {
                MessageContent::Text(text) => self.0.push_str(&text.text),
                MessageContent::SystemNotification(note) => {
                    self.0.push('\n');
                    self.0.push_str(&note.msg);
                    self.0.push('\n');
                }
                _ => {}
            }
        }
    }

    fn has(&self, text: &str) -> bool {
        self.0.contains(text)
    }
}

/// How a turn that did not do its work ended.
pub(crate) struct Aborted {
    pub(crate) code: TurnAbortCode,
    pub(crate) message: String,
}

impl Aborted {
    /// The words for the chat, unless it has them already.
    pub(crate) fn words(&self, said: &Said) -> Option<SessionUpdate> {
        let message = self.message.trim();
        if message.is_empty() {
            return Some(line("The turn stopped before it finished."));
        }
        (!said.has(message)).then(|| line(message))
    }

    /// The same for a program. The stop reason stays `end_turn`: a client treats `refusal` as a
    /// reason to drop the prompt, and an error as a broken connection.
    pub(crate) fn meta(&self) -> Meta {
        let retryable = match &self.code {
            TurnAbortCode::ProviderFailure { kind } => kind.is_transient(),
            TurnAbortCode::SignedStreamTruncated => true,
            TurnAbortCode::SessionStore
            | TurnAbortCode::ToolLoop { .. }
            | TurnAbortCode::WorkerTimeout { .. }
            | TurnAbortCode::OutputRecoveryExhausted { .. }
            | TurnAbortCode::SignedReplayInvalidated => false,
        };
        failed(self.code.wire_code(), retryable)
    }
}

fn failed(code: &str, retryable: bool) -> Meta {
    Meta::from_iter([(
        META_KEY.to_owned(),
        json!({"outcome": "failed", "code": code, "retryable": retryable}),
    )])
}

/// The words and the value for a turn that never began, because an idle chat's tools did not
/// start again.
pub(crate) fn not_started_again() -> (SessionUpdate, Meta) {
    (
        line(
            "This chat had been idle, and its tools did not start again. Your message was not \
             sent. Send it again, or open a new chat if that does not help.",
        ),
        failed("tools_not_started", true),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use biorouter::conversation::message::SystemNotificationType;

    fn aborted(message: &str) -> Aborted {
        Aborted {
            code: TurnAbortCode::SignedStreamTruncated,
            message: message.to_owned(),
        }
    }

    fn text(update: Option<SessionUpdate>) -> Option<String> {
        match update? {
            SessionUpdate::AgentMessageChunk(ContentChunk {
                content: ContentBlock::Text(text),
                ..
            }) => Some(text.text),
            other => panic!("expected words for the chat, got {other:?}"),
        }
    }

    #[test]
    fn a_failure_is_said_once() {
        let failure = aborted(" The connection dropped. \n");
        let mut said = Said::default();
        assert_eq!(
            text(failure.words(&said)).unwrap(),
            "\n\nThe connection dropped.\n\n"
        );
        // Streamed in pieces, as a reply is.
        said.hear(&Message::assistant().with_text("Ran into this error: The connec"));
        assert!(failure.words(&said).is_some());
        said.hear(&Message::assistant().with_text("tion dropped. Please retry."));
        assert!(failure.words(&said).is_none());
    }

    #[test]
    fn a_notice_counts_as_said_and_the_persons_own_words_do_not() {
        let failure = aborted("The connection dropped.");
        let mut said = Said::default();
        said.hear(&Message::user().with_text("The connection dropped."));
        assert!(failure.words(&said).is_some());
        said.hear(&Message::assistant().with_system_notification(
            SystemNotificationType::InlineMessage,
            "The connection dropped.",
        ));
        assert!(failure.words(&said).is_none());
    }

    #[test]
    fn a_failure_without_words_still_says_the_turn_stopped() {
        assert_eq!(
            text(aborted("  ").words(&Said::default())).unwrap(),
            "\n\nThe turn stopped before it finished.\n\n"
        );
    }

    #[test]
    fn a_program_can_tell_how_the_turn_ended() {
        assert_eq!(
            aborted("x").meta()[META_KEY],
            json!({"outcome": "failed", "code": "signed_stream_truncated", "retryable": true})
        );
    }
}
