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

const REGION: &str = "PROFILE_TEST_REGION";

fn keys_with_default() -> Vec<ConfigKey> {
    let mut keys = keys();
    keys.push(ConfigKey::new(
        REGION,
        false,
        false,
        Some("example-region-1"),
    ));
    keys
}

async fn read_in(
    scope: ProfileScope,
    config: &Config,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    ACTIVE_PROFILE
        .scope(scope, async {
            (
                config.get_secret::<String>(API_KEY).ok(),
                config.get_secret::<String>(HEADERS).ok(),
                config.get_param::<String>(HOST).ok(),
                config.get_param::<String>(REGION).ok(),
            )
        })
        .await
}

#[tokio::test]
async fn a_new_account_candidate_reads_neither_the_global_setup_nor_another_account() {
    let dir = tempfile::tempdir().unwrap();
    let config = fixture(&dir);
    let store = ProfileStore {
        root: dir.path().join("profiles"),
        config: &config,
    };
    let keys = keys_with_default();
    config.set_secret(API_KEY, &"global-key").unwrap();
    config.set_param(HOST, "global-host").unwrap();
    store
        .save(
            "openai",
            "first",
            &keys,
            [
                (API_KEY.to_string(), "first-key".to_string()),
                (HOST.to_string(), "first-host".to_string()),
            ]
            .into(),
        )
        .unwrap();
    let scope = store
        .candidate_scope(
            "openai",
            None,
            [(HEADERS.to_string(), "typed-headers".to_string())].into(),
            &keys,
            true,
        )
        .unwrap();
    assert_eq!(
        read_in(scope, &config).await,
        (
            None,
            Some("typed-headers".to_string()),
            None,
            Some("example-region-1".to_string())
        )
    );
}

#[tokio::test]
async fn a_saved_account_candidate_reads_its_own_secret_only_when_asked() {
    let dir = tempfile::tempdir().unwrap();
    let config = fixture(&dir);
    let store = ProfileStore {
        root: dir.path().join("profiles"),
        config: &config,
    };
    let keys = keys_with_default();
    config.set_secret(API_KEY, &"global-key").unwrap();
    let saved = store
        .save(
            "openai",
            "work",
            &keys,
            [
                (API_KEY.to_string(), "work-key".to_string()),
                (HOST.to_string(), "work-host".to_string()),
            ]
            .into(),
        )
        .unwrap()
        .selector();

    let unproven = store
        .candidate_scope("openai", Some(&saved), BTreeMap::new(), &keys, false)
        .unwrap();
    assert_eq!(
        read_in(unproven, &config).await,
        (None, None, Some("work-host".to_string()), None)
    );
    let proven = store
        .candidate_scope(
            "openai",
            Some(&saved),
            [(HOST.to_string(), "typed-host".to_string())].into(),
            &keys,
            true,
        )
        .unwrap();
    assert_eq!(
        read_in(proven, &config).await,
        (
            Some("work-key".to_string()),
            None,
            Some("typed-host".to_string()),
            None
        )
    );
    assert!(matches!(
        store.candidate_scope("anthropic", Some(&saved), BTreeMap::new(), &keys, true),
        Err(ProfileError::InvalidSelector)
    ));
    assert!(matches!(
        store.candidate_scope(
            "openai",
            Some("openai@absent"),
            BTreeMap::new(),
            &keys,
            true
        ),
        Err(ProfileError::NotFound)
    ));
}

