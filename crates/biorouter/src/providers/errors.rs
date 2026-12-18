use reqwest::StatusCode;
use std::time::Duration;
use thiserror::Error;

#[derive(Error, Debug, PartialEq)]
pub enum ProviderError {
    #[error("Authentication error: {0}")]
    Authentication(String),

    #[error("Context length exceeded: {0}")]
    ContextLengthExceeded(String),

    #[error("Rate limit exceeded: {details}")]
    RateLimitExceeded {
        details: String,
        retry_delay: Option<Duration>,
    },

    #[error("Server error: {0}")]
    ServerError(String),

    /// Malformed JSON in an established response stream. Created at the parser
    /// boundary so arbitrary provider error text cannot opt into a retry.
    #[error("Stream decode error: {0}")]
    StreamDecode(String),

    #[error("Incomplete response stream: {0}")]
    StreamIncomplete(String),

    #[error("Request failed: {0}")]
    RequestFailed(String),

    #[error("Request failed: {0}")]
    Transport(Box<TransportDiagnostic>),

    #[error("Execution error: {0}")]
    ExecutionError(String),

    #[error("Usage data error: {0}")]
    UsageError(String),

    #[error("Unsupported operation: {0}")]
    NotImplemented(String),

    /// A local inference server sent nothing for the provider's idle bound
    /// (`OLLAMA_TIMEOUT`). The text is a whole sentence naming the setting to
    /// raise.
    ///
    /// Its own variant because it must not be re-sent by ANYONE. The provider
    /// already hands a timeout straight back (`retry::TimeoutRetry::GiveUp`):
    /// the server is still reading the abandoned request, and a second copy
    /// queues behind it. As a `RequestFailed` it was classed a network blip
    /// and the agent re-sent the whole prompt once anyway. Diagnostics
    /// 20261006_2: on an Intel Mac reading about 25 prompt tokens a second, a
    /// first prompt of about 37,000 tokens outlasts a 600-second bound, so the
    /// person waited twenty minutes for "error sending request ... (timeout)".
    #[error("{0}")]
    IdleTimeout(String),

    /// The provider already spent its transport recovery budget. An agent
    /// resend would multiply that budget and misreport the number of attempts.
    #[error("{source} (after {attempts} request attempts; automatic retries exhausted)")]
    RetryExhausted {
        source: Box<ProviderError>,
        attempts: usize,
    },
}

/// Only allowlisted transport facts, never upstream error text or bodies.
#[derive(Debug, Clone, PartialEq)]
pub struct TransportDiagnostic {
    cause: &'static str,
    os_error: Option<i32>,
    status: Option<u16>,
    timeout: bool,
    configuration_error: bool,
    endpoint: Option<String>,
    host_family: Option<&'static str>,
    proxy_policy: Option<&'static str>,
    service: Option<&'static str>,
    recovery: Option<&'static str>,
}

impl TransportDiagnostic {
    pub(crate) fn for_service(
        mut self,
        service: &'static str,
        recovery: &'static str,
        loopback: bool,
    ) -> Self {
        self.service = Some(service);
        self.recovery = Some(recovery);
        self.proxy_policy = Some(if loopback {
            "bypass loopback"
        } else {
            "automatic"
        });
        self
    }

    pub(crate) fn is_timeout(&self) -> bool {
        self.timeout
    }

    fn metadata(&self) -> serde_json::Value {
        let endpoint = self
            .endpoint
            .as_deref()
            .and_then(|endpoint| url::Url::parse(endpoint).ok());
        let path = endpoint.as_ref().map(|endpoint| match endpoint.path() {
            "/api/chat"
            | "/api/version"
            | "/api/tags"
            | "/api/show"
            | "/api/ps"
            | "/v1/chat/completions" => endpoint.path(),
            _ => "custom API path",
        });
        serde_json::json!({
            "cause": self.cause,
            "os_error": self.os_error,
            "status": self.status,
            "timeout": self.timeout,
            "configuration_error": self.configuration_error,
            "endpoint_origin": endpoint.as_ref().map(|endpoint| endpoint.origin().ascii_serialization()),
            "endpoint_path": path,
            "host_family": self.host_family,
            "proxy_policy": self.proxy_policy,
            "service": self.service,
        })
    }
}

