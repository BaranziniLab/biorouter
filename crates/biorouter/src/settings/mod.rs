//! Biorouter's own settings, as one registry the agent can read.
//!
//! The registry (`registry.json`) lists every Settings control, every configuration key the
//! code reads through `get_param`, `set_param` or `config_value!`, the layout and per-chat
//! preferences, pointers to what other capabilities own, and the entries a chat can never
//! set (environment and launch keys), each with its sensitivity class and approval rule. It is
//! the source the desktop's generated `registry.generated.ts` and
//! `docs/configuration/settings-reference.md` are built from
//! (`ui/desktop/scripts/generate-settings-registry.mjs`).
//!
//! This module is read only: [`search`], [`render`] and [`effective`] answer what the model
//! asks, and nothing here writes a setting. The write path (`policy`, `standing`, the
//! appliers and the journal) builds on it. [`write_gate`] is the first piece of it: the gates
//! a configuration write passes, which `/config/upsert` and `/config/remove` ask and which
//! answer whether a write may land without writing anything themselves.
//!
//! Reference: `docs/configuration/settings-reference.md` (generated). The classification table
//! that does not read the JSON is `golden_tiers_tests`, a test module.

pub mod effective;
pub mod from_environment;
pub mod registry;
pub mod render;
pub mod search;
pub mod unregistered;
pub mod write_gate;

#[cfg(test)]
mod census_tests;
#[cfg(test)]
mod golden_tiers_tests;
#[cfg(test)]
mod tests;

pub use effective::{effective, unset_value, Effective, Source};
pub use from_environment::loosening_needs_person;
pub use registry::{registry, Area, Class, Entry, Registry, Rule, Store, Tier};
pub use unregistered::{unregistered_reason, UNREGISTERED_CONFIG_KEYS};
