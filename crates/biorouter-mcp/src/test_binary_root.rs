//! The throwaway app folder every Biorouter **test binary** runs in.
//!
//! A test binary that resolves a path with no `BIOROUTER_PATH_ROOT` in force reads and writes
//! the developer's real folders: `Config::global()` writes their `config.yaml`, the first
//! `AgentManager::instance()` seeds the built-in skills and the Soul knowledge base into their
//! config folder, and the request log lands in their state folder. On 2026-12-18 one run of
//! `crates/biorouter/tests/subagent_delegation.rs`, which set no root, rewrote four built-in
//! skills and the Soul graph cache in a developer's own `~/.config/biorouter`. So every test
//! binary gets a root before `main`, from a `#[ctor]`, rather than each file that remembers to.
//!
//! Nothing in production calls this. It is public (and hidden) because the test binaries that
//! call it link this crate built without `cfg(test)`: every `tests/*.rs` of `biorouter` and
//! `biorouter-acp`, through `biorouter::sandbox_this_test_binary!`, and this crate's lib and
//! integration test binaries, through `src/test_sandbox.rs` and `tests/support/path_sandbox.rs`.
//! `biorouter`'s `only_test_code_keeps_a_binary_off_the_os_credential_store` fails if anything
//! else under a crate's `src/` calls it.
//!
//! An outer root wins, read with the predicate every resolver uses
//! ([`crate::paths::path_root_override`]): unset, blank and not UTF-8 count as no root, so a
//! blank value cannot pass for a sandbox here while the resolvers read the real folders. A
//! binary that sets a root of its own, in its own `#[ctor]` or inside a test, still does; this is
//! only the default underneath it. The folder is never removed: anything in the binary may
//! resolve into it until the process exits.

use std::sync::OnceLock;

/// The root in force when [`keep_off_the_real_app_folder`] first returned.
static ROOT_BEFORE_MAIN: OnceLock<Option<String>> = OnceLock::new();

/// Point `BIOROUTER_PATH_ROOT` at a new temporary folder unless a root is already in force, and
/// record the root in force afterwards. Called from a `#[ctor]`, before `main`.
///
/// Stops the process when no folder can be made: a panic cannot unwind out of a ctor, and
/// without a root every test would use the developer's real folders.
#[doc(hidden)]
pub fn keep_off_the_real_app_folder() {
    if crate::paths::path_root_override().is_none() {
        match tempfile::TempDir::new() {
            Ok(root) => std::env::set_var("BIOROUTER_PATH_ROOT", root.keep()),
            Err(error) => {
                eprintln!(
                    "test binary: could not create a temporary folder for BIOROUTER_PATH_ROOT \
                     ({error}). Refusing to run: every test would read and write the developer's \
                     real config and data folders. Fix the temporary folder, or export \
                     BIOROUTER_PATH_ROOT to a folder to use."
                );
                std::process::abort();
            }
        }
    }
    let _ = ROOT_BEFORE_MAIN.set(crate::paths::path_root_override());
}

/// The root [`keep_off_the_real_app_folder`] left in force before `main`, or `None` when it
/// never ran.
#[doc(hidden)]
pub fn root_before_main() -> Option<&'static str> {
    ROOT_BEFORE_MAIN.get().and_then(|root| root.as_deref())
}
