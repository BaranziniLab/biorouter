use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use biorouter::agents::Agent;
use biorouter::providers::base::Provider;
use biorouter::providers::decision::chat::is_decision_chat_provider;
use biorouter::providers::model_display::model_display_name;
use biorouter::providers::{
    create_from_saved_session, create_with_session_model, providers, supports_session_model_change,
};
use biorouter::session::{activity, Session};
use sacp::Error;
use serde_json::{json, Value};

/// Only the bound account can supply alternatives. In particular, a client cannot
/// turn a model id into a provider selector, a path, or a new download spec.
async fn alternatives(provider: &dyn Provider) -> Vec<String> {
    if !supports_session_model_change(provider) || is_decision_chat_provider(provider.get_name()) {
        return Vec::new();
    }
    let Some((metadata, _)) = providers()
        .await
        .into_iter()
        .find(|(metadata, _)| metadata.name == provider.get_name())
    else {
        return Vec::new();
    };

    if metadata.live_model_catalogue {
        // A slow or unavailable account catalogue must not prevent reopening a chat.
        return tokio::time::timeout(Duration::from_secs(3), provider.fetch_supported_models())
            .await
            .ok()
            .and_then(Result::ok)
            .flatten()
            .unwrap_or_default();
    }
    metadata
        .known_models
        .into_iter()
        .map(|model| model.name)
        .collect()
}

fn config_options(current: &str, models: &[String]) -> Value {
    let mut seen = HashSet::new();
    let options: Vec<_> = std::iter::once(current)
        .chain(models.iter().map(String::as_str))
        .filter(|id| !id.trim().is_empty() && seen.insert(*id))
        .map(|id| json!({"name": model_display_name(id), "value": id}))
        .collect();

    json!([{
        "id": "model",
        "name": "Model",
        "category": "model",
        "type": "select",
        "currentValue": current,
        "options": options
    }])
}

pub(crate) async fn bind(
    agent: &Agent,
    session: &Session,
    default: Arc<dyn Provider>,
) -> Result<Value, Error> {
    let provider = match (&session.provider_name, &session.model_config) {
        (None, None) => default,
        // Embedded clients may supply their own provider instance. Compare the
        // entire config so a saved exact account binding always gets restored.
        (Some(name), Some(model))
            if name == default.get_name() && json!(model) == json!(default.get_model_config()) =>
        {
            default
        }
        (Some(name), Some(model)) => create_from_saved_session(
            &agent.config.session_manager,
            &session.id,
            name,
            &model.model_name,
        )
        .await
        .map_err(|_| Error::internal_error().data("Could not restore the saved provider"))?,
        _ => return Err(Error::internal_error().data("Incomplete saved provider configuration")),
    };
    activity::opening(agent.update_provider(provider.clone(), &session.id))
        .await
        .map_err(|_| Error::internal_error().data("Could not bind this session's provider"))?;
    let models = alternatives(provider.as_ref()).await;
    Ok(config_options(&provider.get_active_model_name(), &models))
}

pub(crate) async fn select(
    agent: &Agent,
    session_id: &str,
    config_id: &str,
    value: &str,
) -> Result<Value, Error> {
    let invalid = || Error::invalid_params().data("Unknown or unavailable session model option");
    if config_id != "model" || value.trim().is_empty() {
        return Err(invalid());
    }
    let current = agent.provider().await.map_err(|_| invalid())?;
    let models = alternatives(current.as_ref()).await;
    if value == current.get_active_model_name() {
        return Ok(config_options(value, &models));
    }
    if !models.iter().any(|model| model == value) {
        return Err(invalid());
    }

    let candidate = create_with_session_model(current.as_ref(), value)
        .await
        .map_err(|_| invalid())?;
    agent
        .update_provider(candidate, session_id)
        .await
        .map_err(|_| invalid())?;
    Ok(config_options(value, &models))
}

