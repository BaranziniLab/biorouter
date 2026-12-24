//! How a connection stands, as the person, the terminal and the log read it.

use super::keeper::{By, Kind};
use super::stay_connected::{Ended, Saved};
use super::{Connection, CrewManager};
use serde::Serialize;
use std::fmt;
use std::time::Duration;
use utoipa::ToSchema;

pub(super) use self::{CrewLinkReason as LinkReason, CrewLinkState as LinkState};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CrewLinkState {
    Connected,
    /// It was cut, or Biorouter just started, and is being connected again by itself.
    Reconnecting,
    /// That failed three times or more in a row, and goes on without end.
    Retrying,
    /// Nothing is tried until the person does something, or something else changes.
    NeedsYou,
    /// The person did not connect it or disconnected it, or another Biorouter keeps it.
    Off,
    /// The workspace was deleted, or this account is no longer in it.
    Ended,
}

/// Why a connection is not up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CrewLinkReason {
    /// The server cannot be reached.
    Network,
    /// Crew does not run on the server.
    BrokerStopped,
    /// The server closes the connection before the sign-in and does not say why.
    ClosedEarly,
    /// The workspace has no place left for this account.
    AccountFull,
    /// Nothing answered in time. The server may wait for the person's approval.
    Stalled,
    /// This computer could not start the connection.
    LocalFault,
    /// Crew cannot be run in the account on the server.
    BridgeMissing,
    /// A connection that was up has ended.
    BridgeEnded,
    SignInNeeded,
    KeyRefused,
    /// The server refused sign-ins earlier, so none is tried. What it wants now is not known.
    RefusedEarlier,
    HostKeyUnknown,
    HostKeyChanged,
    /// What answered is not the workspace this computer knows.
    IdentityMismatch,
    /// Crew does not connect with these settings.
    PolicyRefused,
    /// The person has not connected it, or disconnected it.
    Person,
    /// The workspace was deleted.
    Deleted,
    /// This account is no longer a member of the workspace.
    MembershipEnded,
}

impl From<Kind> for LinkReason {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::NoPath => Self::Network,
            Kind::BridgeEnded | Kind::BridgeFailed => Self::BridgeEnded,
            Kind::BrokerDown => Self::BrokerStopped,
            Kind::ClosedEarly => Self::ClosedEarly,
            Kind::AccountFull => Self::AccountFull,
            Kind::Silent => Self::Stalled,
            Kind::Local => Self::LocalFault,
            Kind::BridgeMissing => Self::BridgeMissing,
            Kind::SignInNeeded => Self::SignInNeeded,
            Kind::KeyRefused => Self::KeyRefused,
            Kind::RefusedEarlier => Self::RefusedEarlier,
            Kind::HostKeyUnknown => Self::HostKeyUnknown,
            Kind::HostKeyChanged => Self::HostKeyChanged,
            Kind::IdentityMismatch => Self::IdentityMismatch,
            Kind::PolicyRefused => Self::PolicyRefused,
            Kind::Ended(Ended::WorkspaceDeleted) => Self::Deleted,
            Kind::Ended(Ended::Membership) => Self::MembershipEnded,
        }
    }
}

/// How a connection stands. Times are in seconds since 1970.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct CrewLink {
    pub state: CrewLinkState,
    /// Why it is not up, where that is known.
    pub reason: Option<CrewLinkReason>,
    /// Since when it has been in this state, as far as this Biorouter saw.
    pub since: u64,
    /// When it is tried again by itself. Absent while it is being tried, and when nothing is
    /// planned.
    pub next_try: Option<u64>,
    /// Whether Biorouter may read this workspace by itself. When it may not, reading would make
    /// this computer ask the person for the device key.
    pub background_reads: bool,
}

/// What a link reads as. Times since 1970.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LinkView {
    pub(super) state: LinkState,
    pub(super) reason: Option<LinkReason>,
    pub(super) since: Duration,
    pub(super) next_try: Option<Duration>,
}

/// What a connection that nothing here connects reads as.
pub(super) fn at_rest(saved: &Saved, id: &str) -> (LinkState, Option<LinkReason>) {
    match saved.connections.get(id).and_then(|choice| choice.ended) {
        Some(why) => (LinkState::Ended, Some(Kind::Ended(why).into())),
        // One that is wanted is another Biorouter's to keep.
        None => (
            LinkState::Off,
            (!saved.wants(id)).then_some(LinkReason::Person),
        ),
    }
}

/// A change of what a link reads as, as one line for the log. It names nobody: no server, no
/// address, no account and nothing `ssh` said.
pub(super) struct Told<'a> {
    pub(super) id: &'a str,
    pub(super) from: LinkState,
    pub(super) to: LinkState,
    /// Why it is not up, or was not until now.
    pub(super) reason: Option<LinkReason>,
    pub(super) by: By,
    /// Dials since it was last up, and how long the last of them took.
    pub(super) tries: u32,
    pub(super) took: Option<Duration>,
    /// How long it was not up.
    pub(super) down: Option<Duration>,
}

impl fmt::Display for Told<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "crew link: connection={} from={} to={} reason={} by={} tries={}",
            self.id,
            code(self.from),
            code(self.to),
            code(self.reason),
            code(self.by),
            self.tries
        )?;
        if let Some(took) = self.took {
            write!(f, " took_ms={}", took.as_millis())?;
        }
        if let Some(down) = self.down {
            write!(f, " down_s={}", down.as_secs())?;
        }
        Ok(())
    }
}

/// The word that clients read for `value`, or `none`.
fn code(value: impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(code)) => code,
        _ => "none".into(),
    }
}

impl CrewManager {
    /// How `connection` stands. Waits for nothing.
    pub fn link(&self, connection: &Connection) -> CrewLink {
        let id = &connection.id;
        let mut view = match self.keeper.get() {
            Some(keeper) => keeper.view(id),
            None => {
                let (state, reason) = at_rest(&self.choices.read(), id);
                LinkView {
                    state,
                    reason,
                    since: super::dial::since_1970(),
                    next_try: None,
                }
            }
        };
        // A bridge that is there counts, whoever made it.
        if view.state == LinkState::Off && connection.status == "connected" {
            (view.state, view.reason) = (LinkState::Connected, None);
        }
        CrewLink {
            state: view.state,
            reason: view.reason,
            since: view.since.as_secs(),
            next_try: view.next_try.map(|at| at.as_secs()),
            background_reads: self.background_reads(id),
        }
    }
}
