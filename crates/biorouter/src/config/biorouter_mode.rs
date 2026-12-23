use std::str::FromStr;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

#[derive(Copy, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BioRouterMode {
    Auto,
    Approve,
    SmartApprove,
    Chat,
}

impl FromStr for BioRouterMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "auto" => Ok(BioRouterMode::Auto),
            "approve" => Ok(BioRouterMode::Approve),
            "smart_approve" => Ok(BioRouterMode::SmartApprove),
            "chat" => Ok(BioRouterMode::Chat),
            _ => Err(format!("invalid mode: {}", s)),
        }
    }
}

impl BioRouterMode {
    /// The byte a [`ModeCell`] stores. Private, and matched exhaustively, so a
    /// new mode cannot be added without a byte of its own.
    const fn to_byte(self) -> u8 {
        match self {
            BioRouterMode::Auto => 0,
            BioRouterMode::Approve => 1,
            BioRouterMode::SmartApprove => 2,
            BioRouterMode::Chat => 3,
        }
    }

    /// The mode a [`ModeCell`] byte stands for. Only [`Self::to_byte`] writes the
    /// byte, so the last arm cannot be reached; if it ever were, the agent would
    /// ask before every tool call rather than run one unasked.
    const fn from_byte(byte: u8) -> Self {
        match byte {
            0 => BioRouterMode::Auto,
            1 => BioRouterMode::Approve,
            2 => BioRouterMode::SmartApprove,
            3 => BioRouterMode::Chat,
            _ => BioRouterMode::Approve,
        }
    }
}

/// The approval mode one agent enforces, changeable while it runs.
///
/// An agent reads `BIOROUTER_MODE` once, when it is built, and keeps the answer
/// here (`AgentConfig::biorouter_mode`). Everything that judges one of its tool
/// calls reads this cell at that call: the reply loop samples it once per tool
/// batch, and the coding-agent bridge's grant and a script's call judge hold a
/// [`ModeHandle`] and sample it once per call. The agent's system prompt reads
/// it too, never the configuration. So `Agent::set_mode` reaches the chat at
/// its next tool call, and the prompt and the gates always name the same mode.
///
/// ⚠ `Agent::set_mode` is the only door that changes a cell
/// ([`Self::replace_mode`] is crate-private, and `door_census_tests` fails on any
/// other caller): it also tells Biorouter Copilot and the Biorouter Browser,
/// which revoke their grants on a move to Chat. A caller that set the cell
/// directly would leave them acting in a chat that refuses every tool.
///
/// ⚠ Cloning a `ModeCell` copies the mode into a NEW cell. A cloned
/// `AgentConfig` (a subagent's, a bridged child's) starts from this agent's
/// mode and does not follow it afterwards, exactly as when the field was a
/// plain [`BioRouterMode`]. A live view is [`Self::handle`], which shares.
#[derive(Debug)]
pub struct ModeCell(Arc<Shared>);

/// What a cell and its handles share.
#[derive(Debug)]
struct Shared {
    mode: AtomicU8,
    /// How many times a [`ModeHandle`] read the mode, so a test can tell a
    /// judge that samples once per call from one that kept a snapshot (no read)
    /// or samples twice in one call (two reads that can straddle a change).
    #[cfg(test)]
    handle_reads: std::sync::atomic::AtomicUsize,
}

