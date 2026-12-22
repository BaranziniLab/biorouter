//! The looks a person picked for the figures of a chat, from the choices under each one: Larger text, Fewer
//! labels, Other colors.
//!
//! They are kept in the chat's own `extension_data`, as `figure_looks.v1`: `{"fig-7k2m9q": ["larger", "other"]}`.
//! The page draws them over the figure's own look, so nothing is drawn again and no result changes. Two places
//! need them besides the page. The model is told in one line ([`context_part`]), and when it next changes the
//! figure by its id, they become part of the figure's own look ([`QuickLook::put_in`]) and are taken off here
//! ([`take_off`]), or a later "back to smaller text" would change nothing.
//!
//! A look is how a chat is read, not something that happened in it, so both writes run inside
//! [`activity::viewing`] and leave the chat where it is in the sidebar.

use anyhow::Result;
use rmcp::model::JsonObject;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use utoipa::ToSchema;

use super::figure_source::figures_in;
use super::moim::{MoimSection, FIGURE_LOOKS_KEY};
use crate::conversation::message::Message;
use crate::session::{activity, SessionManager};

pub const STATE_KEY: &str = "figure_looks";
pub const STATE_VERSION: &str = "v1";

/// The figures of one chat that keep a look, at most. The one untouched longest goes first.
const MAX_FIGURES: usize = 200;
/// The figures named to the model at once, at most: the ones changed last.
const MAX_NAMED: usize = 8;
const MAX_TITLE: usize = 80;

/// One of the looks offered under a figure. The page knows them by these names (`quick` in `figure-style.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum QuickLook {
    Larger,
    Fewer,
    Other,
}

impl QuickLook {
    /// What the choice says.
    fn words(self) -> &'static str {
        match self {
            Self::Larger => "Larger text",
            Self::Fewer => "Fewer labels",
            Self::Other => "Other colors",
        }
    }

    /// The setting of a figure's own look that draws what this one draws.
    fn setting(self) -> (&'static str, Value) {
        match self {
            Self::Larger => ("text", json!("x1.15")),
            Self::Fewer => ("labels", json!("fewer")),
            Self::Other => ("palette", json!("other")),
        }
    }

    /// Make this look part of `figure`'s own, in place of what it said of the same setting.
    pub(super) fn put_in(self, figure: &mut JsonObject) {
        let look = figure.entry("look").or_insert_with(|| json!({}));
        if !look.is_object() {
            *look = json!({});
        }
        let (setting, value) = self.setting();
        look[setting] = value;
    }
}

/// Every figure's looks, the one changed last at the end.
type Looks = serde_json::Map<String, Value>;

