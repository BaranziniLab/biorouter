//! `POST /coding_agents/{provider}/update` on a daemon that HOLDS a user-action
//! key (the desktop application's): the vendor's updater runs only for a request
//! that proves the person at the keyboard sent it.
//!
//! The daemon secret is recoverable from inside a chat's shell (AR-11), so a
//! request that holds only `X-Secret-Key` may be a model. Updating a CLI
//! downloads and installs software, so it is the person's decision every time:
//! an unproven request is refused with a sentence and the updater never starts.
//!
//! No real CLI is ever reached: `CODEX_COMMAND` points at a fake `codex` in a
//! temporary folder that records each `update` it is asked to run.
//!
//! Its own binary, because the installed digest is a process-global `OnceLock`:
//! this one installs a key, and the server's lib tests (which pin the keyless
//! refusal) must not.

// Redirects this binary's Biorouter data/config/state dirs at a throwaway root
// before `main`, so the catalog's disk copy lands in this binary's own.
#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

#[cfg(unix)]
mod keyed {
    use std::path::{Path, PathBuf};

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use biorouter_server::routes::coding_agents::UPDATE_NEEDS_USER;
    use biorouter_server::state::AppState;
    use serial_test::serial;
    use tower::ServiceExt;

    /// The user-action key the desktop app would hold. The daemon keeps only its
    /// digest, exactly as `commands::agent` installs one read off stdin.
    const USER_KEY: &str = "coding-agent-update-user-action-key";

    fn install_the_desktop_key() {
        let digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(USER_KEY.as_bytes()).into();
        biorouter_server::auth::install_user_action_digest(Some(digest));
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("X-User-Action", USER_KEY.parse().unwrap());
        assert!(
            biorouter_server::auth::is_user_action(&headers),
            "the digest this binary installs did not take, so the positive arm below would be \
             measuring a refusal"
        );
    }

    /// A fake `codex`: `--version` reads a side file, `update` records itself
    /// and moves the version, anything else fails.
    struct FakeCodex {
        _dir: tempfile::TempDir,
        exe: PathBuf,
        starts: PathBuf,
    }

    impl FakeCodex {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let exe = dir.path().join("codex");
            let version = dir.path().join("version.txt");
            let starts = dir.path().join("starts.txt");
            std::fs::write(&version, "codex-cli 1.0.0\n").unwrap();
            write_script(
                &exe,
                &format!(
                    "#!/bin/sh\n\
                     case \"$1\" in\n\
                     --version) cat '{version}' ;;\n\
                     update) echo started >> '{starts}'; echo 'codex-cli 2.0.0' > '{version}' ;;\n\
                     *) exit 1 ;;\n\
                     esac\n",
                    version = version.display(),
                    starts = starts.display(),
                ),
            );
            Self {
                _dir: dir,
                exe,
                starts,
            }
        }

        fn starts(&self) -> usize {
            std::fs::read_to_string(&self.starts)
                .map(|text| text.lines().count())
                .unwrap_or(0)
        }
    }

    /// Written by a child `sh`, never with `fs::write` from this process: a test
    /// on another thread that forks while this process holds the file open for
    /// writing gives its child a copy of the descriptor, and an `exec` of the
    /// file then fails with `ETXTBSY` on Linux.
    fn write_script(path: &Path, body: &str) {
        use std::io::Write;
        let mut writer = std::process::Command::new("/bin/sh")
            .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
            .arg(path)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .expect("spawn sh");
        writer
            .stdin
            .take()
            .unwrap()
            .write_all(body.as_bytes())
            .unwrap();
        assert!(writer.wait().unwrap().success());
    }

    async fn post_update(
        state: std::sync::Arc<AppState>,
        user_key: Option<&str>,
    ) -> (StatusCode, serde_json::Value) {
        let app = biorouter_server::routes::coding_agents::routes(state);
        let mut builder = Request::builder()
            .method("POST")
            .uri("/coding_agents/codex/update");
        if let Some(key) = user_key {
            builder = builder.header("X-User-Action", key);
        }
        let response = app
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    }

    #[tokio::test]
    #[serial]
    async fn only_the_person_starts_the_updater() {
        install_the_desktop_key();
        let fake = FakeCodex::new();
        let _env = env_lock::lock_env([(
            "CODEX_COMMAND",
            Some(fake.exe.to_string_lossy().into_owned()),
        )]);
        let state = AppState::new().await.unwrap();

        // The daemon secret alone (no proof).
        let (status, body) = post_update(state.clone(), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["message"], UPDATE_NEEDS_USER, "{body}");
        assert_eq!(
            fake.starts(),
            0,
            "an unproven request must never start the updater"
        );

        // A wrong key is no better.
        let (status, body) = post_update(state.clone(), Some("not-the-key")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["message"], UPDATE_NEEDS_USER, "{body}");
        assert_eq!(fake.starts(), 0);

        // The person.
        let (status, body) = post_update(state, Some(USER_KEY)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(fake.starts(), 1);
        assert_eq!(body["report"]["result"]["outcome"], "updated", "{body}");
        assert_eq!(
            body["report"]["result"]["after"], "codex-cli 2.0.0",
            "{body}"
        );
        assert_eq!(body["summary"], "Updated to codex-cli 2.0.0.", "{body}");
        assert_eq!(body["report"]["command"], "codex update");
    }
}
