pub mod bench_config;
pub mod bench_session;
pub mod bench_work_dir;
pub mod error_capture;
pub mod eval_suites;
pub mod reporting;
pub mod runners;
pub mod utilities;

// The lib test binary keeps every `keyring::Entry` in process memory, never the OS
// credential store, and runs under a temporary `BIOROUTER_PATH_ROOT`, never the
// developer's own app folder (`biorouter::config::test_binary_credentials`).
#[cfg(test)]
biorouter::sandbox_this_test_binary!();
