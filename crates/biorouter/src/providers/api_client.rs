use crate::session_context::SESSION_ID_HEADER;
use anyhow::Result;
use async_trait::async_trait;
use reqwest::{
    header::{HeaderMap, HeaderName, HeaderValue},
    Certificate, Client, Identity, Response, StatusCode,
};
use serde_json::Value;
use std::fmt;
use std::fs::read_to_string;
use std::path::PathBuf;
use std::time::Duration;

pub struct ApiClient {
    client: Client,
    host: String,
    auth: AuthMethod,
    default_headers: HeaderMap,
    timeout: Duration,
    /// How `timeout` is applied; see [`TimeoutMode`].
    timeout_mode: TimeoutMode,
    tls_config: Option<TlsConfig>,
}

/// Opaque, borrowed account check for a live model change. Never persist or log
/// credentials or their fingerprints alongside a provider restore binding.
pub struct SessionAccount<'a> {
    auth: AccountAuth<'a>,
    default_headers: Option<&'a HeaderMap>,
}

#[derive(PartialEq)]
enum AccountAuth<'a> {
    Bearer(&'a str),
    ApiKey(&'a str, &'a str),
    #[cfg(feature = "aws-providers")]
    Bedrock(&'a str, &'a str),
    NoAuth,
}

impl<'a> SessionAccount<'a> {
    pub(super) fn matches(&self, other: &Self) -> bool {
        self.auth == other.auth && self.default_headers == other.default_headers
    }

    pub(super) fn api_key(header: &'a str, key: &'a str) -> Self {
        Self {
            auth: AccountAuth::ApiKey(header, key),
            default_headers: None,
        }
    }

    pub(super) fn no_auth() -> Self {
        Self {
            auth: AccountAuth::NoAuth,
            default_headers: None,
        }
    }

    #[cfg(feature = "aws-providers")]
    pub(super) fn bedrock(id: &'a str, secret: &'a str) -> Self {
        Self {
            auth: AccountAuth::Bedrock(id, secret),
            default_headers: None,
        }
    }
}

pub(crate) fn is_loopback_host(host: &str) -> bool {
    url::Url::parse(host)
        .ok()
        .is_some_and(|url| match url.host() {
            Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
            Some(url::Host::Ipv4(address)) => address.is_loopback(),
            Some(url::Host::Ipv6(address)) => address.is_loopback(),
            None => false,
        })
}

fn route_client(builder: reqwest::ClientBuilder, host: &str) -> reqwest::ClientBuilder {
    if is_loopback_host(host) {
        // An automatic proxy must never intercept a request to this computer.
        // Keep the hostname so reqwest retains its normal IPv4/IPv6 fallback.
        builder.no_proxy()
    } else {
        builder
    }
}

/// How an [`ApiClient`] applies its `timeout`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TimeoutMode {
    /// `timeout` is the deadline for the whole request, streamed body included.
    Overall,
    /// No overall deadline; `timeout` only bounds silence between reads.
    ///
    /// For local inference servers (Ollama, Llama Server). A healthy local turn
    /// can stream for longer than any fixed deadline on a slow machine, and a
    /// deadline that fires mid-stream kills a working generation and, being
    /// classified transient, re-sends the whole prompt to a server that is still
    /// busy with the abandoned one. What has to be bounded there is a stall.
    IdleOnly,
}

/// Overall request-timeout default (seconds). Deliberately generous so a healthy
/// long generation is not killed mid-stream — per-read inactivity is bounded
/// separately by the read timeout below. Override: `BIOROUTER_HTTP_TIMEOUT_SECS`.
fn default_overall_timeout_secs() -> u64 {
    crate::config::Config::global()
        .get_param_text("BIOROUTER_HTTP_TIMEOUT_SECS")
        .and_then(|v| v.parse().ok())
        .unwrap_or(1800)
}

fn redirect_matches_initial_origin(destination: &url::Url, previous: &[url::Url]) -> bool {
    previous
        .first()
        .is_some_and(|initial| initial.origin() == destination.origin())
}

fn same_origin_redirect_policy() -> reqwest::redirect::Policy {
    let limit = reqwest::redirect::Policy::limited(10);
    reqwest::redirect::Policy::custom(move |attempt| {
        // Custom API-key headers are not removed by reqwest's cross-origin redirect handling.
        if !redirect_matches_initial_origin(attempt.url(), attempt.previous()) {
            return attempt.error("cross-origin API redirect blocked");
        }
        limit.redirect(attempt)
    })
}

