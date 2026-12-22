//! How long a Bedrock request may take, over a fake endpoint and tokio's paused
//! clock, so a wait of twenty minutes costs nothing.
//!
//! Versa's gateway sends its response headers only once the reply is nearly
//! complete, so the wait for them covers the whole reply.

use super::*;
use aws_smithy_http_client::test_util::NeverClient;
use aws_smithy_runtime_api::client::http::{
    HttpClient, HttpConnector, HttpConnectorFuture, HttpConnectorSettings, SharedHttpConnector,
};
use aws_smithy_runtime_api::client::orchestrator::{HttpRequest, HttpResponse};
use aws_smithy_runtime_api::client::runtime_components::RuntimeComponents;
use aws_smithy_runtime_api::shared::IntoShared;
use aws_smithy_types::body::SdkBody;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// An endpoint that takes `delay` to answer each request, then gives `status`.
#[derive(Clone, Debug)]
pub(crate) struct SlowEndpoint {
    delay: Duration,
    status: u16,
    calls: Arc<AtomicUsize>,
}

impl SlowEndpoint {
    pub(crate) fn new(delay: Duration, status: u16) -> Self {
        Self {
            delay,
            status,
            calls: Arc::default(),
        }
    }

    pub(crate) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl HttpConnector for SlowEndpoint {
    fn call(&self, _request: HttpRequest) -> HttpConnectorFuture {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let (delay, status) = (self.delay, self.status);
        HttpConnectorFuture::new(async move {
            tokio::time::sleep(delay).await;
            Ok(HttpResponse::new(
                status.try_into().unwrap(),
                SdkBody::empty(),
            ))
        })
    }
}

impl HttpClient for SlowEndpoint {
    fn http_connector(
        &self,
        _: &HttpConnectorSettings,
        _: &RuntimeComponents,
    ) -> SharedHttpConnector {
        self.clone().into_shared()
    }
}

/// Versa Bedrock as a chat builds it, with `http` in place of the network and no
/// setting for the time limit.
async fn versa(http: impl HttpClient + 'static) -> VersaBedrockProvider {
    let signing = Credentials::new("test-access-key", "test-secret-key", None, None, "Test");
    let sdk_config = aws_config::defaults(aws_config::BehaviorVersion::latest())
        .credentials_provider(signing.clone())
        .region(aws_config::Region::new(VERSA_BEDROCK_DEFAULT_REGION))
        .endpoint_url("https://versa-bedrock.invalid")
        .http_client(http)
        .timeout_config(
            aws_smithy_types::timeout::TimeoutConfig::builder()
                .operation_timeout(Duration::from_secs(300))
                .build(),
        )
        .load()
        .await;
    VersaBedrockProvider {
        signing: SigningCredentials(signing),
        client: Client::new(&sdk_config),
        model: ModelConfig::new_or_fail(VERSA_BEDROCK_DEFAULT_MODEL),
        retry_config: RetryConfig {
            max_retries: VERSA_BEDROCK_DEFAULT_MAX_RETRIES,
            initial_interval_ms: VERSA_BEDROCK_DEFAULT_INITIAL_RETRY_INTERVAL_MS,
            backoff_multiplier: VERSA_BEDROCK_DEFAULT_BACKOFF_MULTIPLIER,
            max_interval_ms: VERSA_BEDROCK_DEFAULT_MAX_RETRY_INTERVAL_MS,
        },
        name: "versa_bedrock".to_string(),
        resolved_endpoint: "https://versa-bedrock.invalid".to_string(),
        region: VERSA_BEDROCK_DEFAULT_REGION.to_string(),
        time_limit: BedrockTimeLimit::SizedToReply,
        prompt_caching: BedrockPromptCaching::default(),
    }
}

fn hello() -> Vec<Message> {
    vec![Message::user().with_text("hello")]
}

/// Opens a stream and answers how it went and how long it took.
async fn open(provider: &VersaBedrockProvider) -> (Option<ProviderError>, Duration) {
    let started = tokio::time::Instant::now();
    let error = provider.stream("", &hello(), &[]).await.err();
    (error, started.elapsed())
}

/// TURN-2: a long reply took over 300 seconds to arrive, so it was cut there and
/// the same request was sent again from the start.
#[tokio::test(start_paused = true)]
async fn a_reply_that_takes_over_five_minutes_arrives() {
    let endpoint = SlowEndpoint::new(Duration::from_secs(420), 200);
    let provider = versa(endpoint.clone()).await;
    let (error, took) = open(&provider).await;
    assert_eq!(error, None);
    assert_eq!(endpoint.calls(), 1);
    assert!(took >= Duration::from_secs(420), "{took:?}");
}

/// An endpoint that never answers is given up on after about twenty minutes and
/// at most three attempts, and the agent is told not to start over.
#[tokio::test(start_paused = true)]
async fn an_endpoint_that_never_answers_is_given_up_on_within_twenty_minutes() {
    let endpoint = NeverClient::new();
    let provider = versa(endpoint.clone()).await;
    let (error, took) = open(&provider).await;
    let error = error.expect("nothing answered");
    assert!((2..=3).contains(&endpoint.num_calls()), "{error}");
    assert!(took <= Duration::from_secs(20 * 60 + 5), "{took:?}");
    assert!(
        matches!(error, ProviderError::RetryExhausted { .. }),
        "{error:?}"
    );
    assert!(!crate::agents::mistakes::is_recoverable(&error));
    let said = error.to_string();
    assert!(said.contains("20 minutes"), "{said}");
    assert!(said.contains("shorter"), "{said}");
}

/// A gateway that answers with a timeout of its own is a timeout too: tried
/// three times, not seven.
#[tokio::test(start_paused = true)]
async fn a_gateway_timeout_is_retried_at_most_twice() {
    // The SDK itself sends a refused request up to three times per attempt.
    let endpoint = SlowEndpoint::new(Duration::from_secs(10), 504);
    let provider = versa(endpoint.clone()).await;
    let (error, _) = open(&provider).await;
    let sent_by_sdk = 3;
    assert_eq!(endpoint.calls(), 3 * sent_by_sdk);
    assert!(matches!(error, Some(ProviderError::RetryExhausted { .. })));
}

/// Any other passing failure keeps Versa's own budget of six more attempts.
#[tokio::test(start_paused = true)]
async fn other_failures_keep_their_own_budget() {
    let endpoint = SlowEndpoint::new(Duration::from_secs(1), 500);
    let provider = versa(endpoint.clone()).await;
    let (error, _) = open(&provider).await;
    let sent_by_sdk = 3;
    assert_eq!(
        endpoint.calls(),
        (VERSA_BEDROCK_DEFAULT_MAX_RETRIES + 1) * sent_by_sdk
    );
    assert!(matches!(error, Some(ProviderError::ServerError(_))));
}
