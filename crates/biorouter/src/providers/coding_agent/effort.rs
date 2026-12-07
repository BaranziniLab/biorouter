//! BioRouter's three effort tiers onto a coding-agent CLI's ladder.
//!
//! # Why these providers do not use `ReasoningEffort::provider_effort`
//!
//! The shared helper maps `Quick -> low`, `Deep -> high`, `Normal -> None`, which
//! is right for an API where `high` is the top of the scale. Both coding-agent
//! CLIs have a taller ladder (`low, medium, high, xhigh, max`, and on some Codex
//! models `ultra` above `max`, which `Deep` deliberately does not reach), so
//! `Deep` landing on `high` would make "deep" mean less here than the word
//! implies. These providers therefore climb their own ladder:
//!
//! | BioRouter | Claude Code | Codex, with a live, cached or bundled row | Codex, an id in none |
//! |---|---|---|---|
//! | `Quick` | `low` | the lowest ordinary rung the row lists | nothing sent |
//! | `Normal` (and unset) | `high` | the row's own `defaultReasoningEffort` | nothing sent |
//! | `Deep` | `max` | the highest ordinary rung the row lists, never `ultra` | nothing sent |
//!
//! # Codex's middle rung is the model's own default
//!
//! `Normal` asks Codex for exactly what the model would do unprompted: the
//! `defaultReasoningEffort` its `model/list` row carries (`low` on GPT-6.2 and
//! GPT-6.1, `medium` on the rest, codex-cli 0.174.0). This module used to send
//! `high` for every Codex turn at `Normal`; that was true only of an old turn
//! template that the runtime row always replaced, and it is gone. For an id no
//! row describes, nothing is sent and Codex applies its own default, which
//! always works: an unadvertised value is accepted and silently clamped or
//! ignored, so a guess could only ever deliver less than asked.
//!
//! # Claude Code's middle rung is not silence
//!
//! Elsewhere in Biorouter `Normal` means "say nothing and let the model decide".
//! For Claude Code it emits `high`, so every turn from a user who never touched
//! `/effort` asks for more reasoning than the CLI default. That is a deliberate
//! product choice (a coding agent is reached for when the work is hard), and it
//! costs thinking tokens against the user's own subscription on every turn.
//!
//! **`Normal` never actually arrives.** `Agent::effort_stamped_provider` returns
//! early when `effort.is_default()`, so the model config is not re-stamped and the
//! provider sees `None` rather than `Some(Normal)`. Both spellings map to the same
//! rung here, and a test pins it.

use crate::agents::effort::ReasoningEffort;

/// The rung `Deep` reaches on the Claude CLI.
///
/// Verified against `claude` 2.1.235: `--effort` accepts
/// `low, medium, high, xhigh, max`, one ladder for every model, and an unknown
/// value is **not** an error — the CLI warns and silently falls back to the
/// default, which would be a downgrade rather than a failure. So this must never
/// be a value the CLI does not know.
const CLAUDE_TOP: &str = "max";

/// The `--effort` value for a Claude Code turn. Always emits: see the module
/// header on why the middle rung is not silence here.
pub fn claude_effort(effort: Option<ReasoningEffort>) -> &'static str {
    match effort {
        Some(ReasoningEffort::Quick) => "low",
        Some(ReasoningEffort::Deep) => CLAUDE_TOP,
        Some(ReasoningEffort::Normal) | None => "high",
    }
}

/// The ordinary rungs, lowest first. `ultra` is not one: it is the delegating
/// mode above the ladder, and `/effort deep` must never silently buy it.
const ORDINARY_EFFORTS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max"];