/// Connection-reuse + timeout tuning shared by every `ApiClient`:
/// - `connect_timeout`: fail fast on a black-holed connect instead of hanging
///   toward the overall timeout, so a retry can open a fresh connection (SW3).
/// - `read_timeout`: a stalled SSE stream / hung response body aborts on
///   inactivity instead of waiting the full overall timeout; a healthy stream
///   that keeps emitting deltas is unaffected (FW3 SSE idle timeout).
/// - `tcp_keepalive` + `pool_idle_timeout`: keep warm HTTP/1.1 keep-alive
///   connections in the pool so successive turns reuse them (SW3).
///
/// The three timeouts are settable, in the environment or in `config.yaml`; defaults are safe
/// for slow local models.
fn tune_client_builder(
    builder: reqwest::ClientBuilder,
    timeout: Duration,
    mode: TimeoutMode,
) -> reqwest::ClientBuilder {
    let connect = crate::config::Config::global()
        .get_param_text("BIOROUTER_HTTP_CONNECT_TIMEOUT_SECS")
        .and_then(|v| v.parse().ok())
        .unwrap_or(15);
    // The read timeout is a STALL detector, so it must never be tighter than the
    // budget the caller actually asked for. It used to be a flat 300 s while the
    // llamacpp provider passes `timeout` = LLAMACPP_TIMEOUT (600 s by default),
    // which meant a local turn died at five minutes with a *network* error while
    // llama-server was healthily working. That mattered because a local model
    // sends no bytes at all during prefill — a cold agent bootstrap is ~20 s of
    // silence on a fast Mac and minutes on a slow one, and a first run adds a
    // multi-GB download — so "no bytes yet" is the normal case here, not a stall.
    // Worse, the resulting timeout classified as transient and was retried three
    // more times against a single-slot server still generating the abandoned
    // request, so each retry queued behind the last.
    //
    // An explicit BIOROUTER_HTTP_READ_TIMEOUT_SECS is still honoured verbatim —
    // if an operator asks for a tighter stall detector they get one. Only the
    // DEFAULT is lifted to cover the caller's own timeout.
    //
    // ⚠ The 300 s floor applies to `Overall` only. For `IdleOnly` the caller's
    // `timeout` IS the stall bound — it is the only bound such a client has —
    // so a floor under it silently overrode the provider's own setting: an
    // `OLLAMA_TIMEOUT` of 60 s still waited five minutes on a hung server.
    let read = crate::config::Config::global()
        .get_param_text("BIOROUTER_HTTP_READ_TIMEOUT_SECS")
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| match mode {
            TimeoutMode::Overall => 300.max(timeout.as_secs()),
            TimeoutMode::IdleOnly => timeout.as_secs(),
        });
    let builder = match mode {
        TimeoutMode::Overall => builder.timeout(timeout),
        TimeoutMode::IdleOnly => builder,
    };
    builder
        .redirect(same_origin_redirect_policy())
        .connect_timeout(Duration::from_secs(connect))
        .read_timeout(Duration::from_secs(read))
        .tcp_keepalive(Duration::from_secs(30))
        .pool_idle_timeout(Duration::from_secs(90))
}

pub enum AuthMethod {
    BearerToken(String),
    ApiKey {
        header_name: String,
        key: String,
    },
    #[allow(dead_code)]
    OAuth(OAuthConfig),
    Custom(Box<dyn AuthProvider>),
}

#[derive(Debug, Clone)]
pub struct TlsCertKeyPair {
    pub cert_path: PathBuf,
    pub key_path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct TlsConfig {
    pub client_identity: Option<TlsCertKeyPair>,
    pub ca_cert_path: Option<PathBuf>,
}

impl TlsConfig {
    pub fn new() -> Self {
        Self {
            client_identity: None,
            ca_cert_path: None,
        }
    }