#[test]
fn a_value_equal_to_a_runtime_default_is_not_saved() {
    let dir = tempfile::tempdir().unwrap();
    let config = fixture(&dir);
    let store = ProfileStore {
        root: dir.path().join("profiles"),
        config: &config,
    };
    let keys = vec![
        ConfigKey::new("OPENAI_API_KEY", true, true, None),
        ConfigKey::new("OPENAI_HOST", false, false, Some("https://api.openai.com")),
        ConfigKey::new(HOST, false, false, Some("https://example.test")),
    ];
    let profile = store
        .save(
            "openai",
            "work",
            &keys,
            [
                (
                    "OPENAI_HOST".to_string(),
                    " https://api.openai.com ".to_string(),
                ),
                (HOST.to_string(), "https://example.test".to_string()),
            ]
            .into(),
        )
        .unwrap();
    assert!(!profile.settings.contains_key("OPENAI_HOST"));
    assert_eq!(
        profile.settings.get(HOST).map(String::as_str),
        Some("https://example.test"),
        "only a default the provider itself falls back to is implicit"
    );
    let moved = store
        .save(
            "openai",
            "work",
            &keys,
            [(
                "OPENAI_HOST".to_string(),
                "https://proxy.example.test".to_string(),
            )]
            .into(),
        )
        .unwrap();
    assert_eq!(
        moved.settings.get("OPENAI_HOST").map(String::as_str),
        Some("https://proxy.example.test")
    );
    let back = store
        .save(
            "openai",
            "work",
            &keys,
            [(
                "OPENAI_HOST".to_string(),
                "https://api.openai.com".to_string(),
            )]
            .into(),
        )
        .unwrap();
    assert!(!back.settings.contains_key("OPENAI_HOST"));
}

fn temp_store<'a>(dir: &tempfile::TempDir, config: &'a Config) -> ProfileStore<'a> {
    ProfileStore {
        root: dir.path().join("profiles"),
        config,
    }
}

#[test]
fn account_names_are_checked_and_normalised() {
    assert_eq!(clean_account_name("  Lab   one ").unwrap(), "Lab one");
    assert_eq!(clean_account_name("研究 室").unwrap(), "研究 室");
    assert_eq!(clean_account_name("v1.2_lab-b").unwrap(), "v1.2_lab-b");
    assert_eq!(
        clean_account_name(&"a".repeat(ACCOUNT_NAME_LIMIT))
            .unwrap()
            .len(),
        ACCOUNT_NAME_LIMIT
    );
    for refused in [
        "",
        "   ",
        "Lab\nTwo",
        "Lab\tTwo",
        "Lab (work)",
        "Lab [x]",
        "\"Lab\"",
        "Lab's",
        "Lab;",
        "Lab\u{200d}",
        "Lab/Two",
    ] {
        assert!(
            matches!(clean_account_name(refused), Err(ProfileError::InvalidName)),
            "{refused:?} should be refused"
        );
    }
    assert!(matches!(
        clean_account_name(&"a".repeat(ACCOUNT_NAME_LIMIT + 1)),
        Err(ProfileError::InvalidName)
    ));
}

#[test]
fn slugs_are_derived_once_and_told_apart() {
    let free = |_: &str| false;
    assert_eq!(slug_for_name("Lab", free), "lab");
    assert_eq!(slug_for_name("Wet Lab 2", free), "wet-lab-2");
    assert_eq!(slug_for_name("_lab", free), "lab");
    assert_eq!(slug_for_name("Lab-", free), "lab");
    assert_eq!(slug_for_name("Lab.", free), "lab");
    assert_eq!(slug_for_name("a..b__c", free), "a-b-c");
    assert_eq!(slug_for_name("研究", free), "account-1");
    assert_eq!(slug_for_name("...", free), "account-1");
    let taken = |slug: &str| matches!(slug, "lab" | "lab-2" | "account-1");
    assert_eq!(slug_for_name("LAB", taken), "lab-3");
    assert_eq!(slug_for_name("研究", taken), "account-2");
    let long = format!("{}-z", "x".repeat(47));
    assert_eq!(slug_for_name(&long, free), "x".repeat(47));
}

#[test]
fn every_name_yields_a_valid_selector() {
    let forty = format!("A {}", "b".repeat(ACCOUNT_NAME_LIMIT - 2));
    for name in [
        "_lab",
        "Lab-",
        "Lab.",
        "研究",
        "...",
        forty.as_str(),
        "x-",
        "9",
    ] {
        let name = clean_account_name(name).unwrap();
        let first = slug_for_name(&name, |_| false);
        // The same name again, its slug taken twice over.
        let third = slug_for_name(&name, |slug| {
            slug == first || slug == format!("{first}-2") || slug == "account-2"
        });
        for slug in [first, third] {
            let selector = format!("openai@{slug}");
            assert!(
                matches!(parse_profile_selector(&selector), Ok(Some(_))),
                "{name:?} gave {selector}"
            );
        }
    }
}

