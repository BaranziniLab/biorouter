use super::*;
use crate::config::with_config_overrides;

const API_KEY: &str = "PROFILE_TEST_API_KEY";
const HEADERS: &str = "PROFILE_TEST_HEADERS";
const HOST: &str = "PROFILE_TEST_HOST";
const UNRELATED: &str = "PROFILE_TEST_UNRELATED";

fn keys() -> Vec<ConfigKey> {
    vec![
        ConfigKey::new(API_KEY, true, true, None),
        ConfigKey::new(HEADERS, false, true, None),
        ConfigKey::new(HOST, false, false, None),
    ]
}

fn fixture(dir: &tempfile::TempDir) -> Config {
    Config::new_with_file_secrets(
        dir.path().join("config.yaml"),
        dir.path().join("secrets.yaml"),
    )
    .unwrap()
}

#[test]
fn rejects_noncanonical_selectors() {
    assert_eq!(parse_profile_selector("openai").unwrap(), None);
    assert_eq!(
        parse_profile_selector("openai@team_1-prod").unwrap(),
        Some(("openai", "team_1-prod"))
    );
    for selector in [
        "openai@",
        "openai@-test",
        "openai@test_",
        "openai@Test",
        "openai@te/st",
        "openai@../test",
        "openai@test@more",
        "openai@name.txt",
        "../openai@test",
    ] {
        assert!(matches!(
            parse_profile_selector(selector),
            Err(ProfileError::InvalidSelector)
        ));
    }
}

#[tokio::test]
async fn profile_reads_and_grouped_secrets_never_fall_through() {
    let dir = tempfile::tempdir().unwrap();
    let config = fixture(&dir);
    let store = ProfileStore {
        root: dir.path().join("profiles"),
        config: &config,
    };
    let keys = keys();
    config.set_secret(API_KEY, &"global-key").unwrap();
    config.set_secret(HEADERS, &"global-headers").unwrap();
    config.set_param(HOST, "global-host").unwrap();
    config.set_param(UNRELATED, "unrelated-value").unwrap();
    let a = store
        .save(
            "openai",
            "first",
            &keys,
            [(API_KEY.to_string(), "123456".to_string())].into(),
        )
        .unwrap();
    let b = store
        .save(
            "openai",
            "second",
            &keys,
            [
                (HEADERS.to_string(), "second-headers".to_string()),
                (HOST.to_string(), "second-host".to_string()),
            ]
            .into(),
        )
        .unwrap();

    let a_scope = store.scope(&a, &keys).unwrap();
    let b_scope = store.scope(&b, &keys).unwrap();
    let overrides = [
        (API_KEY.to_string(), "override-key".to_string()),
        (HOST.to_string(), "override-host".to_string()),
    ]
    .into();
    tokio::join!(
        ACTIVE_PROFILE.scope(
            a_scope,
            with_config_overrides(overrides, async {
                tokio::task::yield_now().await;
                assert_eq!(config.get_secret::<String>(API_KEY).unwrap(), "123456");
                assert_eq!(
                    config.get_secrets(API_KEY, &[HEADERS]).unwrap(),
                    [(API_KEY.to_string(), "123456".to_string())].into()
                );
                assert!(matches!(
                    config.get_param::<String>(HOST),
                    Err(ConfigError::NotFound(_))
                ));
                assert_eq!(
                    config.get_param::<String>(UNRELATED).unwrap(),
                    "unrelated-value"
                );
            }),
        ),
        ACTIVE_PROFILE.scope(b_scope, async {
            tokio::task::yield_now().await;
            assert_eq!(
                config.get_secret::<String>(HEADERS).unwrap(),
                "second-headers"
            );
            assert_eq!(config.get_param::<String>(HOST).unwrap(), "second-host");
            assert!(matches!(
                config.get_secrets(API_KEY, &[HEADERS]),
                Err(ConfigError::NotFound(_))
            ));
        }),
    );
    assert_eq!(config.get_secret::<String>(API_KEY).unwrap(), "global-key");
}