    pub fn from_config() -> Result<Option<Self>> {
        let config = crate::config::Config::global();
        let mut tls_config = TlsConfig::new();
        let mut has_tls_config = false;

        let client_cert_path = config
            .get_param::<String>("BIOROUTER_CLIENT_CERT_PATH")
            .ok();
        let client_key_path = config.get_param::<String>("BIOROUTER_CLIENT_KEY_PATH").ok();

        // Validate that both cert and key are provided if either is provided
        match (client_cert_path, client_key_path) {
            (Some(cert_path), Some(key_path)) => {
                tls_config = tls_config.with_client_cert_and_key(
                    std::path::PathBuf::from(cert_path),
                    std::path::PathBuf::from(key_path),
                );
                has_tls_config = true;
            }
            (Some(_), None) => {
                return Err(anyhow::anyhow!(
                    "Client certificate provided (BIOROUTER_CLIENT_CERT_PATH) but no private key (BIOROUTER_CLIENT_KEY_PATH)"
                ));
            }
            (None, Some(_)) => {
                return Err(anyhow::anyhow!(
                    "Client private key provided (BIOROUTER_CLIENT_KEY_PATH) but no certificate (BIOROUTER_CLIENT_CERT_PATH)"
                ));
            }
            (None, None) => {}
        }

        if let Ok(ca_cert_path) = config.get_param::<String>("BIOROUTER_CA_CERT_PATH") {
            tls_config = tls_config.with_ca_cert(std::path::PathBuf::from(ca_cert_path));
            has_tls_config = true;
        }

        if has_tls_config {
            Ok(Some(tls_config))
        } else {
            Ok(None)
        }
    }

    pub fn with_client_cert_and_key(mut self, cert_path: PathBuf, key_path: PathBuf) -> Self {
        self.client_identity = Some(TlsCertKeyPair {
            cert_path,
            key_path,
        });
        self
    }

    pub fn with_ca_cert(mut self, path: PathBuf) -> Self {
        self.ca_cert_path = Some(path);
        self
    }

    pub fn is_configured(&self) -> bool {
        self.client_identity.is_some() || self.ca_cert_path.is_some()
    }

    pub fn load_identity(&self) -> Result<Option<Identity>> {
        if let Some(cert_key_pair) = &self.client_identity {
            let cert_pem = read_to_string(&cert_key_pair.cert_path)
                .map_err(|e| anyhow::anyhow!("Failed to read client certificate: {}", e))?;
            let key_pem = read_to_string(&cert_key_pair.key_path)
                .map_err(|e| anyhow::anyhow!("Failed to read client private key: {}", e))?;

            // Create a combined PEM file with certificate and private key
            let combined_pem = format!("{}\n{}", cert_pem, key_pem);

            let identity = Identity::from_pem(combined_pem.as_bytes()).map_err(|e| {
                anyhow::anyhow!("Failed to create identity from cert and key: {}", e)
            })?;

            Ok(Some(identity))
        } else {
            Ok(None)
        }
    }

    pub fn load_ca_certificates(&self) -> Result<Vec<Certificate>> {
        match &self.ca_cert_path {
            Some(ca_path) => {
                let ca_pem = read_to_string(ca_path)
                    .map_err(|e| anyhow::anyhow!("Failed to read CA certificate: {}", e))?;

                let certs = Certificate::from_pem_bundle(ca_pem.as_bytes())
                    .map_err(|e| anyhow::anyhow!("Failed to parse CA certificate bundle: {}", e))?;

                Ok(certs)
            }
            None => Ok(Vec::new()),
        }
    }
}

impl Default for TlsConfig {
    fn default() -> Self {
        Self::new()
    }
}

pub struct OAuthConfig {
    pub host: String,
    pub client_id: String,
    pub redirect_url: String,
    pub scopes: Vec<String>,
}

#[async_trait]
pub trait AuthProvider: Send + Sync {
    fn session_account(&self) -> Option<SessionAccount<'_>> {
        None
    }

    async fn get_auth_header(&self) -> Result<(String, String)>;
}

pub struct ApiResponse {
    pub status: StatusCode,
    pub payload: Option<Value>,
}

impl fmt::Debug for AuthMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AuthMethod::BearerToken(_) => f.debug_tuple("BearerToken").field(&"[hidden]").finish(),
            AuthMethod::ApiKey { header_name, .. } => f
                .debug_struct("ApiKey")
                .field("header_name", header_name)
                .field("key", &"[hidden]")
                .finish(),
            AuthMethod::OAuth(_) => f.debug_tuple("OAuth").field(&"[config]").finish(),
            AuthMethod::Custom(_) => f.debug_tuple("Custom").field(&"[provider]").finish(),
        }
    }
}