#[test]
fn names_are_unique_per_provider() {
    let dir = tempfile::tempdir().unwrap();
    let config = fixture(&dir);
    let store = temp_store(&dir, &config);
    let keys = keys();
    let lab = store
        .create("openai", "OpenAI", "Lab", &keys, BTreeMap::new())
        .unwrap();
    assert_eq!(lab.alias, "lab");
    // The refusal names the account as the person typed it, as the dialog does.
    for (clash, typed) in [
        ("Lab", "Lab"),
        ("lab ", "lab"),
        ("LAB", "LAB"),
        ("  lab", "lab"),
    ] {
        match store.create("openai", "OpenAI", clash, &keys, BTreeMap::new()) {
            Err(ProfileError::NameTaken(message)) => assert_eq!(
                message,
                format!("You already have an OpenAI account named {typed}.")
            ),
            other => panic!("{clash:?} was not refused: {other:?}"),
        }
    }
    store.rename("claude_code", "Claude Code", "Home").unwrap();
    store
        .create("claude_code", "Claude Code", "Lab", &[], BTreeMap::new())
        .unwrap();
    match store.create("claude_code", "Claude Code", "home", &[], BTreeMap::new()) {
        Err(ProfileError::NameTaken(message)) => {
            assert_eq!(
                message,
                "You already have a Claude Code account named home."
            )
        }
        other => panic!("a name the main account holds was not refused: {other:?}"),
    }
    // An unnamed account counts by its slug.
    store
        .save("openai", "work", &keys, BTreeMap::new())
        .unwrap();
    assert!(matches!(
        store.create("openai", "OpenAI", "Work", &keys, BTreeMap::new()),
        Err(ProfileError::NameTaken(_))
    ));
    // Renaming an account to its own name, in another case, is not a clash with itself.
    store.rename(&lab.selector(), "OpenAI", "LAB").unwrap();
    assert!(matches!(
        store.rename("openai@work", "OpenAI", "lab"),
        Err(ProfileError::NameTaken(_))
    ));
    assert!(matches!(
        store.rename("openai", "OpenAI", "Lab"),
        Err(ProfileError::NameTaken(_))
    ));
    assert!(matches!(
        store.rename("openai@absent", "OpenAI", "Other"),
        Err(ProfileError::NotFound)
    ));
    assert!(matches!(
        store.rename("Not A Provider", "OpenAI", "Other"),
        Err(ProfileError::InvalidSelector)
    ));
    assert!(matches!(
        store.rename(&lab.selector(), "OpenAI", "bad (name)"),
        Err(ProfileError::InvalidName)
    ));
    let names = store.read_names().unwrap();
    assert_eq!(names.of(&lab), Some("LAB"));
}

