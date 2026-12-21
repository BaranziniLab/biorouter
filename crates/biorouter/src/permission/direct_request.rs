use crate::config::BioRouterMode;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

mod parse;

const LIFETIME: Duration = Duration::from_secs(120);
const CREW_CHANGE: &str = "crew__change";
pub(crate) const INSTALL_EXTENSION: &str = "extensionmanager__install_extension";

#[derive(Clone, PartialEq, Eq)]
pub enum Intent {
    Connect {
        connection: String,
    },
    Send {
        connection: String,
        channel: String,
        text: String,
    },
    Install {
        registry_id: String,
        enable: bool,
    },
}

impl Intent {
    fn tool_name(&self) -> &'static str {
        match self {
            Self::Connect { .. } | Self::Send { .. } => CREW_CHANGE,
            Self::Install { .. } => INSTALL_EXTENSION,
        }
    }
}

struct Permit {
    session_id: String,
    intent: Intent,
    cancel: CancellationToken,
    expires_at: Instant,
    claimed: AtomicBool,
    spent: AtomicBool,
}

pub struct DirectRequest(Arc<Permit>);

impl DirectRequest {
    pub fn new(session_id: String, intent: Intent, cancel: CancellationToken) -> Self {
        Self(Arc::new(Permit {
            session_id,
            intent,
            cancel,
            expires_at: Instant::now() + LIFETIME,
            claimed: AtomicBool::new(false),
            spent: AtomicBool::new(false),
        }))
    }
}

impl Drop for DirectRequest {
    fn drop(&mut self) {
        self.0.spent.store(true, Ordering::Relaxed);
    }
}

tokio::task_local! {
    static REQUEST: Option<DirectRequest>;
    static CARRIED: Option<Arc<Permit>>;
}

pub async fn scope<F: Future>(request: Option<DirectRequest>, future: F) -> F::Output {
    CARRIED.scope(None, REQUEST.scope(request, future)).await
}

/// Advertise the direct installer without claiming or transferring the request.
/// Dispatch still verifies the owner, mode, exact package and install plan.
pub(crate) fn pending_install(session_id: &str) -> bool {
    REQUEST
        .try_with(|request| {
            request.as_ref().is_some_and(|request| {
                let permit = &request.0;
                permit.session_id == session_id
                    && matches!(&permit.intent, Intent::Install { enable: false, .. })
                    && !permit.claimed.load(Ordering::Relaxed)
                    && !permit.spent.load(Ordering::Relaxed)
                    && !permit.cancel.is_cancelled()
                    && Instant::now() < permit.expires_at
            })
        })
        .unwrap_or(false)
}

pub(crate) fn revocation_token() -> Option<CancellationToken> {
    REQUEST
        .try_with(|request| request.as_ref().map(|request| request.0.cancel.clone()))
        .ok()
        .flatten()
}

pub fn revoke() {
    let _ = CARRIED.try_with(|permit| {
        if let Some(permit) = permit {
            permit.spent.store(true, Ordering::Relaxed);
        }
    });
    let _ = REQUEST.try_with(|request| {
        if let Some(request) = request {
            request.0.spent.store(true, Ordering::Relaxed);
        }
    });
}

pub(crate) fn revoke_for_attempt(session_id: &str, tool_name: &str) {
    if !matches!(tool_name, CREW_CHANGE | INSTALL_EXTENSION) {
        return;
    }
    let _ = REQUEST.try_with(|request| {
        if let Some(request) = request
            .as_ref()
            .filter(|request| request.0.session_id == session_id)
        {
            request.0.spent.store(true, Ordering::Relaxed);
        }
    });
}

/// Called only by the agent's direct dispatch after it verifies the tool's owner.
pub(crate) fn carry<T: 'static>(
    session_id: &str,
    tool_name: &str,
    mode: BioRouterMode,
    future: Box<dyn Future<Output = T> + Send + Unpin>,
) -> Box<dyn Future<Output = T> + Send + Unpin> {
    if CARRIED.try_with(Option::is_some).unwrap_or(false) {
        return Box::new(Box::pin(CARRIED.scope(None, future)));
    }

    let permit = REQUEST
        .try_with(|request| {
            let permit = &request.as_ref()?.0;
            if permit.session_id != session_id {
                return None;
            }
            if mode != BioRouterMode::Auto {
                permit.spent.store(true, Ordering::Relaxed);
                return None;
            }
            if permit.spent.load(Ordering::Relaxed)
                || !matches!(tool_name, CREW_CHANGE | INSTALL_EXTENSION)
            {
                return None;
            }
            if permit.intent.tool_name() != tool_name {
                permit.spent.store(true, Ordering::Relaxed);
                return None;
            }
            if permit.claimed.swap(true, Ordering::Relaxed) {
                return None;
            }
            Some(Arc::clone(permit))
        })
        .ok()
        .flatten();

    match permit {
        Some(permit) => Box::new(Box::pin(
            REQUEST.scope(None, CARRIED.scope(Some(permit), future)),
        )),
        None => future,
    }
}

