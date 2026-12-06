//! `POST /coding_agents/{provider}/update` on a daemon that holds NO user-action
//! key, as `biorouter serve` starts its daemon: no request can prove a person
//! sent it, so the update is refused to everyone, with a sentence naming this
//! backend as the reason (never an empty 403), and the updater never starts.
//!
//! No real CLI is ever reached: `CODEX_COMMAND` points at a fake `codex` in a
//! temporary folder that records each `update` it is asked to run.
//!
//! Its own binary, because the installed digest is a process-global `OnceLock`:
//! the server's lib tests install one (`routes::session`), and the keyed half
//! lives in `tests/coding_agent_update_keyed.rs`.

// Redirects this binary's Biorouter data/config/state dirs at a throwaway root
// before `main`, so nothing here reads or writes the operator's own.
#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

#[cfg(unix)]
mod keyless {
    use std::path::{Path, PathBuf};

    use axum::body::Body;
    use axum::http::{HeaderMap, Request, StatusCode};
    use biorouter_server::auth::{user_action_proof, UserActionProof};
    use biorouter_server::routes::coding_agents::UPDATE_NO_USER_KEY;
    use biorouter_server::state::AppState;
    use serial_test::serial;
    use tower::ServiceExt;

    /// A fake `codex` whose `update` records itself and fails anything else.
    struct FakeCodex {
        _dir: tempfile::TempDir,
        exe: PathBuf,
        starts: PathBuf,
    }

    impl FakeCodex {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let exe = dir.path().join("codex");
            let starts = dir.path().join("starts.txt");
            write_script(
                &exe,
                &format!(
                    "#!/bin/sh\n\
                     case \"$1\" in\n\
                     --version) echo 'codex-cli 1.0.0' ;;\n\
                     update) echo started >> '{starts}' ;;\n\
                     *) exit 1 ;;\n\
                     esac\n",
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

    /// Written by a child `sh`, never with `fs::write` from this process, so no
    /// forked child can inherit a writable descriptor (`ETXTBSY` on Linux).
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
        provider: &str,
        user_key: Option<&str>,
    ) -> (StatusCode, serde_json::Value) {
        let app = biorouter_server::routes::coding_agents::routes(state);
        let mut builder = Request::builder()
            .method("POST")
            .uri(format!("/coding_agents/{provider}/update"));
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
    async fn a_keyless_daemon_refuses_every_update_with_a_sentence() {
        assert_eq!(
            user_action_proof(&HeaderMap::new()),
            UserActionProof::NoKeyInstalled,
            "something in this binary installed a user-action digest"
        );
        let fake = FakeCodex::new();
        let _env = env_lock::lock_env([(
            "CODEX_COMMAND",
            Some(fake.exe.to_string_lossy().into_owned()),
        )]);
        let state = AppState::new().await.unwrap();

        for key in [None, Some("anything at all")] {
            let (status, body) = post_update(state.clone(), "codex", key).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(body["message"], UPDATE_NO_USER_KEY, "{body}");
        }
        // The proof is asked before anything about the provider is said.
        let (status, body) = post_update(state, "openai", None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["message"], UPDATE_NO_USER_KEY, "{body}");

        assert_eq!(
            fake.starts(),
            0,
            "a keyless daemon must never start the updater"
        );
    }
}