impl ApiResponse {
    pub async fn from_response(response: Response) -> Result<Self> {
        let status = response.status();
        let payload = response.json().await.ok();
        Ok(Self { status, payload })
    }
}

pub struct ApiRequestBuilder<'a> {
    client: &'a ApiClient,
    path: &'a str,
    headers: HeaderMap,
}

impl ApiClient {
    pub fn new(host: String, auth: AuthMethod) -> Result<Self> {
        Self::with_timeout(
            host,
            auth,
            Duration::from_secs(default_overall_timeout_secs()),
        )
    }

    pub fn with_timeout(host: String, auth: AuthMethod, timeout: Duration) -> Result<Self> {
        Self::build(host, auth, timeout, TimeoutMode::Overall)
    }

    /// A client for a local inference server: no overall deadline, and `idle`
    /// bounds only the silence between reads (prefill included, since a local
    /// server sends nothing until the prompt is processed). See
    /// [`TimeoutMode::IdleOnly`]. `BIOROUTER_HTTP_READ_TIMEOUT_SECS` still
    /// overrides the stall bound, as it does for every client.
    pub fn with_idle_timeout(host: String, auth: AuthMethod, idle: Duration) -> Result<Self> {
        Self::build(host, auth, idle, TimeoutMode::IdleOnly)
    }

    fn build(
        host: String,
        auth: AuthMethod,
        timeout: Duration,
        timeout_mode: TimeoutMode,
    ) -> Result<Self> {
        let mut client_builder = route_client(
            tune_client_builder(Client::builder(), timeout, timeout_mode),
            &host,
        );

        // Configure TLS if needed
        let tls_config = TlsConfig::from_config()?;
        if let Some(ref config) = tls_config {
            client_builder = Self::configure_tls(client_builder, config)?;
        }

        let client = client_builder.build()?;

        Ok(Self {
            client,
            host,
            auth,
            default_headers: HeaderMap::new(),
            timeout,
            timeout_mode,
            tls_config,
        })
    }

    fn rebuild_client(&mut self) -> Result<()> {
        let mut client_builder = route_client(
            tune_client_builder(Client::builder(), self.timeout, self.timeout_mode),
            &self.host,
        )
        .default_headers(self.default_headers.clone());

        // Configure TLS if needed
        if let Some(ref tls_config) = self.tls_config {
            client_builder = Self::configure_tls(client_builder, tls_config)?;
        }

        self.client = client_builder.build()?;
        Ok(())
    }

    /// Configure TLS settings on a reqwest ClientBuilder
    fn configure_tls(
        mut client_builder: reqwest::ClientBuilder,
        tls_config: &TlsConfig,
    ) -> Result<reqwest::ClientBuilder> {
        if tls_config.is_configured() {
            // Load client identity (certificate + private key)
            if let Some(identity) = tls_config.load_identity()? {
                client_builder = client_builder.identity(identity);
            }

            // Load CA certificates
            let ca_certs = tls_config.load_ca_certificates()?;
            for ca_cert in ca_certs {
                client_builder = client_builder.add_root_certificate(ca_cert);
            }
        }
        Ok(client_builder)
    }

    pub fn with_headers(mut self, headers: HeaderMap) -> Result<Self> {
        self.default_headers = headers;
        self.rebuild_client()?;
        Ok(self)
    }

    pub fn with_header(mut self, key: &str, value: &str) -> Result<Self> {
        let header_name = HeaderName::from_bytes(key.as_bytes())?;
        let header_value = HeaderValue::from_str(value)?;
        self.default_headers.insert(header_name, header_value);
        self.rebuild_client()?;
        Ok(self)
    }

    pub fn request<'a>(&'a self, path: &'a str) -> ApiRequestBuilder<'a> {
        ApiRequestBuilder {
            client: self,
            path,
            headers: HeaderMap::new(),
        }
    }

    pub async fn api_post(&self, path: &str, payload: &Value) -> Result<ApiResponse> {
        self.request(path).api_post(payload).await
    }

    pub async fn response_post(&self, path: &str, payload: &Value) -> Result<Response> {
        self.request(path).response_post(payload).await
    }

