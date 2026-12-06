//! Sandbox this crate's lib test binary before any test runs (R-31).
//!
//! The `biorouter`, `biorouter-cli` and `biorouter-server` lib test binaries
//! each point `BIOROUTER_PATH_ROOT` at a throwaway directory in a `#[ctor]`.
//! This one did not, so a test that reached a resolver (for instance
//! `paths::tests::in_config_dir_appends_the_subdir`, which exercises the real
//! one) read the developer's real folders, and on Windows the resolver also
//! takes the lock beside the folder earlier releases used
//! ([`crate::app_folder`]). Under a root of its own, `platform_dirs` looks at
//! neither, and no store resolves outside the sandbox.
//!
//! An outer root wins, read with the predicate every resolver uses
//! ([`crate::paths::path_root_override`]): unset, blank and not UTF-8 all count
//! as no root, so a blank value cannot pass for a sandbox here while the
//! resolvers read the real folders.

use std::sync::OnceLock;

/// Never dropped: every resolution in the binary may land here.
static SANDBOX_ROOT: OnceLock<tempfile::TempDir> = OnceLock::new();

#[ctor::ctor]
fn sandbox_this_crates_lib_test_binary() {
    if crate::paths::path_root_override().is_some() {
        return;
    }
    match tempfile::TempDir::new() {
        Ok(root) => {
            std::env::set_var("BIOROUTER_PATH_ROOT", root.path());
            let _ = SANDBOX_ROOT.set(root);
        }
        Err(error) => {
            // A panic cannot unwind out of a ctor, and the message is the point.
            eprintln!(
                "biorouter-mcp test sandbox: could not create a temporary directory ({error}); \
                 without one every test would read the developer's real config and data \
                 directories. Fix the temp directory, or export BIOROUTER_PATH_ROOT."
            );
            std::process::abort();
        }
    }
}

/// Write `contents` to `path` with permission bits `mode`, from a child process, for a
/// test that then runs the file.
///
/// Linux refuses to `exec` a file that any process holds open for writing (ETXTBSY,
/// "Text file busy", os error 26). Written by this process with `std::fs::write`, the
/// file is open here while the write runs, and a test on another thread that spawns a
/// process in that moment gives its child a copy of the descriptor: close-on-exec acts
/// only at the child's own exec, so until then the child holds the file open for
/// writing, and running the file in that window fails the spawn. It showed at random
/// on Linux CI; measured on Linux 6.12, 690 to 732 of 12,000 runs failed when the test
/// process wrote the file, and none of 12,000 when a child did. Written by a child
/// `sh`, the descriptor never exists in this process, so no fork here can carry it,
/// and once that child has exited nothing holds the file open for writing. macOS lets
/// a file open for writing be run, so the race never shows there. A test that rewrites
/// a program it already ran must rewrite it through this function too: an in-process
/// rewrite reopens the window.
///
/// `test` in the gate is redundant for the compiler (lib.rs declares this module only
/// under `#[cfg(test)]`), but the console-window census reads this file on its own and
/// would otherwise count the spawn below as a shipped one.
#[cfg(all(test, unix))]
pub(crate) fn write_executable(path: &std::path::Path, contents: impl AsRef<[u8]>, mode: u32) {
    use std::io::Write;
    let mut writer = std::process::Command::new("/bin/sh")
        .args(["-c", r#"cat > "$1" && chmod "$2" "$1""#, "sh"])
        .arg(path)
        .arg(format!("{mode:o}"))
        // The system's own `cat` and `chmod`, whatever `PATH` a sibling test has set.
        .env("PATH", "/usr/bin:/bin")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap_or_else(|error| {
            panic!(
                "could not start /bin/sh to write {}: {error}",
                path.display()
            )
        });
    let written = writer
        .stdin
        .take()
        .expect("sh's standard input is piped")
        .write_all(contents.as_ref());
    // The pipe is closed by now, so `cat` sees the end of the contents.
    let output = writer.wait_with_output().unwrap_or_else(|error| {
        panic!("could not wait for sh writing {}: {error}", path.display())
    });
    assert!(
        written.is_ok() && output.status.success(),
        "sh could not write the executable {} with mode {mode:o} ({}; sending the contents: \
         {written:?}): {}",
        path.display(),
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
}

#[cfg(test)]
mod tests {
    /// The helper writes from a child, keeps a path with spaces whole, sets exactly the
    /// mode asked for, and a rewrite replaces both the contents and the mode.
    #[cfg(unix)]
    #[test]
    fn write_executable_writes_the_program_with_the_mode_asked_for() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a program with spaces");
        let first = "#!/bin/sh\nprintf 'ran %s' \"$1\"\n";
        super::write_executable(&path, first, 0o700);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), first);
        let mode =
            |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o700);
        let out = std::process::Command::new(&path)
            .arg("once")
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "ran once");

        super::write_executable(&path, b"#!/bin/sh\nexit 3\n", 0o755);
        assert_eq!(std::fs::read(&path).unwrap(), b"#!/bin/sh\nexit 3\n");
        assert_eq!(mode(&path), 0o755);
        let status = std::process::Command::new(&path).status().unwrap();
        assert_eq!(status.code(), Some(3));
    }

    /// A write that cannot happen fails the test that asked for it, naming the file,
    /// rather than leaving a later spawn to fail with a less useful error.
    #[cfg(unix)]
    #[test]
    #[should_panic(expected = "sh could not write the executable")]
    fn write_executable_panics_when_the_file_cannot_be_written() {
        let dir = tempfile::tempdir().unwrap();
        super::write_executable(&dir.path().join("missing/program"), "#!/bin/sh\n", 0o755);
    }

    #[test]
    fn this_binary_never_reaches_the_real_app_folder() {
        assert!(
            crate::paths::path_root_override().is_some(),
            "the lib test binary runs without a BIOROUTER_PATH_ROOT, so every resolver reaches the \
             developer's real folders"
        );
        // Resolve the way every store does.
        let _ = crate::paths::platform_dirs();
        let _ = crate::paths::config_dir();
        let _ = crate::knowledge::paths::knowledge_root();
        assert!(
            crate::app_folder::process_move().is_none(),
            "a resolver ran the Windows folder move in a test binary; only `biorouterd agent` may"
        );
        assert!(
            !crate::app_folder::process_holds_a_lock(),
            "a test took the lock beside the real folder earlier releases used"
        );
    }
}
