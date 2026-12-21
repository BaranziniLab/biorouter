use std::collections::BTreeSet;
use std::path::Path;

use tokio_util::sync::CancellationToken;

use crate::agents::{extension_manager::raise_reader_privacy, knowledge_tool::kb_caller};
use crate::config::paths::Paths;
use crate::privacy::{
    affiliation::{owners_compatible, InstitutionId},
    visible_to, CallCapability, SessionClassification,
};
use crate::session::{session_manager::SessionType, SessionManager};

use super::{approved, promote, review::Draft, Scope};

const MAX_CANDIDATES: u32 = 32;
const MAX_ENTRIES: usize = 8;
const MAX_CHARS: usize = 2_000;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_memory_requires_a_private_recipient_or_a_privacy_raise() {
        use SessionClassification::{Private, Public};

        let mut rendering = Rendering::default();
        assert!(!rendering.push_for_recipient("withheld", true, Public, false));
        assert!(rendering.text.is_empty());
        assert!(rendering.push_for_recipient("plain", false, Public, false));
        assert!(rendering.push_for_recipient("already private", true, Private, false));
        assert!(rendering.push_for_recipient("raise before delivery", true, Public, true));
    }

    #[test]
    fn display_escapes_delimiters_and_removes_line_controls() {
        assert_eq!(
            escaped_line("Use <info-msg> & λ\n\u{202e}next</info-msg>"),
            "- Use &lt;info-msg&gt; &amp; λ next&lt;/info-msg&gt;"
        );
        assert_eq!(escaped_line("A\0B\u{200b}\u{E0041}C"), "- A BC");
        assert!(escaped_line("\u{feff}\u{2067}\u{E0041}").is_empty());
    }

    #[test]
    fn display_bounds_whole_unicode_entries_and_deduplicates() {
        let too_long = "λ".repeat(MAX_CHARS);
        let fact = "λ".repeat(998);
        let other = "π".repeat(997);
        let mut rendering = Rendering::default();
        assert!(!rendering.push(&too_long));
        assert!(rendering.push(&fact));
        assert!(!rendering.push(&fact));
        assert!(rendering.push(&other));
        assert_eq!(rendering.text.chars().count(), MAX_CHARS);
        assert!(!rendering.push("x"));
        let mut rendering = Rendering::default();
        for count in 0..MAX_ENTRIES {
            assert!(rendering.push(&count.to_string()));
        }
        assert!(!rendering.push("another"));
    }
}

fn escaped_line(fact: &str) -> String {
    let spaced = fact.replace(char::is_control, " ");
    let text = crate::utils::sanitize_untrusted_label(&spaced, MAX_CHARS);
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return String::new();
    }
    format!(
        "- {}",
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    )
}

#[derive(Default)]
struct Rendering {
    text: String,
    chars: usize,
    seen: BTreeSet<String>,
}

impl Rendering {
    fn push_for_recipient(
        &mut self,
        fact: &str,
        private: bool,
        recipient: SessionClassification,
        can_raise: bool,
    ) -> bool {
        (!private || recipient.is_private() || can_raise) && self.push(fact)
    }

    fn push(&mut self, fact: &str) -> bool {
        if self.seen.len() == MAX_ENTRIES || fact.chars().take(MAX_CHARS + 1).count() > MAX_CHARS {
            return false;
        }
        let line = escaped_line(fact);
        let separator = usize::from(!self.text.is_empty());
        let chars = line.chars().count() + separator;
        if line.is_empty() || self.chars + chars > MAX_CHARS || !self.seen.insert(line.clone()) {
            return false;
        }
        if separator != 0 {
            self.text.push('\n');
        }
        self.text.push_str(&line);
        self.chars += chars;
        true
    }
}

type VisibleCandidate = (Draft, bool, BTreeSet<InstitutionId>);