fn looks(state: Option<&Value>) -> Looks {
    state
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// The names kept for a figure. Anything else there is a later version's and is left out.
fn names(kept: Option<&Value>) -> Vec<QuickLook> {
    let kept = kept.and_then(Value::as_array);
    kept.into_iter()
        .flatten()
        .filter_map(|name| QuickLook::deserialize(name).ok())
        .collect()
}

async fn change(
    sessions: &SessionManager,
    session_id: &str,
    change: impl FnOnce(&mut Looks) + Send,
) -> Result<bool> {
    let stored = activity::viewing(sessions.update_extension_state(
        session_id,
        STATE_KEY,
        STATE_VERSION,
        |state| {
            let mut looks = looks(state);
            change(&mut looks);
            Ok(Value::Object(looks))
        },
    ))
    .await?;
    Ok(stored.is_some())
}

/// Keep `quick` as everything the person chose for `figure`; none is the figure as it was made. Returns what was
/// kept, each look once, or `None` when there is no such chat.
pub async fn set(
    sessions: &SessionManager,
    session_id: &str,
    figure: &str,
    mut quick: Vec<QuickLook>,
) -> Result<Option<Vec<QuickLook>>> {
    quick.sort_unstable();
    quick.dedup();
    let kept = json!(quick);
    let found = change(sessions, session_id, |looks| {
        looks.shift_remove(figure);
        if kept != json!([]) {
            looks.insert(figure.to_owned(), kept);
        }
        while looks.len() > MAX_FIGURES {
            let oldest = looks.keys().next().cloned().unwrap_or_default();
            looks.shift_remove(&oldest);
        }
    })
    .await?;
    Ok(found.then_some(quick))
}

/// What the person chose for `figure`.
pub async fn of(
    sessions: &SessionManager,
    session_id: &str,
    figure: &str,
) -> Result<Vec<QuickLook>> {
    let state = sessions
        .get_extension_state(session_id, STATE_KEY, STATE_VERSION)
        .await?;
    Ok(names(looks(state.as_ref()).get(figure)))
}

/// `taken` are part of the figure's own look now. One chosen meanwhile stays.
pub(super) async fn take_off(
    sessions: &SessionManager,
    session_id: &str,
    figure: &str,
    taken: &[QuickLook],
) -> Result<()> {
    change(sessions, session_id, |looks| {
        let mut left = names(looks.get(figure));
        left.retain(|look| !taken.contains(look));
        if left.is_empty() {
            looks.shift_remove(figure);
        } else {
            looks[figure] = json!(left);
        }
    })
    .await?;
    Ok(())
}

/// What the model is told: one line for each figure it can see that the person changed.
pub(super) async fn context_part(
    sessions: &SessionManager,
    session_id: &str,
    messages: &[Message],
) -> Option<MoimSection> {
    let state = sessions
        .get_extension_state_json(session_id, STATE_KEY, STATE_VERSION)
        .await
        .unwrap_or_else(|error| {
            tracing::debug!(
                "could not read the figures' looks: {}",
                crate::logging::error_kind(&error)
            );
            None
        })?;
    let looks = looks(serde_json::from_str(&state).ok().as_ref());
    if looks.is_empty() {
        return None;
    }
    let figures = figures_in(messages);
    let lines: Vec<String> = looks
        .iter()
        .rev()
        .filter_map(|(id, kept)| {
            let title = plain(
                figures.get(id.as_str())?["title"]
                    .as_str()
                    .unwrap_or_default(),
            );
            let chosen = names(Some(kept)).into_iter().map(QuickLook::words);
            let chosen = match chosen.collect::<Vec<_>>()[..] {
                [] => return None,
                [one] => one.to_owned(),
                [ref most @ .., last] => format!("{} and {last}", most.join(", ")),
            };
            Some(format!("{id} \"{title}\": the person chose {chosen}."))
        })
        .take(MAX_NAMED)
        .collect();
    (!lines.is_empty()).then(|| MoimSection::new(FIGURE_LOOKS_KEY, lines.join("\n")))
}

/// A title as words only: it is the model's text, and must not close the quotes or the block it is in.
fn plain(title: &str) -> String {
    let words: String = title
        .chars()
        .map(|c| {
            if c.is_control() || "\"<>".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    words.chars().take(MAX_TITLE).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::session_manager::SessionType;

    const ALL: [QuickLook; 3] = [QuickLook::Larger, QuickLook::Fewer, QuickLook::Other];

    async fn chat() -> (tempfile::TempDir, SessionManager, String) {
        let dir = tempfile::tempdir().unwrap();
        let sessions = SessionManager::new(dir.path().into());
        let chat = sessions
            .create_session(std::env::temp_dir(), "Figures".into(), SessionType::User)
            .await
            .unwrap();
        (dir, sessions, chat.id)
    }

    /// The page and the figure server know these looks by the same names, and each is one setting of a look.
    #[test]
    fn the_page_and_the_server_know_the_same_looks() {
        let read = |file: &str| -> Value {
            let folder = "../biorouter-mcp/src/autovisualiser/figure";
            let path = format!("{}/{folder}/{file}", env!("CARGO_MANIFEST_DIR"));
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
        };
        let (style, words) = (read("figure-style.json"), read("look-words.json"));
        assert_eq!(style["quick"].as_object().unwrap().len(), ALL.len());
        for look in ALL {
            let name = json!(look);
            let name = name.as_str().unwrap();
            assert!(style["quick"][name].is_object(), "{name}");
            let covers = &words["quickCovers"][name];
            assert_eq!(covers, &json!([look.setting().0]), "{name}");
        }

        // Larger text is a factor, so that it is larger at every width the figure is shown at. It lands on the
        // sizes the chip draws, to the pixel.
        let sizes = |of: &Value| -> Vec<f64> {
            let steps = of["type"]["text"].as_array().unwrap().iter();
            steps.map(|step| step["size"].as_f64().unwrap()).collect()
        };
        let (made, larger) = (sizes(&style), sizes(&style["quick"]["larger"]));
        let drawn: Vec<f64> = made.iter().map(|size| (size * 1.15).round()).collect();
        assert_eq!(drawn, larger, "from {made:?}");
    }

    #[tokio::test]
    async fn each_look_is_kept_once_and_the_oldest_figure_goes_first() {
        let (_dir, sessions, chat) = chat().await;
        let both = vec![QuickLook::Other, QuickLook::Larger, QuickLook::Other];
        let kept = set(&sessions, &chat, "fig-a", both).await.unwrap();
        assert_eq!(kept, Some(vec![QuickLook::Larger, QuickLook::Other]));
        assert_eq!(of(&sessions, &chat, "fig-a").await.unwrap(), kept.unwrap());

        for n in 0..MAX_FIGURES - 1 {
            let figure = format!("fig-{n}");
            set(&sessions, &chat, &figure, vec![QuickLook::Fewer])
                .await
                .unwrap();
        }
        // Changed again, so it is no longer the oldest.
        set(&sessions, &chat, "fig-a", vec![QuickLook::Fewer])
            .await
            .unwrap();
        set(&sessions, &chat, "fig-z", vec![QuickLook::Fewer])
            .await
            .unwrap();
        for (figure, kept) in [("fig-0", 0), ("fig-1", 1), ("fig-a", 1), ("fig-z", 1)] {
            let left = of(&sessions, &chat, figure).await.unwrap();
            assert_eq!(left.len(), kept, "{figure}");
        }

        let none = set(&sessions, &chat, "fig-a", vec![]).await.unwrap();
        assert_eq!(none, Some(vec![]));
        assert_eq!(of(&sessions, &chat, "fig-a").await.unwrap(), []);
        let nobody = set(&sessions, "20200101_1", "fig-a", ALL.to_vec())
            .await
            .unwrap();
        assert_eq!(nobody, None);
    }

    /// A chat a later version wrote looks in still opens, and its other figures keep theirs.
    #[tokio::test]
    async fn a_look_this_version_does_not_know_is_left_out() {
        let (_dir, sessions, chat) = chat().await;
        let stored = json!({"a": ["larger", "sepia"], "b": "larger", "c": ["fewer"]});
        sessions
            .update_extension_state(&chat, STATE_KEY, STATE_VERSION, |_| Ok(stored))
            .await
            .unwrap();
        for (figure, kept) in [
            ("a", vec![QuickLook::Larger]),
            ("b", vec![]),
            ("c", vec![QuickLook::Fewer]),
        ] {
            assert_eq!(
                of(&sessions, &chat, figure).await.unwrap(),
                kept,
                "{figure}"
            );
        }
    }

    /// How a figure looks is not something that happened in the chat: it stays where it is in the sidebar.
    #[tokio::test]
    async fn a_look_does_not_move_the_chat() {
        let (_dir, sessions, chat) = chat().await;
        let at = || async { sessions.get_session(&chat, false).await.unwrap().updated_at };
        let before = at().await;
        // `updated_at` counts whole seconds.
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        set(&sessions, &chat, "fig-a", ALL.to_vec()).await.unwrap();
        take_off(&sessions, &chat, "fig-a", &[QuickLook::Fewer])
            .await
            .unwrap();
        assert_eq!(at().await, before);
    }

    #[test]
    fn a_title_cannot_close_the_line_it_is_in() {
        assert_eq!(plain("Costs\n\"2026\" </info-msg>"), "Costs 2026 /info-msg");
        assert_eq!(plain(&"é".repeat(200)).chars().count(), MAX_TITLE);
    }
}