impl std::fmt::Display for TransportDiagnostic {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(service) = self.service {
            write!(
                out,
                "Cannot reach {service} at {}. {} ",
                self.endpoint
                    .as_deref()
                    .unwrap_or("the configured endpoint"),
                self.recovery
                    .unwrap_or("Check the service, then check again.")
            )?;
        }
        write!(out, "{}", self.cause)?;
        if let Some(code) = self.os_error {
            write!(out, "; OS error {code}")?;
        }
        if let Some(status) = self.status {
            write!(out, "; HTTP status {status}")?;
        }
        if let Some(endpoint) = self.endpoint.as_deref() {
            write!(out, "; endpoint={endpoint}")?;
        }
        if let Some(family) = self.host_family {
            write!(out, "; host_family={family}")?;
        }
        if let Some(policy) = self.proxy_policy {
            write!(out, "; proxy_policy={policy}")?;
        }
        Ok(())
    }
}

/// The coarse class of a provider failure — enough for a caller to decide
/// "retry", "fix your credentials", or "give up", without string-matching the
/// error message.
///
/// Exists because a 403 and a transient 502 were both flattened into the same
/// assistant chat message, so nothing downstream could tell a misconfigured key
/// from a blip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderErrorKind {
    /// 401/403 — the credentials are wrong, absent, or not allowed here.
    Auth,
    /// 429 — back off and retry.
    RateLimit,
    /// The account has no remaining credit or has hit a billing limit.
    Quota,
    /// 5xx from the provider.
    Server,
    /// The request never got a usable answer (timeout, DNS, connection reset).
    Network,
    /// The prompt exceeded the model's context window.
    ContextLength,
    /// The request shape or one of its parameters is not supported.
    InvalidRequest,
    /// The requested model or deployment does not exist or is unavailable.
    ModelUnavailable,
    /// The provider rejected the request under a safety or content policy.
    Policy,
    /// Anything else.
    Other,
}

impl ProviderErrorKind {
    /// True when the operator must fix a credential — the one class that will
    /// never succeed on retry.
    pub fn is_auth(&self) -> bool {
        matches!(self, Self::Auth)
    }

    /// True when retrying the same request could plausibly succeed.
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::RateLimit | Self::Server | Self::Network)
    }

    pub fn wire_code(&self) -> &'static str {
        match self {
            Self::Auth => "auth",
            Self::RateLimit => "rate_limit",
            Self::Quota => "quota",
            Self::Server => "server",
            Self::Network => "network",
            Self::ContextLength => "context_length",
            Self::InvalidRequest => "invalid_request",
            Self::ModelUnavailable => "model_unavailable",
            Self::Policy => "policy",
            Self::Other => "unknown",
        }
    }
}

/// `details` with every URL cut out, so the port or path a request was sent to
/// cannot be read as the status it got back.
///
/// Measured (2026-10): `From<anyhow::Error>` renders a reqwest timeout as
/// `error sending request for url (http://127.0.0.1:50451/v1/chat/completions)
/// (timeout)`, and the bundled llama-server falls back to an ephemeral port
/// when 11543 is taken. Sniffed whole, that `:50451` read as a 504, so a timeout
/// was classified `Server` — retried, and never seen by `retry::is_timeout` — and
/// a port like `:54031` read as a 403 and failed the turn as bad credentials.
fn without_urls(details: &str) -> String {
    let mut out = String::with_capacity(details.len());
    let mut rest = details;
    while let Some(start) = ["http://", "https://"]
        .iter()
        .filter_map(|scheme| rest.find(scheme))
        .min()
    {
        // `find` returns char boundaries, so these splits cannot fail.
        let (before, url) = rest.split_at(start);
        out.push_str(before);
        let end = url
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | '>' | ','))
            .unwrap_or(url.len());
        out.push(' ');
        rest = url.split_at(end).1;
    }
    out.push_str(rest);
    out
}