    pub async fn api_get(&self, path: &str) -> Result<ApiResponse> {
        self.request(path).api_get().await
    }

    pub async fn response_get(&self, path: &str) -> Result<Response> {
        self.request(path).response_get().await
    }

    pub(super) fn session_account(&self) -> Option<SessionAccount<'_>> {
        // A certificate file can change without its path changing.
        if self
            .tls_config
            .as_ref()
            .is_some_and(|tls| tls.client_identity.is_some())
        {
            return None;
        }
        let auth = match &self.auth {
            AuthMethod::BearerToken(token) => AccountAuth::Bearer(token),
            AuthMethod::ApiKey { header_name, key } => AccountAuth::ApiKey(header_name, key),
            AuthMethod::Custom(provider) => provider.session_account()?.auth,
            AuthMethod::OAuth(_) => return None,
        };
        Some(SessionAccount {
            auth,
            default_headers: Some(&self.default_headers),
        })
    }

    pub(super) fn computer_use_destination(&self, path: &str) -> Option<String> {
        super::base::computer_use_destination_origin(self.build_url(path).ok()?.as_str())
    }

    pub(super) fn computer_use_destination_identity(&self, path: &str) -> String {
        super::base::computer_use_destination_digest(&format!("{}\0{}", self.host, path))
    }

    fn build_url(&self, path: &str) -> Result<url::Url> {
        use url::Url;
        let mut base_url =
            Url::parse(&self.host).map_err(|e| anyhow::anyhow!("Invalid base URL: {}", e))?;

        let base_path = base_url.path();
        if !base_path.is_empty() && base_path != "/" && !base_path.ends_with('/') {
            base_url.set_path(&format!("{}/", base_path));
        }

        base_url
            .join(path)
            .map_err(|e| anyhow::anyhow!("Failed to construct URL: {}", e))
    }

    async fn get_oauth_token(&self, config: &OAuthConfig) -> Result<String> {
        super::oauth::get_oauth_token_async(
            &config.host,
            &config.client_id,
            &config.redirect_url,
            &config.scopes,
        )
        .await
    }
}

impl<'a> ApiRequestBuilder<'a> {
    pub fn header(mut self, key: &str, value: &str) -> Result<Self> {
        let header_name = HeaderName::from_bytes(key.as_bytes())?;
        let header_value = HeaderValue::from_str(value)?;
        self.headers.insert(header_name, header_value);
        Ok(self)
    }

    #[allow(dead_code)]
    pub fn headers(mut self, headers: HeaderMap) -> Self {
        self.headers.extend(headers);
        self
    }

    pub async fn api_post(self, payload: &Value) -> Result<ApiResponse> {
        let response = self.response_post(payload).await?;
        ApiResponse::from_response(response).await
    }

    pub async fn response_post(self, payload: &Value) -> Result<Response> {
        let request = self.send_request(|url, client| client.post(url)).await?;
        Ok(request.json(payload).send().await?)
    }

    pub async fn api_get(self) -> Result<ApiResponse> {
        let response = self.response_get().await?;
        ApiResponse::from_response(response).await
    }

    pub async fn response_get(self) -> Result<Response> {
        let request = self.send_request(|url, client| client.get(url)).await?;
        Ok(request.send().await?)
    }

    async fn send_request<F>(&self, request_builder: F) -> Result<reqwest::RequestBuilder>
    where
        F: FnOnce(url::Url, &Client) -> reqwest::RequestBuilder,
    {
        let url = self.client.build_url(self.path)?;
        let mut request = request_builder(url, &self.client.client);
        request = request.headers(self.headers.clone());

        if let Some(session_id) = crate::session_context::current_session_id() {
            request = request.header(SESSION_ID_HEADER, session_id);
        }

        request = match &self.client.auth {
            AuthMethod::BearerToken(token) => {
                request.header("Authorization", format!("Bearer {}", token))
            }
            AuthMethod::ApiKey { header_name, key } => request.header(header_name.as_str(), key),
            AuthMethod::OAuth(config) => {
                let token = self.client.get_oauth_token(config).await?;
                request.header("Authorization", format!("Bearer {}", token))
            }
            AuthMethod::Custom(provider) => {
                let (header_name, header_value) = provider.get_auth_header().await?;
                request.header(header_name, header_value)
            }
        };

        Ok(request)
    }
}

