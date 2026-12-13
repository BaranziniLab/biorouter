//! Who is behind a settings write (agent-settings design, "Standing").
//!
//! Every applier reaches its owner's gate with a [`Standing`]. [`Standing::Agent`] is what a
//! chat's own request carries: it fails every proof gate, exactly as a bare daemon secret does,
//! so a write the person's door gates is never made on the model's word. Only
//! [`Standing::PersonApproved`] passes those gates, and its token has a private field, so no
//! crate can write one as a literal. It is minted in three places, each pinned by
//! `person_approved_is_minted_only_where_the_design_says`:
//!
//! 1. [`super::approval::approve`], after `require_platform_approval` returned an allow, which
//!    only a proven surface (the desktop's click, an interactive terminal's answer) can give;
//! 2. the tool row's Undo route, after `auth::user_action_proof` returned `Proven` for that
//!    request ([`PersonApproved::from_proven_user_action`]);
//! 3. nowhere else. An interactive terminal answers the same card through its approval prompt
//!    (`DecisionAuthority::from_local_human_surface`), so it reaches constructor 1.
//!
//! The model never holds a standing: a change a chat asks for always enters with
//! [`Standing::Agent`], and the host upgrades it only with a token one of the doors above
//! minted.

/// Who stands behind one settings write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// The chat asked. Passes no gate that asks for the person's proof.
    Agent,
    /// The person approved this write on a card, or clicked the tool row's Undo.
    PersonApproved(PersonApproved),
}

impl Standing {
    /// Whether the person stands behind the write.
    pub fn is_person(self) -> bool {
        matches!(self, Standing::PersonApproved(_))
    }
}

/// A person approved a settings write. Its field is private, so the only way to hold one is a
/// constructor below; see the module header for where each is called.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PersonApproved {
    _private: (),
}

impl PersonApproved {
    /// Mint after an approval card was allowed. `super::approval::approve` is the one caller.
    pub(super) fn after_card() -> Self {
        Self { _private: () }
    }

    /// Mint ONLY after `auth::user_action_proof` returned `Proven` for the request being
    /// answered: the tool row's Undo route, which the person's click sends with the desktop's
    /// user-action proof.
    pub fn from_proven_user_action() -> Self {
        Self { _private: () }
    }

    /// Stand in for an approved card in a test that exercises an applier, not the gate.
    /// `#[cfg(test)]` keeps it out of every shipped build.
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self { _private: () }
    }
}

/// How a journaled change was approved. Recorded for the person's history only: Undo never
/// reads it to decide anything (the tier is recomputed from live values).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Approved {
    /// A direct change: the chat asked and no card was needed.
    None,
    /// The person allowed a card.
    Card,
    /// The person allowed a card and then the computer's own sign-in.
    CardAndOsAuth,
    /// The person answered the card in a terminal.
    Terminal,
    /// The person clicked Undo on the tool row.
    ToolRow,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The constructor census: `PersonApproved` is minted only by the card, the Undo route
    /// and tests. A new door that mints one must be added here on purpose.
    #[test]
    fn person_approved_is_minted_only_where_the_design_says() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut found: Vec<(String, &str)> = Vec::new();
        for crate_dir in [
            "biorouter",
            "biorouter-server",
            "biorouter-cli",
            "biorouter-acp",
        ] {
            let src = root.join(crate_dir).join("src");
            for entry in walkdir::WalkDir::new(&src)
                .into_iter()
                .filter_map(Result::ok)
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "rs"))
            {
                let text = std::fs::read_to_string(entry.path()).unwrap();
                let relative = entry
                    .path()
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                for constructor in [
                    "PersonApproved::after_card(",
                    "PersonApproved::from_proven_user_action(",
                ] {
                    if text.contains(constructor) {
                        found.push((relative.clone(), constructor));
                    }
                }
            }
        }
        found.sort();
        let allowed = [
            (
                "biorouter-server/src/routes/settings.rs",
                "PersonApproved::from_proven_user_action(",
            ),
            (
                "biorouter/src/settings/approval.rs",
                "PersonApproved::after_card(",
            ),
            // This census names both constructors.
            (
                "biorouter/src/settings/standing.rs",
                "PersonApproved::after_card(",
            ),
            (
                "biorouter/src/settings/standing.rs",
                "PersonApproved::from_proven_user_action(",
            ),
        ];
        for (file, constructor) in &found {
            assert!(
                allowed
                    .iter()
                    .any(|(allowed_file, allowed_constructor)| allowed_file == file
                        && allowed_constructor == constructor),
                "{file} mints a PersonApproved with {constructor}; only the approval card and \
                 the Undo route may"
            );
        }
    }

    /// The model's standing passes no proof gate; only the person's does.
    #[test]
    fn only_the_person_stands_behind_a_write() {
        assert!(!Standing::Agent.is_person());
        assert!(Standing::PersonApproved(PersonApproved::for_test()).is_person());
    }
}