/// Whether `code` appears in `details` as a number of its own: not a slice of a
/// longer number (`50451`), not part of a word or hex id (`deepseek-r1:8b-75faa429a979`, a
/// model named `foo-401b`), not a host's port (`localhost:504`, `127.0.0.1:50451`,
/// `[::1]:504`), not part of a dotted number. A URL is already gone (see [`without_urls`]);
/// this catches the `failed to connect to 127.0.0.1:50451` form, which has no scheme.
///
/// ⚠ A colon alone does not make a port. An error body quoted into the message
/// says `"code":401` or `status:429`, and those ARE the status: only a colon
/// after something shaped like a host (dotted, `localhost`, or a bracketed
/// IPv6 address) is read as one.
fn mentions_status(details: &str, code: &str) -> bool {
    details.match_indices(code).any(|(at, _)| {
        // `match_indices` yields char boundaries, so the split cannot fail.
        let (head, tail) = details.split_at(at);
        let before = head.chars().next_back();
        let mut after = tail.chars().skip(code.chars().count());
        let next = after.next();
        let standalone_start = match before {
            Some(c) if c.is_ascii_alphanumeric() || c == '.' => false,
            Some(':') => !ends_with_host(head.strip_suffix(':').unwrap_or(head)),
            _ => true,
        };
        let standalone_end = match next {
            Some(c) if c.is_ascii_alphanumeric() => false,
            // `504.` ends a sentence; `504.5` is not a status.
            Some('.') => !after.next().is_some_and(|c| c.is_ascii_digit()),
            _ => true,
        };
        standalone_start && standalone_end
    })
}

/// Whether `text` ends in a host name or address: the token a `:port` follows.
fn ends_with_host(text: &str) -> bool {
    if text.ends_with(']') {
        return true;
    }
    let token = text
        .rsplit(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')))
        .next()
        .unwrap_or_default();
    token == "localhost" || (token.contains('.') && !token.starts_with('.'))
}

/// Whether a provider's own words say the API key is what it refused.
///
/// Not every provider says so with a 401. Google answers a bad or expired key
/// with 400 `INVALID_ARGUMENT` ("API key not valid. Please pass a valid API
/// key.", reason `API_KEY_INVALID`) and xAI with 400 ("Incorrect API key
/// provided: …"), so the status alone filed both as a bad request and the person
/// was never told the key is the thing to fix. One list, read by the HTTP
/// mapping (`utils::map_http_error_to_provider_error`) and by
/// [`classify_provider_details`], so the two cannot disagree.
pub(crate) fn names_an_invalid_key(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    [
        "invalid api key",
        "incorrect api key",
        "invalid_api_key",
        "api key not valid",
        "api_key_invalid",
        "api key expired",
    ]
    .iter()
    .any(|phrase| text.contains(phrase))
}

pub(crate) fn policy_finish(reason: &str) -> bool {
    matches!(
        reason.to_ascii_lowercase().as_str(),
        "content_filter"
            | "content_filtered"
            | "guardrail_intervened"
            | "guardrailintervened"
            | "refusal"
            | "safety"
            | "blocked"
            | "prohibited_content"
            | "blocklist"
            | "recitation"
    )
}

pub(crate) fn policy_code(code: &str) -> bool {
    policy_finish(code) || policy_rejection(code)
}

/// A gateway can supply a generic code alongside a more specific type, or
/// vice versa. Preserve account failures before simplifying a rejected input.
pub(crate) fn account_error(body: &serde_json::Value) -> Option<ProviderError> {
    let error = body.get("error").filter(|e| e.is_object()).unwrap_or(body);
    for label in ["code", "type"]
        .into_iter()
        .filter_map(|key| error.get(key)?.as_str())
        .chain(
            error
                .pointer("/metadata/error_type")
                .and_then(|v| v.as_str()),
        )
    {
        match label {
            "authentication"
            | "authentication_error"
            | "invalid_api_key"
            | "permission_denied"
            | "permission_error"
            | "unauthorized"
            | "access_denied" => {
                return Some(ProviderError::Authentication(
                    "The provider refused the credentials or account permissions.".into(),
                ));
            }
            "insufficient_quota"
            | "quota_exceeded"
            | "billing_hard_limit"
            | "billing_error"
            | "payment_required"
            | "insufficient_credits" => {
                return Some(ProviderError::RequestFailed(
                    "Payment required for this provider account.".into(),
                ));
            }
            _ => {}
        }
    }
    let message = error.get("message")?.as_str()?;
    message
        .to_ascii_lowercase()
        .contains("credit balance")
        .then(|| ProviderError::RequestFailed("Payment required for this provider account.".into()))
}

pub(crate) fn policy_payload(body: &serde_json::Value) -> bool {
    [
        "/error/code",
        "/error/type",
        "/code",
        "/type",
        "/__type",
        "/metadata/error_type",
        "/details/error_code",
        "/error/metadata/error_type",
        "/error/details/error_code",
    ]
    .iter()
    .filter_map(|key| body.pointer(key)?.as_str())
    .any(policy_code)
        || [
            "/error/message",
            "/message",
            "/error",
            "/Message",
            "/errorMessage",
        ]
        .iter()
        .filter_map(|key| body.pointer(key)?.as_str())
        .any(policy_rejection)
}

pub(crate) fn policy_rejection(details: &str) -> bool {
    let details = details.to_ascii_lowercase();
    details
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|code| {
            matches!(
                code,
                "content_filter" | "refusal" | "prohibited_content" | "policy_violation"
            )
        })
        || [
            "content_policy",
            "content policy",
            "safety policy",
            "safety filter",
            "safety violation",
            "policy violation",
            "blocked by safety",
            "content blocked",
            "content filter blocked",
            "content_filtered",
            "content filtering policy",
            "guardrailintervened",
            "guardrail_intervened",
            "guardrail intervened",
            "blocked by a guardrail",
            "blocked by guardrail",
            "safety refusal",
            "biosecurity",
            "biosafety",
        ]
        .iter()
        .any(|marker| details.contains(marker))
}

