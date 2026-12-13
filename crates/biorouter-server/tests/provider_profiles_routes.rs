//! The account routes on a daemon that holds a user-action key (the desktop's):
//! `GET|POST /config/provider_profiles`, `POST /config/provider_profiles/rename`,
//! `DELETE /config/provider_profiles/{provider}/{alias}` and
//! `GET /config/setup_fields/{target}`.
//!
//! - every write (create, rename, remove) is refused without the proof, with a sentence;
//! - an account created with a name gets a slug derived from it, and the name is listed;
//! - a rename keeps the account id and slug, and a taken name is refused with the sentence
//!   the dialog shows;
//! - the main account can be named, and the name is listed;
//! - a private account's settings and how many chats use it are withheld from a caller without
//!   private standing, here and in its setup fields, and a secret is served only as `saved`;
//! - a Claude Code account's sign-out runs the vendor's own `auth logout` under the account's
//!   folder and only for the person; a removal signs the account out first and only then
//!   deletes the folder, and a removal whose sign-out fails is a 424 that changes nothing until
//!   the person asks for it again with `anyway`.
//!
//! ⚠ Its own binary: the user-action digest is a process-global `OnceLock`.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use serial_test::serial;
use tower::ServiceExt;

const SECRET: &str = "provider-profiles-routes-secret";
const USER_KEY: &str = "provider-profiles-routes-user-action-key";

#[derive(Clone, Copy, Debug)]
enum Caller {
    SecretOnly,
    Proof,
}

fn daemon() -> Router {
    let digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(USER_KEY.as_bytes()).into();
    biorouter_server::auth::install_user_action_digest(Some(digest));
    biorouter_server::routes::provider_profiles::routes()
        .merge(biorouter_server::routes::setup_fields::routes())
        .layer(axum::middleware::from_fn_with_state(
            SECRET.to_string(),
            biorouter_server::auth::check_token,
        ))
}

async fn call(
    app: &Router,
    method: &str,
    uri: &str,
    caller: Caller,
    body: Value,
) -> (StatusCode, String) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("X-Secret-Key", SECRET)
        .header("content-type", "application/json");
    if let Caller::Proof = caller {
        builder = builder.header("X-User-Action", USER_KEY);
    }
    let body = if body.is_null() {
        Body::empty()
    } else {
        Body::from(body.to_string())
    };
    let response = app
        .clone()
        .oneshot(builder.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = tokio::time::timeout(
        Duration::from_secs(60),
        axum::body::to_bytes(response.into_body(), usize::MAX),
    )
    .await
    .expect("the response finished")
    .unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

async fn listing(app: &Router, caller: Caller) -> Value {
    let (status, body) = call(app, "GET", "/config/provider_profiles", caller, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str(&body).unwrap()
}

fn listed<'a>(listing: &'a Value, selector: &str) -> &'a Value {
    listing["profiles"]
        .as_array()
        .expect("profiles")
        .iter()
        .find(|profile| profile["selector"] == selector)
        .unwrap_or_else(|| panic!("{selector} is not listed in {listing}"))
}

