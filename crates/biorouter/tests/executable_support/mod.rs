//! Writing a program that a test, or the code under test, then runs.
//!
//! ⚠ Linux refuses to `exec` a file that any process holds open for writing (`ETXTBSY`,
//! "Text file busy", os error 26). A file this test process writes with `std::fs::write` is
//! open here while the write runs, and close-on-exec acts only at exec: a test on another
//! thread that forks or `posix_spawn`s in that moment hands its child a copy of the write
//! descriptor that lives until the child's own exec, and running the file in that window
//! fails. macOS allows the exec, so the race shows only on Linux CI, at random (measured on
//! Linux 6.12: 690 to 732 of 12,000 runs failed with the write in process, none of 12,000
//! with a child writing). A file a child shell writes is never open in this process, so no
//! fork here can carry its descriptor.
//!
//! The library's `test_sandbox::write_executable` does the same for the library's own tests.
//! It is `pub(crate)` and compiled only under the library's `#[cfg(test)]`, so an integration
//! binary cannot reach it; each binary that writes a program declares this module instead,
//! with `mod executable_support;`. It is Unix only.
//!
//! A fake written before `main` (in a `#[ctor]`, while no other thread exists) or behind a
//! `OnceLock` is written here too, so that moving the write somewhere else later cannot bring
//! the race back.

#![cfg(unix)]

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// Write `contents` to `path` and give it permission bits `mode`, from a child `/bin/sh`, and
/// wait for it. An existing file is truncated and rewritten in place. Panics, with the
/// shell's error output, when the file cannot be written or its mode cannot be set.
pub fn write_executable(path: &Path, contents: impl AsRef<[u8]>, mode: u32) {
    // `cat` writes the file and `chmod` sets its mode. When the file cannot be opened or
    // written, the shell still reads its input to the end before it fails, so this process
    // never writes into a closed pipe: in a `#[ctor]`, which runs before the Rust runtime
    // ignores SIGPIPE, that would end the process with no message.
    let script = r#"if cat > "$1"; then chmod "$2" "$1"; else cat > /dev/null; exit 1; fi"#;
    let mut writer = Command::new("/bin/sh")
        .args(["-c", script, "sh"])
        .arg(path)
        .arg(format!("{mode:o}"))
        // The system's own `cat` and `chmod`, never a stand-in a test put on `PATH`.
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|error| {
            panic!(
                "could not start /bin/sh to write {}: {error}",
                path.display()
            )
        });
    // The standard input is dropped at the end of this statement, which is the end of file
    // `cat` waits for.
    let written = writer
        .stdin
        .take()
        .expect("sh's standard input is piped")
        .write_all(contents.as_ref());
    let output = writer.wait_with_output().unwrap_or_else(|error| {
        panic!(
            "could not wait for /bin/sh writing {}: {error}",
            path.display()
        )
    });
    assert!(
        output.status.success() && written.is_ok(),
        "/bin/sh could not write {} with mode {mode:o} ({}; sending the contents: {written:?}):\n{}",
        path.display(),
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(test)]
mod tests {
    /// The helper writes exactly the bytes it is given, at a path with a space in it, sets
    /// the mode asked for, and a rewrite replaces the whole file and its mode.
    #[test]
    fn write_executable_writes_a_program_that_runs_with_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("a fake program");
        let script = "#!/bin/sh\nprintf 'ran %s' \"$1\"\n";
        super::write_executable(&program, script, 0o700);
        assert_eq!(std::fs::read_to_string(&program).unwrap(), script);
        let mode =
            |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode(&program), 0o700);
        let output = std::process::Command::new(&program)
            .arg("once")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"ran once");

        super::write_executable(&program, "#!/bin/sh\nexit 3\n", 0o755);
        assert_eq!(
            std::fs::read_to_string(&program).unwrap(),
            "#!/bin/sh\nexit 3\n"
        );
        assert_eq!(mode(&program), 0o755);
        let status = std::process::Command::new(&program).status().unwrap();
        assert_eq!(status.code(), Some(3));
    }

    /// A file that cannot be written fails the test that asked for it, naming the path,
    /// rather than leaving a later spawn to trip over a missing program.
    #[test]
    #[should_panic(expected = "could not write")]
    fn write_executable_panics_when_the_file_cannot_be_written() {
        let dir = tempfile::tempdir().unwrap();
        super::write_executable(
            &dir.path().join("missing folder/program"),
            "#!/bin/sh\n",
            0o700,
        );
    }
}