fn classify_provider_details(details: &str) -> ProviderErrorKind {
    let details = without_urls(&details.to_ascii_lowercase());
    let status = |code: &str| mentions_status(&details, code);
    if status("401")
        || status("403")
        || details.contains("unauthorized")
        || details.contains("authentication failed")
        || details.contains("authentication error")
        || names_an_invalid_key(&details)
    {
        ProviderErrorKind::Auth
    } else if policy_rejection(&details) {
        ProviderErrorKind::Policy
    } else if status("402")
        || details.contains("insufficient_quota")
        || details.contains("quota_exceeded")
        || details.contains("billing_hard_limit")
        || details.contains("payment required")
        || details.contains("credit balance")
    {
        ProviderErrorKind::Quota
    } else if status("429") || details.contains("rate_limit") {
        ProviderErrorKind::RateLimit
    } else if details.contains("context_length")
        || details.contains("context window")
        || details.contains("maximum context")
        || details.contains("too many tokens")
    {
        ProviderErrorKind::ContextLength
    } else if status("404")
        || details.contains("model_not_found")
        || details.contains("model not found")
        || details.contains("resource not found")
        || details.contains("deployment not found")
        || (details.contains("model") && details.contains("not installed"))
    {
        ProviderErrorKind::ModelUnavailable
    } else if status("400")
        || status("415")
        || status("422")
        || details.contains("bad request")
        || details.contains("validationexception")
        || details.contains("invalid_request")
        || details.contains("invalid request")
        || details.contains("invalid image")
        || details.contains("invalid argument")
        || details.contains("invalid_argument")
        || details.contains("unsupported parameter")
        || details.contains("not supported")
        || details.contains("does not support")
    {
        ProviderErrorKind::InvalidRequest
    } else if status("500") || status("502") || status("503") || status("504") {
        ProviderErrorKind::Server
    } else if details.contains("timeout")
        || details.contains("timed out")
        || details.contains("connection")
        // `From<anyhow::Error>`'s own wording for a refused connect.
        || details.contains("failed to connect")
        || details.contains("dns")
        || details.contains("network")
        || details.contains("failed to fetch")
        || details.contains("error sending request")
        || details.contains("error decoding response body")
    {
        ProviderErrorKind::Network
    } else {
        ProviderErrorKind::Other
    }
}

