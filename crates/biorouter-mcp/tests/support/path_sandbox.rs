//! Included by every integration binary in this directory (`#[path]`), and
//! required of each by `every_integration_binary_is_sandboxed` below: points
//! `BIOROUTER_PATH_ROOT` at a throwaway directory before `main`, unless a root
//! is already in force (`biorouter_mcp::test_binary_root`, the function every
//! `biorouter` and `biorouter-acp` integration binary runs too).
//!
//! Without it a test that reaches a resolver reads the developer's real
//! folders, and on Windows the resolver also holds the lock beside the folder
//! earlier releases used (R-31, `biorouter_mcp::app_folder`). Binaries that
//! set a root of their own under `env_lock` still do; this is only the default
//! underneath them. Same predicate as every resolver
//! (`biorouter_mcp::paths::path_root_override`): unset, blank and not UTF-8
//! count as no root.

#[ctor::ctor]
fn sandbox_this_integration_binary() {
    biorouter_mcp::test_binary_root::keep_off_the_real_app_folder();
}

/// Every `tests/*.rs` includes this file, so a new binary cannot run
/// unsandboxed. Asserted from each binary that includes it, which is all of
/// them; one failing is enough.
#[test]
fn every_integration_binary_is_sandboxed() {
    assert!(
        biorouter_mcp::test_binary_root::root_before_main().is_some(),
        "this binary had no BIOROUTER_PATH_ROOT before main"
    );
    let tests = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let include = ["#[path = \"support/path_", "sandbox.rs\"]"].concat();
    let mut missing = Vec::new();
    for entry in std::fs::read_dir(&tests).unwrap().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "rs")
            && !std::fs::read_to_string(&path).unwrap().contains(&include)
        {
            missing.push(path.display().to_string());
        }
    }
    assert!(
        missing.is_empty(),
        "these integration binaries do not include tests/support/path_sandbox.rs: {missing:?}"
    );
}
