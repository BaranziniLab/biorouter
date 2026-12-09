//! A local decision model on the decision instance of the bundled Llama
//! Server (`llamacpp_decision`): Clef 27B or Clef-Flash 9B.
//!
//! Each call leases the decision instance (`llamacpp_decision_server`), which
//! starts the model when it is not running, and asks it through the same
//! System One adapter Baseten and Ollama use, in its `LlamaServer` flavor. The
//! instance is always this computer's own server on loopback, so the model is
//! Private with `local: true` from its metadata alone.

use std::time::Duration;

use async_trait::async_trait;

use crate::decision::error::{DecisionError, DecisionResult};
use crate::decision::model::{DecisionCaps, DecisionModel, DecisionModelEntry};
use crate::decision::types::{DecisionAdapter, DecisionModelRef, DecisionRequest, ModelVerdicts};
use crate::privacy::affiliation::ModelAffiliation;
use crate::privacy::ProviderTier;
use crate::providers::llamacpp::{
    decision_catalog_entry, DecisionCatalogEntry, DECISION_MODEL_CATALOG,
};
use crate::providers::llamacpp_decision_server::{self as server, DecisionFilesState};

use super::catalog::{ALL_KINDS, LLAMACPP_DECISION_PROVIDER};
use super::system_one::{system_one_caps, SystemOneAdapter, SystemOneFlavor};

/// How long a launch may go without progress before the lease gives up. The
/// service's own deadline for the call is shorter and ends it first.
const STARTUP_NO_PROGRESS: Duration = Duration::from_secs(600);

/// The entry a local decision model is listed and opened with.
pub fn llama_server_entry(catalog: &DecisionCatalogEntry) -> DecisionModelEntry {
    DecisionModelEntry {
        provider: LLAMACPP_DECISION_PROVIDER.to_string(),
        model: catalog.name.to_string(),
        display_name: catalog.display_name.to_string(),
        context_tokens: catalog.window,
        kinds: ALL_KINDS.to_vec(),
        // Always the bundled server on loopback: Private, on this machine.
        tier: ProviderTier::Private,
        affiliation: Some(ModelAffiliation::Local),
        adapter: DecisionAdapter::SystemOne,
        local: true,
        load_refusal: None,
    }
}

/// The downloaded local decision models, for the listing: a model whose files
/// are not all here is not offered to an automatic choice.
pub fn downloaded_entries() -> Vec<DecisionModelEntry> {
    downloaded_entries_in(&crate::providers::llamacpp_sidecar::model_cache_dir())
}

/// [`downloaded_entries`] from `cache_dir`. A model one of whose files failed or warned its
/// check in this process stays listed with that sentence as its `load_refusal`, so the listing
/// says why it is not used and an automatic choice skips it.
fn downloaded_entries_in(cache_dir: &std::path::Path) -> Vec<DecisionModelEntry> {
    DECISION_MODEL_CATALOG
        .iter()
        .filter(|catalog| {
            server::files_state_in(cache_dir, catalog) == DecisionFilesState::Downloaded
        })
        .map(|catalog| DecisionModelEntry {
            load_refusal: server::file_warning_in(cache_dir, catalog),
            ..llama_server_entry(catalog)
        })
        .collect()
}

/// A local decision model, opened by name.
pub struct LlamaServerDecisionModel {
    catalog: &'static DecisionCatalogEntry,
    entry: DecisionModelEntry,
}

impl LlamaServerDecisionModel {
    /// The model `wanted` names. A name outside the decision catalog (a chat
    /// model among them) is refused, as is a model that is not downloaded.
    pub fn open(wanted: &DecisionModelRef) -> DecisionResult<Self> {
        if wanted
            .adapter
            .is_some_and(|adapter| adapter != DecisionAdapter::SystemOne)
        {
            return Err(DecisionError::Unsupported(
                "Local Clef models answer only through System One.".to_string(),
            ));
        }
        let catalog = decision_catalog_entry(&wanted.model)
            .or_else(|| {
                DECISION_MODEL_CATALOG
                    .iter()
                    .find(|catalog| catalog.display_name == wanted.model)
            })
            .ok_or_else(|| {
                DecisionError::NoModel(format!(
                    "`{}` is not a local decision model. The local ones are {}.",
                    wanted.model,
                    DECISION_MODEL_CATALOG
                        .iter()
                        .map(|catalog| catalog.name)
                        .collect::<Vec<_>>()
                        .join(" and ")
                ))
            })?;
        if server::files_state(catalog) != DecisionFilesState::Downloaded {
            return Err(DecisionError::NoModel(server::not_downloaded_sentence(
                catalog,
            )));
        }
        Ok(Self::new(catalog))
    }

