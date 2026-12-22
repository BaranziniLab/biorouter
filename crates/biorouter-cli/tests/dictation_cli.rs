//! `biorouter dictation`'s model commands, through the real binary (PR-11,
//! `testing-and-release.md`, "Models and installer"). Offline: nothing here downloads.
//!
//! * `install` refuses in an agent's shell (`BIOROUTER_TERMINAL=1`) even with `--yes`,
//!   needs `--yes` without a terminal, and `--system` needs root or Administrator; all
//!   three exit 2 with their sentence alone;
//! * `install --from` identifies a renamed file by its SHA-256, installs it with its
//!   license and `installed.json`, and lists the file it did not recognize;
//! * with managed `model_downloads: false`, `install` refuses with the policy's own
//!   sentence (the same text as `status.policy.install.reason`), and a verified file the
//!   administrator placed in `models_dir` is found, with `location: managed`;
//! * `urls` prints each file's URL, size and SHA-256;
//! * `verify` hashes again and deletes a failing copy in this account's folder;
//! * `remove` is never refused by policy; the voice detector stays while another speech
//!   model in the folder needs it or is being installed, and goes with the last one;
//!   `remove` given the detector's id refuses while a speech model needs it;
//! * with downloads off, `install --system --from` into the managed folder is the one
//!   install admitted (as root; elsewhere it stops at the root check);
//! * `use` refuses an unknown id, an uninstalled model, and a `.en` model while the
//!   language is not English (MSG-LANGUAGE-EN);
//! * `list --format json` rates every catalog model;
//! * (PR-23, DD-56) `install --suggest-from-chats` and `--no-suggest-from-chats` decide the
//!   `dictionary` capability at the first verified install, which writes the activation
//!   marker whatever they say, and `--yes` alone keeps what the configuration holds: on in a
//!   fresh configuration (owner, 2026-11-19), off where it was saved off; a later install neither
//!   asks again nor changes the choice, and given either flag says the earlier choice
//!   stands (MSG-SUGGEST-KEPT); under a managed `dictionary_agent_writes: false` the first
//!   install's `--suggest-from-chats` is answered with the policy's sentence; without a
//!   terminal and in an agent's shell nothing is asked, and at a pseudo terminal the
//!   question comes first unless a flag answers it;
//! * `biorouter transcribe` (PR-12): `jfk.wav` with the `for-tests` model exits 3 with
//!   `{schema: 1, error_code: "no_speech", message}`, from a file and from standard input;
//!   generated silence exits 3 before any worker is needed; both hold in an agent's shell
//!   (`BIOROUTER_TERMINAL=1`); a recording under half a second exits 3; Opus and WebM
//!   exit 1 with the `ffmpeg` line; a missing file exits 1; no model, an unknown or
//!   uninstalled model, a language the model cannot take and a managed `enabled: false`
//!   exit 2 with their sentences.
//!
//! Ignored, for the accuracy workflow and by hand: MP3, M4A, AAC (ADTS), Ogg Vorbis and Ogg
//! FLAC files encoded by `ffmpeg` decode to the expected length, while Opus, WebM and Apple
//! Lossless are refused with the `ffmpeg` line (PR-12b, O-39); `transcribe` with the real
//! catalog models in `BIOROUTER_DICTATION_MODELS_DIR` writes the JFK sentence and reports
//! its timings, from the WAV and from its M4A, AAC and Ogg Vorbis copies, and turbo told
//! `--language auto` reports the language it detected; and
//! (PR-14, DD-77) `transcribe --session <a private chat>` at a pseudo terminal with a
//! private model configured reaches the private terms, while the same run in an agent's
//! shell (`BIOROUTER_TERMINAL=1`) is public and writes none of them; and (PR-14b) once its
//! text is written, `transcribe` raises the `uses` of the terms the text holds, while
//! `--no-dictionary` and an agent's shell raise none.
//!
//! The vendored detector fixture is byte identical to the production detector, so it
//! stands in for a real catalog file. A speech model is 264 MB or more, so the cases
//! that need one plant a file whose bytes are wrong: `remove` deletes by path, and
//! everything that reads a model verifies it first.

// Redirects this binary's Biorouter data/config/state dirs at a throwaway root before
// `main`, as every test binary here does.
#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;

const VAD_ID: &str = "silero-vad-v6.2.0";
const VAD_FILE: &str = "ggml-silero-v6.2.0.bin";
const SMALL_EN: &str = "whisper-small.en-q8_0";
const TURBO: &str = "whisper-large-v3-turbo-q5_0";

fn biorouter() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_biorouter"))
}

fn detector_fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../vendor/whisper.cpp/source/models/for-tests-silero-v6.2.0-ggml.bin")
}

/// A fresh Biorouter root and HOME.
fn sandbox() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("home")).unwrap();
    root
}

fn models_dir(root: &Path) -> PathBuf {
    root.join("data").join("dictation").join("models")
}

/// Runs `biorouter dictation <args>` under `root`, with stdin closed (no terminal) and
/// no dictation variables from the caller's environment.
fn run(root: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut command = Command::new(biorouter());
    command
        .arg("dictation")
        .args(args)
        .env("BIOROUTER_PATH_ROOT", root)
        .env("HOME", root.join("home"))
        .env("BIOROUTER_DISABLE_KEYRING", "true")
        .env_remove("BIOROUTER_TERMINAL")
        .env_remove("BIOROUTER_DICTATION_MODELS_DIR")
        .env_remove("BIOROUTER_DICTATION_MODEL_MIRROR")
        .env_remove("BIOROUTER_DICTATION_WORKER")
        .stdin(Stdio::null());
    for (key, value) in env {
        command.env(key, value);
    }
    command.output().expect("run biorouter")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|e| panic!("not JSON ({e}): {}", stdout(output)))
}

/// Whether this build and processor can install at all; the refusal tests below hold
/// either way, the install tests need it.
fn can_install() -> bool {
    biorouter::dictation::service::spawn_refusal().is_none()
}

/// The refusal's sentence alone on stderr, exit 2.
fn assert_refused(output: &Output, sentence: &str) {
    assert_eq!(
        output.status.code(),
        Some(2),
        "{}{}",
        stdout(output),
        stderr(output)
    );
    assert_eq!(
        stderr(output).trim(),
        sentence,
        "stdout: {}",
        stdout(output)
    );
}

const MSG_INSTALL_SHELL: &str =
    "Install the speech model yourself: run this in a terminal, or use Models > Speech models.";

#[test]
fn install_refuses_in_an_agent_shell_even_with_yes() {
    let root = sandbox();
    let agent = [("BIOROUTER_TERMINAL", "1")];
    for args in [
        vec!["install", "--yes", SMALL_EN],
        vec!["install", "--yes"],
        vec![
            "install",
            "--yes",
            "--from",
            detector_fixture().to_str().unwrap(),
        ],
        vec!["pull", "--yes", SMALL_EN],
    ] {
        assert_refused(&run(root.path(), &args, &agent), MSG_INSTALL_SHELL);
    }
    let change =
        "Change speech models yourself: run this in a terminal, or use Models > Speech models.";
    assert_refused(
        &run(root.path(), &["remove", "--yes", SMALL_EN], &agent),
        change,
    );
    assert_refused(&run(root.path(), &["use", SMALL_EN], &agent), change);
    assert!(!models_dir(root.path()).exists(), "nothing may be written");
}

