#![recursion_limit = "256"]

mod a2ui;
mod attachments;
mod ending;
mod idle;
mod models;
mod naming;
mod permission;
mod progress;
mod roster;
pub mod server;
mod surface;
mod tool_view;
mod turn_end;

// The lib test binary keeps every `keyring::Entry` in process memory, never the OS
// credential store, and runs under a temporary `BIOROUTER_PATH_ROOT`, never the
// developer's own app folder (`biorouter::config::test_binary_credentials`).
#[cfg(test)]
biorouter::sandbox_this_test_binary!();
