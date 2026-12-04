//! BRSDK content guardrails — a deny-by-default safety layer run around the
//! agent loop for apps that declare it.
//!
//! Phase 2a (this commit) ships the **local** PII/PHI detector ([`pii`]): it
//! runs entirely on-device (no provider, no network), which is what makes it
//! safe to apply to clinical/biomedical text. The LLM-judge checks
//! (prompt-injection / groundedness / moderation), the staged pipeline, and the
//! wiring into the agent loop land in Phase 2b.

/// The connector envelope as the two funnels reach it with a binding. In the
/// crate because only the crate may build a binding (OP-P0-04).
#[cfg(test)]
mod connector_envelope_tests;
/// Fold-aware detection of a spoofed `</tool-output` close inside a connector
/// field: look-alike angle brackets, fullwidth letters, tag characters and
/// invisible separators are folded before the match (OP-P0-04).
pub mod connector_fold;
/// Hidden-text and representation checks for a connector's HTML field. Read
/// only: it reports what a person would not see and never rewrites the field.
pub mod connector_html;
pub mod pii;
pub mod run_state;
/// Credential redaction in tool output — the second line behind
/// `SecretGuard`'s argument scan (H1). Applied at the dispatch choke point, on
/// every tool result, in every chat.
pub mod secret_output;
/// Chat-template special tokens in tool text, neutralised by policy when the
/// text is bound for a model whose template is rendered locally.
pub mod special_tokens;
/// Main-loop tool-*output* guardrail: scans returned tool content for
/// prompt-injection markers and PII/PHI and (by default) annotates it as
/// untrusted data before it re-enters the model context. This is the first
/// implementation of a [`GuardrailStage::ToolOutput`] on the CLI/GUI loop.
pub mod tool_output;
/// The inverse of [`tool_output`]'s frame, for the surfaces where a **human**
/// reads tool text or where it becomes durable content. Display only: nothing
/// in it may run on the path to a model. Kept out of [`tool_output`] so that
/// making a view prettier is never a reason to edit the control.
pub mod tool_output_display;

/// Where in a turn's lifecycle a guardrail runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardrailStage {
    /// Before the model sees the user input (e.g. PII masking of the prompt).
    PreFlight,
    /// The user input, alongside the model call.
    Input,
    /// A tool's arguments, before the tool runs.
    ToolInput,
    /// A tool's result, before it re-enters the conversation.
    ToolOutput,
    /// The final answer, before it is returned.
    Output,
}

/// The outcome of evaluating a guardrail against some text/args.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardrailVerdict {
    /// Allowed unchanged.
    Pass,
    /// Allowed after rewriting (e.g. PII masked); `finding` summarizes what.
    Mask {
        masked_text: String,
        finding: String,
    },
    /// Tripped. `blocked` drives block-vs-warn behavior at the call site.
    Trip { reason: String, blocked: bool },
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    /// Files whose provider names are data owned elsewhere: the output
    /// redactor lists the provider key store's own key names, which are kept
    /// under that redactor's admission rule rather than here.
    const NAMES_HELD_AS_DATA: &[&str] = &["secret_output.rs"];

    /// `text` as lower-case ASCII words, split at every other character.
    fn words(text: &str) -> Vec<String> {
        text.split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_ascii_lowercase)
            .collect()
    }

    /// Every provider's registered name and display name, from the compiled
    /// registry and the bundled provider files, each as its run of words and
    /// as those words written together.
    fn provider_names() -> BTreeSet<Vec<String>> {
        let mut labels: Vec<String> = Vec::new();
        for metadata in crate::providers::builtin_provider_metadata() {
            labels.push(metadata.name);
            labels.push(metadata.display_name);
        }
        let bundled = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/providers/declarative");
        for entry in std::fs::read_dir(&bundled).expect("the bundled provider files") {
            let path = entry.expect("a directory entry").path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("a bundled provider file");
            let file: serde_json::Value =
                serde_json::from_str(&text).expect("a bundled provider file is JSON");
            for key in ["name", "display_name"] {
                if let Some(label) = file.get(key).and_then(serde_json::Value::as_str) {
                    labels.push(label.to_string());
                }
            }
        }
        let mut names = BTreeSet::new();
        for label in labels {
            let label = words(&label);
            if label.is_empty() {
                continue;
            }
            names.insert(vec![label.concat()]);
            names.insert(label);
        }
        names
    }

    /// The first provider name `text` holds, as a run of whole words or as one
    /// name written across up to three adjacent words (`a.b` for `ab`).
    fn named_provider(text: &str, names: &BTreeSet<Vec<String>>) -> Option<String> {
        let text = words(text);
        for name in names {
            if text.windows(name.len()).any(|run| run == name.as_slice()) {
                return Some(name.join(" "));
            }
            if let [joined] = name.as_slice() {
                for width in 2..=3 {
                    if text.windows(width).any(|run| run.concat() == *joined) {
                        return Some(joined.clone());
                    }
                }
            }
        }
        None
    }

    /// The guardrails stay generic: no source file here names a provider, in
    /// code, a test fixture or a comment. What a provider does differently is
    /// a property the provider declares, and the names are read from the
    /// registry and the bundled provider files, never listed here.
    #[test]
    fn no_provider_is_named_in_the_guardrails() {
        let names = provider_names();
        assert!(
            names.len() > 10,
            "the registry yielded too few provider names to check against: {names:?}"
        );
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/guardrails");
        let mut found = Vec::new();
        for entry in std::fs::read_dir(&folder).expect("the guardrails folder") {
            let path = entry.expect("a directory entry").path();
            let Some(file) = path.file_name().and_then(|file| file.to_str()) else {
                continue;
            };
            if !file.ends_with(".rs") || NAMES_HELD_AS_DATA.contains(&file) {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("a guardrails source file");
            if let Some(name) = named_provider(&source, &names) {
                found.push(format!("{file}: {name}"));
            }
        }
        found.sort();
        assert!(
            found.is_empty(),
            "the guardrails name a provider; make it a property the provider declares: {found:?}"
        );
    }
}