#[test]
fn install_needs_yes_without_a_terminal() {
    let root = sandbox();
    let output = run(root.path(), &["install", SMALL_EN], &[]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    if can_install() {
        assert_eq!(
            stderr(&output).trim(),
            format!("Installing a speech model needs your confirmation at a terminal. To install without one, run: biorouter dictation install --yes {SMALL_EN}")
        );
        // It printed what it would install, and where, before refusing.
        let out = stdout(&output);
        assert!(out.contains("264,477,561 B  sha256 67a179f608ea6114bd3fdb9060e762b588a3fb3bd00c4387971be4d177958067"), "{out}");
        assert!(
            out.contains("github.com/BaranziniLab/biorouter-models"),
            "{out}"
        );
        assert!(
            out.contains(&models_dir(root.path()).display().to_string()),
            "{out}"
        );
    }
    let output = run(
        root.path(),
        &["install", "--from", detector_fixture().to_str().unwrap()],
        &[],
    );
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(!models_dir(root.path()).join(VAD_ID).exists());
}

#[cfg(unix)]
#[test]
fn system_installs_need_root() {
    // SAFETY: geteuid has no preconditions and cannot fail.
    if unsafe { libc::geteuid() } == 0 || !can_install() {
        return;
    }
    let root = sandbox();
    let output = run(
        root.path(),
        &["install", "--system", "--yes", SMALL_EN],
        &[],
    );
    assert_refused(&output, "Installing into the computer's shared folder needs root or Administrator. Run `sudo biorouter dictation install --system`, or leave out --system to install for your account.");
    let output = run(root.path(), &["remove", "--system", "--yes", SMALL_EN], &[]);
    assert_eq!(output.status.code(), Some(2));
}

/// Installs the detector fixture under `root` with `--from`, from a copy named `name`.
fn install_detector_from(root: &Path, name: &str) -> Output {
    let carried = root.join("carried");
    std::fs::create_dir_all(&carried).unwrap();
    std::fs::copy(detector_fixture(), carried.join(name)).unwrap();
    std::fs::write(carried.join("notes.txt"), b"not a model").unwrap();
    run(
        root,
        &["install", "--yes", "--from", carried.to_str().unwrap()],
        &[],
    )
}

#[test]
fn from_installs_a_renamed_file_by_hash_and_reports_the_rest() {
    if !can_install() {
        return;
    }
    let root = sandbox();
    let output = install_detector_from(root.path(), "downloaded-detector.data");
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let out = stdout(&output);
    let installed = models_dir(root.path()).join(VAD_ID).join(VAD_FILE);
    assert!(
        out.contains(&format!("Installed {VAD_ID} ({})", installed.display())),
        "{out}"
    );
    assert!(
        out.contains("notes.txt is not a Biorouter model file"),
        "{out}"
    );
    assert_eq!(
        std::fs::read(&installed).unwrap(),
        std::fs::read(detector_fixture()).unwrap()
    );
    assert!(models_dir(root.path())
        .join(VAD_ID)
        .join("LICENSE-silero-vad.txt")
        .is_file());
    let record: Value = serde_json::from_slice(
        &std::fs::read(models_dir(root.path()).join(VAD_ID).join("installed.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(record["source"], "import");
    assert_eq!(record["release_tag"], "stt-silero-vad-v6.2.0-r1");

    let status = json(&run(root.path(), &["status", "--format", "json"], &[]));
    let models = status["models"].as_array().unwrap();
    assert_eq!(models.len(), 1, "{status}");
    assert_eq!(models[0]["id"], VAD_ID);
    assert_eq!(models[0]["location"], "user");
    assert_eq!(models[0]["verified"], true);
    // A detector alone is not a dictation model.
    assert_eq!(status["active_model"], Value::Null);

    // The same file again is already there; a folder with nothing known fails.
    let again = install_detector_from(root.path(), "again.bin");
    assert_eq!(again.status.code(), Some(0));
    assert!(stdout(&again).contains(&format!("{VAD_ID} is already installed")));
    let empty = root.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    std::fs::write(empty.join("x.bin"), b"lmgg").unwrap();
    let none = run(
        root.path(),
        &["install", "--yes", "--from", empty.to_str().unwrap()],
        &[],
    );
    assert_eq!(none.status.code(), Some(1));
    assert!(
        stderr(&none).contains("matches a Biorouter model"),
        "{}",
        stderr(&none)
    );
}

/// The question `install` asks a person at a terminal (PR-23, DD-56).
const SUGGEST_QUESTION: &str = "Suggest dictionary words from your chats?";
/// The start of MSG-IMPORT-CONFIRM, the question `install --from` asks next.
const IMPORT_QUESTION: &str = "Install the speech model files in";
const ACTIVATION_MARKER: &str = "dictation_dictionary_activation_version";

/// What `biorouter dictionary settings` under `root` says of the `dictionary`
/// capability: `on` or `off`.
fn suggestions(root: &Path) -> String {
    let output = Command::new(biorouter())
        .args(["dictionary", "settings"])
        .env("BIOROUTER_PATH_ROOT", root)
        .env("HOME", root.join("home"))
        .env("BIOROUTER_DISABLE_KEYRING", "true")
        .env_remove("BIOROUTER_TERMINAL")
        .stdin(Stdio::null())
        .output()
        .expect("run biorouter");
    assert!(output.status.success(), "{}", stderr(&output));
    stdout(&output)
        .lines()
        .find_map(|line| line.strip_prefix("suggest_from_chats: "))
        .unwrap_or_else(|| panic!("no suggest_from_chats line: {}", stdout(&output)))
        .to_string()
}

/// A configuration under `root` that saved the `dictionary` capability off, as an existing
/// person's choice does, with no activation marker yet.
fn save_suggestions_off(root: &Path) {
    let dir = root.join("config");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("config.yaml"),
        "computer_use_capabilities_version: 2\nextensions:\n  dictionary:\n    enabled: false\n    type: platform\n    name: dictionary\n    description: Saved off\n    bundled: true\n    available_tools: []\n",
    )
    .unwrap();
    assert_eq!(suggestions(root), "off", "the saved choice reads back");
}

/// The activation marker in `root`'s configuration file, or `None` when nothing wrote it.
fn activation_marker(root: &Path) -> Option<u64> {
    let file = root.join("config").join("config.yaml");
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => panic!("{}: {e}", file.display()),
    };
    let values: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
    values
        .get(ACTIVATION_MARKER)
        .map(|value| value.as_u64().expect("the marker is a number"))
}

/// Installs the detector fixture under `root` with `install --yes <flags> --from`, after
/// deleting any copy an earlier install placed, so each call is a verified install.
fn install_detector_with(root: &Path, flags: &[&str]) -> Output {
    let _ = std::fs::remove_dir_all(models_dir(root));
    let carried = root.join("carried-for-suggest");
    std::fs::create_dir_all(&carried).unwrap();
    std::fs::copy(detector_fixture(), carried.join("detector.bin")).unwrap();
    let mut args = vec!["install", "--yes"];
    args.extend_from_slice(flags);
    args.extend(["--from", carried.to_str().unwrap()]);
    let output = run(root, &args, &[]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{args:?}: {}",
        stderr(&output)
    );
    assert!(
        stdout(&output).contains(&format!("Installed {VAD_ID}")),
        "a verified install: {}",
        stdout(&output)
    );
    assert!(
        !stderr(&output).contains(SUGGEST_QUESTION),
        "{}",
        stderr(&output)
    );
    output
}

/// PR-23, DD-56: `--suggest-from-chats` and `--no-suggest-from-chats` answer the question
/// `install` asks at a terminal, and that answer is what the first verified install hands
/// to `activation.rs`. The marker is written whatever the answer; the `dictionary`
/// capability is off only after `--no-suggest-from-chats`, and `--yes` without either flag
/// keeps what the configuration holds: on in a fresh configuration (owner, 2026-11-19), and
/// off where the person saved it off, because a script never shows the question. The two
/// flags cannot be given together.
#[test]
fn the_suggest_flags_decide_the_dictionary_capability_at_the_first_verified_install() {
    if !can_install() {
        return;
    }
    for (saved_off, flags, expected) in [
        (false, &["--suggest-from-chats"][..], "on"),
        (false, &["--no-suggest-from-chats"][..], "off"),
        (false, &[][..], "on"),
        (true, &["--suggest-from-chats"][..], "on"),
        (true, &[][..], "off"),
    ] {
        let root = sandbox();
        if saved_off {
            save_suggestions_off(root.path());
        } else {
            assert_eq!(
                suggestions(root.path()),
                "on",
                "a fresh configuration has it on"
            );
        }
        assert_eq!(activation_marker(root.path()), None);
        install_detector_with(root.path(), flags);
        assert_eq!(
            activation_marker(root.path()),
            Some(1),
            "{saved_off} {flags:?}"
        );
        assert_eq!(suggestions(root.path()), expected, "{saved_off} {flags:?}");
    }

    let root = sandbox();
    let both = run(
        root.path(),
        &[
            "install",
            "--yes",
            "--suggest-from-chats",
            "--no-suggest-from-chats",
            "--from",
            detector_fixture().to_str().unwrap(),
        ],
        &[],
    );
    assert_eq!(both.status.code(), Some(2), "{}", stderr(&both));
    assert!(
        stderr(&both).contains("cannot be used with"),
        "{}",
        stderr(&both)
    );
    assert!(!models_dir(root.path()).exists());
    assert_eq!(activation_marker(root.path()), None);
}

/// DD-56: the question is the first verified install's alone. Once the marker records a
/// choice a later install changes nothing: `--yes` alone leaves on a capability the first
/// install turned on, and `--suggest-from-chats` leaves off one the first install left
/// off ("a later off sticks"). Only the person's own switch changes it then.
#[test]
fn a_later_install_keeps_the_choice_the_first_install_made() {
    if !can_install() {
        return;
    }
    let on_first = sandbox();
    install_detector_with(on_first.path(), &["--suggest-from-chats"]);
    assert_eq!(suggestions(on_first.path()), "on");
    install_detector_with(on_first.path(), &[]);
    assert_eq!(
        suggestions(on_first.path()),
        "on",
        "a later `install --yes` turned the capability off"
    );
    install_detector_with(on_first.path(), &["--no-suggest-from-chats"]);
    assert_eq!(
        suggestions(on_first.path()),
        "on",
        "a later install answered a question it no longer asks"
    );
    assert_eq!(activation_marker(on_first.path()), Some(1));

    let off_first = sandbox();
    install_detector_with(off_first.path(), &["--no-suggest-from-chats"]);
    assert_eq!(suggestions(off_first.path()), "off");
    install_detector_with(off_first.path(), &["--suggest-from-chats"]);
    assert_eq!(
        suggestions(off_first.path()),
        "off",
        "a later install turned the capability on"
    );
    assert_eq!(activation_marker(off_first.path()), Some(1));
}

/// PR-23, DD-56: under a managed `dictionary_agent_writes: false` a first install cannot
/// turn the capability on, as `dictionary settings --suggest-from-chats on` cannot and the
/// desktop does not show its box. The model still installs, the explicit flag is answered
/// with a warning, and the capability stays off.
#[test]
fn a_managed_rule_against_agent_writes_keeps_the_capability_off_at_install() {
    if !can_install() {
        return;
    }
    let root = sandbox();
    write_managed(root.path(), "  dictionary_agent_writes: false\n");
    let output = install_detector_with(root.path(), &["--suggest-from-chats"]);
    assert_eq!(suggestions(root.path()), "off", "{}", stderr(&output));
    assert_eq!(activation_marker(root.path()), Some(1));
    assert_eq!(
        stderr(&output).trim(),
        biorouter::permission::managed_inspector::MANAGED_DENY_REASON,
        "the refused flag is answered with the policy's reason"
    );
}

/// MSG-SUGGEST-KEPT.
const MSG_SUGGEST_KEPT: &str = "This install keeps your earlier choice about suggesting dictionary words from your chats; to change it, run `biorouter dictionary settings --suggest-from-chats` with on or off, or use Suggest dictionary words from my chats on the Models page.";

/// DD-56: a later verified install given either flag keeps the recorded choice and says
/// so, naming the switch that changes it (MSG-SUGGEST-KEPT). The first install's flag and
/// a later install without a flag print nothing of the kind.
#[test]
fn a_later_install_given_a_flag_says_the_earlier_choice_stands() {
    if !can_install() {
        return;
    }
    let root = sandbox();
    let first = install_detector_with(root.path(), &["--no-suggest-from-chats"]);
    assert!(
        !stderr(&first).contains(MSG_SUGGEST_KEPT),
        "{}",
        stderr(&first)
    );
    for flags in [
        &["--suggest-from-chats"][..],
        &["--no-suggest-from-chats"][..],
    ] {
        let later = install_detector_with(root.path(), flags);
        assert_eq!(stderr(&later).trim(), MSG_SUGGEST_KEPT, "{flags:?}");
        assert_eq!(suggestions(root.path()), "off", "{flags:?}");
    }
    let plain = install_detector_with(root.path(), &[]);
    assert!(
        !stderr(&plain).contains(MSG_SUGGEST_KEPT),
        "{}",
        stderr(&plain)
    );
    assert_eq!(activation_marker(root.path()), Some(1));
}

/// PR-23: without a terminal `install` asks nothing, with or without a suggest flag, and
/// stops for want of `--yes` before anything is installed; in an agent's shell it refuses
/// before any question even with `--yes`. Neither writes the marker or turns on the
/// `dictionary` capability a person saved off.
#[test]
fn install_asks_nothing_about_suggestions_without_a_terminal_or_in_an_agent_shell() {
    let root = sandbox();
    save_suggestions_off(root.path());
    let from = detector_fixture();
    let from = from.to_str().unwrap();
    for flags in [&[][..], &["--suggest-from-chats"][..]] {
        let mut args = vec!["install"];
        args.extend_from_slice(flags);
        args.extend(["--from", from]);
        let output = run(root.path(), &args, &[]);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{args:?}: {}",
            stderr(&output)
        );
        assert!(
            !stderr(&output).contains(SUGGEST_QUESTION),
            "{}",
            stderr(&output)
        );
        if can_install() {
            assert_eq!(
                stderr(&output).trim(),
                format!("Installing a speech model needs your confirmation at a terminal. To install without one, run: biorouter dictation install --yes --from {from}")
            );
        }

        let mut args = vec!["install", "--yes"];
        args.extend_from_slice(flags);
        args.extend(["--from", from]);
        assert_refused(
            &run(root.path(), &args, &[("BIOROUTER_TERMINAL", "1")]),
            MSG_INSTALL_SHELL,
        );
    }
    assert!(!models_dir(root.path()).exists(), "nothing was installed");
    assert_eq!(activation_marker(root.path()), None);
    assert_eq!(suggestions(root.path()), "off");
}

/// How a run at a pseudo terminal ended.
#[cfg(unix)]
struct AtATerminal {
    /// It showed one of the questions it was watched for, and was ended there unanswered.
    asked: bool,
    /// Its exit code, when it ended by itself.
    code: Option<i32>,
    /// Everything it wrote.
    shown: String,
}

/// Runs `biorouter dictation <args>` under `root` with standard input, output and error on
/// a pseudo terminal, so `prompt_can_run()` is true, as for a person at a terminal. The
/// run is ended, unanswered, as soon as the terminal shows one of `questions`.
#[cfg(unix)]
fn dictation_at_a_terminal(
    root: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    questions: &[&str],
) -> AtATerminal {
    use std::io::Read;
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    let (mut master, mut slave) = (-1, -1);
    // A wide window, so no question is cut or wrapped to fit.
    let mut size = libc::winsize {
        ws_row: 50,
        ws_col: 400,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: openpty writes two new descriptors into `master` and `slave` and reads the
    // window size from `size`, which outlives the call; the name and the terminal
    // settings are not asked for.
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    };
    assert_eq!(rc, 0, "openpty: {}", std::io::Error::last_os_error());
    // SAFETY: both descriptors are open and owned by nothing else.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    let mut command = Command::new(biorouter());
    command
        .arg("dictation")
        .args(args)
        .env("BIOROUTER_PATH_ROOT", root)
        .env("HOME", root.join("home"))
        .env("BIOROUTER_DISABLE_KEYRING", "true")
        .env_remove("BIOROUTER_TERMINAL")
        .env_remove("BIOROUTER_DICTATION_MODELS_DIR")
        .env_remove("BIOROUTER_DICTATION_MODEL_MIRROR")
        .env_remove("BIOROUTER_DICTATION_WORKER")
        .stdin(Stdio::from(slave.try_clone().expect("a second descriptor")))
        .stdout(Stdio::from(slave.try_clone().expect("a third descriptor")))
        .stderr(Stdio::from(slave));
    for (key, value) in env {
        command.env(key, value);
    }
    let mut child = command.spawn().expect("run biorouter");
    // The command holds this process's copies of the terminal's other end; dropping it
    // closes them, so the terminal ends when the child does.
    drop(command);
    let written = Arc::new(Mutex::new(Vec::new()));
    let reader = {
        let written = Arc::clone(&written);
        std::thread::spawn(move || {
            let mut terminal = std::fs::File::from(master);
            let mut buf = [0u8; 4096];
            while let Ok(n) = terminal.read(&mut buf) {
                if n == 0 {
                    break;
                }
                written.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        })
    };
    let shown = || String::from_utf8_lossy(&written.lock().unwrap()).into_owned();
    let deadline = Instant::now() + Duration::from_secs(120);
    let (asked, code) = loop {
        if let Some(status) = child.try_wait().expect("poll biorouter") {
            break (false, status.code());
        }
        if questions.iter().any(|question| shown().contains(question)) {
            child.kill().expect("end biorouter at its question");
            child.wait().expect("reap biorouter");
            break (true, None);
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "biorouter neither ended nor asked within two minutes; it showed:\n{}",
                shown()
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    // Wait a little for the drain, never for ever.
    let drained = Instant::now() + Duration::from_secs(2);
    while !reader.is_finished() && Instant::now() < drained {
        std::thread::sleep(Duration::from_millis(20));
    }
    AtATerminal {
        asked,
        code,
        shown: shown(),
    }
}

/// PR-23 at a pseudo terminal: with no flag the install's first question is "Suggest
/// dictionary words from your chats?"; `--suggest-from-chats` answers it, so the install's
/// own confirmation comes first; in an agent's shell the install refuses before any
/// question; and once a first install recorded the choice, a later install does not ask
/// again (DD-56). Each run is ended at its first question, so it installs nothing.
#[cfg(unix)]
#[test]
fn at_a_terminal_install_asks_about_suggestions_only_until_a_choice_is_recorded() {
    if !can_install() {
        return;
    }
    let root = sandbox();
    let from = detector_fixture();
    let from = from.to_str().unwrap();
    let questions = [SUGGEST_QUESTION, IMPORT_QUESTION];

    let plain = dictation_at_a_terminal(root.path(), &["install", "--from", from], &[], &questions);
    assert!(plain.asked, "{}", plain.shown);
    assert!(plain.shown.contains(SUGGEST_QUESTION), "{}", plain.shown);
    assert!(!plain.shown.contains(IMPORT_QUESTION), "{}", plain.shown);

    let flagged = dictation_at_a_terminal(
        root.path(),
        &["install", "--suggest-from-chats", "--from", from],
        &[],
        &questions,
    );
    assert!(flagged.asked, "{}", flagged.shown);
    assert!(flagged.shown.contains(IMPORT_QUESTION), "{}", flagged.shown);
    assert!(
        !flagged.shown.contains(SUGGEST_QUESTION),
        "{}",
        flagged.shown
    );

    let agent = dictation_at_a_terminal(
        root.path(),
        &["install", "--from", from],
        &[("BIOROUTER_TERMINAL", "1")],
        &questions,
    );
    assert!(!agent.asked, "{}", agent.shown);
    assert_eq!(agent.code, Some(2), "{}", agent.shown);
    assert!(agent.shown.contains(MSG_INSTALL_SHELL), "{}", agent.shown);

    assert!(!models_dir(root.path()).exists(), "nothing was installed");
    assert_eq!(activation_marker(root.path()), None);

    install_detector_with(root.path(), &["--no-suggest-from-chats"]);
    std::fs::remove_dir_all(models_dir(root.path())).unwrap();
    let later = dictation_at_a_terminal(root.path(), &["install", "--from", from], &[], &questions);
    assert!(later.asked, "{}", later.shown);
    assert!(later.shown.contains(IMPORT_QUESTION), "{}", later.shown);
    assert!(
        !later.shown.contains(SUGGEST_QUESTION),
        "a later install asked again: {}",
        later.shown
    );
    assert_eq!(suggestions(root.path()), "off");
}

/// A managed policy in the sandbox: owned by this account and not group writable, as
/// `managed::trust` requires.
fn write_managed(root: &Path, block: &str) {
    let dir = root.join("managed");
    std::fs::create_dir_all(&dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let file = dir.join("managed-policy.yaml");
    std::fs::write(&file, format!("dictation:\n{block}")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
}

#[test]
fn downloads_off_refuses_and_the_managed_folder_is_used() {
    if !can_install() {
        return;
    }
    let root = sandbox();
    let admin = root.path().join("admin-models");
    std::fs::create_dir_all(&admin).unwrap();
    std::fs::copy(detector_fixture(), admin.join(VAD_FILE)).unwrap();
    write_managed(
        root.path(),
        &format!(
            "  model_downloads: false\n  models_dir: {}\n",
            admin.display()
        ),
    );
    let status = json(&run(root.path(), &["status", "--format", "json"], &[]));
    let reason = status["policy"]["install"]["reason"]
        .as_str()
        .expect("downloads off has a reason")
        .to_string();
    assert!(reason.contains(&admin.display().to_string()), "{reason}");
    assert_eq!(status["install"]["reason"], reason.as_str());
    assert_eq!(status["models"][0]["id"], VAD_ID);
    assert_eq!(status["models"][0]["location"], "managed");
    assert_eq!(
        status["models"][0]["path"],
        admin.join(VAD_FILE).display().to_string()
    );

    let output = run(root.path(), &["install", "--yes", SMALL_EN], &[]);
    assert_refused(&output, &reason);
    // `--from` into this account's folder would never be read while the managed folder
    // is the only source, so it is refused the same way.
    let output = install_detector_from(root.path(), "d.bin");
    assert_refused(&output, &reason);
}

/// The one install downloads off admits: `--system --from` when the computer's shared
/// folder is the managed `models_dir`. Under `BIOROUTER_PATH_ROOT` the shared folder is
/// `<root>/system/dictation/models`. As root it installs and `status` finds the detector
/// at `location: managed`; as anyone else it stops at the root check, which comes first.
#[test]
fn downloads_off_admits_system_from_into_the_managed_folder() {
    if !can_install() {
        return;
    }
    let root = sandbox();
    let shared = root.path().join("system").join("dictation").join("models");
    write_managed(
        root.path(),
        &format!(
            "  model_downloads: false\n  models_dir: {}\n",
            shared.display()
        ),
    );
    let carried = root.path().join("carried");
    std::fs::create_dir_all(&carried).unwrap();
    std::fs::copy(detector_fixture(), carried.join("d.bin")).unwrap();
    let output = run(
        root.path(),
        &[
            "install",
            "--system",
            "--yes",
            "--from",
            carried.join("d.bin").to_str().unwrap(),
        ],
        &[],
    );
    if !biorouter::dictation::models::running_as_administrator() {
        assert_refused(&output, "Installing into the computer's shared folder needs root or Administrator. Run `sudo biorouter dictation install --system`, or leave out --system to install for your account.");
        return;
    }
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let status = json(&run(root.path(), &["status", "--format", "json"], &[]));
    assert_eq!(status["models"][0]["id"], VAD_ID);
    assert_eq!(status["models"][0]["location"], "managed");
}

#[test]
fn urls_prints_address_size_and_sha256() {
    let root = sandbox();
    let output = run(root.path(), &["urls", SMALL_EN], &[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        stdout(&output),
        "whisper-small.en-q8_0  264,477,561 B  sha256 67a179f608ea6114bd3fdb9060e762b588a3fb3bd00c4387971be4d177958067\n  \
         https://github.com/BaranziniLab/biorouter-models/releases/download/stt-whisper-small.en-q8_0-r1/ggml-small.en-q8_0.bin\n\
         silero-vad-v6.2.0  885,098 B  sha256 2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987\n  \
         https://github.com/BaranziniLab/biorouter-models/releases/download/stt-silero-vad-v6.2.0-r1/ggml-silero-v6.2.0.bin\n"
    );
    let unknown = run(root.path(), &["urls", "whisper-tiny"], &[]);
    assert_refused(
        &unknown,
        "There is no speech model named whisper-tiny. Run `biorouter dictation list` to see the models.",
    );
}

#[test]
fn verify_hashes_again_and_deletes_a_failing_copy() {
    if !can_install() {
        return;
    }
    let root = sandbox();
    assert_eq!(
        install_detector_from(root.path(), "d.bin").status.code(),
        Some(0)
    );
    let ok = run(root.path(), &["verify"], &[]);
    assert_eq!(ok.status.code(), Some(0), "{}", stderr(&ok));
    assert!(
        stdout(&ok).starts_with(&format!("ok      {VAD_ID} (user, ")),
        "{}",
        stdout(&ok)
    );

    // Same size, same modification time, other bytes: only a full hash sees it.
    let installed = models_dir(root.path()).join(VAD_ID).join(VAD_FILE);
    let mtime = std::fs::metadata(&installed).unwrap().modified().unwrap();
    let mut bytes = std::fs::read(&installed).unwrap();
    bytes[1000] ^= 1;
    std::fs::write(&installed, &bytes).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&installed)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    let status = json(&run(root.path(), &["status", "--format", "json"], &[]));
    assert_eq!(
        status["models"][0]["id"], VAD_ID,
        "the record is trusted until verify"
    );
    let failed = run(root.path(), &["verify"], &[]);
    assert_eq!(failed.status.code(), Some(1));
    assert!(
        stdout(&failed).contains("does not match its pin, so it was deleted"),
        "{}",
        stdout(&failed)
    );
    assert!(!installed.exists());
}

#[test]
fn remove_is_never_refused_by_policy_and_takes_the_last_detector_with_it() {
    if !can_install() {
        return;
    }
    let root = sandbox();
    assert_eq!(
        install_detector_from(root.path(), "d.bin").status.code(),
        Some(0)
    );
    // Two planted speech models: `remove` deletes by path; nothing would ever load them.
    let plant = |id: &str, file: &str| {
        let dir = models_dir(root.path()).join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(file), b"lmgg not really").unwrap();
        dir
    };
    let speech = plant(SMALL_EN, "ggml-small.en-q8_0.bin");
    let turbo = plant(TURBO, "ggml-large-v3-turbo-q5_0.bin");
    write_managed(root.path(), "  enabled: false\n");
    // DD-23: the detector stays while another speech model in the folder needs it.
    let output = run(root.path(), &["rm", "--yes", SMALL_EN], &[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains(&format!("Removed {SMALL_EN}")), "{out}");
    assert!(!out.contains(&format!("Removed {VAD_ID}")), "{out}");
    assert!(!speech.exists());
    assert!(models_dir(root.path())
        .join(VAD_ID)
        .join(VAD_FILE)
        .is_file());
    // ... and goes with the last one.
    let output = run(root.path(), &["rm", "--yes", TURBO], &[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains(&format!("Removed {TURBO}")), "{out}");
    assert!(out.contains(&format!("Removed {VAD_ID}")), "{out}");
    assert!(!turbo.exists());
    assert!(!models_dir(root.path()).join(VAD_ID).exists());
    let again = run(root.path(), &["remove", "--yes", SMALL_EN], &[]);
    assert_eq!(again.status.code(), Some(1));
    assert!(
        stderr(&again).contains("is not installed"),
        "{}",
        stderr(&again)
    );
}

/// The voice detector stays while a speech model in its folder is there, or is being
/// installed by another process (whose lock is held): such an install planned its files
/// while the detector was there and does not fetch it again. Found by PR-11's live check,
/// where removing the last installed model during another model's download left that
/// model with "voice detector missing".
#[test]
fn the_detector_stays_while_a_speech_model_needs_it_or_is_being_installed() {
    if !can_install() {
        return;
    }
    let root = sandbox();
    assert_eq!(
        install_detector_from(root.path(), "d.bin").status.code(),
        Some(0)
    );
    let vad = models_dir(root.path()).join(VAD_ID).join(VAD_FILE);
    let turbo = models_dir(root.path()).join(TURBO);
    std::fs::create_dir_all(&turbo).unwrap();
    std::fs::write(
        turbo.join("ggml-large-v3-turbo-q5_0.bin"),
        b"lmgg not really",
    )
    .unwrap();
    // The detector's own id is refused while a speech model needs it (MSG-DETECTOR-NEEDED).
    assert_refused(
        &run(root.path(), &["remove", "--yes", VAD_ID], &[]),
        "whisper-large-v3-turbo-q5_0 needs silero-vad-v6.2.0; it is removed with the last speech model that needs it.",
    );
    assert!(vad.is_file());

    // Another process is installing small.en and holds its lock.
    let small = models_dir(root.path()).join(SMALL_EN);
    std::fs::create_dir_all(&small).unwrap();
    let held = std::fs::File::create(small.join(".lock")).unwrap();
    held.lock().unwrap();
    let output = run(root.path(), &["remove", "--yes", TURBO], &[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains(&format!("Removed {TURBO}")), "{out}");
    assert!(!out.contains(&format!("Removed {VAD_ID}")), "{out}");
    assert!(vad.is_file());
    assert_refused(
        &run(root.path(), &["remove", "--yes", VAD_ID], &[]),
        "whisper-small.en-q8_0 needs silero-vad-v6.2.0; it is removed with the last speech model that needs it.",
    );
    held.unlock().unwrap();
    drop(held);

    // Nothing needs it now, so it may go on its own.
    let output = run(root.path(), &["remove", "--yes", VAD_ID], &[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        stdout(&output).contains(&format!("Removed {VAD_ID}")),
        "{}",
        stdout(&output)
    );
    assert!(!vad.exists());
}

#[test]
fn use_checks_the_id_the_language_and_the_files() {
    let root = sandbox();
    assert_refused(
        &run(root.path(), &["use", "whisper-nope"], &[]),
        "There is no speech model named whisper-nope. Run `biorouter dictation list` to see the models.",
    );
    assert_refused(
        &run(root.path(), &["use", VAD_ID], &[]),
        "There is no speech model named silero-vad-v6.2.0. Run `biorouter dictation list` to see the models.",
    );
    assert_refused(
        &run(root.path(), &["use", "whisper-large-v3-turbo-q5_0"], &[]),
        "whisper-large-v3-turbo-q5_0 is not installed on this computer. Run `biorouter dictation install whisper-large-v3-turbo-q5_0`.",
    );
    let config = root.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("config.yaml"),
        "BIOROUTER_DICTATION_LANGUAGE: fr\n",
    )
    .unwrap();
    assert_refused(
        &run(root.path(), &["use", SMALL_EN], &[]),
        "whisper-small.en-q8_0 understands only English. Choose a multilingual model for other languages, or set the language to English.",
    );
}

#[test]
fn list_rates_every_catalog_model() {
    let root = sandbox();
    let output = run(root.path(), &["list", "--format", "json"], &[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let list = json(&output);
    let models = list["models"].as_array().unwrap();
    let ids: Vec<&str> = models.iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["whisper-large-v3-turbo-q5_0", SMALL_EN, VAD_ID]);
    let suitabilities = [
        "recommended",
        "suitable",
        "too_slow",
        "below_minimum",
        "unsupported_cpu",
        "unknown",
    ];
    for model in models {
        assert!(
            suitabilities.contains(&model["suitability"].as_str().unwrap()),
            "{model}"
        );
        assert_eq!(model["installed"], false);
    }
    let class = biorouter::dictation::hardware::HostFacts::current().class;
    let has_default = biorouter::dictation::catalog::CATALOG
        .default_for(class)
        .is_some();
    assert_eq!(
        models.iter().filter(|m| m["recommended"] == true).count(),
        usize::from(has_default),
        "one recommended model on a supported host"
    );
    let text = run(root.path(), &["ls"], &[]);
    assert_eq!(text.status.code(), Some(0));
    assert!(stdout(&text).contains("not installed"));
}

// ---- biorouter transcribe (PR-12) -------------------------------------------------

const JFK_TEXT: &str = "And so my fellow Americans, ask not what your country can do for you, ask what you can do for your country.";

/// Words, case folded, without punctuation: the catalog models agree on the JFK words
/// and not on its commas (`whisper-small.en-q8_0` writes "And so, my fellow Americans,
/// ... for you. Ask what ..." [M]).
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn vendored(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../vendor/whisper.cpp/source")
        .join(relative)
}

fn jfk_wav() -> PathBuf {
    vendored("samples/jfk.wav")
}

/// The first 2 s of `jfk.wav`, written to `dir`: real speech, so the detector passes it on
/// and the model decodes it, for the tests that check a flag, an input or a sentence. The
/// `for-tests` model answers every recording with nothing, so a longer one proves no more
/// there and costs a detector pass per 32 ms of it.
fn short_speech_wav(dir: &Path) -> PathBuf {
    // 16 kHz mono 16 bit, the format `wav_of` writes. The samples follow the data chunk's
    // name and its size.
    let bytes = std::fs::read(jfk_wav()).expect("jfk.wav");
    let data = bytes
        .windows(4)
        .position(|name| name == b"data")
        .expect("a data chunk")
        + 8;
    let pcm: Vec<i16> = bytes[data..data + 2 * 16_000 * 2]
        .chunks_exact(2)
        .map(|sample| i16::from_le_bytes([sample[0], sample[1]]))
        .collect();
    let path = dir.join("jfk-2s.wav");
    std::fs::write(&path, wav_of(&pcm)).expect("write the clip");
    path
}

/// Held while a `biorouter transcribe` runs, so this binary's tests start one engine worker
/// at a time. The voice detector inside whisper.cpp's decode always uses 4 threads and
/// ggml's threads spin at every barrier, once per node of a graph that runs for each 32 ms
/// of audio. Three workers at once on a 4 core machine took 134 s where one took 0.8 s
/// (2026-12-21), and 286 s on GitHub's ubuntu runner. No test here is about two
/// transcriptions at once.
static ONE_WORKER: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Runs `biorouter transcribe <args>` under `root`, with `stdin` piped in when given, one
/// at a time across this binary ([`ONE_WORKER`]).
fn transcribe(root: &Path, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Output {
    // A test that failed while it held the lock says nothing about the next one.
    let _one = ONE_WORKER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut command = Command::new(biorouter());
    command
        .arg("transcribe")
        .args(args)
        .env("BIOROUTER_PATH_ROOT", root)
        .env("HOME", root.join("home"))
        .env("BIOROUTER_DISABLE_KEYRING", "true")
        .env_remove("BIOROUTER_TERMINAL")
        .env_remove("BIOROUTER_DICTATION_MODELS_DIR")
        .env_remove("BIOROUTER_DICTATION_TEST_MODEL")
        .env_remove("BIOROUTER_DICTATION_WORKER")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    for (key, value) in env {
        command.env(key, value);
    }
    let mut child = command.spawn().expect("run biorouter");
    if let Some(bytes) = stdin {
        use std::io::Write;
        let mut pipe = child.stdin.take().expect("stdin");
        pipe.write_all(bytes).expect("write stdin");
    }
    child.wait_with_output().expect("biorouter ends")
}

/// A 16 bit mono WAV at 16 kHz: `ms` of a 440 Hz tone, or of exact zeros.
fn wav_16k(ms: u64, tone: bool) -> Vec<u8> {
    let n = (ms * 16) as usize;
    let mut data = Vec::with_capacity(n * 2);
    for i in 0..n {
        let x = if tone {
            (8_000.0 * (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 16_000.0).sin()) as i16
        } else {
            0
        };
        data.extend_from_slice(&x.to_le_bytes());
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&16_000u32.to_le_bytes());
    out.extend_from_slice(&32_000u32.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&data);
    out
}

/// The schema 1 error `--format json` prints, and its exit code.
fn assert_json_error(output: &Output, code: i32, error_code: &str) -> Value {
    assert_eq!(
        output.status.code(),
        Some(code),
        "{}{}",
        stdout(output),
        stderr(output)
    );
    let error = json(output);
    assert_eq!(error["schema"], 1, "{error}");
    assert_eq!(error["error_code"], error_code, "{error}");
    assert!(error["message"].as_str().is_some_and(|m| !m.is_empty()));
    error
}

/// The plan's offline acceptance (DD-48): the `for-tests` model decodes `jfk.wav` to
/// nothing, so the command exits 3 with `no_speech`, from a file and from standard input.
/// Debug builds only, since a release build ignores `BIOROUTER_DICTATION_TEST_MODEL`.
#[cfg(debug_assertions)]
#[test]
fn transcribe_jfk_with_the_test_model_hears_nothing() {
    if !can_install() {
        return;
    }
    let root = sandbox();
    let model = vendored("models/for-tests-ggml-base.en.bin");
    let env = [("BIOROUTER_DICTATION_TEST_MODEL", model.to_str().unwrap())];
    let jfk = jfk_wav();
    let output = transcribe(
        root.path(),
        &[jfk.to_str().unwrap(), "--format", "json"],
        &env,
        None,
    );
    assert_json_error(&output, 3, "no_speech");

    // The whole 11 s clip went through once, above. What follows is about where the audio
    // comes from and how the answer is printed.
    let short = short_speech_wav(root.path());
    let bytes = std::fs::read(&short).unwrap();
    let output = transcribe(root.path(), &["-", "--format", "json"], &env, Some(&bytes));
    assert_json_error(&output, 3, "no_speech");

    // Text format: the sentence alone on stderr, nothing on stdout.
    let output = transcribe(root.path(), &[short.to_str().unwrap()], &env, None);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert!(stdout(&output).is_empty());
    assert_eq!(
        stderr(&output).trim(),
        "No speech was heard in that recording, so nothing was transcribed."
    );

    // The fixture is English only.
    let output = transcribe(
        root.path(),
        &[
            jfk.to_str().unwrap(),
            "--language",
            "de",
            "--format",
            "json",
        ],
        &env,
        None,
    );
    let error = assert_json_error(&output, 2, "language");
    assert!(error["message"]
        .as_str()
        .unwrap()
        .contains("understands only English"));
}

/// Exact zeros are no speech, decided before the engine is needed: no model is installed
/// and the worker named cannot even start, yet the answer is exit 3.
#[test]
fn transcribe_hears_nothing_in_digital_silence_without_a_worker() {
    if !can_install() {
        return;
    }
    let root = sandbox();
    let silence = root.path().join("silence.wav");
    std::fs::write(&silence, wav_16k(2_000, false)).unwrap();
    let nowhere = root.path().join("no-such-worker");
    let output = transcribe(
        root.path(),
        &[silence.to_str().unwrap(), "--format", "json"],
        &[("BIOROUTER_DICTATION_WORKER", nowhere.to_str().unwrap())],
        None,
    );
    assert_json_error(&output, 3, "no_speech");
}

/// `transcribe` works in an agent's shell (S11): `BIOROUTER_TERMINAL=1` with no terminal
/// changes nothing, where `dictate` and `install` refuse. In a debug build the `for-tests`
/// model takes the whole path through the worker there too.
#[test]
fn transcribe_works_in_an_agent_shell() {
    if !can_install() {
        return;
    }
    let root = sandbox();
    let agent = ("BIOROUTER_TERMINAL", "1");
    let silence = root.path().join("silence.wav");
    std::fs::write(&silence, wav_16k(2_000, false)).unwrap();
    let output = transcribe(
        root.path(),
        &[silence.to_str().unwrap(), "--format", "json"],
        &[agent],
        None,
    );
    assert_json_error(&output, 3, "no_speech");
    if cfg!(debug_assertions) {
        let model = vendored("models/for-tests-ggml-base.en.bin");
        let speech = short_speech_wav(root.path());
        let output = transcribe(
            root.path(),
            &[speech.to_str().unwrap(), "--format", "json"],
            &[
                agent,
                ("BIOROUTER_DICTATION_TEST_MODEL", model.to_str().unwrap()),
            ],
            None,
        );
        assert_json_error(&output, 3, "no_speech");
    }
}

#[test]
fn transcribe_refuses_what_it_cannot_use() {
    if !can_install() {
        return;
    }
    let root = sandbox();
    let dir = root.path();

    // Under half a second: exit 3, before any model is needed.
    let short = dir.join("short.wav");
    std::fs::write(&short, wav_16k(300, true)).unwrap();
    let output = transcribe(dir, &[short.to_str().unwrap()], &[], None);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert_eq!(
        stderr(&output).trim(),
        "That recording was under half a second, so nothing was transcribed."
    );

    // Opus and WebM: exit 1 with the ffmpeg line.
    let opus = dir.join("memo.opus");
    std::fs::write(&opus, wav_16k(1_000, true)).unwrap();
    let output = transcribe(dir, &[opus.to_str().unwrap()], &[], None);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("Biorouter cannot read Opus recordings")
            && stderr(&output).contains("ffmpeg -i"),
        "{}",
        stderr(&output)
    );
    let webm = dir.join("talk.webm");
    std::fs::write(&webm, wav_16k(1_000, true)).unwrap();
    let output = transcribe(
        dir,
        &[webm.to_str().unwrap(), "--format", "json"],
        &[],
        None,
    );
    assert_json_error(&output, 1, "unsupported_format");

    // M4A is read now (O-39): a damaged one is `unsupported_format` with no kind named, and
    // a recording named `.m4a` that holds a WAV is read as one, so it reaches the model.
    let mut cut = vec![0, 0, 0, 32];
    cut.extend_from_slice(b"ftypM4A ");
    cut.extend_from_slice(&[0; 52]);
    let damaged = dir.join("cut.m4a");
    std::fs::write(&damaged, &cut).unwrap();
    let output = transcribe(dir, &[damaged.to_str().unwrap()], &[], None);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output).starts_with("Biorouter cannot read this recording.")
            && stderr(&output).contains("ffmpeg -i"),
        "{}",
        stderr(&output)
    );
    let named = dir.join("memo.m4a");
    std::fs::write(&named, wav_16k(2_000, true)).unwrap();
    let output = transcribe(dir, &[named.to_str().unwrap()], &[], None);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(
        stderr(&output).starts_with("Dictation needs a speech model"),
        "{}",
        stderr(&output)
    );

    // A file that is not there.
    let missing = dir.join("missing.wav");
    let output = transcribe(
        dir,
        &[missing.to_str().unwrap(), "--format", "json"],
        &[],
        None,
    );
    assert_json_error(&output, 1, "not_found");

    // Speech to transcribe, but no model on this computer: exit 2 with MSG-NO-MODEL.
    let tone = dir.join("tone.wav");
    std::fs::write(&tone, wav_16k(2_000, true)).unwrap();
    let output = transcribe(dir, &[tone.to_str().unwrap()], &[], None);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(
        stderr(&output).starts_with("Dictation needs a speech model on this computer"),
        "{}",
        stderr(&output)
    );
    let output = transcribe(
        dir,
        &[
            tone.to_str().unwrap(),
            "--model",
            SMALL_EN,
            "--format",
            "json",
        ],
        &[],
        None,
    );
    let error = assert_json_error(&output, 2, "not_installed");
    assert!(error["message"]
        .as_str()
        .unwrap()
        .contains("biorouter dictation install whisper-small.en-q8_0"));
    let output = transcribe(
        dir,
        &[
            tone.to_str().unwrap(),
            "--model",
            "whisper-tiny",
            "--format",
            "json",
        ],
        &[],
        None,
    );
    assert_json_error(&output, 2, "unknown_model");
    let output = transcribe(
        dir,
        &[
            tone.to_str().unwrap(),
            "--language",
            "xx",
            "--format",
            "json",
        ],
        &[],
        None,
    );
    assert_json_error(&output, 2, "language");
}

/// A managed `enabled: false` declines every dictation door, `transcribe` included;
/// `capture: false` stops only live microphones.
#[test]
fn transcribe_follows_the_managed_switch() {
    if !can_install() {
        return;
    }
    let root = sandbox();
    let tone = root.path().join("tone.wav");
    std::fs::write(&tone, wav_16k(2_000, true)).unwrap();
    write_managed(root.path(), "  enabled: false\n");
    let output = transcribe(root.path(), &[tone.to_str().unwrap()], &[], None);
    assert_refused(&output, biorouter::managed::MANAGED_DICTATION_OFF);

    write_managed(root.path(), "  capture: false\n");
    let output = transcribe(root.path(), &[tone.to_str().unwrap()], &[], None);
    // Past the switch, to the missing model.
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).starts_with("Dictation needs a speech model"));
}

/// `ffmpeg` with the arguments given, quietly; panics when it fails.
fn ffmpeg(args: &[&std::ffi::OsStr]) {
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "ffmpeg {args:?}");
}

/// `source` encoded by `ffmpeg` into `dir/name` with `codec` and any extra arguments.
fn encode(dir: &Path, source: &Path, name: &str, codec: &[&str]) -> PathBuf {
    let encoded = dir.join(name);
    let mut args: Vec<&std::ffi::OsStr> = Vec::new();
    for arg in ["-i".as_ref(), source.as_os_str(), "-c:a".as_ref()] {
        args.push(arg);
    }
    args.extend(codec.iter().map(|a| std::ffi::OsStr::new(*a)));
    args.push(encoded.as_os_str());
    ffmpeg(&args);
    encoded
}

/// What AAC in ADTS may add to a recording's length, in samples at its own rate: the
/// encoder's priming (1,024 samples from ffmpeg, 2,112 from Apple's encoder) and the rest
/// of its last 1,024 sample frame. ADTS says nothing of either, so a `.aac` decodes up to
/// that much longer [M: +669 samples at 16 kHz, 42 ms, on a 3 s tone from ffmpeg]. An M4A
/// says both, in its edit list or Apple's `iTunSMPB` tag, and decodes to its length.
#[cfg(feature = "dictation")]
const ADTS_EXTRA_SAMPLES: f64 = 2_112.0 + 1_024.0;

/// The compressed kinds `transcribe` reads (DD-78, O-39, O-41), each as `ffmpeg` writes
/// it, with the codec arguments and whether it is ADTS: MP3, AAC in an MP4 file (`.m4a`)
/// and in ADTS (`.aac`), Apple Lossless in an MP4 file, Ogg Vorbis (ffmpeg's own encoder, which Homebrew's build carries
/// where libvorbis is missing, and which takes stereo only) and FLAC in Ogg.
#[cfg(feature = "dictation")]
const COMPRESSED: [(&str, &[&str], bool); 6] = [
    ("tone.mp3", &["libmp3lame"], false),
    ("tone.m4a", &["aac"], false),
    ("lossless.m4a", &["alac"], false),
    ("tone.aac", &["aac", "-f", "adts"], true),
    ("tone.ogg", &["vorbis", "-strict", "-2", "-ac", "2"], false),
    ("tone.oga", &["flac", "-f", "ogg"], false),
];

/// MP3, M4A (AAC and Apple Lossless), AAC and Ogg Vorbis, which no test process can
/// encode, through `ffmpeg` (the
/// accuracy workflow installs it), beside the committed encoder output that the default
/// tests in `decode.rs` read. A 44.1 kHz stereo tone of 3 s decodes to 16 kHz mono
/// within 1 % of its length from each, from a file and from standard input: gapless
/// decoding trims the encoder's delay and padding (MP3's LAME header, Ogg's granule
/// positions, the M4A's edit list), which on this tone were 1 % of it otherwise [M]; ADTS
/// keeps its priming ([`ADTS_EXTRA_SAMPLES`]). Opus (in Ogg) and WebM are refused with
/// the `ffmpeg` line, each named; Apple Lossless decodes since O-41.
#[cfg(feature = "dictation")]
#[test]
#[ignore = "needs ffmpeg"]
fn mp3_m4a_aac_and_ogg_decode_to_the_expected_length() {
    use biorouter_cli::dictation::decode::{decode_path, decode_reader, DecodeError};
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("tone.wav");
    ffmpeg(&[
        "-f".as_ref(),
        "lavfi".as_ref(),
        "-i".as_ref(),
        "sine=frequency=440:sample_rate=44100:duration=3".as_ref(),
        "-ac".as_ref(),
        "2".as_ref(),
        source.as_os_str(),
    ]);
    let expected = 3.0 * 16_000.0;
    for (name, codec, adts) in COMPRESSED {
        let encoded = encode(dir.path(), &source, name, codec);
        let started = std::time::Instant::now();
        let decoded = decode_path(&encoded).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let took = started.elapsed();
        let got = decoded.samples.len() as f64;
        let extra = if adts {
            ADTS_EXTRA_SAMPLES * 16_000.0 / 44_100.0
        } else {
            0.0
        };
        assert!(
            got >= expected * 0.99 && got <= expected * 1.01 + extra,
            "{name}: {got} samples, expected {expected}"
        );
        assert_eq!(
            (decoded.source_rate, decoded.channels),
            (44_100, 2),
            "{name}"
        );
        let bytes = std::fs::read(&encoded).unwrap();
        let piped = decode_reader(bytes.as_slice()).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(piped, decoded, "{name} on stdin");
        println!("{name}: {got} samples, decoded in {took:?}");
    }

    // The MP4 layouts a recording arrives in: metadata tags (an `ilst` under `udta` and
    // `meta`), `moov` before the audio, a fragmented file, QuickTime's `.mov`, and a file
    // with a video track. The box walk that refuses a box longer than its parent must pass
    // every one of them, to the expected length. A fragmented file keeps its encoder's
    // priming, as ADTS does: the trim is read from `moov`'s edit list or Apple's tag, and
    // ffmpeg's fragmented `moov` carries neither [M: +669 samples at 16 kHz, 42 ms].
    let video = "testsrc=size=160x120:rate=10:duration=3";
    let layouts: [(&str, Vec<&str>); 6] = [
        (
            "tagged.m4a",
            vec![
                "-c:a",
                "aac",
                "-metadata",
                "title=Lab meeting",
                "-metadata",
                "comment=EPAS1",
            ],
        ),
        (
            "tagged-lossless.m4a",
            vec!["-c:a", "alac", "-metadata", "title=Lossless memo"],
        ),
        (
            "faststart.m4a",
            vec!["-c:a", "aac", "-movflags", "+faststart"],
        ),
        (
            "fragmented.mp4",
            vec!["-c:a", "aac", "-movflags", "frag_keyframe+empty_moov"],
        ),
        ("quicktime.mov", vec!["-c:a", "aac", "-f", "mov"]),
        (
            "video.mp4",
            vec![
                "-f",
                "lavfi",
                "-i",
                video,
                "-map",
                "1:v",
                "-map",
                "0:a",
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac",
                "-shortest",
            ],
        ),
    ];
    for (name, codec) in &layouts {
        let encoded = dir.path().join(name);
        let mut args: Vec<&std::ffi::OsStr> = vec!["-i".as_ref(), source.as_os_str()];
        args.extend(codec.iter().map(|a| std::ffi::OsStr::new(*a)));
        args.push(encoded.as_os_str());
        ffmpeg(&args);
        let decoded = decode_path(&encoded).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let got = decoded.samples.len() as f64;
        let extra = if name.starts_with("fragmented") {
            ADTS_EXTRA_SAMPLES * 16_000.0 / 44_100.0
        } else {
            0.0
        };
        assert!(
            got >= expected * 0.99 && got <= expected * 1.01 + extra,
            "{name}: {got} samples, expected {expected}"
        );
        let bytes = std::fs::read(&encoded).unwrap();
        assert_eq!(
            decode_reader(bytes.as_slice()).unwrap_or_else(|e| panic!("{name}: {e:?}")),
            decoded,
            "{name} on stdin"
        );
    }

    // Apple's encoder writes ADTS headers that say MPEG-2 (0xFFF9), which symphonia's ADTS
    // reader does not sync on: the same frames with that bit decode to the same samples.
    let mpeg4 = std::fs::read(dir.path().join("tone.aac")).unwrap();
    let mut mpeg2 = mpeg4.clone();
    let mut at = 0usize;
    while at + 7 <= mpeg2.len() && mpeg2[at] == 0xFF && mpeg2[at + 1] == 0xF1 {
        mpeg2[at + 1] = 0xF9;
        let len = ((usize::from(mpeg2[at + 3]) & 0x03) << 11)
            | (usize::from(mpeg2[at + 4]) << 3)
            | (usize::from(mpeg2[at + 5]) >> 5);
        at += len.max(7);
    }
    assert_eq!(at, mpeg2.len(), "every frame was rewritten");
    let apple = dir.path().join("apple.aac");
    std::fs::write(&apple, &mpeg2).unwrap();
    let from_mpeg4 = decode_path(&dir.path().join("tone.aac")).expect("MPEG-4 ADTS");
    assert_eq!(decode_path(&apple).expect("MPEG-2 ADTS"), from_mpeg4);
    assert_eq!(
        decode_reader(mpeg2.as_slice()).expect("MPEG-2 ADTS on stdin"),
        from_mpeg4
    );

    for (name, codec, kind) in [
        ("tone.opus", &["libopus"][..], "Opus"),
        ("voice.ogg", &["libopus", "-f", "ogg"][..], "Opus"),
        ("talk.webm", &["libopus"][..], "WebM"),
    ] {
        let encoded = encode(dir.path(), &source, name, codec);
        let refused = DecodeError::UnsupportedFormat {
            kind: Some(kind.into()),
        };
        assert_eq!(decode_path(&encoded).unwrap_err(), refused, "{name}");
        let bytes = std::fs::read(&encoded).unwrap();
        assert_eq!(
            decode_reader(bytes.as_slice()).unwrap_err(),
            refused,
            "{name} on stdin"
        );
        assert!(refused.message(name).contains("ffmpeg -i"));
    }
}

/// PR-14's flags: `--session`, `--context-file` and `--no-dictionary` are accepted, a
/// context file that is not there is `not_found` (exit 1) before the model is needed, and a
/// `--session` naming no chat leaves the run as it was.
#[test]
fn transcribe_takes_the_dictionary_flags() {
    if !can_install() {
        return;
    }
    let root = sandbox();
    let model = vendored("models/for-tests-ggml-base.en.bin");
    let env = [("BIOROUTER_DICTATION_TEST_MODEL", model.to_str().unwrap())];
    let speech = short_speech_wav(root.path());
    let speech = speech.to_str().unwrap();
    let missing = root.path().join("no-such-context.txt");
    let output = transcribe(
        root.path(),
        &[
            speech,
            "--format",
            "json",
            "--context-file",
            missing.to_str().unwrap(),
        ],
        &env,
        None,
    );
    assert_json_error(&output, 1, "not_found");
    let context = root.path().join("context.txt");
    std::fs::write(&context, "EPAS1 and HIF-2α in the Tibetan cohort").unwrap();
    for args in [
        vec![speech, "--format", "json", "--no-dictionary"],
        vec![speech, "--format", "json", "--session", "20261106_1"],
        vec![
            speech,
            "--format",
            "json",
            "--context-file",
            context.to_str().unwrap(),
        ],
    ] {
        let output = transcribe(root.path(), &args, &env, None);
        assert_json_error(&output, 3, "no_speech");
    }
}

/// Imports `rows` (the export JSON's entries) into the sandbox's dictionary through a pipe,
/// the one write a run without a terminal may make.
fn import_rows(root: &Path, rows: Value) {
    let export = serde_json::json!({
        "format": "biorouter.dictionary", "version": 1,
        "exported_at": "2026-11-06T00:00:00Z", "entries": rows,
    });
    let mut child = Command::new(biorouter())
        .args(["dictionary", "import", "-"])
        .env("BIOROUTER_PATH_ROOT", root)
        .env("HOME", root.join("home"))
        .env("BIOROUTER_DISABLE_KEYRING", "true")
        .env_remove("BIOROUTER_TERMINAL")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run biorouter");
    {
        use std::io::Write;
        let mut pipe = child.stdin.take().expect("stdin");
        pipe.write_all(export.to_string().as_bytes())
            .expect("write");
    }
    let output = child.wait_with_output().expect("biorouter ends");
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
}

/// A 16 kHz mono WAV of `pcm`.
fn wav_of(pcm: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(44 + pcm.len() * 2);
    let data = (pcm.len() * 2) as u32;
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&16_000u32.to_le_bytes());
    out.extend_from_slice(&32_000u32.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in pcm {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Creates a chat in the sandbox's session store and raises it to Private the way a real
/// chat gets there, by a turn on a private provider, and returns its id.
fn private_chat(root: &Path) -> String {
    use biorouter::model::ModelConfig;
    use biorouter::privacy::SessionClassification;
    use biorouter::session::session_manager::SessionType;
    use biorouter::session::SessionManager;

    let data = root.join("data");
    tokio::runtime::Runtime::new()
        .expect("a runtime")
        .block_on(async {
            let manager = SessionManager::new(data.clone());
            let chat = manager
                .create_session(data.clone(), "Cohort notes".into(), SessionType::User)
                .await
                .expect("a chat");
            manager
                .update(&chat.id)
                .provider_name("versa_azure")
                .model_config(ModelConfig::new("gpt-5.5").expect("a model"))
                .raise_privacy(SessionClassification::Private, "turn:versa_azure")
                .apply()
                .await
                .expect("raised");
            let stored = manager
                .get_session(&chat.id, false)
                .await
                .expect("the chat");
            assert_eq!(stored.privacy_tier, SessionClassification::Private);
            manager.close().await;
            chat.id
        })
}

/// [`transcribe`] with standard input and standard error on a pseudo terminal, so the
/// command's `prompt_can_run()` is true, as for a person at a terminal. Standard output
/// stays a pipe for the JSON. What the command writes to the terminal is drained while it
/// runs and returned as `stderr`.
#[cfg(unix)]
fn transcribe_at_a_terminal(root: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    use std::io::Read;
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::sync::{Arc, Mutex};

    let (mut master, mut slave) = (-1, -1);
    // SAFETY: openpty writes two new descriptors into `master` and `slave`; the name, the
    // terminal settings and the window size are not asked for.
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(rc, 0, "openpty: {}", std::io::Error::last_os_error());
    // SAFETY: both descriptors are open and owned by nothing else.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    let mut command = Command::new(biorouter());
    command
        .arg("transcribe")
        .args(args)
        .env("BIOROUTER_PATH_ROOT", root)
        .env("HOME", root.join("home"))
        .env("BIOROUTER_DISABLE_KEYRING", "true")
        .env_remove("BIOROUTER_TERMINAL")
        .env_remove("BIOROUTER_DICTATION_MODELS_DIR")
        .env_remove("BIOROUTER_DICTATION_TEST_MODEL")
        .env_remove("BIOROUTER_DICTATION_WORKER")
        .stdin(Stdio::from(slave.try_clone().expect("a second descriptor")))
        .stderr(Stdio::from(slave))
        .stdout(Stdio::piped());
    for (key, value) in env {
        command.env(key, value);
    }
    let child = command.spawn().expect("run biorouter");
    // The command holds this process's copies of the terminal's other end; dropping it
    // closes them, so the terminal ends when the child and its worker do.
    drop(command);
    let written = Arc::new(Mutex::new(Vec::new()));
    let reader = {
        let written = Arc::clone(&written);
        std::thread::spawn(move || {
            let mut terminal = std::fs::File::from(master);
            let mut buf = [0u8; 4096];
            while let Ok(n) = terminal.read(&mut buf) {
                if n == 0 {
                    break;
                }
                written.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        })
    };
    let mut output = child.wait_with_output().expect("biorouter ends");
    // A worker that outlives the command could keep the terminal open; wait a little for
    // the drain, never for ever.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !reader.is_finished() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    output.stderr = written.lock().unwrap().clone();
    output
}

/// PR-14, DD-77: in an agent's shell (`BIOROUTER_TERMINAL=1`), `transcribe --session` is
/// public only, whatever else holds. The run is set up so that everything else admits
/// private terms: the chat is a real private chat in the sandbox's store, the command runs
/// at a (pseudo) terminal, and the configured model is a private one. A control run of the
/// same command without `BIOROUTER_TERMINAL` must report `bias_scope: "private"`, so the
/// variable alone separates the two outcomes. The private terms are ones the token prompt
/// and the decoder bonus carry (none collides with an English word); on JFK's speech
/// played backwards, and forwards, none may come out of the agent's shell, and nothing
/// may be corrected there.
#[cfg(unix)]
#[test]
#[ignore = "needs the real speech models"]
fn an_agent_shell_never_gets_private_terms() {
    let models = std::env::var("BIOROUTER_DICTATION_MODELS_DIR")
        .expect("set BIOROUTER_DICTATION_MODELS_DIR to a folder holding the catalog models");
    let root = sandbox();
    std::fs::create_dir_all(root.path().join("config")).unwrap();
    // A private provider's name: only its declared tier is read, nothing is sent to it.
    std::fs::write(
        root.path().join("config").join("config.yaml"),
        "BIOROUTER_PROVIDER: versa_azure\nBIOROUTER_MODEL: gpt-5.5\n",
    )
    .unwrap();
    let chat = private_chat(root.path());
    let private: Vec<&str> = vec!["EPAS1", "EGLN1", "natalizumab", "ocrelizumab", "Biorouter"];
    for term in &private {
        assert!(
            !biorouter::dictation::recognize::collides(term),
            "{term} collides, so the prompt and the bonus would leave it out anyway"
        );
    }
    import_rows(
        root.path(),
        Value::Array(
            private
                .iter()
                .map(|w| serde_json::json!({"written": w, "tier": "private", "affiliation": null}))
                .collect(),
        ),
    );
    let bytes = std::fs::read(jfk_wav()).unwrap();
    let mut pcm = biorouter::dictation::audio::parse_wav_s16(&bytes)
        .expect("16 bit PCM")
        .to_16k_mono();
    pcm.reverse();
    let reversed = root.path().join("reversed.wav");
    std::fs::write(&reversed, wav_of(&pcm)).unwrap();
    let forward = jfk_wav();
    let selected: Vec<String> = std::env::var("BIOROUTER_DICTATION_ACCURACY_MODELS")
        .ok()
        .filter(|list| !list.trim().is_empty())
        .map(|list| list.split(',').map(|id| id.trim().to_string()).collect())
        .unwrap_or_else(|| vec![SMALL_EN.to_string(), TURBO.to_string()]);
    for model in selected.iter().map(String::as_str) {
        for audio in [reversed.to_str().unwrap(), forward.to_str().unwrap()] {
            let is_forward = audio == forward.to_str().unwrap();
            let args = [
                audio,
                "--model",
                model,
                "--format",
                "json",
                "--session",
                chat.as_str(),
            ];
            // The control: a person at a terminal, a private chat, a private model.
            let control = transcribe_at_a_terminal(
                root.path(),
                &args,
                &[("BIOROUTER_DICTATION_MODELS_DIR", models.as_str())],
            );
            let code = control.status.code();
            assert!(
                matches!(code, Some(0) | Some(3)) && (code == Some(0) || !is_forward),
                "{model} control: {}",
                stderr(&control)
            );
            let transcript = json(&control);
            if code == Some(0) {
                assert_eq!(
                    transcript["bias_scope"], "private",
                    "{model}: the control run must reach the private terms"
                );
            }
            println!(
                "{model} {audio} control: {:?}",
                transcript["text"].as_str().unwrap_or_default()
            );

            // The same run, in an agent's shell.
            let output = transcribe_at_a_terminal(
                root.path(),
                &args,
                &[
                    ("BIOROUTER_DICTATION_MODELS_DIR", models.as_str()),
                    ("BIOROUTER_TERMINAL", "1"),
                ],
            );
            let code = output.status.code();
            assert!(
                matches!(code, Some(0) | Some(3)) && (code == Some(0) || !is_forward),
                "{model}: {}",
                stderr(&output)
            );
            let transcript = json(&output);
            if code == Some(0) {
                assert_eq!(transcript["bias_scope"], "public", "{model}");
                let changes = transcript["changes"].as_array().unwrap();
                assert!(changes.is_empty(), "{model}: {changes:?}");
            }
            let text = transcript["text"].as_str().unwrap_or_default();
            for term in &private {
                assert!(!text.contains(term), "{model} wrote {term}: {text}");
            }
            println!("{model} {audio} agent shell: {text:?}");
        }
    }
}

/// The `uses` counters in the sandbox's `usage.json`, per map, by written form.
fn uses_of(root: &Path) -> (BTreeMap<String, u64>, BTreeMap<String, u64>) {
    let folder = root.join("config").join("dictionary");
    let store: Value =
        serde_json::from_slice(&std::fs::read(folder.join("dictionary.json")).unwrap()).unwrap();
    let written: BTreeMap<String, String> = store["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["id"].as_str().unwrap().to_string(),
                e["written"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    let usage: Value = std::fs::read(folder.join("usage.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    let map = |name: &str| -> BTreeMap<String, u64> {
        usage[name]
            .as_object()
            .map(|m| {
                m.iter()
                    .filter_map(|(id, row)| {
                        Some((written.get(id)?.clone(), row["uses"].as_u64().unwrap_or(0)))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    (map("all"), map("public"))
}

/// "Usage" (PR-14b): once `transcribe` has written its text, the dictionary's terms that
/// text holds have their `uses` raised by one, in both maps for a public dictation, while
/// `dictionary.json` stays byte identical. `--no-dictionary` and an agent's shell raise
/// nothing. PR-14's live check found `uses` still 0 after 168 transcriptions.
#[test]
#[ignore = "needs the real speech models"]
fn transcribe_raises_the_uses_of_the_terms_it_wrote() {
    let models = std::env::var("BIOROUTER_DICTATION_MODELS_DIR")
        .expect("set BIOROUTER_DICTATION_MODELS_DIR to a folder holding the catalog models");
    let model = std::env::var("BIOROUTER_DICTATION_ACCURACY_MODELS")
        .ok()
        .and_then(|list| list.split(',').next().map(|id| id.trim().to_string()))
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| SMALL_EN.to_string());
    let root = sandbox();
    import_rows(
        root.path(),
        serde_json::json!([
            {"written": "Americans", "tier": "public"},
            {"written": "country", "tier": "public"},
            {"written": "EPAS1", "tier": "public"},
        ]),
    );
    let store_file = root
        .path()
        .join("config")
        .join("dictionary")
        .join("dictionary.json");
    let before = std::fs::read(&store_file).unwrap();
    let jfk = jfk_wav();
    let env = [("BIOROUTER_DICTATION_MODELS_DIR", models.as_str())];
    let run = |extra: &[&str], env: &[(&str, &str)]| {
        let mut args = vec![jfk.to_str().unwrap(), "--model", model.as_str()];
        args.extend_from_slice(extra);
        let output = transcribe(root.path(), &args, env, None);
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        let text = if extra.contains(&"json") {
            json(&output)["text"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        } else {
            stdout(&output)
        };
        assert_eq!(words(&text), words(JFK_TEXT));
    };

    run(&[], &env);
    let (all, public) = uses_of(root.path());
    let want: BTreeMap<String, u64> = [("Americans".to_string(), 1), ("country".to_string(), 1)]
        .into_iter()
        .collect();
    assert_eq!(all, want, "each term the text holds, once per dictation");
    assert_eq!(public, want, "a public dictation reaches both maps");
    assert_eq!(std::fs::read(&store_file).unwrap(), before, "no rev moved");

    run(&["--no-dictionary"], &env);
    let agent = [env[0], ("BIOROUTER_TERMINAL", "1")];
    run(&[], &agent);
    assert_eq!(uses_of(root.path()).0, want, "neither raised anything");

    run(&["--format", "json"], &env);
    let twice: BTreeMap<String, u64> = want.keys().map(|k| (k.clone(), 2)).collect();
    assert_eq!(uses_of(root.path()), (twice.clone(), twice));
    assert_eq!(std::fs::read(&store_file).unwrap(), before);
}

/// `transcribe` with each catalog model found in `BIOROUTER_DICTATION_MODELS_DIR` writes
/// the JFK sentence and reports its timings (printed for the record). The models are
/// those `BIOROUTER_DICTATION_ACCURACY_MODELS` names, comma separated, or both. With
/// `ffmpeg` on the path (the accuracy workflow installs it) the M4A, AAC and Ogg Vorbis
/// copies of the sample give the same words (O-39); and turbo, told `--language auto`,
/// reports the language it detected, `en`, rather than `auto`.
#[test]
#[ignore = "needs the real speech models"]
fn transcribe_writes_the_jfk_sentence_with_each_catalog_model() {
    let models = std::env::var("BIOROUTER_DICTATION_MODELS_DIR")
        .expect("set BIOROUTER_DICTATION_MODELS_DIR to a folder holding the catalog models");
    let selected: Vec<String> = std::env::var("BIOROUTER_DICTATION_ACCURACY_MODELS")
        .ok()
        .filter(|list| !list.trim().is_empty())
        .map(|list| list.split(',').map(|id| id.trim().to_string()).collect())
        .unwrap_or_else(|| vec![SMALL_EN.to_string(), TURBO.to_string()]);
    let root = sandbox();
    let jfk = jfk_wav();
    for model in selected.iter().map(String::as_str) {
        let output = transcribe(
            root.path(),
            &[jfk.to_str().unwrap(), "--model", model, "--format", "json"],
            &[("BIOROUTER_DICTATION_MODELS_DIR", models.as_str())],
            None,
        );
        assert_eq!(
            output.status.code(),
            Some(0),
            "{model}: {}",
            stderr(&output)
        );
        let transcript = json(&output);
        let text = transcript["text"].as_str().unwrap();
        assert_eq!(words(text), words(JFK_TEXT), "{model}: {text}");
        assert_eq!(transcript["model"], model);
        assert_eq!(transcript["no_speech"], false);
        assert_eq!(transcript["language"], "en");
        println!("{model}: {text}\n{model}: {}", transcript["timings"]);

        if model == TURBO {
            let output = transcribe(
                root.path(),
                &[
                    jfk.to_str().unwrap(),
                    "--model",
                    model,
                    "--language",
                    "auto",
                    "--format",
                    "json",
                ],
                &[("BIOROUTER_DICTATION_MODELS_DIR", models.as_str())],
                None,
            );
            assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
            let detected = json(&output);
            assert_eq!(detected["language"], "en", "{detected}");
            assert_eq!(words(detected["text"].as_str().unwrap()), words(JFK_TEXT));
        }
    }

    if Command::new("ffmpeg").arg("-version").output().is_ok() {
        let dir = tempfile::tempdir().unwrap();
        for model in selected.iter().map(String::as_str) {
            for (name, codec) in [
                ("jfk.m4a", &["aac"][..]),
                ("jfk.aac", &["aac", "-f", "adts"][..]),
                ("jfk.ogg", &["vorbis", "-strict", "-2", "-ac", "2"][..]),
            ] {
                let copy = encode(dir.path(), &jfk, name, codec);
                let output = transcribe(
                    root.path(),
                    &[copy.to_str().unwrap(), "--model", model, "--format", "json"],
                    &[("BIOROUTER_DICTATION_MODELS_DIR", models.as_str())],
                    None,
                );
                assert_eq!(
                    output.status.code(),
                    Some(0),
                    "{model} {name}: {}",
                    stderr(&output)
                );
                let transcript = json(&output);
                let text = transcript["text"].as_str().unwrap();
                assert_eq!(words(text), words(JFK_TEXT), "{model} {name}: {text}");
                println!("{model} {name}: {}", transcript["timings"]);
            }
        }
    }
}