impl ProviderError {
    /// The API accepted the call and reported an unfamiliar failure during
    /// generation. Allow one agent-level continuation without opting into
    /// transport retries or echoing the provider's arbitrary response.
    pub(crate) fn generation_failed() -> Self {
        Self::ExecutionError("Provider reported an error while generating the reply.".into())
    }

    /// Input errors returned by an API share legacy variants with local setup
    /// and permission failures. Only the former justify changing a request.
    pub(crate) fn is_request_rejection(&self) -> bool {
        let (Self::RequestFailed(text) | Self::ExecutionError(text)) = self else {
            return false;
        };
        let text = without_urls(&text.to_ascii_lowercase());
        ["400", "415", "422"]
            .iter()
            .any(|code| mentions_status(&text, code))
            || [
                "bad request",
                "rejected the request",
                "invalid request",
                "invalid_request",
                "invalid_argument",
                "validationexception",
            ]
            .iter()
            .any(|term| text.contains(term))
    }

    pub fn technical_metadata(&self) -> Option<serde_json::Value> {
        match self {
            Self::Transport(diagnostic) => Some(diagnostic.metadata()),
            Self::RetryExhausted { source, attempts } => {
                let mut metadata = source.technical_metadata()?;
                metadata["attempts"] = serde_json::json!(attempts);
                Some(metadata)
            }
            _ => None,
        }
    }

    /// Classify this error. Used to decide the CLI exit code and the wire frame
    /// for [`crate::agents::turn_abort::TurnAbortCode::ProviderFailure`].
    pub fn kind(&self) -> ProviderErrorKind {
        match self {
            ProviderError::Authentication(_) => ProviderErrorKind::Auth,
            ProviderError::RateLimitExceeded { .. } => ProviderErrorKind::RateLimit,
            // A proxy may wrap a refusal in a server error. Decide before
            // either the transport retry or the agent sends a second request.
            ProviderError::ServerError(details)
            | ProviderError::StreamDecode(details)
            | ProviderError::StreamIncomplete(details)
                if policy_rejection(details) =>
            {
                ProviderErrorKind::Policy
            }
            ProviderError::ServerError(_) => ProviderErrorKind::Server,
            ProviderError::StreamDecode(_) | ProviderError::StreamIncomplete(_) => {
                ProviderErrorKind::Network
            }
            ProviderError::ContextLengthExceeded(_) => ProviderErrorKind::ContextLength,
            // Providers that format their own failures still carry HTTP status
            // text here. A 401/403 must stay fatal instead of becoming a
            // retryable network blip.
            ProviderError::RequestFailed(details)
            | ProviderError::ExecutionError(details)
            | ProviderError::UsageError(details) => classify_provider_details(details),
            ProviderError::NotImplemented(_) => ProviderErrorKind::InvalidRequest,
            ProviderError::IdleTimeout(_) => ProviderErrorKind::Network,
            ProviderError::Transport(diagnostic) => {
                if diagnostic.configuration_error {
                    ProviderErrorKind::InvalidRequest
                } else {
                    diagnostic
                        .status
                        .map_or(ProviderErrorKind::Network, |status| {
                            classify_provider_details(&format!("HTTP {status}"))
                        })
                }
            }
            ProviderError::RetryExhausted { source, .. } => source.kind(),
        }
    }

    pub fn telemetry_type(&self) -> &'static str {
        match self {
            ProviderError::Authentication(_) => "auth",
            ProviderError::ContextLengthExceeded(_) => "context_length",
            ProviderError::RateLimitExceeded { .. } => "rate_limit",
            ProviderError::ServerError(_) => "server",
            ProviderError::StreamDecode(_) => "stream_decode",
            ProviderError::StreamIncomplete(_) => "stream_incomplete",
            ProviderError::RequestFailed(_) | ProviderError::Transport(_) => "request",
            ProviderError::ExecutionError(_) => "execution",
            ProviderError::UsageError(_) => "usage",
            ProviderError::NotImplemented(_) => "not_implemented",
            ProviderError::IdleTimeout(_) => "timeout",
            ProviderError::RetryExhausted { source, .. } => source.telemetry_type(),
        }
    }
}

pub(crate) fn sanitized_endpoint(url: &url::Url) -> String {
    let mut endpoint = url.clone();
    let _ = endpoint.set_username("");
    let _ = endpoint.set_password(None);
    endpoint.set_query(None);
    endpoint.set_fragment(None);
    endpoint.to_string()
}