/// The `turn/start.effort` value for a Codex turn, from the model's own row
/// (live from this turn's `model/list`, cached, or bundled).
///
/// `None` means send nothing. That is the answer for a row that lists no
/// ordinary rung and no ordinary default, and the caller gives it for an id no
/// row describes.
pub fn codex_effort(
    effort: Option<ReasoningEffort>,
    row: &super::catalog::CatalogModel,
) -> Option<String> {
    let rank = |effort: &str| ORDINARY_EFFORTS.iter().position(|known| *known == effort);
    let default = row
        .default_effort
        .as_deref()
        .filter(|effort| rank(effort).is_some());
    let supported: Vec<(usize, &str)> = row
        .efforts
        .iter()
        .filter_map(|effort| rank(effort).map(|rank| (rank, effort.as_str())))
        .collect();
    match effort {
        Some(ReasoningEffort::Quick) => supported
            .iter()
            .min_by_key(|(rank, _)| *rank)
            .map(|(_, effort)| *effort)
            .or(default),
        Some(ReasoningEffort::Deep) => supported
            .iter()
            .max_by_key(|(rank, _)| *rank)
            .map(|(_, effort)| *effort)
            .or(default),
        Some(ReasoningEffort::Normal) | None => default,
    }
    .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::super::catalog::CatalogModel;
    use super::*;

    fn row(default: &str, efforts: &[&str]) -> CatalogModel {
        CatalogModel {
            id: "fixture".into(),
            display_name: None,
            aliases: Vec::new(),
            cli_default: false,
            upgrade: None,
            default_effort: Some(default.into()),
            efforts: efforts.iter().map(|e| e.to_string()).collect(),
        }
    }

    /// The ladder, end to end. `Deep` reaching the top rung is the whole point of
    /// this module existing rather than reusing `provider_effort()`.
    #[test]
    fn the_ladder_climbs_all_the_way_on_claude() {
        assert_eq!(claude_effort(Some(ReasoningEffort::Quick)), "low");
        assert_eq!(claude_effort(Some(ReasoningEffort::Normal)), "high");
        assert_eq!(claude_effort(Some(ReasoningEffort::Deep)), "max");
    }

    /// `Normal` never reaches a provider; `None` arrives instead. If these two
    /// disagreed, the middle rung would silently never apply.
    #[test]
    fn unset_and_normal_are_the_same_rung() {
        assert_eq!(
            claude_effort(None),
            claude_effort(Some(ReasoningEffort::Normal))
        );
        let sol = row("low", &["low", "medium", "high", "xhigh", "max", "ultra"]);
        assert_eq!(
            codex_effort(None, &sol),
            codex_effort(Some(ReasoningEffort::Normal), &sol)
        );
        assert_eq!(claude_effort(None), "high");
    }

    /// Normal is the model's own default, which differs per model.
    #[test]
    fn codex_normal_follows_the_models_own_default() {
        let sol = row("low", &["low", "medium", "high", "xhigh", "max", "ultra"]);
        let luna = row("medium", &["low", "medium", "high", "xhigh", "max"]);
        assert_eq!(codex_effort(None, &sol).as_deref(), Some("low"));
        assert_eq!(codex_effort(None, &luna).as_deref(), Some("medium"));
    }

    /// Deep takes the highest ordinary rung the row lists, and never `ultra`.
    #[test]
    fn codex_deep_is_the_top_ordinary_rung_and_never_ultra() {
        let tall = row("low", &["low", "medium", "high", "xhigh", "max", "ultra"]);
        let short = row("medium", &["low", "medium", "high", "xhigh"]);
        assert_eq!(
            codex_effort(Some(ReasoningEffort::Deep), &tall).as_deref(),
            Some("max")
        );
        assert_eq!(
            codex_effort(Some(ReasoningEffort::Deep), &short).as_deref(),
            Some("xhigh")
        );
        let only_ultra = row("medium", &["ultra"]);
        assert_eq!(
            codex_effort(Some(ReasoningEffort::Deep), &only_ultra).as_deref(),
            Some("medium"),
            "a row whose only rung is ultra falls back to its default"
        );
        assert_ne!(claude_effort(Some(ReasoningEffort::Deep)), "ultra");
    }

    /// Quick is the bottom rung on both, so `/effort quick` means one thing.
    #[test]
    fn quick_is_the_bottom_rung_on_both() {
        assert_eq!(claude_effort(Some(ReasoningEffort::Quick)), "low");
        let sol = row("low", &["xhigh", "low", "medium"]);
        assert_eq!(
            codex_effort(Some(ReasoningEffort::Quick), &sol).as_deref(),
            Some("low")
        );
    }

    /// A row with nothing ordinary in it sends nothing.
    #[test]
    fn a_row_with_no_ordinary_rung_sends_nothing() {
        let odd = CatalogModel {
            default_effort: Some("turbo".into()),
            efforts: vec!["turbo".into()],
            ..row("low", &[])
        };
        for effort in [
            None,
            Some(ReasoningEffort::Quick),
            Some(ReasoningEffort::Deep),
        ] {
            assert_eq!(codex_effort(effort, &odd), None);
        }
    }
}
