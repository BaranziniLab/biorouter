//! Live dispatch observations stay outside persisted messages and replay streams.

use std::future::Future;
use std::sync::Arc;

#[derive(Clone)]
pub struct Observer {
    session: String,
    notify: Arc<Notify>,
}

type Notify = dyn Fn(&str, Option<&str>) + Send + Sync;

tokio::task_local! {
    static OBSERVER: Observer;
    static SCRIPT: Option<(Observer, String)>;
}

impl Observer {
    /// The callback receives the outer request ID and, during a script's
    /// sub-call, the name of the tool currently executing inside it.
    pub fn new(
        session: String,
        notify: impl Fn(&str, Option<&str>) + Send + Sync + 'static,
    ) -> Self {
        Self {
            session,
            notify: Arc::new(notify),
        }
    }

    pub async fn scope<F: Future>(&self, future: F) -> F::Output {
        OBSERVER.scope(self.clone(), future).await
    }
}

pub(super) fn started(session: &str, request: &str) {
    let _ = OBSERVER.try_with(|observer| {
        if observer.session == session {
            (observer.notify)(request, None);
        }
    });
}

pub(super) async fn within_script<F: Future>(request: &str, future: F) -> F::Output {
    let observer = OBSERVER
        .try_with(|observer| (observer.clone(), request.to_owned()))
        .ok();
    SCRIPT.scope(observer, future).await
}

// The sandbox handler is spawned, so capture the parent before spawning it.
pub(super) fn carry_script<F: Future>(future: F) -> impl Future<Output = F::Output> {
    let parent = SCRIPT.try_with(Clone::clone).ok().flatten();
    SCRIPT.scope(parent, future)
}

/// Whether this is a call a script makes, not one the agent made itself.
pub(super) fn in_script() -> bool {
    SCRIPT.try_with(|_| ()).is_ok()
}

pub(super) async fn nested<F: Future>(session: &str, tool: &str, future: F) -> F::Output {
    let notify = |name: Option<&str>| {
        let _ = SCRIPT.try_with(|parent| {
            if let Some((observer, request)) = parent {
                if observer.session == session {
                    (observer.notify)(request, name);
                }
            }
        });
    };
    notify(Some(tool));
    let result = future.await;
    notify(None);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[tokio::test]
    async fn reports_only_scoped_dispatch_and_carries_the_parent_into_the_handler() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let capture = events.clone();
        let observer = Observer::new("session".into(), move |id, tool| {
            capture
                .lock()
                .unwrap()
                .push((id.to_owned(), tool.map(str::to_owned)));
        });
        observer
            .scope(async {
                started("other", "call");
                started("session", "call");
                within_script("call", async {
                    tokio::spawn(carry_script(async {
                        nested("other", "hidden", async {}).await;
                        nested("session", "search", async { Err::<(), _>("failure") }).await
                    }))
                    .await
                    .unwrap()
                    .unwrap_err();
                })
                .await;
            })
            .await;
        started("session", "call");
        assert_eq!(
            *events.lock().unwrap(),
            [
                ("call".to_owned(), None),
                ("call".to_owned(), Some("search".to_owned())),
                ("call".to_owned(), None),
            ]
        );
    }
}