    /// The model for `catalog`, whether or not it is downloaded.
    pub fn new(catalog: &'static DecisionCatalogEntry) -> Self {
        Self {
            catalog,
            entry: llama_server_entry(catalog),
        }
    }
}

#[async_trait]
impl DecisionModel for LlamaServerDecisionModel {
    fn model_ref(&self) -> DecisionModelRef {
        self.entry.model_ref()
    }

    fn display_name(&self) -> String {
        self.entry.display_name.clone()
    }

    fn tier(&self) -> ProviderTier {
        self.entry.tier
    }

    fn affiliation(&self) -> Option<ModelAffiliation> {
        self.entry.affiliation
    }

    fn caps(&self) -> DecisionCaps {
        system_one_caps(&self.entry, SystemOneFlavor::LlamaServer)
    }

    fn request_bytes(&self, request: &DecisionRequest) -> usize {
        serde_json::to_vec(&super::system_one::build_body(&self.entry.model, request))
            .map_or(usize::MAX, |body| body.len())
    }

    fn minimum_timeouts(&self) -> Option<(Duration, Duration)> {
        Some((
            Duration::from_secs(self.catalog.call_timeout_secs),
            Duration::from_secs(self.catalog.first_call_timeout_secs),
        ))
    }

    async fn decide(&self, request: &DecisionRequest) -> DecisionResult<ModelVerdicts> {
        let unreachable = |error: anyhow::Error| DecisionError::Backend {
            model: self.entry.model.clone(),
            status: None,
            error_type: None,
            message: error.to_string(),
        };
        let lease = server::global()
            .lease(self.catalog, STARTUP_NO_PROGRESS)
            .await
            .map_err(unreachable)?;
        let adapter = SystemOneAdapter::llama_server(
            lease.port(),
            lease.api_key().to_string(),
            self.entry.clone(),
        )?;
        let verdicts = adapter.decide(request).await;
        drop(lease);
        // A refused key means this server is not the one Biorouter started
        // with that key (or it lost it): stop it, so the next request starts
        // a fresh one with a new key, as the error sentence says.
        if matches!(
            verdicts,
            Err(DecisionError::Backend {
                status: Some(401),
                ..
            })
        ) {
            server::global().stop().await;
        }
        verdicts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decision::types::{DecisionContext, DecisionKind, Question};
    use crate::providers::decision::system_one::refusal_before_sending;

    fn request(images: usize, levels: usize) -> DecisionRequest {
        let mut questions = indexmap::IndexMap::new();
        questions.insert(
            "q".to_string(),
            Question {
                instructions: "Is it so?".to_string(),
                kind: DecisionKind::Score {
                    levels: (0..levels).map(|i| format!("level {i}")).collect(),
                },
                threshold: None,
            },
        );
        DecisionRequest {
            questions,
            context: DecisionContext::Text("state".to_string()),
            images: vec!["data:image/png;base64,iVBORw0KGgo=".to_string(); images],
        }
    }

    #[test]
    fn local_clef_entries_are_private_local_and_read_images() {
        for catalog in DECISION_MODEL_CATALOG {
            let model = LlamaServerDecisionModel::new(catalog);
            assert_eq!(model.tier(), ProviderTier::Private);
            assert_eq!(model.affiliation(), Some(ModelAffiliation::Local));
            let caps = model.caps();
            assert!(caps.local);
            assert_eq!(caps.max_concurrency, 1);
            assert_eq!(caps.context_tokens, catalog.window);
            assert_eq!(caps.max_images, catalog.max_images);
            assert!(caps.max_images > 0);
            assert_eq!(model.model_ref().provider, LLAMACPP_DECISION_PROVIDER);
        }
    }

    /// DM3: a downloaded model whose file did not match its pin stays listed with the check's
    /// sentence, and the other downloaded model is listed as usable.
    #[test]
    fn a_model_whose_file_failed_its_check_is_listed_with_the_reason() {
        use crate::providers::llamacpp_verify::{note_verdict, FileVerdict};
        let cache = tempfile::tempdir().unwrap();
        for catalog in DECISION_MODEL_CATALOG {
            for file in catalog.files() {
                let path = server::entry_dir_in(cache.path(), catalog).join(file.file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, b"GGUF").unwrap();
            }
        }
        let refused = &DECISION_MODEL_CATALOG[0];
        let sentence = "That file does not match the published file, so Biorouter will not use \
                        it.";
        let path = server::entry_dir_in(cache.path(), refused).join(refused.model_file.file);
        note_verdict(&path, &FileVerdict::Refused(sentence.to_string()));

        let entries = downloaded_entries_in(cache.path());
        assert_eq!(entries.len(), DECISION_MODEL_CATALOG.len());
        for entry in &entries {
            if entry.model == refused.name {
                assert_eq!(entry.load_refusal.as_deref(), Some(sentence));
            } else {
                assert_eq!(entry.load_refusal, None, "{}", entry.model);
            }
        }

        // A check that matches again clears the reason.
        note_verdict(&path, &FileVerdict::Matches);
        assert!(downloaded_entries_in(cache.path())
            .iter()
            .all(|entry| entry.load_refusal.is_none()));
    }

    #[test]
    fn a_chat_model_is_not_opened_as_a_decision_model() {
        for chat in ["qwen3.8-27b", "gemma4-31b", "ggml-org/Clef-GGUF"] {
            let wanted = DecisionModelRef::new(LLAMACPP_DECISION_PROVIDER, chat);
            assert!(matches!(
                LlamaServerDecisionModel::open(&wanted),
                Err(DecisionError::NoModel(_))
            ));
        }
    }

    #[test]
    fn too_many_images_are_refused_before_sending() {
        let model = LlamaServerDecisionModel::new(&DECISION_MODEL_CATALOG[1]);
        let caps = model.caps();
        let refusal = refusal_before_sending(
            "Clef-Flash 9B",
            &caps,
            SystemOneFlavor::LlamaServer,
            &request(caps.max_images + 1, 3),
        )
        .expect("one image over the limit is refused");
        assert!(refusal.to_string().contains("at most"), "{refusal}");
        assert!(refusal_before_sending(
            "Clef-Flash 9B",
            &caps,
            SystemOneFlavor::LlamaServer,
            &request(caps.max_images, 3)
        )
        .is_none());
    }

    #[test]
    fn a_one_level_score_is_refused_before_sending() {
        let model = LlamaServerDecisionModel::new(&DECISION_MODEL_CATALOG[0]);
        let refusal = refusal_before_sending(
            "Clef 27B",
            &model.caps(),
            SystemOneFlavor::LlamaServer,
            &request(0, 1),
        )
        .expect("llama-server takes 2 to 10 levels");
        assert!(refusal.to_string().contains("2 to 10 levels"), "{refusal}");
        // Baseten and Ollama take one level, so they are not refused here.
        assert!(refusal_before_sending(
            "x",
            &model.caps(),
            SystemOneFlavor::Ollama,
            &request(0, 1)
        )
        .is_none());
    }

    /// Baseten and Ollama read no image (`max_images` 0): an image request to
    /// either is refused before anything is sent.
    #[test]
    fn images_are_refused_by_a_model_without_a_projector() {
        let entry = |provider: &str, model: &str, local: bool| DecisionModelEntry {
            provider: provider.to_string(),
            model: model.to_string(),
            display_name: model.to_string(),
            context_tokens: 8_192,
            kinds: ALL_KINDS.to_vec(),
            tier: ProviderTier::Public,
            affiliation: None,
            adapter: DecisionAdapter::SystemOne,
            local,
            load_refusal: None,
        };
        for (flavor, model) in [
            (
                SystemOneFlavor::Baseten,
                entry(
                    super::super::catalog::BASETEN_DECISION_PROVIDER,
                    "joey-1",
                    false,
                ),
            ),
            (
                SystemOneFlavor::Ollama,
                entry(
                    super::super::catalog::OLLAMA_DECISION_PROVIDER,
                    "tev1:0.8b",
                    true,
                ),
            ),
        ] {
            let caps = system_one_caps(&model, flavor);
            assert_eq!(caps.max_images, 0, "{flavor:?}");
            let refusal = refusal_before_sending("A model", &caps, flavor, &request(1, 3))
                .expect("an image to a model without a projector is refused");
            assert!(
                refusal.to_string().contains("cannot read images"),
                "{refusal}"
            );
        }
    }

    /// The `declared_axes` arm and the metadata both say Private for
    /// `llamacpp_decision`, whatever `LLAMACPP_EXTERNAL_HOST` names: the
    /// decision instance never reads it.
    #[test]
    fn a_decision_chat_on_llamacpp_decision_is_private() {
        use crate::providers::decision::chat::{declared_axes, DecisionChatKind};
        let _env = env_lock::lock_env([
            (
                "LLAMACPP_EXTERNAL_HOST",
                Some("http://elsewhere.example.org:8080"),
            ),
            ("LLAMACPP_EXTRA_ARGS", Some("--host 0.0.0.0")),
        ]);
        for catalog in DECISION_MODEL_CATALOG {
            assert_eq!(
                declared_axes(DecisionChatKind::LlamaServer, catalog.name),
                (ProviderTier::Private, Some(ModelAffiliation::Local))
            );
        }
        use crate::providers::base::Provider;
        let metadata = crate::providers::decision::LlamaServerDecisionChatProvider::metadata();
        assert_eq!(metadata.tier, ProviderTier::Private);
        assert_eq!(metadata.name, LLAMACPP_DECISION_PROVIDER);
    }

    /// `is_unmetered_decision_provider` is pricing only: Ollama's and Llama
    /// Server's ids are unmetered and Baseten's is not, and the tier each
    /// declares does not follow from that (an Ollama cloud tag is unmetered
    /// and Public).
    #[test]
    fn unmetered_is_not_a_tier_input() {
        use crate::providers::decision::chat::{
            declared_axes, is_unmetered_decision_provider, DecisionChatKind,
        };
        assert!(is_unmetered_decision_provider(LLAMACPP_DECISION_PROVIDER));
        assert!(is_unmetered_decision_provider(
            super::super::catalog::OLLAMA_DECISION_PROVIDER
        ));
        assert!(!is_unmetered_decision_provider(
            super::super::catalog::BASETEN_DECISION_PROVIDER
        ));
        assert_eq!(
            declared_axes(DecisionChatKind::Ollama, "gpt-oss:120b-cloud").0,
            ProviderTier::Public
        );
        // No tier, gate or fold reads it: only pricing names it.
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut readers = Vec::new();
        for path in rust_files(&crates) {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let production = production_part(&text);
            if production.lines().any(|line| {
                line.contains("is_unmetered_decision_provider") && !line.contains("pub fn ")
            }) {
                readers.push(relative(&crates, &path));
            }
        }
        readers.sort();
        assert_eq!(
            readers,
            vec!["biorouter/src/session/session_manager.rs".to_string()],
            "a new reader of is_unmetered_decision_provider: it is a pricing fact, \
             never a tier input"
        );
    }

    /// Every production file that names `ollama_decision` names
    /// `llamacpp_decision` too, or is on this list with the reason it is
    /// Ollama's alone. A new match site that forgets the third provider fails
    /// here (the design's pairing census).
    #[test]
    fn every_decision_provider_id_is_matched_where_ollama_decision_is() {
        const OLLAMA_ONLY: &[(&str, &str)] = &[
            (
                "biorouter-cli/src/commands/configure.rs",
                "a doc comment's example command",
            ),
            (
                "biorouter-cli/src/commands/session_gates.rs",
                "an example in a usage error",
            ),
            (
                "biorouter-cli/src/commands/session_monitors.rs",
                "an example in a usage error",
            ),
            (
                "biorouter-cli/src/session/tui/mod.rs",
                "a doc comment; the status line asks decide::model_place, which has the arm",
            ),
            (
                "biorouter/src/agents/orchestration_plan.rs",
                "examples in validation errors",
            ),
            (
                "biorouter/src/agents/decisions_extension.rs",
                "Ollama's 64 KiB request limit, which Llama Server does not have",
            ),
            (
                "biorouter/src/decision/settings.rs",
                "an example in a validation error",
            ),
        ];
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut unpaired = Vec::new();
        for path in rust_files(&crates) {
            let relative = relative(&crates, &path);
            if relative.contains("/tests/") || relative.ends_with("_tests.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let production = production_part(&text);
            let ollama = production.contains("ollama_decision")
                || production.contains("OLLAMA_DECISION_PROVIDER");
            let llama = production.contains("llamacpp_decision")
                || production.contains("LLAMACPP_DECISION_PROVIDER");
            if ollama && !llama {
                unpaired.push(relative);
            }
        }
        unpaired.sort();
        let mut listed: Vec<String> = OLLAMA_ONLY
            .iter()
            .map(|(file, _)| file.to_string())
            .collect();
        listed.sort();
        assert_eq!(
            unpaired, listed,
            "a file names ollama_decision without llamacpp_decision: add the Llama Server arm, \
             or list it here with the reason it is Ollama's alone"
        );
    }

    fn rust_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return out;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if path.is_dir() {
                if name != "target" && !name.starts_with('.') {
                    out.extend(rust_files(&path));
                }
            } else if name.ends_with(".rs") {
                out.push(path);
            }
        }
        out
    }

    /// A file's text before its first `#[cfg(test)]` test module: the code
    /// that ships. A `#[cfg(test)]` constant or helper above the module does
    /// not end it (the session manager has both, and reads the pricing fact
    /// far below its first one).
    fn production_part(text: &str) -> &str {
        const MARK: &str = "\n#[cfg(test)]\n";
        let mut from = 0;
        while let Some(found) = text.get(from..).and_then(|rest| rest.find(MARK)) {
            let at = from + found;
            let next_line = text
                .get(at + MARK.len()..)
                .and_then(|rest| rest.lines().next())
                .unwrap_or_default();
            if next_line.split_whitespace().any(|word| word == "mod") {
                return text.get(..at).unwrap_or(text);
            }
            from = at + MARK.len();
        }
        text
    }

    fn relative(root: &std::path::Path, path: &std::path::Path) -> String {
        path.strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    }
}