#[test]
fn upsert_keeps_credentials_private_and_recreated_aliases_get_new_ids() {
    let dir = tempfile::tempdir().unwrap();
    let config = fixture(&dir);
    let store = ProfileStore {
        root: dir.path().join("profiles"),
        config: &config,
    };
    let keys = keys();
    let profile = store
        .save(
            "openai",
            "work",
            &keys,
            [
                (API_KEY.to_string(), "initial-key".to_string()),
                (HEADERS.to_string(), "initial-headers".to_string()),
            ]
            .into(),
        )
        .unwrap();
    let selector = profile.selector();
    let updated = store
        .save(
            "openai",
            "work",
            &keys,
            [(API_KEY.to_string(), "replacement-key".to_string())].into(),
        )
        .unwrap();
    assert_eq!(profile.id, updated.id);
    assert_eq!(store.list().unwrap(), vec![updated.clone()]);
    assert_eq!(
        config.read_profile_credentials(profile.id).unwrap(),
        [
            (API_KEY.to_string(), "replacement-key".to_string()),
            (HEADERS.to_string(), "initial-headers".to_string()),
        ]
        .into()
    );

    let persisted = fs::read_to_string(store.path(&selector).unwrap()).unwrap();
    assert!(!persisted.contains("replacement-key"));
    assert!(!persisted.contains("initial-headers"));
    let reserved = format!("__BIOROUTER_PROVIDER_PROFILE_{}", profile.id);
    assert!(config.all_secrets().unwrap().is_empty());
    assert!(config.get_secret::<String>(&reserved).is_err());
    assert!(config.set_secret(&reserved, &"injected").is_err());
    assert!(config.delete_secret(&reserved).is_err());

    store.delete(&selector).unwrap();
    assert!(config
        .read_profile_credentials(profile.id)
        .unwrap()
        .is_empty());
    assert!(matches!(store.get(&selector), Err(ProfileError::NotFound)));
    let recreated = store
        .save("openai", "work", &keys, BTreeMap::new())
        .unwrap();
    assert_ne!(recreated.id, profile.id);
    assert!(matches!(
        store.scope(&profile, &keys),
        Err(ProfileError::Changed)
    ));
}

#[test]
fn configured_default_and_worker_profiles_cannot_be_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let config = fixture(&dir);
    let store = ProfileStore {
        root: dir.path().join("profiles"),
        config: &config,
    };
    let keys = keys();
    let profile = store
        .save("openai", "work", &keys, BTreeMap::new())
        .unwrap();
    for key in [
        "BIOROUTER_PROVIDER",
        crate::agents::default_worker::WORKER_PROVIDER_KEY,
    ] {
        config.set_param(key, profile.selector()).unwrap();
        assert!(matches!(
            store.delete(&profile.selector()),
            Err(ProfileError::InUse)
        ));
        config.set_param(key, "openai").unwrap();
    }
    store.delete(&profile.selector()).unwrap();
}

#[test]
fn rejects_credentials_in_nonsecret_endpoints() {
    for value in [
        "https://user:password@example.test",
        "https:///user:password@example.test",
        "http://user@example.test",
        "user:password@example.test",
        "https://example.test/api?key=token",
        "https://example.test/#token",
    ] {
        assert!(matches!(
            split_values(
                "openai",
                &keys(),
                [(HOST.to_string(), value.to_string())].into()
            ),
            Err(ProfileError::InvalidConfigKey)
        ));
    }
    for value in [
        "https://example.test/api",
        "localhost:1234",
        "http://[::1]:8080",
    ] {
        assert!(split_values(
            "openai",
            &keys(),
            [(HOST.to_string(), value.to_string())].into(),
        )
        .is_ok());
    }
    assert!(!endpoint_with_credentials(
        "PROVIDER_ORGANIZATION",
        "a@b?c#d"
    ));
    assert!(endpoint_with_credentials(
        "AWS_ENDPOINT_URL_BEDROCK_RUNTIME",
        "https://example.test/runtime?access_token=synthetic"
    ));
}

#[test]
fn failed_secret_store_read_preserves_profile_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let config = fixture(&dir);
    let store = ProfileStore {
        root: dir.path().join("profiles"),
        config: &config,
    };
    let keys = keys();
    let profile = store
        .save("openai", "work", &keys, BTreeMap::new())
        .unwrap();
    fs::write(dir.path().join("secrets.yaml"), "invalid: [").unwrap();
    let result = store.save(
        "openai",
        "work",
        &keys,
        [
            (API_KEY.to_string(), "new-key".to_string()),
            (HOST.to_string(), "new-host".to_string()),
        ]
        .into(),
    );
    assert!(matches!(result, Err(ProfileError::Storage)));
    assert_eq!(store.get(&profile.selector()).unwrap(), profile);
}