#[tokio::test]
#[serial]
async fn accounts_are_named_renamed_and_removed_by_a_person_only() {
    let app = daemon();
    let create = json!({"provider": "claude_code", "name": "Routes Lab", "values": {}});

    let (status, body) = call(
        &app,
        "POST",
        "/config/provider_profiles",
        Caller::SecretOnly,
        create.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(
        body.contains("Settings"),
        "the refusal is a sentence: {body}"
    );

    let (status, body) = call(
        &app,
        "POST",
        "/config/provider_profiles",
        Caller::Proof,
        create.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let created: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(created["alias"], "routes-lab");
    assert_eq!(created["name"], "Routes Lab");
    let selector = created["selector"].as_str().unwrap().to_string();
    assert_eq!(selector, "claude_code@routes-lab");
    assert_eq!(
        listed(&listing(&app, Caller::SecretOnly).await, &selector)["name"],
        "Routes Lab"
    );

    // The same name again, in another case, is refused with the dialog's sentence.
    let (status, body) = call(
        &app,
        "POST",
        "/config/provider_profiles",
        Caller::Proof,
        json!({"provider": "claude_code", "name": "routes LAB", "values": {}}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        "You already have a Claude Code account named routes LAB."
    );

    let rename = json!({"target": selector, "name": "Routes Wet Lab"});
    let (status, body) = call(
        &app,
        "POST",
        "/config/provider_profiles/rename",
        Caller::SecretOnly,
        rename.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = call(
        &app,
        "POST",
        "/config/provider_profiles/rename",
        Caller::Proof,
        rename,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let after = listing(&app, Caller::SecretOnly).await;
    let renamed = listed(&after, &selector);
    assert_eq!(renamed["name"], "Routes Wet Lab");
    assert_eq!(renamed["alias"], "routes-lab", "a rename keeps the slug");

    let (status, body) = call(
        &app,
        "POST",
        "/config/provider_profiles/rename",
        Caller::Proof,
        json!({"target": selector, "name": "bad (name)"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // The main account can be named, held to the same rule.
    let (status, body) = call(
        &app,
        "POST",
        "/config/provider_profiles/rename",
        Caller::Proof,
        json!({"target": "claude_code", "name": "routes wet lab"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, body) = call(
        &app,
        "POST",
        "/config/provider_profiles/rename",
        Caller::Proof,
        json!({"target": "claude_code", "name": "Routes Home"}),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        listing(&app, Caller::SecretOnly).await["main_names"]["claude_code"],
        "Routes Home"
    );

    let path = "/config/provider_profiles/claude_code/routes-lab";
    let (status, body) = call(&app, "DELETE", path, Caller::SecretOnly, Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = call(&app, "DELETE", path, Caller::Proof, Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let gone = listing(&app, Caller::SecretOnly).await;
    assert!(!gone["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .any(|profile| profile["selector"] == selector));
}

#[tokio::test]
#[serial]
async fn a_private_accounts_settings_need_private_standing() {
    let app = daemon();
    let (status, body) = call(
        &app,
        "POST",
        "/config/provider_profiles",
        Caller::Proof,
        json!({
            "provider": "versa_azure",
            "name": "Routes Private",
            "values": {
                "VERSA_AZURE_API_KEY": "routes-throwaway-key",
                "VERSA_AZURE_ENDPOINT": "https://lab.example.test/general"
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.contains("routes-throwaway-key"), "{body}");
    let selector = "versa_azure@routes-private";

    // One saved chat on the account: how many chats use a private account is its use, withheld
    // with its settings.
    let sessions = biorouter::session::SessionManager::instance();
    let chat = sessions
        .create_session(
            std::env::temp_dir(),
            "Routes private chat".into(),
            biorouter::session::SessionType::User,
        )
        .await
        .unwrap();
    sessions
        .update(&chat.id)
        .provider_name(selector)
        .apply()
        .await
        .unwrap();

    let reduced = listing(&app, Caller::SecretOnly).await;
    let row = listed(&reduced, selector);
    assert_eq!(row["reduced"], true);
    assert_eq!(row["settings"], json!({}));
    assert_eq!(
        row["name"], "Routes Private",
        "a name is the person's label and stays"
    );
    assert!(
        row.get("chats").is_none(),
        "a reduced row does not say how many chats use the account: {row}"
    );

    let whole = listing(&app, Caller::Proof).await;
    let row = listed(&whole, selector);
    assert_eq!(row["reduced"], false);
    assert_eq!(
        row["settings"]["VERSA_AZURE_ENDPOINT"],
        "https://lab.example.test/general"
    );
    assert_eq!(row["chats"], 1, "private standing reads the count: {row}");
    sessions.delete_session(&chat.id).await.unwrap();

    let fields_uri = format!("/config/setup_fields/{selector}");
    let (status, body) = call(&app, "GET", &fields_uri, Caller::SecretOnly, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.contains("lab.example.test"), "{body}");
    assert!(!body.contains("routes-throwaway-key"), "{body}");
    let fields: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(fields["reduced"], true);

    let (status, body) = call(&app, "GET", &fields_uri, Caller::Proof, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        !body.contains("routes-throwaway-key"),
        "a secret is never served: {body}"
    );
    let fields: Value = serde_json::from_str(&body).unwrap();
    let field = |key: &str| {
        fields["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|field| field["field"]["key"] == key)
            .unwrap_or_else(|| panic!("no {key} in {fields}"))
            .clone()
    };
    assert_eq!(field("VERSA_AZURE_API_KEY")["saved"], true);
    assert_eq!(
        field("VERSA_AZURE_ENDPOINT")["value"],
        "https://lab.example.test/general"
    );

    let (status, body) = call(
        &app,
        "DELETE",
        "/config/provider_profiles/versa_azure/routes-private",
        Caller::Proof,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// The main setup's fields carry the main setup's own values, a secret only as `saved`, and a
/// new account's fields carry none of them: the first account's address and key are never lent
/// to a second one. A private provider's values are withheld without private standing.
#[tokio::test]
#[serial]
async fn setup_fields_carry_each_targets_own_values() {
    let app = daemon();
    let config = biorouter::config::Config::global();
    config
        .set_param(
            "VERSA_AZURE_ENDPOINT",
            "https://routes-main.example.test/general",
        )
        .unwrap();
    config
        .set_secret(
            "VERSA_AZURE_API_KEY",
            &"routes-main-throwaway-key".to_string(),
        )
        .unwrap();
    let field = |fields: &Value, key: &str| {
        fields["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|field| field["field"]["key"] == key)
            .unwrap_or_else(|| panic!("no {key} in {fields}"))
            .clone()
    };

    let (status, body) = call(
        &app,
        "GET",
        "/config/setup_fields/versa_azure",
        Caller::Proof,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.contains("routes-main-throwaway-key"), "{body}");
    let main: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(main["account"], false, "{main}");
    assert_eq!(main["reduced"], false, "{main}");
    assert_eq!(
        field(&main, "VERSA_AZURE_ENDPOINT")["value"],
        "https://routes-main.example.test/general"
    );
    assert_eq!(field(&main, "VERSA_AZURE_API_KEY")["saved"], true);
    assert!(field(&main, "VERSA_AZURE_API_KEY")["value"].is_null());

    let (status, body) = call(
        &app,
        "GET",
        "/config/setup_fields/versa_azure",
        Caller::SecretOnly,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.contains("routes-main.example.test"), "{body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["reduced"],
        true
    );

    let (status, body) = call(
        &app,
        "GET",
        "/config/setup_fields/versa_azure?account=new",
        Caller::Proof,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        !body.contains("routes-main.example.test"),
        "a new account reads nothing of the main setup: {body}"
    );
    let new: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(new["account"], true, "{new}");
    assert_eq!(field(&new, "VERSA_AZURE_API_KEY")["saved"], false);

    let _ = config.delete("VERSA_AZURE_ENDPOINT");
    let _ = config.delete_secret("VERSA_AZURE_API_KEY");
}

/// `POST /config/check_provider` with a candidate for an account, new or saved, builds the
/// provider in the account's sealed candidate scope: the typed key goes only to the address the
/// form shows, and the first account's host is never asked. Two loopback hosts stand in for the
/// first account's endpoint and the new account's, and each records what reached it.
#[tokio::test]
#[serial]
async fn an_account_candidate_never_reaches_the_first_accounts_host() {
    use wiremock::matchers::any;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let first = MockServer::start().await;
    let second = MockServer::start().await;
    for server in [&first, &second] {
        Mock::given(any())
            .respond_with(
                ResponseTemplate::new(401)
                    .set_body_json(json!({"error": {"message": "invalid api key"}})),
            )
            .mount(server)
            .await;
    }
    let config = biorouter::config::Config::global();
    config.set_param("OPENAI_HOST", first.uri()).unwrap();
    config
        .set_secret("OPENAI_API_KEY", &"routes-first-account-key".to_string())
        .unwrap();

    // `daemon` installs the digest the check reads, and serves the account routes.
    let accounts = daemon();
    let state = biorouter_server::state::AppState::new().await.unwrap();
    let app = biorouter_server::routes::config_management::routes(state);
    let check = |body: Value| {
        let app = app.clone();
        async move { call(&app, "POST", "/config/check_provider", Caller::Proof, body).await }
    };

    // A new account: the typed key goes to the typed host only.
    let (status, body) = check(json!({
        "provider": "openai",
        "account": "new",
        "live": true,
        "candidate": {
            "OPENAI_API_KEY": "routes-second-account-key",
            "OPENAI_HOST": second.uri(),
        }
    }))
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let asked = second.received_requests().await.unwrap();
    assert!(!asked.is_empty(), "the new account's host was asked");
    for request in &asked {
        let bearer = request
            .headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        assert_eq!(bearer, "Bearer routes-second-account-key");
    }
    assert!(
        first.received_requests().await.unwrap().is_empty(),
        "the first account's host is never asked for a new account's check"
    );

    // A saved account checked with a newly typed key: its own host, never the first account's.
    let (status, body) = call(
        &accounts,
        "POST",
        "/config/provider_profiles",
        Caller::Proof,
        json!({
            "provider": "openai",
            "name": "Routes Work",
            "values": {"OPENAI_API_KEY": "routes-saved-key", "OPENAI_HOST": second.uri()}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let created: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(created["selector"], "openai@routes-work");
    second.reset().await;
    Mock::given(any())
        .respond_with(
            ResponseTemplate::new(401)
                .set_body_json(json!({"error": {"message": "invalid api key"}})),
        )
        .mount(&second)
        .await;
    let (status, body) = check(json!({
        "provider": "openai@routes-work",
        "live": true,
        "candidate": {"OPENAI_API_KEY": "routes-typed-key"}
    }))
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let asked = second.received_requests().await.unwrap();
    assert!(!asked.is_empty(), "the saved account's own host was asked");
    for request in &asked {
        assert_eq!(
            request
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer routes-typed-key")
        );
    }
    assert!(
        first.received_requests().await.unwrap().is_empty(),
        "the first account's host is never asked for a saved account's check"
    );

    biorouter::providers::provider_profiles::delete_profile("openai@routes-work").unwrap();
    let _ = config.delete("OPENAI_HOST");
    let _ = config.delete_secret("OPENAI_API_KEY");
}

/// A fake `claude` for the removal and sign-out routes, in a temporary folder, named by
/// `CLAUDE_CODE_COMMAND`. It answers `auth status` from a `signed-in` file in the folder it is
/// given (`CLAUDE_CONFIG_DIR`), and its `auth logout` removes that file, or fails when the
/// folder holds `logout-fails`. Every call is recorded as `<argv> | <CLAUDE_CONFIG_DIR> |
/// <present or absent>`, the last saying whether the folder still existed when it ran.
#[cfg(unix)]
struct FakeClaude {
    dir: tempfile::TempDir,
}

#[cfg(unix)]
impl FakeClaude {
    fn install() -> Self {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claude");
        let script = format!(
            r#"#!/bin/sh
folder="$CLAUDE_CONFIG_DIR"
if [ -d "$folder" ]; then present=present; else present=absent; fi
echo "$* | $folder | $present" >> "{calls}"
if [ "$1 $2" = "auth status" ]; then
  if [ -f "$folder/signed-in" ]; then
    printf '{{"loggedIn":true,"authMethod":"claude.ai","email":"ada@example.com","subscriptionType":"max","configDirectory":"%s"}}\n' "$folder"
    exit 0
  fi
  printf '{{"loggedIn":false,"configDirectory":"%s"}}\n' "$folder"
  exit 1
fi
if [ "$1 $2" = "auth logout" ]; then
  if [ -f "$folder/logout-fails" ]; then exit 1; fi
  rm -f "$folder/signed-in"
  exit 0
fi
exit 2
"#,
            calls = dir.path().join("calls").display()
        );
        // Written by a child `sh`, never with `fs::write` from this process, so a fork on
        // another thread cannot hold the file open for writing when it is run (`ETXTBSY`).
        let mut writer = std::process::Command::new("/bin/sh")
            .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
            .arg(&path)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .expect("spawn sh");
        writer
            .stdin
            .take()
            .unwrap()
            .write_all(script.as_bytes())
            .unwrap();
        assert!(writer.wait().unwrap().success());
        biorouter::config::Config::global()
            .set_param("CLAUDE_CODE_COMMAND", path.display().to_string())
            .unwrap();
        Self { dir }
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn logouts(&self) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|line| line.starts_with("auth logout |"))
            .collect()
    }
}

#[cfg(unix)]
impl Drop for FakeClaude {
    fn drop(&mut self) {
        let _ = biorouter::config::Config::global().delete("CLAUDE_CODE_COMMAND");
    }
}

/// A Claude Code account made through the route, with a sign-in in its folder.
#[cfg(unix)]
async fn signed_in_claude_account(app: &Router, name: &str) -> (String, std::path::PathBuf) {
    let (status, body) = call(
        app,
        "POST",
        "/config/provider_profiles",
        Caller::Proof,
        json!({"provider": "claude_code", "name": name, "values": {}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let created: Value = serde_json::from_str(&body).unwrap();
    let selector = created["selector"].as_str().unwrap().to_string();
    let home = biorouter::providers::provider_profiles::get_profile(&selector)
        .unwrap()
        .native_home()
        .expect("a Claude Code account has a folder");
    assert!(home.is_dir(), "the route makes the folder");
    std::fs::write(home.join("signed-in"), "").unwrap();
    (selector, home)
}

#[cfg(unix)]
fn is_listed(listing: &Value, selector: &str) -> bool {
    listing["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .any(|profile| profile["selector"] == selector)
}

/// Sign-out runs the vendor's own `auth logout` under the account's folder, for the person
/// only; the bare `auth status` before it proves the CLI reads that folder.
#[cfg(unix)]
#[tokio::test]
#[serial]
async fn a_sign_out_runs_the_vendors_logout_under_the_accounts_folder() {
    let app = daemon();
    let fake = FakeClaude::install();
    let (selector, home) = signed_in_claude_account(&app, "Routes Sign Out").await;
    let alias = selector.trim_start_matches("claude_code@");
    let uri = format!("/config/provider_profiles/claude_code/{alias}/sign_out");
    let folder = home.display().to_string();

    let (status, body) = call(&app, "POST", &uri, Caller::SecretOnly, Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(fake.calls().is_empty(), "a refused sign-out runs nothing");
    assert!(home.join("signed-in").exists());

    let (status, body) = call(&app, "POST", &uri, Caller::Proof, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let row: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(row["state"], "not_signed_in", "{row}");
    assert!(!home.join("signed-in").exists(), "the logout ran");
    let calls = fake.calls();
    assert_eq!(
        calls.first().map(String::as_str),
        Some(format!("auth status | {folder} | present").as_str()),
        "the folder is proven before the logout: {calls:?}"
    );
    assert_eq!(
        fake.logouts(),
        vec![format!("auth logout | {folder} | present")],
        "one logout, under the account's own folder: {calls:?}"
    );
    for line in &calls {
        assert!(line.contains(&format!("| {folder} |")), "{calls:?}");
    }

    let (status, body) = call(
        &app,
        "DELETE",
        &format!("/config/provider_profiles/claude_code/{alias}"),
        Caller::Proof,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// A removal signs the account out first and only then deletes its folder. A removal whose
/// sign-out fails is a 424 that changes nothing, so the page can offer "Remove anyway", and
/// only a second request with `anyway` removes it, without another logout.
#[cfg(unix)]
#[tokio::test]
#[serial]
async fn a_removal_signs_out_first_and_a_failed_sign_out_waits_for_anyway() {
    let app = daemon();
    let fake = FakeClaude::install();

    // A sign-out the vendor's CLI does not confirm.
    let (selector, home) = signed_in_claude_account(&app, "Routes Stuck").await;
    std::fs::write(home.join("logout-fails"), "").unwrap();
    let path = format!(
        "/config/provider_profiles/claude_code/{}",
        selector.trim_start_matches("claude_code@")
    );
    let (status, body) = call(&app, "DELETE", &path, Caller::Proof, Value::Null).await;
    assert_eq!(status, StatusCode::FAILED_DEPENDENCY, "{body}");
    assert_eq!(
        body,
        "Claude Code (Routes Stuck) did not confirm the sign-out."
    );
    assert!(home.is_dir(), "a failed sign-out keeps the folder");
    assert!(home.join("signed-in").exists());
    assert!(
        !home.join(".signed-out").exists(),
        "a sign-out that did not finish leaves no marker"
    );
    assert!(is_listed(
        &listing(&app, Caller::SecretOnly).await,
        &selector
    ));
    assert_eq!(fake.logouts().len(), 1, "{:?}", fake.calls());

    let anyway = format!("{path}?anyway=true");
    let (status, body) = call(&app, "DELETE", &anyway, Caller::SecretOnly, Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(home.is_dir());
    let (status, body) = call(&app, "DELETE", &anyway, Caller::Proof, Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(!home.exists(), "the folder is removed");
    assert!(!is_listed(
        &listing(&app, Caller::SecretOnly).await,
        &selector
    ));
    assert_eq!(
        fake.logouts().len(),
        1,
        "Remove anyway runs no second logout: {:?}",
        fake.calls()
    );

    // A sign-out that works: the logout runs while the folder is still there, then it goes.
    let (selector, home) = signed_in_claude_account(&app, "Routes Clean").await;
    let folder = home.display().to_string();
    let path = format!(
        "/config/provider_profiles/claude_code/{}",
        selector.trim_start_matches("claude_code@")
    );
    let (status, body) = call(&app, "DELETE", &path, Caller::Proof, Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        fake.logouts().last().map(String::as_str),
        Some(format!("auth logout | {folder} | present").as_str()),
        "the account was signed out before its folder was removed: {:?}",
        fake.calls()
    );
    assert!(!home.exists(), "the folder is removed after the sign-out");
    assert!(!is_listed(
        &listing(&app, Caller::SecretOnly).await,
        &selector
    ));
}