#[cfg(test)]
mod tests {
    use super::*;
    use biorouter::agents::AgentConfig;
    use biorouter::config::{permission::PermissionManager, BioRouterMode};
    use biorouter::model::ModelConfig;
    use biorouter::privacy::SessionClassification;
    use biorouter::providers::api_client::{ApiClient, AuthMethod};
    use biorouter::providers::create_with_named_model;
    use biorouter::providers::llamacpp::MODEL_CATALOG;
    use biorouter::providers::openai::OpenAiProvider;
    use biorouter::session::{session_manager::SessionType, SessionManager};

    fn agent(manager: &Arc<SessionManager>, root: &std::path::Path) -> Agent {
        Agent::with_config(AgentConfig::new(
            manager.clone(),
            Arc::new(PermissionManager::new(root.to_path_buf())),
            None,
            BioRouterMode::Auto,
        ))
    }

    #[tokio::test]
    async fn restoring_an_injected_provider_still_checks_the_current_privacy_tier() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let manager = Arc::new(SessionManager::new(root.clone()));
        let chat = manager
            .create_session(root.clone(), "ACP".into(), SessionType::User)
            .await
            .unwrap();
        let client = ApiClient::new(
            "http://127.0.0.1:1".to_string(),
            AuthMethod::BearerToken("test-key".to_string()),
        )
        .unwrap();
        let default: Arc<dyn Provider> = Arc::new(OpenAiProvider::new(
            client,
            ModelConfig::new("gpt-4.1").unwrap(),
        ));
        bind(&agent(&manager, &root), &chat, default.clone())
            .await
            .unwrap();
        let saved = manager.get_session(&chat.id, false).await.unwrap();
        let reopened = agent(&manager, &root);
        bind(&reopened, &saved, default.clone()).await.unwrap();
        assert_eq!(
            reopened
                .provider()
                .await
                .unwrap()
                .computer_use_destination_identity(),
            default.computer_use_destination_identity(),
        );

        manager
            .update(&chat.id)
            .raise_privacy(SessionClassification::Private, "fixture")
            .apply()
            .await
            .unwrap();
        let fresh = agent(&manager, &root);
        assert!(bind(&fresh, &saved, default).await.is_err());
        assert!(fresh.provider().await.is_err());
    }

    #[tokio::test]
    async fn model_selection_is_validated_isolated_and_restored() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let manager = Arc::new(SessionManager::new(root.clone()));
        let create = || manager.create_session(root.clone(), "ACP".into(), SessionType::User);
        let first = create().await.unwrap();
        let second = create().await.unwrap();
        let (a, b) = (agent(&manager, &root), agent(&manager, &root));
        let initial = MODEL_CATALOG[0].name;
        let other = MODEL_CATALOG[1].name;
        let default = create_with_named_model("llamacpp", initial).await.unwrap();
        let original = bind(&a, &first, default.clone()).await.unwrap();
        assert_eq!(original, bind(&b, &second, default.clone()).await.unwrap());
        assert_eq!(original[0]["category"], "model");
        assert_eq!(original[0]["id"], "model");
        assert_eq!(original[0]["type"], "select");
        assert_eq!(original[0]["currentValue"], initial);
        assert!(original[0]["options"]
            .as_array()
            .unwrap()
            .iter()
            .any(|option| option["value"] == other));

        let selected = select(&a, &first.id, "model", other).await.unwrap();
        assert_eq!(selected[0]["currentValue"], other);
        for (id, value) in [("other", initial), ("model", "unknown"), ("model", "")] {
            assert!(select(&a, &first.id, id, value).await.is_err());
        }
        assert_eq!(a.provider().await.unwrap().get_active_model_name(), other);
        assert_eq!(b.provider().await.unwrap().get_active_model_name(), initial);
        assert_eq!(default.get_active_model_name(), initial);

        let stored = manager.get_session(&first.id, false).await.unwrap();
        let reopened = agent(&manager, &root);
        assert_eq!(bind(&reopened, &stored, default).await.unwrap(), selected);
        assert_eq!(
            reopened.provider().await.unwrap().get_active_model_name(),
            other
        );
    }
}
