//! The coding-agent status routes on a daemon that holds a user-action key (the
//! desktop's):
//!
//! - `GET /coding_agents/status` carries the main account's whole address only
//!   to a request with the proof, and its hint to everyone else;
//! - `GET /coding_agents/accounts/{account}/status` reads that one account's
//!   folder and no other, and gives its address and folder to the person only;
//! - an id that names no Claude Code or Codex account is a 404.
//!
//! No real CLI is reached: `CLAUDE_CODE_COMMAND` and `CODEX_COMMAND` name fake
//! scripts in a temporary folder. The fake `claude` answers `auth status` from a
//! `signed-in` file in the folder it is given (`CLAUDE_CONFIG_DIR`, or its own
//! `main` folder for the main account) and records each call with that folder.
//!
//! ⚠ Its own binary: the user-action digest is a process-global `OnceLock`.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

#[cfg(unix)]
mod keyed {
    use std::path::{Path, PathBuf};

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use biorouter::providers::coding_agent::accounts;
    use biorouter::providers::provider_profiles;
    use biorouter_server::state::AppState;
    use serde_json::Value;
    use serial_test::serial;
    use tower::ServiceExt;

    const USER_KEY: &str = "coding-agents-routes-user-action-key";
    const ADDRESS: &str = "ada@example.com";
    const HINT: &str = "a…@example.com";

    fn install_the_desktop_key() {
        let digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(USER_KEY.as_bytes()).into();
        biorouter_server::auth::install_user_action_digest(Some(digest));
    }

    /// Written by a child `sh`, never with `fs::write` from this process, so a
    /// fork on another thread cannot hold the file open for writing when it is
    /// run (`ETXTBSY` on Linux).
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

    struct FakeClis {
        dir: tempfile::TempDir,
        claude: PathBuf,
        codex: PathBuf,
    }

    impl FakeClis {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let main = dir.path().join("main");
            std::fs::create_dir_all(&main).unwrap();
            std::fs::write(main.join("signed-in"), "").unwrap();
            let calls = dir.path().join("calls");
            let claude = dir.path().join("claude");
            write_script(
                &claude,
                &format!(
                    r#"#!/bin/sh
folder="${{CLAUDE_CONFIG_DIR:-{main}}}"
echo "$folder $*" >> "{calls}"
if [ "$1" = "--version" ]; then echo "2.1.400 (Claude Code)"; exit 0; fi
if [ "$1 $2" = "auth status" ]; then
  if [ -f "$folder/signed-in" ]; then
    printf '{{"loggedIn":true,"authMethod":"claude.ai","email":"{ADDRESS}","subscriptionType":"max","configDirectory":"%s"}}\n' "$folder"
    exit 0
  fi
  printf '{{"loggedIn":false,"configDirectory":"%s"}}\n' "$folder"
  exit 1
fi
exit 2
"#,
                    main = main.display(),
                    calls = calls.display(),
                ),
            );
            let codex = dir.path().join("codex");
            write_script(
                &codex,
                "#!/bin/sh\n\
                 while [ \"$1\" = \"-c\" ]; do shift 2; done\n\
                 if [ \"$1\" = \"--version\" ]; then echo 'codex-cli 0.174.0'; exit 0; fi\n\
                 if [ \"$1 $2\" = \"login status\" ]; then echo 'Not logged in'; exit 1; fi\n\
                 exit 2\n",
            );
            Self { dir, claude, codex }
        }