fn transport_details(error: &reqwest::Error) -> TransportDiagnostic {
    let mut cause = "network request failed";
    let mut os_error = None;
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(current) = source {
        if let Some(io) = current.downcast_ref::<std::io::Error>() {
            os_error = io.raw_os_error();
            cause = match io.kind() {
                std::io::ErrorKind::ConnectionRefused => "connection refused",
                std::io::ErrorKind::ConnectionReset => "connection reset",
                std::io::ErrorKind::ConnectionAborted => "connection aborted",
                std::io::ErrorKind::AddrNotAvailable => {
                    "address family or bind address unavailable"
                }
                std::io::ErrorKind::PermissionDenied => "network permission denied",
                std::io::ErrorKind::TimedOut => "connection timed out",
                _ => cause,
            };
        }
        // Classify provider/library text, but never echo it: it may contain a
        // proxy password, a credential-bearing URL, or a response body.
        let text = current.to_string().to_ascii_lowercase();
        if text.contains("dns")
            || text.contains("resolve")
            || text.contains("name or service")
            || text.contains("lookup address")
            || text.contains("nodename")
        {
            cause = "DNS resolution failed";
        } else if text.contains("certificate")
            || text.contains("tls")
            || text.contains("handshake")
            || text.contains("invalidcontenttype")
            || text.contains("received corrupt")
        {
            cause = "TLS certificate or handshake failed";
        } else if text.contains("proxy") {
            cause = "proxy connection failed";
        }
        source = current.source();
    }
    if error.is_timeout() {
        cause = "request timed out";
    } else if error.is_builder() {
        cause = "invalid request configuration";
    } else if error.is_redirect() {
        cause = "request redirect policy rejected the response";
    }
    let endpoint = error.url().map(sanitized_endpoint);
    let host_family = error.url().map(|url| match url.host() {
        Some(url::Host::Ipv4(_)) => "IPv4",
        Some(url::Host::Ipv6(_)) => "IPv6",
        _ => "hostname (IPv4/IPv6 resolver fallback)",
    });
    TransportDiagnostic {
        cause,
        os_error,
        status: error.status().map(|status| status.as_u16()),
        timeout: error.is_timeout(),
        configuration_error: error.is_builder() || error.is_redirect(),
        endpoint,
        host_family,
        proxy_policy: None,
        service: None,
        recovery: None,
    }
}

impl From<anyhow::Error> for ProviderError {
    fn from(error: anyhow::Error) -> Self {
        if let Some(error) = error.downcast_ref::<reqwest::Error>() {
            return ProviderError::Transport(Box::new(transport_details(error)));
        }
        ProviderError::ExecutionError(error.to_string())
    }
}

impl From<reqwest::Error> for ProviderError {
    fn from(error: reqwest::Error) -> Self {
        ProviderError::Transport(Box::new(transport_details(&error)))
    }
}

#[derive(Debug)]
pub enum GoogleErrorCode {
    BadRequest = 400,
    Unauthorized = 401,
    Forbidden = 403,
    NotFound = 404,
    TooManyRequests = 429,
    InternalServerError = 500,
    ServiceUnavailable = 503,
}

impl GoogleErrorCode {
    pub fn to_status_code(&self) -> StatusCode {
        match self {
            Self::BadRequest => StatusCode::BAD_REQUEST,
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::TooManyRequests => StatusCode::TOO_MANY_REQUESTS,
            Self::InternalServerError => StatusCode::INTERNAL_SERVER_ERROR,
            Self::ServiceUnavailable => StatusCode::SERVICE_UNAVAILABLE,
        }
    }

