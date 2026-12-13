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
//! [`search`], [`render`] and [`effective`] answer what the model asks. The write path builds
//! on them: [`policy`] decides how a change may happen (`tier_for`), [`standing`] says who is
//! behind it, [`approval`] builds and parks the card, [`write_gate`] holds the gates a
//! configuration write passes (which the configuration routes and a chat's write all ask),
//! [`appliers`] write through each owner's own function, [`records`] reaches the two privacy
//! records through theirs, [`journal`] records what a chat changed for Undo, and [`host`] runs
//! one call end to end. [`watch`] tells an open window when `config.yaml` moved under it, and
//! [`window`] delivers the settings the app's windows and the desktop's main process own.
//!
//! Reference: `docs/configuration/settings-reference.md` (generated). The classification table
//! that does not read the JSON is `golden_tiers_tests`, a test module.

pub mod appliers;
pub mod approval;
pub mod effective;
pub mod from_environment;
pub mod host;
pub mod journal;
pub mod policy;
pub mod records;
pub mod registry;
pub mod render;
pub mod search;
pub mod standing;
pub mod terminal;
pub mod unregistered;
pub mod watch;
pub mod window;
pub mod write_gate;

#[cfg(test)]
mod census_tests;
#[cfg(test)]
mod floor_tests;
#[cfg(test)]
mod golden_tiers_tests;
#[cfg(test)]
mod roster_tests;
#[cfg(test)]
mod tests;

pub use effective::{effective, unset_value, Effective, Source};
pub use from_environment::loosening_needs_person;
pub use registry::{registry, Area, Class, Entry, Registry, Rule, Store, Tier};
pub use unregistered::{unregistered_reason, UNREGISTERED_CONFIG_KEYS};