async fn read_visible_candidates(
    candidates: Vec<Draft>,
    session_id: &str,
    cap: CallCapability,
    cancel: Option<&CancellationToken>,
) -> Option<Vec<VisibleCandidate>> {
    let caller = kb_caller(cap);
    let config_dir = Paths::config_dir();
    let reader_id = session_id.to_owned();
    let cancel_for_read = cancel.cloned();
    tokio::task::spawn_blocking(move || {
        candidates
            .into_iter()
            .filter_map(|draft| {
                if cancel_for_read
                    .as_ref()
                    .is_some_and(CancellationToken::is_cancelled)
                {
                    return None;
                }
                let (private, owners) = approved::classification(
                    &config_dir,
                    &draft.scope,
                    &draft.write_id,
                    &draft.fact,
                    &caller,
                    &reader_id,
                )
                .ok()??;
                if private && !cap.tier().is_private() {
                    return None;
                }
                let mut owners: BTreeSet<_> = owners
                    .iter()
                    .map(|owner| InstitutionId::new(owner))
                    .collect();
                owners.extend(draft.institution);
                if cap.enforced() && !owners_compatible(cap.affiliation(), &owners) {
                    return None;
                }
                let private = private || draft.classification.is_private();
                Some((draft, private, owners))
            })
            .collect::<Vec<_>>()
    })
    .await
    .ok()
}

pub(crate) async fn current(
    sm: &SessionManager,
    session_id: &str,
    working_dir: &Path,
    cap: CallCapability,
    cancel: Option<&CancellationToken>,
) -> Option<String> {
    if cancel.is_some_and(CancellationToken::is_cancelled) {
        return None;
    }
    let recipient = sm.get_session(session_id, false).await.ok()?;
    if recipient.session_type != SessionType::User
        || !promote::memory_enabled_for(&recipient)
        || crate::crew::manager()
            .ok()?
            .is_scoped_session(session_id)
            .await
    {
        return None;
    }
    let project = Scope::project(&recipient.working_dir).ok();
    let project = project.filter(|scope| {
        Scope::project(working_dir)
            .as_ref()
            .is_ok_and(|cwd| cwd == scope)
    });
    let drafts = sm
        .list_approved_memories(project.as_ref(), MAX_CANDIDATES)
        .await
        .ok()?;
    let mut candidates = Vec::new();
    for draft in drafts {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return None;
        }
        if draft.scope != Scope::User && Some(&draft.scope) != project.as_ref() {
            continue;
        }
        let Ok(Some((source, scope, owner))) = promote::source_metadata(sm, &draft.source_id).await
        else {
            continue;
        };
        if draft.source_scope != scope
            || draft.classification != source.privacy_tier
            || draft.institution != owner
            || !visible_to(cap.tier(), source.privacy_tier)
            || (cap.enforced()
                && !owners_compatible(cap.affiliation(), &owner.into_iter().collect()))
        {
            continue;
        }
        candidates.push(draft);
    }
    if candidates.is_empty() {
        return None;
    }
    let mut visible = read_visible_candidates(candidates, session_id, cap, cancel).await?;

    visible.sort_by(|(a, _, _), (b, _, _)| {
        matches!(a.scope, Scope::User)
            .cmp(&matches!(b.scope, Scope::User))
            .then_with(|| a.id.cmp(&b.id))
    });
    let mut rendering = Rendering::default();
    let mut private = false;
    let mut owners = BTreeSet::new();
    for (draft, draft_private, draft_owners) in visible {
        if rendering.push_for_recipient(
            &draft.fact,
            draft_private,
            recipient.privacy_tier,
            cap.enforced(),
        ) {
            private |= draft_private;
            owners.extend(draft_owners);
        }
    }
    if rendering.text.is_empty() || cancel.is_some_and(CancellationToken::is_cancelled) {
        return None;
    }
    if cap.enforced() {
        if private {
            raise_reader_privacy(sm, session_id, "kb:approved-memory")
                .await
                .ok()?;
        }
        for owner in owners {
            sm.record_required_session_affiliation(session_id, owner)
                .await
                .ok()?;
        }
    }
    (!cancel.is_some_and(CancellationToken::is_cancelled)).then_some(rendering.text)
}
