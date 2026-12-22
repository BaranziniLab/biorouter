//! Keep this test binary's scoped tracing captures from missing events that
//! another test thread's callsite registration would otherwise hide.
//!
//! The mechanism, and why this has to run before `main`, is in
//! [`biorouter_mcp::test_tracing`]. The captures it protects here are the ones
//! that install a thread-local subscriber and assert on what it received:
//! `providers::utils`'s `private_error_logging_*` traces,
//! `agents::phase_timing`'s drop emission, `privacy::master_switch`'s load
//! warning, `slash_commands`' and `workflow::local_workflows`' warnings.

/// Whether the ctor registered the inert dispatchers, read as the ctor
/// returned — before any test could run.
static REGISTERED_BEFORE_MAIN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

#[ctor::ctor]
fn register_inert_tracing_dispatchers_before_main() {
    biorouter_mcp::test_tracing::register_inert_dispatchers();
    let _ = REGISTERED_BEFORE_MAIN.set(biorouter_mcp::test_tracing::inert_dispatchers_registered());
}

/// What the current thread logs, at DEBUG and above, while [`Captured::subscriber`] is its default.
#[derive(Clone, Default)]
pub(crate) struct Captured(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Captured {
    pub(crate) fn subscriber(&self) -> impl tracing::Subscriber + Send + Sync {
        let writer = self.clone();
        tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(move || writer.clone())
            .finish()
    }

    pub(crate) fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

/// What `work` answers and what it logs.
pub(crate) fn logged_by<T>(work: impl std::future::Future<Output = T>) -> (T, String) {
    let captured = Captured::default();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let answer =
        tracing::subscriber::with_default(captured.subscriber(), || runtime.block_on(work));
    (answer, captured.text())
}

pub(crate) use biorouter_mcp::test_tracing::{unmarked, unmarked_after, MARKED};

/// A configuration that holds `yaml`.
pub(crate) fn config_of(yaml: &str) -> (crate::config::Config, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config.yaml");
    std::fs::write(&file, yaml).unwrap();
    let config =
        crate::config::Config::new_with_file_secrets(&file, dir.path().join("secrets.yaml"));
    (config.unwrap(), dir)
}

/// A provider that fails every request with the marked word, as one that sends the request back does.
pub(crate) struct Refusing;

#[async_trait::async_trait]
impl crate::providers::base::Provider for Refusing {
    fn metadata() -> crate::providers::base::ProviderMetadata {
        crate::providers::base::ProviderMetadata::empty()
    }

    fn get_name(&self) -> &str {
        "refusing"
    }

    fn get_model_config(&self) -> crate::model::ModelConfig {
        crate::model::ModelConfig::new_or_fail("refusing-model")
    }

    async fn complete_with_model(
        &self,
        _model_config: &crate::model::ModelConfig,
        _system: &str,
        _messages: &[crate::conversation::message::Message],
        _tools: &[rmcp::model::Tool],
    ) -> Result<
        (
            crate::conversation::message::Message,
            crate::providers::base::ProviderUsage,
        ),
        crate::providers::errors::ProviderError,
    > {
        Err(crate::providers::errors::ProviderError::RequestFailed(
            format!("no {MARKED}"),
        ))
    }
}

/// What a provider logs when its service refuses the list of its models, once with an error of the
/// service and once with a page. Both replies hold the marked word, and the log may not.
pub(crate) fn logged_when_the_model_list_is_refused<P>(provider: impl Fn(String) -> P) -> String
where
    P: crate::providers::base::Provider,
{
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let ((), text) = logged_by(async {
        let refused = serde_json::json!({
            "error": {"code": "no_access", "message": "zebraword is not valid"},
            "message": "zebraword is not valid",
        });
        for reply in [
            ResponseTemplate::new(403).set_body_json(refused),
            ResponseTemplate::new(502).set_body_string("<p>zebraword</p>"),
        ] {
            let server = MockServer::start().await;
            Mock::given(wiremock::matchers::method("GET"))
                .respond_with(reply)
                .mount(&server)
                .await;
            let listed = provider(server.uri()).fetch_supported_models().await;
            assert_eq!(listed.unwrap(), None);
        }
    });
    assert!(!text.contains("zebraword"), "{text}");
    text
}

#[cfg(test)]
mod tests {
    use super::Captured;

    /// A callsite nothing else in the binary reaches, so the thread below is
    /// the first to register it — the event every capture here depends on.
    fn emit_the_probe_warning() {
        tracing::warn!("test_tracing probe 7c1e");
    }

    /// The ctor's work is what every capture in this binary depends on, and
    /// its absence is invisible to them until a sibling wins a race, so it is
    /// asserted directly.
    #[test]
    fn the_inert_dispatchers_are_registered_before_main() {
        assert_eq!(
            super::REGISTERED_BEFORE_MAIN.get(),
            Some(&true),
            "the ctor did not register the inert tracing dispatchers before main. Without \
             them, a sibling test thread that is first to reach a callsite while one \
             capture's subscriber is the only one registered caches Interest::never for \
             it, and that capture then misses its own event (see \
             biorouter_mcp::test_tracing)."
        );
    }

    /// The race itself, forced: another thread, with no subscriber of its own,
    /// is the first to reach the callsite while this test's thread-local
    /// capture is live. That thread's event is not this capture's to see; the
    /// one emitted on this thread afterwards must be.
    ///
    /// Without the ctor's dispatchers, run alone, this fails every time — it
    /// is `providers::utils`' "the control warning must be captured" failure
    /// with the race decided in advance.
    #[test]
    fn a_capture_sees_a_callsite_another_thread_reached_first() {
        let captured = Captured::default();
        tracing::subscriber::with_default(captured.subscriber(), || {
            std::thread::spawn(emit_the_probe_warning)
                .join()
                .expect("the probe thread exits cleanly");
            emit_the_probe_warning();
        });

        let text = captured.text();
        assert_eq!(
            text.matches("test_tracing probe 7c1e").count(),
            1,
            "the capture must see exactly its own thread's event, got: {text:?}. None \
             means the callsite's interest was cached as never by the thread that \
             reached it first."
        );
    }
}
