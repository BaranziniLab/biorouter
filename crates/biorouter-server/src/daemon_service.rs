use axum::{
    http::{HeaderMap, HeaderValue, StatusCode},
    routing::{get, post},
    Json, Router,
};
use biorouter::daemon_runtime::Identity;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::{LazyLock, OnceLock};
use tokio_util::sync::CancellationToken;

static IDENTITY: OnceLock<Identity> = OnceLock::new();
static DEV_EXECUTABLE_IDENTITY: OnceLock<Option<HeaderValue>> = OnceLock::new();
static STOP: LazyLock<CancellationToken> = LazyLock::new(CancellationToken::new);

pub fn install(identity: Identity) -> anyhow::Result<()> {
    DEV_EXECUTABLE_IDENTITY.get_or_init(dev_executable_identity);
    IDENTITY
        .set(identity)
        .map_err(|_| anyhow::anyhow!("Daemon identity already installed"))
}
pub fn shutdown_token() -> CancellationToken {
    STOP.clone()
}
pub fn instance_matches(headers: &HeaderMap) -> bool {
    match headers.get("X-Daemon-Instance") {
        None => true,
        Some(value) => IDENTITY
            .get()
            .is_some_and(|identity| value.to_str().ok() == Some(identity.instance_id.as_str())),
    }
}

#[cfg(unix)]
fn dev_executable_identity() -> Option<HeaderValue> {
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::MetadataExt;

    // Only unpackaged desktop launches request this metadata. Capture it once so
    // later replacements at the same path cannot change the running instance's identity.
    let requested = std::env::var("BIOROUTER_DEV_EXECUTABLE_IDENTITY").ok()?;
    let executable = std::process::current_exe().ok()?.canonicalize().ok()?;
    let metadata = if cfg!(target_os = "linux") {
        std::fs::metadata("/proc/self/exe").ok()?
    } else {
        executable.metadata().ok()?
    };
    let nanos =
        |seconds: i64, fraction: i64| i128::from(seconds) * 1_000_000_000 + i128::from(fraction);
    let fields = format!(
        "{}\0{}\0{}\0{}\0{}",
        executable.to_str()?,
        metadata.dev(),
        metadata.ino(),
        nanos(metadata.mtime(), metadata.mtime_nsec()),
        nanos(metadata.ctime(), metadata.ctime_nsec())
    );
    let current = hex::encode(Sha256::digest(fields));
    if current != requested {
        return None;
    }
    HeaderValue::from_str(&current).ok()
}

#[cfg(not(unix))]
fn dev_executable_identity() -> Option<HeaderValue> {
    None
}

async fn identity() -> Result<(HeaderMap, Json<Identity>), StatusCode> {
    let identity = IDENTITY.get().cloned().ok_or(StatusCode::NOT_FOUND)?;
    let mut headers = HeaderMap::new();
    if let Some(Some(executable)) = DEV_EXECUTABLE_IDENTITY.get() {
        headers.insert("x-biorouter-dev-executable-identity", executable.clone());
    }
    Ok((headers, Json(identity)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StopRequest {
    instance_id: String,
}

async fn stop(
    headers: HeaderMap,
    Json(request): Json<StopRequest>,
) -> Result<Json<Value>, StatusCode> {
    if crate::auth::user_action_proof(&headers) != crate::auth::UserActionProof::Proven {
        return Err(StatusCode::FORBIDDEN);
    }
    let identity = IDENTITY.get().ok_or(StatusCode::NOT_FOUND)?;
    if identity.instance_id != request.instance_id {
        return Err(StatusCode::CONFLICT);
    }
    tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        STOP.cancel();
    });
    Ok(Json(
        json!({"stopping": true, "instance_id": identity.instance_id}),
    ))
}

pub fn routes() -> Router {
    Router::new()
        .route("/daemon/identity", get(identity))
        .route("/daemon/stop", post(stop))
}