#[test]
fn names_survive_an_older_binary_rewriting_the_profile() {
    let dir = tempfile::tempdir().unwrap();
    let config = fixture(&dir);
    let store = temp_store(&dir, &config);
    let keys = keys();
    let lab = store
        .create("openai", "OpenAI", "Wet Lab", &keys, BTreeMap::new())
        .unwrap();
    let path = store.path(&lab.selector()).unwrap();
    // An older binary rewrites the definition from the fields it knows, and never reads or
    // writes names.json.
    let rewritten = serde_json::to_vec(&lab).unwrap();
    fs::write(&path, rewritten).unwrap();
    assert!(!fs::read_to_string(&path).unwrap().contains("Wet Lab"));
    store
        .save(
            "openai",
            &lab.alias,
            &keys,
            [(HOST.to_string(), "https://example.test".to_string())].into(),
        )
        .unwrap();
    let names = store.read_names().unwrap();
    assert_eq!(names.label(&store.get(&lab.selector()).unwrap()), "Wet Lab");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(store.names_path())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn a_recreated_slug_starts_unnamed() {
    let dir = tempfile::tempdir().unwrap();
    let config = fixture(&dir);
    let store = temp_store(&dir, &config);
    let keys = keys();
    let lab = store
        .create("openai", "OpenAI", "Lab", &keys, BTreeMap::new())
        .unwrap();
    store.delete(&lab.selector()).unwrap();
    assert!(store.read_names().unwrap().accounts.is_empty());
    let again = store.save("openai", "lab", &keys, BTreeMap::new()).unwrap();
    assert_ne!(again.id, lab.id);
    assert_eq!(store.read_names().unwrap().label(&again), "lab");

    // A name left behind by an older binary's removal is ignored, then pruned by the next write.
    let named = store
        .create("openai", "OpenAI", "Other", &keys, BTreeMap::new())
        .unwrap();
    fs::remove_file(store.path(&named.selector()).unwrap()).unwrap();
    let recreated = store
        .save("openai", &named.alias, &keys, BTreeMap::new())
        .unwrap();
    assert_eq!(store.read_names().unwrap().label(&recreated), named.alias);
    store.rename("openai@lab", "OpenAI", "Lab").unwrap();
    let names = store.read_names().unwrap();
    assert!(!names.accounts.contains_key(&named.id.to_string()));
}

#[test]
fn renaming_keeps_old_chats_restorable() {
    let dir = tempfile::tempdir().unwrap();
    let config = fixture(&dir);
    let store = temp_store(&dir, &config);
    let keys = keys();
    let lab = store
        .create(
            "openai",
            "OpenAI",
            "Lab",
            &keys,
            [(HOST.to_string(), "https://example.test".to_string())].into(),
        )
        .unwrap();
    let digest = super::super::profiled_provider::settings_digest(&lab);
    store.rename(&lab.selector(), "OpenAI", "Wet lab").unwrap();
    let after = store.get(&lab.selector()).unwrap();
    assert_eq!(after, lab, "a rename changes nothing in the definition");
    assert_eq!(
        super::super::profiled_provider::settings_digest(&after),
        digest
    );
    // What a restore asks of the account: the same id and the same settings.
    assert_eq!(store.current(&lab).unwrap(), lab);
    assert_eq!(store.read_names().unwrap().label(&after), "Wet lab");
}

#[test]
fn the_main_account_can_be_named() {
    let dir = tempfile::tempdir().unwrap();
    let config = fixture(&dir);
    let store = temp_store(&dir, &config);
    assert_eq!(store.read_names().unwrap().of_main("claude_code"), None);
    store
        .rename("claude_code", "Claude Code", " Home ")
        .unwrap();
    store.rename("codex", "Codex", "Home").unwrap();
    let names = store.read_names().unwrap();
    assert_eq!(names.of_main("claude_code"), Some("Home"));
    assert_eq!(
        names.of_main("codex"),
        Some("Home"),
        "the same name on two providers"
    );
    store
        .rename("claude_code", "Claude Code", "Personal")
        .unwrap();
    assert_eq!(
        store.read_names().unwrap().of_main("claude_code"),
        Some("Personal")
    );
    assert_eq!(
        account_display_name("Claude Code", "Personal"),
        "Claude Code (Personal)"
    );
}

#[test]
fn crew_task_model_counts_as_in_use() {
    let dir = tempfile::tempdir().unwrap();
    let config = fixture(&dir);
    let store = temp_store(&dir, &config);
    let keys = keys();
    let profile = store
        .save("openai", "crew-task-in-use", &keys, BTreeMap::new())
        .unwrap();
    config
        .set_param(
            "CREW_TASK_MODEL",
            serde_json::json!({"provider": profile.selector(), "model": "gpt-test"}),
        )
        .unwrap();
    match store.delete(&profile.selector()) {
        Err(error @ ProfileError::InUse) => assert!(
            error.to_string().contains("Crew task model"),
            "the refusal names the Crew task model: {error}"
        ),
        other => panic!("a Crew task model account was deleted: {other:?}"),
    }
    config
        .set_param(
            "CREW_TASK_MODEL",
            serde_json::json!({"provider": "openai", "model": "gpt-test"}),
        )
        .unwrap();
    let value = serde_json::json!({"provider": profile.selector(), "model": "gpt-test"});
    temp_env::with_var("CREW_TASK_MODEL", Some(value.to_string()), || {
        assert!(matches!(
            store.delete(&profile.selector()),
            Err(ProfileError::InUse)
        ));
    });
    store.delete(&profile.selector()).unwrap();
}