impl Shared {
    fn new(mode: BioRouterMode) -> Arc<Self> {
        Arc::new(Self {
            mode: AtomicU8::new(mode.to_byte()),
            #[cfg(test)]
            handle_reads: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    fn get(&self) -> BioRouterMode {
        BioRouterMode::from_byte(self.mode.load(Ordering::Acquire))
    }
}

impl ModeCell {
    pub fn new(mode: BioRouterMode) -> Self {
        Self(Shared::new(mode))
    }

    /// The mode right now. Read it once per decision and thread the value: two
    /// reads of one decision can straddle a change.
    pub fn get(&self) -> BioRouterMode {
        self.0.get()
    }

    /// Replace the mode and return the one it replaced.
    ///
    /// Crate-private, and called only by `Agent::set_mode` (`door_census_tests`
    /// fails on any other caller outside test code), because that door also
    /// tells Biorouter Copilot and the Biorouter Browser.
    pub(crate) fn replace_mode(&self, mode: BioRouterMode) -> BioRouterMode {
        BioRouterMode::from_byte(self.0.mode.swap(mode.to_byte(), Ordering::AcqRel))
    }

    /// A read-only view that follows every later change to this cell.
    pub fn handle(&self) -> ModeHandle {
        ModeHandle(Arc::clone(&self.0))
    }
}

impl Clone for ModeCell {
    /// A copy, not a share: see the type's documentation.
    fn clone(&self) -> Self {
        Self::new(self.get())
    }
}

impl From<BioRouterMode> for ModeCell {
    fn from(mode: BioRouterMode) -> Self {
        Self::new(mode)
    }
}

/// A read-only, live view of one [`ModeCell`].
///
/// Held by what judges an agent's tool calls from outside the agent (the
/// coding-agent bridge's grant, a script's call judge), so a mode change made
/// while a bridged turn or a script runs reaches the next call it judges.
/// Cloning shares the view. A `ModeHandle` made from a bare [`BioRouterMode`]
/// views a cell of its own that nothing changes: the shape for a caller that
/// has no agent, such as a workflow's own bridge or a test.
#[derive(Clone, Debug)]
pub struct ModeHandle(Arc<Shared>);

impl ModeHandle {
    /// The mode right now. Read it once per call and thread the value.
    pub fn get(&self) -> BioRouterMode {
        #[cfg(test)]
        self.0.handle_reads.fetch_add(1, Ordering::SeqCst);
        self.0.get()
    }

    /// How many times any handle of this cell has read it.
    #[cfg(test)]
    pub(crate) fn reads_for_test(&self) -> usize {
        self.0.handle_reads.load(Ordering::SeqCst)
    }
}

impl From<BioRouterMode> for ModeHandle {
    fn from(mode: BioRouterMode) -> Self {
        ModeCell::new(mode).handle()
    }
}

#[cfg(test)]
pub(crate) mod census_source_tests;
#[cfg(test)]
mod door_census_tests;
#[cfg(test)]
mod reader_census_tests;

#[cfg(test)]
mod tests {
    use super::*;

    const EVERY_MODE: [BioRouterMode; 4] = [
        BioRouterMode::Auto,
        BioRouterMode::Approve,
        BioRouterMode::SmartApprove,
        BioRouterMode::Chat,
    ];

    #[test]
    fn every_mode_round_trips_through_the_cell() {
        for mode in EVERY_MODE {
            assert_eq!(ModeCell::new(mode).get(), mode);
            assert_eq!(BioRouterMode::from_byte(mode.to_byte()), mode);
        }
    }

    /// The unreachable byte fails toward asking, never toward running unasked.
    #[test]
    fn an_unknown_byte_reads_as_manual_approval() {
        assert_eq!(BioRouterMode::from_byte(200), BioRouterMode::Approve);
    }

    #[test]
    fn replace_mode_returns_the_mode_it_replaced() {
        let cell = ModeCell::new(BioRouterMode::Approve);
        assert_eq!(
            cell.replace_mode(BioRouterMode::Auto),
            BioRouterMode::Approve
        );
        assert_eq!(cell.replace_mode(BioRouterMode::Chat), BioRouterMode::Auto);
        assert_eq!(cell.get(), BioRouterMode::Chat);
    }

    #[test]
    fn a_handle_follows_its_cell_and_a_clone_of_the_handle_does_too() {
        let cell = ModeCell::new(BioRouterMode::Auto);
        let handle = cell.handle();
        let shared = handle.clone();
        cell.replace_mode(BioRouterMode::Approve);
        assert_eq!(handle.get(), BioRouterMode::Approve);
        assert_eq!(shared.get(), BioRouterMode::Approve);
    }

    /// A cloned `AgentConfig` (a subagent's) must keep the snapshot semantics it
    /// had when the field was a plain mode: a later change to the parent does not
    /// reach it, and a change to it does not reach the parent.
    #[test]
    fn a_cloned_cell_is_a_copy_not_a_share() {
        let parent = ModeCell::new(BioRouterMode::Auto);
        let child = parent.clone();
        assert_eq!(child.get(), BioRouterMode::Auto);
        parent.replace_mode(BioRouterMode::Approve);
        assert_eq!(child.get(), BioRouterMode::Auto);
        child.replace_mode(BioRouterMode::Chat);
        assert_eq!(parent.get(), BioRouterMode::Approve);
    }

    /// The counter the judges' liveness tests read: every handle of one cell
    /// counts into it, and the cell's own reads (the reply loop's) do not.
    #[test]
    fn handle_reads_are_counted_per_cell() {
        let cell = ModeCell::new(BioRouterMode::Auto);
        let handle = cell.handle();
        let shared = handle.clone();
        assert_eq!(handle.reads_for_test(), 0);
        cell.get();
        assert_eq!(
            handle.reads_for_test(),
            0,
            "a cell read is not a handle read"
        );
        handle.get();
        shared.get();
        assert_eq!(handle.reads_for_test(), 2);
        assert_eq!(
            ModeCell::new(BioRouterMode::Auto).handle().reads_for_test(),
            0
        );
    }

    #[test]
    fn a_handle_from_a_bare_mode_is_fixed() {
        let handle = ModeHandle::from(BioRouterMode::SmartApprove);
        assert_eq!(handle.get(), BioRouterMode::SmartApprove);
    }
}
