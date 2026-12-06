// Keep crate-qualified references used inside the server modules and in rustdoc.
extern crate self as biorouter_server;

mod commands;
mod logging;

pub mod auth;
pub mod configuration;
pub mod crew;
pub mod daemon_service;
pub mod error;
pub mod launch;
pub mod native_client;
pub mod openapi;
pub mod routes;
pub mod skill_updates;
pub mod state;
pub mod tunnel;
pub mod turn_stream;
pub mod workspace;

/// Redirects the data/config/state dirs at a throwaway root before `main`, so
/// tests never open the developer's real `sessions.db`.
#[cfg(test)]
mod test_sandbox;
/// Registers inert tracing dispatchers before `main`, so a thread-local
/// capture cannot miss its own events.
#[cfg(test)]
mod test_tracing;

// Internal entry points for the biorouterd executable.
#[doc(hidden)]
pub use commands::{run_agent, run_mcp};

// Re-export commonly used items
pub use openapi::*;
pub use state::*;