impl fmt::Debug for ApiClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiClient")
            .field("host", &self.host)
            .field("auth", &"[auth method]")
            .field("timeout", &self.timeout)
            .field("timeout_mode", &self.timeout_mode)
            .field("default_headers", &self.default_headers)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_client_redirect_origin_matrix_uses_scheme_host_and_effective_port() {
        for (initial, destination, allowed) in [
            (
                "https://example.test/start",
                "https://example.test/finish",
                true,
            ),
            (
                "https://example.test/start",
                "https://example.test:443/finish",
                true,
            ),
            (
                "https://example.test:443/start",
                "https://example.test/finish",
                true,
            ),
            (
                "http://example.test/start",
                "http://example.test:80/finish",
                true,
            ),
            (
                "https://EXAMPLE.test/start",
                "https://example.test/finish",
                true,
            ),
            (
                "https://example.test:8443/start",
                "https://example.test:8443/finish",
                true,
            ),
            (
                "https://example.test/start",
                "https://other.test/finish",
                false,
            ),
            (
                "https://example.test/start",
                "https://sub.example.test/finish",
                false,
            ),
            (
                "https://example.test/start",
                "http://example.test/finish",
                false,
            ),
            (
                "https://example.test/start",
                "http://example.test:443/finish",
                false,
            ),
            (
                "http://example.test/start",
                "https://example.test/finish",
                false,
            ),
            (
                "https://example.test/start",
                "https://example.test:8443/finish",
                false,
            ),
        ] {
            let original = url::Url::parse(initial).unwrap();
            let destination = url::Url::parse(destination).unwrap();
            assert_eq!(
                redirect_matches_initial_origin(&destination, &[original]),
                allowed,
                "origin decision for {initial} to {destination}"
            );
        }
    }

    #[test]
    fn api_client_redirect_origin_is_bound_to_first_request_not_latest_hop() {
        let original = url::Url::parse("https://original.test/start").unwrap();
        let other = url::Url::parse("https://other.test/hop").unwrap();
        let destination = url::Url::parse("https://other.test/finish").unwrap();
        assert!(!redirect_matches_initial_origin(&destination, &[]));
        assert!(!redirect_matches_initial_origin(
            &destination,
            &[original, other]
        ));
    }

    #[tokio::test]
    async fn test_session_id_header_injection() {
        let client = ApiClient::new(
            "http://localhost:8080".to_string(),
            AuthMethod::BearerToken("test-token".to_string()),
        )
        .unwrap();

        // Execute request within session context
        crate::session_context::with_session_id(Some("test-session-456".to_string()), async {
            let builder = client.request("/test");
            let request = builder
                .send_request(|url, client| client.get(url))
                .await
                .unwrap();

            let headers = request.build().unwrap().headers().clone();

            assert!(headers.contains_key(SESSION_ID_HEADER));
            assert_eq!(
                headers.get(SESSION_ID_HEADER).unwrap().to_str().unwrap(),
                "test-session-456"
            );
        })
        .await;
    }

    /// A one-connection HTTP/1.1 server that streams `ticks` chunked lines,
    /// `interval` apart — the shape of a local model streaming tokens. With
    /// `stall_after: Some(n)` it goes silent for `stall` before chunk `n`, the
    /// shape of a hung server.
    async fn serve_ticks(
        ticks: usize,
        interval: Duration,
        stall_after: Option<(usize, Duration)>,
    ) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let mut seen = Vec::new();
            let mut buf = [0u8; 4096];
            while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                match socket.read(&mut buf).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => seen.extend_from_slice(&buf[..n]),
                }
            }
            // Write errors are expected once the client gives up.
            let _ = socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\n\r\n",
                )
                .await;
            for tick in 0..ticks {
                if let Some((at, stall)) = stall_after {
                    if tick == at {
                        tokio::time::sleep(stall).await;
                    }
                }
                let line = format!("tick{tick}\n");
                let _ = socket
                    .write_all(format!("{:x}\r\n{line}\r\n", line.len()).as_bytes())
                    .await;
                let _ = socket.flush().await;
                tokio::time::sleep(interval).await;
            }
            let _ = socket.write_all(b"0\r\n\r\n").await;
        });
        format!("http://{addr}")
    }

    fn no_auth() -> AuthMethod {
        AuthMethod::BearerToken("test-token".to_string())
    }

    /// IdleOnly sets NO overall deadline: a body that streams steadily for
    /// longer than the bound — a slow machine's healthy local generation —
    /// completes, where an Overall client with the same bound kills it.
    #[tokio::test]
    async fn idle_only_client_outlives_its_bound_while_bytes_keep_arriving() {
        let bound = Duration::from_secs(1);
        // 6 ticks 300 ms apart: ~1.8 s of body, every gap well under the bound.
        let host = serve_ticks(6, Duration::from_millis(300), None).await;
        let client = ApiClient::with_idle_timeout(host, no_auth(), bound).unwrap();
        let body = client
            .response_get("stream")
            .await
            .expect("headers arrive at once")
            .text()
            .await
            .expect("a steady stream longer than the bound must complete");
        assert!(body.contains("tick0") && body.contains("tick5"), "{body}");
    }

    /// Overall still means overall: the same steady stream, the same bound,
    /// dies mid-body.
    #[tokio::test]
    async fn overall_client_still_applies_its_deadline_to_the_streamed_body() {
        let host = serve_ticks(6, Duration::from_millis(300), None).await;
        let client = ApiClient::with_timeout(host, no_auth(), Duration::from_secs(1)).unwrap();
        let error = client
            .response_get("stream")
            .await
            .expect("headers arrive at once")
            .text()
            .await
            .expect_err("an overall deadline must cut a body that outlasts it");
        assert!(error.is_timeout(), "{error:?}");
    }

    /// IdleOnly still bounds a STALL: a server that goes silent mid-body is
    /// abandoned after the idle bound rather than waited on forever.
    ///
    /// The bound is the caller's own `idle`, with no 300 s floor under it (the
    /// floor is `Overall`'s). Before that was so, this 1 s client waited the
    /// whole 5 s stall. `BIOROUTER_HTTP_READ_TIMEOUT_SECS` is held UNSET while
    /// the client is built, which is when it is read, so an operator's override
    /// in the test environment cannot make this pass for the wrong reason.
    #[tokio::test]
    async fn idle_only_client_abandons_a_stalled_body() {
        let host = serve_ticks(
            3,
            Duration::from_millis(50),
            Some((1, Duration::from_secs(5))),
        )
        .await;
        let client = {
            let _env = env_lock::lock_env([("BIOROUTER_HTTP_READ_TIMEOUT_SECS", None::<&str>)]);
            ApiClient::with_idle_timeout(host, no_auth(), Duration::from_secs(1)).unwrap()
        };
        let started = std::time::Instant::now();
        let error = client
            .response_get("stream")
            .await
            .expect("headers arrive at once")
            .text()
            .await
            .expect_err("a body that stalls past the idle bound must fail");
        assert!(error.is_timeout() || error.is_body(), "{error:?}");
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "abandoned at the idle bound, not at the end of the stall: {:?}",
            started.elapsed()
        );
    }

    /// The explicit override still wins over an IdleOnly client's own bound,
    /// in both directions.
    #[tokio::test]
    async fn the_read_timeout_override_still_beats_an_idle_bound() {
        let host = serve_ticks(
            3,
            Duration::from_millis(50),
            Some((1, Duration::from_secs(5))),
        )
        .await;
        let client = {
            let _env = env_lock::lock_env([("BIOROUTER_HTTP_READ_TIMEOUT_SECS", Some("1"))]);
            ApiClient::with_idle_timeout(host, no_auth(), Duration::from_secs(600)).unwrap()
        };
        let started = std::time::Instant::now();
        client
            .response_get("stream")
            .await
            .expect("headers arrive at once")
            .text()
            .await
            .expect_err("the operator's 1 s stall bound applies, not the client's 600 s");
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[tokio::test]
    async fn test_no_session_id_header_when_absent() {
        let client = ApiClient::new(
            "http://localhost:8080".to_string(),
            AuthMethod::BearerToken("test-token".to_string()),
        )
        .unwrap();

        // Build a request without session context
        let builder = client.request("/test");
        let request = builder
            .send_request(|url, client| client.get(url))
            .await
            .unwrap();

        let headers = request.build().unwrap().headers().clone();

        assert!(!headers.contains_key(SESSION_ID_HEADER));
    }
}