    pub fn from_code(code: u64) -> Option<Self> {
        match code {
            400 => Some(Self::BadRequest),
            401 => Some(Self::Unauthorized),
            403 => Some(Self::Forbidden),
            404 => Some(Self::NotFound),
            429 => Some(Self::TooManyRequests),
            500 => Some(Self::InternalServerError),
            503 => Some(Self::ServiceUnavailable),
            _ => Some(Self::InternalServerError),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_body_transport_failures_are_retryable() {
        for details in [
            "Stream decode error: error decoding response body",
            "error decoding response body",
            "Stream decode error: error decoding response body: unexpected EOF",
            "STREAM DECODE ERROR: ERROR DECODING RESPONSE BODY",
        ] {
            let error = ProviderError::RequestFailed(details.into());
            assert_eq!(error.kind(), ProviderErrorKind::Network, "{details}");
            assert!(error.kind().is_transient(), "{details}");
        }
    }

    #[test]
    fn typed_stream_decode_failures_are_retryable() {
        let error = ProviderError::StreamDecode(
            "Failed to parse streaming chunk: invalid JSON at line 1 column 2".into(),
        );
        assert_eq!(error.kind(), ProviderErrorKind::Network);
        assert!(error.kind().is_transient());
        assert!(crate::agents::mistakes::is_recoverable(&error));
        assert!(!crate::providers::retry::is_timeout(&error));
    }

    #[test]
    fn typed_incomplete_streams_are_retryable() {
        let error = ProviderError::StreamIncomplete("No terminal marker arrived.".into());
        assert_eq!(error.kind(), ProviderErrorKind::Network);
        assert!(error.kind().is_transient());
        assert!(crate::agents::mistakes::is_recoverable(&error));
        assert!(!crate::providers::retry::is_timeout(&error));
    }

    #[test]
    fn untyped_parse_messages_are_not_transport_failures() {
        for details in [
            "Stream decode error: Failed to parse streaming chunk: missing field delta",
            "Stream decode error: expected value at line 1 column 1",
        ] {
            let error = ProviderError::RequestFailed(details.into());
            assert_eq!(error.kind(), ProviderErrorKind::Other, "{details}");
            assert!(!error.kind().is_transient(), "{details}");
        }
        let error = ProviderError::RequestFailed(
            "HTTP 401 Unauthorized: error decoding response body".into(),
        );
        assert_eq!(error.kind(), ProviderErrorKind::Auth);
        assert!(!error.kind().is_transient());
    }

    #[test]
    fn classifies_common_provider_rejections_without_treating_them_as_network_errors() {
        let cases = [
            ("insufficient_quota", ProviderErrorKind::Quota),
            (
                "Bad request (400): unsupported parameter reasoning_effort",
                ProviderErrorKind::InvalidRequest,
            ),
            ("model_not_found", ProviderErrorKind::ModelUnavailable),
            (
                "request rejected by safety filter",
                ProviderErrorKind::Policy,
            ),
            (
                "Azure's content filter blocked this reply (flagged: violence).",
                ProviderErrorKind::Policy,
            ),
            ("429 rate_limit_exceeded", ProviderErrorKind::RateLimit),
            ("connection timed out", ProviderErrorKind::Network),
        ];

        for (message, expected) in cases {
            assert_eq!(
                ProviderError::RequestFailed(message.into()).kind(),
                expected
            );
        }
    }

    /// A port or a path is not a status. The bundled llama-server falls back to
    /// an ephemeral port, and the first two shapes are what `From<anyhow::Error>`
    /// produces for a timeout and a refused connection there; before the fix
    /// the first read as a 504 (retried, and not a timeout to
    /// `retry::is_timeout`) and the others as a 403 (the turn failed as bad
    /// credentials).
    #[test]
    fn a_port_or_path_that_contains_a_status_code_is_not_that_status() {
        let cases = [
            (
                "error sending request for url (http://127.0.0.1:50451/v1/chat/completions) (timeout)",
                ProviderErrorKind::Network,
            ),
            (
                "error sending request for url (http://127.0.0.1:54031/v1/chat/completions) \
                 (failed to connect to 127.0.0.1:54031, check that the port is correct)",
                ProviderErrorKind::Network,
            ),
            (
                "error sending request for url (https://gateway.example/deployments/500/chat) (timeout)",
                ProviderErrorKind::Network,
            ),
            ("failed to connect to localhost:4290", ProviderErrorKind::Network),
            ("failed to connect to [::1]:50451", ProviderErrorKind::Network),
            ("failed to connect to llama.local:4031", ProviderErrorKind::Network),
        ];
        for (message, expected) in cases {
            assert_eq!(
                ProviderError::RequestFailed(message.into()).kind(),
                expected,
                "{message}"
            );
        }
        assert!(crate::providers::retry::is_timeout(
            &ProviderError::RequestFailed(cases[0].0.into())
        ));

        // A status the server really sent still counts, wherever it sits.
        for (message, expected) in [
            (
                "error sending request for url (http://127.0.0.1:50451/api/chat) (status: 403 Forbidden)",
                ProviderErrorKind::Auth,
            ),
            ("Server error 504.", ProviderErrorKind::Server),
            ("upstream returned 502", ProviderErrorKind::Server),
            ("HTTP 429 from http://127.0.0.1:11434", ProviderErrorKind::RateLimit),
            // An error body quoted into the message: a colon before the code
            // is not a port unless a host stands before it.
            (
                r#"Request failed: {"error":{"code":401,"message":"bad"}}"#,
                ProviderErrorKind::Auth,
            ),
            (r#"upstream said {"code":429}"#, ProviderErrorKind::RateLimit),
            ("status:503", ProviderErrorKind::Server),
        ] {
            assert_eq!(
                ProviderError::RequestFailed(message.into()).kind(),
                expected,
                "{message}"
            );
        }
    }

    /// A status inside a word or a hex id is not a status. An Ollama test's model name carries a
    /// random hex suffix, and `…75faa429a979…` read as a 429 made a refusal look like a rate limit,
    /// so it was retried (CI, 2026-10-17); a model named like `foo-401b` read as bad credentials.
    #[test]
    fn a_status_inside_a_word_or_hex_id_is_not_that_status() {
        for message in [
            "deepseek-r1:8b-75faa429a979487a8f9327d6b7c4c6bb cannot call tools",
            "model foo-401b failed to load",
            "llama-500m stopped",
            "digest sha256:3f403e5 is not on this server",
        ] {
            let kind = ProviderError::RequestFailed(message.into()).kind();
            assert_eq!(kind, ProviderErrorKind::Other, "{message}");
            assert!(!kind.is_transient(), "{message}");
        }
    }

    /// Google's bad-key wording, as a provider that formats its own failure
    /// (`google.rs`'s non-streaming path, Tetrate's Gemini route) carries it in
    /// a `RequestFailed`. It is a 400 with `INVALID_ARGUMENT`, so the status
    /// arm read it as an invalid request, and the person was told to change the
    /// request rather than the key.
    #[test]
    fn google_invalid_key_is_auth() {
        for message in [
            "Request failed with status: 400 Bad Request. Message: API key not valid. Please pass a valid API key.",
            r#"Bad request (400): {"error":{"code":400,"status":"INVALID_ARGUMENT","details":[{"reason":"API_KEY_INVALID"}]}}"#,
            "Request failed with status: 400 Bad Request. Message: API key expired. Please renew the API key.",
        ] {
            let kind = ProviderError::RequestFailed(message.into()).kind();
            assert_eq!(kind, ProviderErrorKind::Auth, "{message}");
            assert!(!kind.is_transient(), "{message}");
        }
        // A 400 about something else keeps its class.
        assert_eq!(
            ProviderError::RequestFailed(
                "Request failed with status: 400 Bad Request. Message: Invalid JSON payload."
                    .into()
            )
            .kind(),
            ProviderErrorKind::InvalidRequest
        );
    }

    #[test]
    fn unknown_rejections_are_explicitly_unknown_and_not_retryable() {
        let kind = ProviderError::RequestFailed("provider rejected the request".into()).kind();
        assert_eq!(kind, ProviderErrorKind::Other);
        assert_eq!(kind.wire_code(), "unknown");
        assert!(!kind.is_transient());
    }

    #[test]
    fn classifies_wrapped_provider_errors_from_their_preserved_details() {
        assert_eq!(
            ProviderError::ExecutionError(
                "Authentication error: Authentication failed. Status: 401 Unauthorized".into()
            )
            .kind(),
            ProviderErrorKind::Auth
        );
        assert_eq!(
            ProviderError::UsageError("provider returned insufficient_quota".into()).kind(),
            ProviderErrorKind::Quota
        );
    }
}