        /// Each `auth status` call's folder, in order.
        fn status_folders(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.path().join("calls"))
                .unwrap_or_default()
                .lines()
                .filter(|line| line.ends_with(" auth status"))
                .map(|line| line.trim_end_matches(" auth status").to_string())
                .collect()
        }
    }

    async fn get(state: std::sync::Arc<AppState>, uri: &str, proof: bool) -> (StatusCode, Value) {
        let app = biorouter_server::routes::coding_agents::routes(state);
        let mut builder = Request::builder().method("GET").uri(uri);
        if proof {
            builder = builder.header("X-User-Action", USER_KEY);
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

    /// A stored Claude Code account with its folder made and, when
    /// `signed_in`, a sign-in in it.
    fn account(name: &str, signed_in: bool) -> (String, PathBuf) {
        let profile = provider_profiles::create_account(
            "claude_code",
            "Claude Code",
            name,
            &[],
            Default::default(),
        )
        .unwrap();
        provider_profiles::provision_native_home(&profile).unwrap();
        let home = profile
            .native_home()
            .expect("a Claude Code account has a folder");
        if signed_in {
            std::fs::write(home.join("signed-in"), "").unwrap();
        }
        (profile.selector(), home)
    }

    fn absent(value: &Value) -> bool {
        value.is_null()
    }

    #[tokio::test]
    #[serial]
    async fn only_the_person_sees_the_main_accounts_address() {
        install_the_desktop_key();
        let fake = FakeClis::new();
        let _env = env_lock::lock_env([
            (
                "CLAUDE_CODE_COMMAND",
                Some(fake.claude.to_string_lossy().into_owned()),
            ),
            (
                "CODEX_COMMAND",
                Some(fake.codex.to_string_lossy().into_owned()),
            ),
        ]);
        let state = AppState::new().await.unwrap();

        let (status, body) = get(state.clone(), "/coding_agents/status", false).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let text = body.to_string();
        assert!(
            !text.contains(ADDRESS),
            "the daemon secret alone sees the hint: {text}"
        );
        assert!(text.contains(HINT), "{text}");

        let (status, body) = get(state, "/coding_agents/status", true).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.to_string().contains(ADDRESS), "{body}");
    }

    /// A person's "Check again" (`GET /coding_agents/status?refresh=true`) forgets every probe
    /// answer kept for either CLI, a stored account's included: that account's sign-in, kept
    /// for recent readers such as `GET /config/providers`, is asked again on the next read, so
    /// a sign-out made in a terminal shows at once. Fails if the route stops calling
    /// `forget_probes`, since a plain read answers from the kept probe for 30 seconds.
    #[tokio::test]
    #[serial]
    async fn check_again_forgets_the_sign_in_kept_for_an_account() {
        use biorouter::providers::coding_agent::discovery::{
            probe_native_profile_auth, AuthState, CodingAgentKind,
        };

        install_the_desktop_key();
        let fake = FakeClis::new();
        let _env = env_lock::lock_env([
            (
                "CLAUDE_CODE_COMMAND",
                Some(fake.claude.to_string_lossy().into_owned()),
            ),
            (
                "CODEX_COMMAND",
                Some(fake.codex.to_string_lossy().into_owned()),
            ),
        ]);
        let state = AppState::new().await.unwrap();
        let (lab, home) = account("Routes Check Again", true);
        let kind = CodingAgentKind::ClaudeCode;

        assert!(probe_native_profile_auth(kind, &home)
            .await
            .is_subscription());
        // Signed out in a terminal Biorouter cannot watch.
        std::fs::remove_file(home.join("signed-in")).unwrap();
        assert!(
            probe_native_profile_auth(kind, &home)
                .await
                .is_subscription(),
            "a recent reader answers from the kept probe"
        );

        let (status, body) = get(state, "/coding_agents/status?refresh=true", false).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            probe_native_profile_auth(kind, &home).await,
            AuthState::SignedOut,
            "Check again forgot the kept answer"
        );

        provider_profiles::delete_profile(&lab).unwrap();
        let _ = std::fs::remove_dir_all(home);
        accounts::invalidate_all();
    }

    #[tokio::test]
    #[serial]
    async fn one_account_is_read_from_its_own_folder_and_only_the_person_sees_where() {
        install_the_desktop_key();
        let fake = FakeClis::new();
        let _env = env_lock::lock_env([
            (
                "CLAUDE_CODE_COMMAND",
                Some(fake.claude.to_string_lossy().into_owned()),
            ),
            (
                "CODEX_COMMAND",
                Some(fake.codex.to_string_lossy().into_owned()),
            ),
        ]);
        let state = AppState::new().await.unwrap();
        let (lab, lab_home) = account("Routes Lab", true);
        let (_other, other_home) = account("Routes Other", true);

        let uri = format!("/coding_agents/accounts/{lab}/status");
        let (status, body) = get(state.clone(), &uri, false).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["account"], lab.as_str(), "{body}");
        assert_eq!(body["state"], "signed_in", "{body}");
        assert_eq!(body["plan"], "max", "{body}");
        assert_eq!(body["hint"], HINT, "{body}");
        assert!(absent(&body["address"]), "{body}");
        assert!(absent(&body["folder"]), "{body}");

        let (status, body) = get(state.clone(), &uri, true).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["address"], ADDRESS, "{body}");
        assert!(body["folder"].is_string(), "{body}");

        let folders = fake.status_folders();
        assert!(!folders.is_empty(), "the account was read");
        for folder in &folders {
            assert_eq!(
                Path::new(folder),
                lab_home.as_path(),
                "only the account asked about is read: {folders:?}"
            );
        }
        assert!(!folders
            .iter()
            .any(|folder| Path::new(folder) == other_home.as_path()));

        for refused in [
            "/coding_agents/accounts/claude_code@nobody/status",
            "/coding_agents/accounts/openai@lab/status",
        ] {
            let (status, body) = get(state.clone(), refused, true).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{refused}: {body}");
        }
    }

    /// A Codex `auth.json` signed in with ChatGPT as `ADDRESS` (upper case here,
    /// so the comparison must fold it) in `workspace`, written into `folder`.
    fn codex_sign_in(folder: &Path, workspace: &str) {
        use base64::Engine;
        let claims = serde_json::json!({
            "email": ADDRESS.to_uppercase(),
            "sub": "one-login",
            "https://api.openai.com/auth": {"chatgpt_plan_type": "pro", "chatgpt_account_id": workspace}
        });
        let jwt = format!(
            "e30.{}.sig",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let auth = serde_json::json!({
            "auth_mode": "chatgpt",
            "tokens": {"id_token": jwt, "access_token": "a", "refresh_token": "r"}
        });
        std::fs::write(folder.join("auth.json"), auth.to_string()).unwrap();
    }

    /// A stored Codex account with its folder made and signed in to `workspace`.
    fn codex_account(name: &str, workspace: &str) -> String {
        let profile =
            provider_profiles::create_account("codex", "Codex", name, &[], Default::default())
                .unwrap();
        provider_profiles::provision_native_home(&profile).unwrap();
        let home = profile.native_home().expect("a Codex account has a folder");
        codex_sign_in(&home, workspace);
        profile.selector()
    }

    /// The main Codex account's `login status` names no address and no
    /// workspace, as the real one does; a stored account's comes from
    /// `account/read` (this fake answers the address and one workspace name
    /// for every folder). Signed in to the same ChatGPT login and workspace as
    /// the main Codex, a stored account reads "same as Codex", whether the main
    /// account was read by its own route (`probe_status("codex")`) or by
    /// `/coding_agents/status`; in another workspace of that login it does not.
    #[tokio::test]
    #[serial]
    async fn a_stored_codex_account_in_the_main_accounts_workspace_is_the_same_account() {
        install_the_desktop_key();
        let fake = FakeClis::new();
        let codex = fake.dir.path().join("codex-signed-in");
        write_script(
            &codex,
            &format!(
                r#"#!/bin/sh
while [ "$1" = "-c" ]; do shift 2; done
if [ "$1" = "--version" ]; then echo 'codex-cli 0.174.0'; exit 0; fi
if [ "$1 $2" = "login status" ]; then
  if [ -f "$CODEX_HOME/auth.json" ]; then echo 'Logged in using ChatGPT'; exit 0; fi
  echo 'Not logged in'; exit 1
fi
if [ "$1" = "app-server" ]; then
  read -r line
  printf '{{"jsonrpc":"2.0","id":1,"result":{{}}}}\n'
  read -r line
  printf '{{"jsonrpc":"2.0","id":2,"result":{{"account":{{"type":"chatgpt","email":"{ADDRESS}","planType":"pro","workspaceName":"Personal"}}}}}}\n'
  read -r line
  exit 0
fi
exit 2
"#
            ),
        );
        let main_home = fake.dir.path().join("main-codex");
        std::fs::create_dir_all(&main_home).unwrap();
        codex_sign_in(&main_home, "acct-personal");
        let _env = env_lock::lock_env([
            (
                "CLAUDE_CODE_COMMAND",
                Some(fake.claude.to_string_lossy().into_owned()),
            ),
            ("CODEX_COMMAND", Some(codex.to_string_lossy().into_owned())),
            ("CODEX_HOME", Some(main_home.to_string_lossy().into_owned())),
        ]);
        let state = AppState::new().await.unwrap();
        // A reading another test left in the process-global cache is not this one.
        accounts::invalidate_all();
        let same = codex_account("Routes Codex Same", "acct-personal");
        let team = codex_account("Routes Codex Team", "acct-team");

        let (status, body) = get(state.clone(), "/coding_agents/accounts/codex/status", true).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["state"], "signed_in", "{body}");
        assert_eq!(
            body["address"].as_str().map(str::to_lowercase).as_deref(),
            Some(ADDRESS),
            "{body}"
        );

        let uri = format!("/coding_agents/accounts/{same}/status");
        let (status, body) = get(state.clone(), &uri, false).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["state"], "signed_in", "{body}");
        assert_eq!(body["sameAccountAs"], "Codex", "{body}");
        let uri = format!("/coding_agents/accounts/{team}/status");
        let (status, body) = get(state.clone(), &uri, false).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["state"], "signed_in", "{body}");
        assert!(absent(&body["sameAccountAs"]), "{body}");

        // The main account read by `/coding_agents/status` instead.
        accounts::invalidate_all();
        let (status, body) = get(state.clone(), "/coding_agents/status", false).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let uri = format!("/coding_agents/accounts/{same}/status");
        let (status, body) = get(state.clone(), &uri, false).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["sameAccountAs"], "Codex", "{body}");

        for account in [&same, &team] {
            let home = provider_profiles::get_profile(account)
                .unwrap()
                .native_home()
                .unwrap();
            provider_profiles::delete_profile(account).unwrap();
            let _ = std::fs::remove_dir_all(home);
        }
        accounts::invalidate_all();
    }
}
