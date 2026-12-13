biorouter::keep_this_test_binary_off_the_os_credential_store!();

use std::collections::BTreeMap;

use biorouter::conversation::message::Message;
use biorouter::providers::{
    create_with_named_model, create_with_session_model, provider_profile_metadata,
    provider_profiles::{delete_profile, save_profile},
};
use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn two_openai_profiles_use_their_own_credentials_and_destination() {
    let root = TempDir::new().unwrap();
    let _env = env_lock::lock_env([
        ("BIOROUTER_PATH_ROOT", root.path().to_str()),
        ("BIOROUTER_DISABLE_KEYRING", Some("true")),
        ("OPENAI_API_KEY", Some("ambient-must-not-be-used")),
        ("OPENAI_HOST", Some("http://127.0.0.1:1")),
        ("OPENAI_CUSTOM_HEADERS", Some("X-Ambient:must-not-be-used")),
    ]);
    let first = MockServer::start().await;
    let second = MockServer::start().await;
    let metadata = provider_profile_metadata("openai").await.unwrap();

    for (alias, server, key) in [
        ("lab", &first, "lab-fixture-key"),
        ("personal", &second, "personal-fixture-key"),
    ] {
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(header("authorization", format!("Bearer {key}").as_str()))
            .and(|request: &wiremock::Request| !request.headers.contains_key("x-ambient"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "profile-fixture",
                "object": "chat.completion",
                "created": 1,
                "model": "gpt-4o-mini",
                "choices": [{
                    "index": 0,
                    "message": {"role": "assistant", "content": alias},
                    "finish_reason": "stop"
                }],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
            })))
            .expect(1)
            .mount(server)
            .await;
        save_profile(
            "openai",
            alias,
            &metadata.config_keys,
            BTreeMap::from([
                ("OPENAI_API_KEY".into(), key.into()),
                ("OPENAI_HOST".into(), server.uri()),
            ]),
        )
        .unwrap();
    }

    async fn complete(selector: &str) {
        let provider = create_with_named_model(selector, "gpt-4o-mini")
            .await
            .unwrap();
        assert_eq!(provider.get_name(), selector);
        provider
            .complete("", &[Message::user().with_text("Reply briefly.")], &[])
            .await
            .unwrap();
    }

    tokio::join!(complete("openai@lab"), complete("openai@personal"));
    first.verify().await;
    second.verify().await;

    let bound = create_with_named_model("openai@lab", "gpt-4o-mini")
        .await
        .unwrap();
    let switched = create_with_session_model(bound.as_ref(), "gpt-4.1-mini")
        .await
        .unwrap();
    assert_eq!(switched.get_name(), "openai@lab");
    assert_eq!(switched.get_active_model_name(), "gpt-4.1-mini");

    delete_profile("openai@lab").unwrap();
    assert!(create_with_named_model("openai@lab", "gpt-4o-mini")
        .await
        .is_err());

    // Same selector and route, different account. A destination-only comparison
    // would silently adopt this replacement account on the next model change.
    save_profile(
        "openai",
        "lab",
        &metadata.config_keys,
        BTreeMap::from([
            ("OPENAI_API_KEY".into(), "replacement-fixture-key".into()),
            ("OPENAI_HOST".into(), first.uri()),
        ]),
    )
    .unwrap();
    assert!(create_with_session_model(switched.as_ref(), "gpt-4.1")
        .await
        .is_err());
    assert_eq!(switched.get_active_model_name(), "gpt-4.1-mini");
}