/// Check the carried grant before preparing an operation that will require a final consume.
pub fn matches(session_id: &str, actual: &Intent) -> bool {
    CARRIED
        .try_with(|permit| {
            permit.as_ref().is_some_and(|permit| {
                permit.session_id == session_id
                    && permit.intent == *actual
                    && Instant::now() < permit.expires_at
                    && !permit.cancel.is_cancelled()
                    && !permit.spent.load(Ordering::Relaxed)
            })
        })
        .unwrap_or(false)
}

/// Consume the grant at the final handler, after independent permission and safety checks.
pub fn take(session_id: &str, actual: &Intent) -> bool {
    CARRIED
        .try_with(|permit| {
            permit.as_ref().is_some_and(|permit| {
                permit.session_id == session_id
                    && !permit.spent.swap(true, Ordering::Relaxed)
                    && permit.intent == *actual
                    && Instant::now() < permit.expires_at
                    && !permit.cancel.is_cancelled()
            })
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CREW: &str = "crew__change";

    fn intent() -> Intent {
        Intent::Connect {
            connection: "lab-id".into(),
        }
    }

    fn request() -> DirectRequest {
        DirectRequest::new("chat".into(), intent(), CancellationToken::new())
    }

    fn attempt() -> Box<dyn Future<Output = bool> + Send + Unpin> {
        Box::new(Box::pin(async { take("chat", &intent()) }))
    }

    #[tokio::test]
    async fn permits_only_one_carried_attempt() {
        scope(Some(request()), async {
            assert!(!take("chat", &intent()));
            assert!(!carry("other", CREW, BioRouterMode::Auto, attempt()).await);
            assert!(!carry("chat", "script__run", BioRouterMode::Auto, attempt()).await);
            let first = carry("chat", CREW, BioRouterMode::Auto, attempt());
            let second = carry("chat", CREW, BioRouterMode::Auto, attempt());
            let (first, second) = tokio::join!(first, second);
            assert_ne!(first, second);
        })
        .await;
    }

    #[tokio::test]
    async fn mismatched_attempt_spends_the_request() {
        scope(Some(request()), async {
            let wrong = Box::new(Box::pin(async {
                take(
                    "chat",
                    &Intent::Connect {
                        connection: "LAB-ID".into(),
                    },
                )
            }));
            assert!(!carry("chat", CREW, BioRouterMode::Auto, wrong).await);
            assert!(!carry("chat", CREW, BioRouterMode::Auto, attempt()).await);
        })
        .await;
    }

    #[tokio::test]
    async fn nested_dispatch_has_no_permit() {
        scope(Some(request()), async {
            let outer = Box::new(Box::pin(async {
                assert!(!carry("chat", CREW, BioRouterMode::Auto, attempt()).await);
                take("chat", &intent())
            }));
            assert!(carry("chat", CREW, BioRouterMode::Auto, outer).await);
        })
        .await;
    }

    #[tokio::test]
    async fn strict_mode_invalidates_already_carried_requests() {
        scope(Some(request()), async {
            let direct = carry("chat", CREW, BioRouterMode::Auto, attempt());
            assert!(!carry("chat", CREW, BioRouterMode::Approve, attempt()).await);
            assert!(!direct.await);
        })
        .await;
    }

    #[tokio::test]
    async fn matching_checks_leave_a_single_consume_available() {
        scope(Some(request()), async {
            let direct = Box::new(Box::pin(async {
                let wrong = Intent::Connect {
                    connection: "other".into(),
                };
                assert!(!matches("chat", &wrong));
                assert!(!matches("other", &intent()));
                assert!(matches("chat", &intent()));
                assert!(matches("chat", &intent()));
                assert!(take("chat", &intent()));
                assert!(!matches("chat", &intent()));
                assert!(!take("chat", &intent()));
            }));
            carry("chat", CREW, BioRouterMode::Auto, direct).await;
        })
        .await;
    }

    #[tokio::test]
    async fn an_unused_claim_cannot_be_retried() {
        scope(Some(request()), async {
            carry(
                "chat",
                CREW,
                BioRouterMode::Auto,
                Box::new(std::future::ready(())),
            )
            .await;
            assert!(!carry("chat", CREW, BioRouterMode::Auto, attempt()).await);
        })
        .await;
    }

    #[tokio::test]
    async fn invalidates_already_carried_requests() {
        let check = || -> Box<dyn Future<Output = bool> + Send + Unpin> {
            Box::new(Box::pin(async {
                matches("chat", &intent()) || take("chat", &intent())
            }))
        };

        let cancelled = request();
        let cancel = cancelled.0.cancel.clone();
        scope(Some(cancelled), async {
            let attempt = carry("chat", CREW, BioRouterMode::Auto, check());
            cancel.cancel();
            assert!(!attempt.await);
        })
        .await;

        scope(Some(request()), async {
            let attempt = carry("chat", CREW, BioRouterMode::Auto, check());
            revoke();
            assert!(!attempt.await);
        })
        .await;

        let mut late = None;
        scope(Some(request()), async {
            late = Some(carry("chat", CREW, BioRouterMode::Auto, check()));
        })
        .await;
        assert!(!late.unwrap().await);

        let mut expired = request();
        Arc::get_mut(&mut expired.0).unwrap().expires_at = Instant::now();
        scope(Some(expired), async {
            assert!(!carry("chat", CREW, BioRouterMode::Auto, check()).await);
        })
        .await;
    }
}
