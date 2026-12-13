//! `models__change download_local`, `install_decision_model`, `install_speech_model` and
//! `select_speech_model` (Models design, "`models__change` actions", PR 5).
//!
//! Each takes a catalog name only, so a chat never starts a raw Hugging Face download or pulls
//! a tag Biorouter does not list. Each asks the person on one proof-backed card written from
//! the daemon's catalog (the model, its download size, where it runs), then runs the same
//! service the Models page runs:
//!
//! - Ollama: the pull `POST /ollama/pull` runs (`decision::install::pull_chat_model`), into an
//!   Ollama on this computer only, under the same one-at-a-time slot;
//! - Llama Server: what `/llamacpp/ensure` runs (`routes::llamacpp::start_model`);
//! - decision models: the `/decisions/models/install` installer, which pulls an Ollama entry
//!   into the Ollama on this computer and has the bundled Llama Server's decision instance
//!   download a Clef entry (`decision::install::install_on_llama_server`, as `biorouter models
//!   decision pull` does);
//! - speech models: the dictation install and select services, with the card's proof standing
//!   where the routes read the header's ([`SpeechModelChanger::ApprovedCard`]).
//!
//! A download goes on in the background: the call follows it for a while, with progress in the
//! tool row, and then answers where it stands.

use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use biorouter::model_setup::tool_host::{self, ModelsToolCall};
use biorouter::providers::decision::install::{
    self, InstallRuntime, InstallableDecisionModel, PullStage,
};
use biorouter::providers::llamacpp::{decision_catalog_entry, DecisionCatalogEntry};
use biorouter::providers::llamacpp_sidecar::{self, SidecarState};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::ChatModelsHost;
use crate::routes::crew_tools::within_call;
use crate::routes::dictation::{
    self, DictationInstallPhase, DictationSelectRequest, SpeechModelChanger,
};
use crate::routes::{llamacpp, ollama};

/// How long a call follows a download before answering that it goes on.
const DOWNLOAD_WAIT: Duration = Duration::from_secs(600);
/// How often a call following a download reads its progress.
const DOWNLOAD_POLL: Duration = Duration::from_millis(500);

/// Said for a runtime outside the closed list.
pub const NOT_A_RUNTIME: &str = "download_local takes runtime llama_server or ollama.";
/// Said for a Llama Server model the catalog does not name.
pub const NOT_A_LLAMA_SERVER_MODEL: &str =
    "That is not a model in Biorouter's Llama Server catalog. models__read models with provider llamacpp lists them.";
/// Said when the person's allow carried no proof, which a proof-backed card should never do.
const NO_PROVEN_ALLOW: &str =
    "The card was allowed without the person's proof, so nothing was changed.";

/// `bytes` as a person reads a download's size.
pub(crate) fn size_words(bytes: u64) -> String {
    const GB: f64 = 1_000_000_000.0;
    const MB: f64 = 1_000_000.0;
    if bytes as f64 >= GB {
        format!("about {:.1} GB", bytes as f64 / GB)
    } else {
        format!("about {} MB", (bytes as f64 / MB).ceil() as u64)
    }
}

/// The share of a download done, as a progress line says it.
fn share(done: u64, total: u64) -> String {
    if total == 0 {
        String::new()
    } else {
        format!(" ({}%)", done.saturating_mul(100) / total)
    }
}

impl ChatModelsHost {
    fn say(call: &ModelsToolCall, line: String) {
        if let Some(progress) = &call.progress {
            progress.say(line, &[]);
        }
    }

    /// `download_local {runtime, model}`.
    pub(super) async fn download_local(&self, call: &ModelsToolCall) -> Result<Value> {
        let runtime = tool_host::param_str(&call.params, "runtime")?.trim();
        let model = tool_host::model_param(&call.params, "model")?;
        match runtime {
            "ollama" => self.pull_ollama(call, &model).await,
            "llama_server" | "llamacpp" => self.start_llama_server(call, &model).await,
            _ => bail!(NOT_A_RUNTIME),
        }
    }

    async fn pull_ollama(&self, call: &ModelsToolCall, name: &str) -> Result<Value> {
        // The name first, then the place: an uncatalogued name or an Ollama that is not this
        // computer's is refused before any card is drawn.
        let (pull, base) = install::chat_preflight(install::configured_ollama_base(), name)
            .await
            .map_err(|refused| anyhow!(refused.message))?;
        let summary = format!("Download {} ({}) into Ollama?", pull.display_name, pull.tag);
        let lines = vec![
            format!(
                "About {} GB, downloaded by the Ollama on this computer from ollama.com.",
                pull.approx_download_gb
            ),
            "Ollama keeps a partial download, so asking again resumes it.".to_string(),
        ];
        self.approve(call, summary, lines).await?;
        let slot = ollama::PullSlot::take().ok_or_else(|| anyhow!(ollama::PULL_BUSY))?;

        let (sender, mut progress) = tokio::sync::watch::channel(None);
        let stop = CancellationToken::new();
        let stopping = stop.clone();
        let tag = pull.tag;
        let mut task = tokio::spawn(async move {
            let _slot = slot;
            let pulling = install::pull_chat_model(&base, tag, move |report| {
                let _ = sender.send(Some(report));
            });
            tokio::select! {
                result = pulling => Some(result.map_err(|error| error.to_string())),
                () = stopping.cancelled() => None,
            }
        });
        let deadline = tokio::time::Instant::now() + within_call(DOWNLOAD_WAIT);
        loop {
            if let Some(report) = progress.borrow_and_update().clone() {
                let doing = match report.stage {
                    PullStage::Downloading => "Downloading",
                    PullStage::Verifying => "Checking",
                };
                Self::say(
                    call,
                    format!(
                        "{doing} {}{}",
                        pull.tag,
                        share(report.completed_bytes, report.total_bytes)
                    ),
                );
            }
            tokio::select! {
                joined = &mut task => {
                    return match joined {
                        Ok(Some(Ok(()))) => Ok(json!({
                            "runtime": "ollama",
                            "model": pull.tag,
                            "downloaded": true,
                        })),
                        Ok(Some(Err(error))) => bail!("The download did not finish: {error}"),
                        Ok(None) | Err(_) => bail!(
                            "The download stopped. Ollama keeps what it downloaded, so asking again resumes it."
                        ),
                    };
                }
                () = call.cancel.cancelled() => {
                    stop.cancel();
                    bail!(
                        "The chat was stopped, so the download stopped. Ollama keeps what it downloaded, so asking again resumes it."
                    );
                }
                () = tokio::time::sleep_until(deadline) => {
                    // The download goes on in the background, holding the slot.
                    return Ok(json!({
                        "runtime": "ollama",
                        "model": pull.tag,
                        "downloading": true,
                        "note": "It is still downloading. models__read status shows it once it is done.",
                    }));
                }
                changed = progress.changed() => {
                    if changed.is_err() {
                        // The sender is gone: the task is ending, and the join arm answers.
                        tokio::time::sleep(DOWNLOAD_POLL).await;
                    }
                }
            }
        }
    }

    async fn start_llama_server(&self, call: &ModelsToolCall, name: &str) -> Result<Value> {
        // Only a catalog name as the catalog lists it: no retired name and no raw Hugging Face
        // spec, which `/llamacpp/ensure` still accepts.
        let entry = llamacpp::catalog()
            .into_iter()
            .find(|entry| entry.name == name)
            .ok_or_else(|| anyhow!(NOT_A_LLAMA_SERVER_MODEL))?;
        let mut lines = vec![if entry.downloaded {
            "Already downloaded. Llama Server starts it on this computer.".to_string()
        } else {
            format!(
                "{} download from Hugging Face, then Llama Server starts it on this computer.",
                entry.download_size
            )
        }];
        lines.push(entry.suitability_message.clone());
        let summary = if entry.downloaded {
            format!("Start {} in Llama Server?", entry.display_name)
        } else {
            format!("Download and start {} in Llama Server?", entry.display_name)
        };
        self.approve(call, summary, lines).await?;
        let model = llamacpp::start_model(&entry.name)
            .await
            .map_err(|(_, message)| anyhow!("Llama Server did not start: {message}"))?;
        let deadline = tokio::time::Instant::now() + within_call(DOWNLOAD_WAIT);
        let mut shown = None;
        loop {
            let status = llamacpp_sidecar::global().status().await;
            match status.state {
                SidecarState::Ready => {
                    return Ok(json!({
                        "runtime": "llama_server",
                        "model": model,
                        "ready": true,
                    }))
                }
                SidecarState::Error | SidecarState::NoBinary => bail!(
                    "Llama Server could not start {}. The Models page shows what happened.",
                    entry.display_name
                ),
                SidecarState::Starting | SidecarState::Stopped => {}
            }
            let line = format!(
                "Starting {}{}",
                entry.display_name,
                status
                    .detail
                    .as_deref()
                    .map(|detail| format!(": {}", detail.chars().take(120).collect::<String>()))
                    .unwrap_or_default()
            );
            if shown.as_ref() != Some(&line) {
                Self::say(call, line.clone());
                shown = Some(line);
            }
            tokio::select! {
                () = call.cancel.cancelled() => bail!(
                    "The chat was stopped. Llama Server goes on starting {}; the Models page shows it.",
                    entry.display_name
                ),
                () = tokio::time::sleep_until(deadline) => {
                    return Ok(json!({
                        "runtime": "llama_server",
                        "model": model,
                        "starting": true,
                        "note": "It is still downloading or loading. models__read status shows it once it is ready.",
                    }));
                }
                () = tokio::time::sleep(DOWNLOAD_POLL) => {}
            }
        }
    }

    /// `install_decision_model {name}`, from the one installable list. An Ollama entry goes
    /// through the Ollama checks first; a Clef entry runs on the bundled Llama Server and asks
    /// no Ollama anything. Either way the card comes first, and the installer starts only once
    /// the person allows it.
    pub(super) async fn install_decision_model(&self, call: &ModelsToolCall) -> Result<Value> {
        let name = tool_host::model_param(&call.params, "name")?;
        match install::installable(&name) {
            Some(model) if model.runtime == InstallRuntime::LlamaServer => {
                self.install_decision_model_on_llama_server(call, model)
                    .await
            }
            // An unlisted name is refused by the preflight, in the install route's words.
            _ => self.install_decision_model_in_ollama(call, &name).await,
        }
    }

    async fn install_decision_model_in_ollama(
        &self,
        call: &ModelsToolCall,
        name: &str,
    ) -> Result<Value> {
        // The installer's own order (offered, busy, then Ollama): a person is never asked to
        // allow an install that would be refused because another one is running.
        if let Some(busy) = self.decisions.busy_refusal(name) {
            bail!(busy.message);
        }
        let (model, _) = install::preflight(install::configured_ollama_base(), name)
            .await
            .map_err(|refused| anyhow!(refused.message))?;
        let snapshot = self.decisions.snapshot().await;
        if snapshot
            .offers
            .iter()
            .any(|offer| offer.model.name == model.name && offer.installed)
        {
            return Ok(already_installed(model));
        }
        let summary = format!("Install the decision model {}?", model.display_name);
        let lines = vec![
            format!(
                "{}, downloaded by the Ollama on this computer from ollama.com.",
                capitalized(model.approx_size)
            ),
            format!("It runs in Ollama: {}.", model.note),
        ];
        self.approve(call, summary, lines).await?;
        self.follow_decision_install(call, model).await
    }

    /// A Clef entry: no Ollama is asked, and a computer with no llama-server binary is told so
    /// before any card is drawn.
    async fn install_decision_model_on_llama_server(
        &self,
        call: &ModelsToolCall,
        model: &'static InstallableDecisionModel,
    ) -> Result<Value> {
        let catalog = decision_catalog_entry(model.name).ok_or_else(|| {
            anyhow!(
                "{} is not in Biorouter's decision catalog.",
                model.display_name
            )
        })?;
        let llama_server = self.decisions.llama_server();
        if llama_server.downloaded(catalog) {
            return Ok(already_installed(model));
        }
        if !llama_server.available() {
            bail!(install::NO_LLAMA_SERVER);
        }
        // Before the card: a person is never asked to allow an install that would be refused
        // because another one is running.
        if let Some(busy) = self.decisions.busy_refusal(model.name) {
            bail!(busy.message);
        }
        let (_, suitability) = install::llama_server_suitability(catalog);
        let summary = format!("Install the decision model {}?", model.display_name);
        self.approve(
            call,
            summary,
            llama_server_card_lines(model, catalog, suitability),
        )
        .await?;
        self.follow_decision_install(call, model).await
    }

    /// Start `model`'s install (the person allowed its card) and follow it for a while, with
    /// progress in the tool row.
    async fn follow_decision_install(
        &self,
        call: &ModelsToolCall,
        model: &'static InstallableDecisionModel,
    ) -> Result<Value> {
        let installer = self.decisions;
        installer
            .start(model.name)
            .await
            .map_err(|refused| anyhow!(refused.message))?;
        let deadline = tokio::time::Instant::now() + within_call(DOWNLOAD_WAIT);
        let mut shown = None;
        loop {
            let Some(job) = installer.job().filter(|job| job.model == model.name) else {
                bail!("The install ended before it could be followed. models__read status shows where it stands.");
            };
            match job.state {
                install::InstallState::Installed => return Ok(installed(model)),
                install::InstallState::Failed => bail!(
                    "The install did not finish: {}",
                    job.error.as_deref().unwrap_or(match model.runtime {
                        InstallRuntime::Ollama => "Ollama stopped",
                        InstallRuntime::LlamaServer => "Llama Server stopped",
                    })
                ),
                install::InstallState::Downloading | install::InstallState::Verifying => {}
            }
            let line = format!(
                "{} {}{}",
                if job.state == install::InstallState::Verifying {
                    "Checking"
                } else {
                    "Downloading"
                },
                model.display_name,
                share(job.completed_bytes, job.total_bytes)
            );
            if shown.as_ref() != Some(&line) {
                Self::say(call, line.clone());
                shown = Some(line);
            }
            tokio::select! {
                () = call.cancel.cancelled() => bail!(
                    "The chat was stopped. The install goes on; the Models page shows it."
                ),
                () = tokio::time::sleep_until(deadline) => {
                    return Ok(json!({
                        "name": model.name,
                        "runtime": model.runtime.as_str(),
                        "installing": true,
                        "note": "It is still installing. models__read status shows it once it is done.",
                    }));
                }
                () = tokio::time::sleep(DOWNLOAD_POLL) => {}
            }
        }
    }

    /// `install_speech_model {id}`.
    pub(super) async fn install_speech_model(&self, call: &ModelsToolCall) -> Result<Value> {
        let id = tool_host::model_param(&call.params, "id")?;
        let entry =
            dictation::speech_entry(&id).map_err(|refused| speech_refusal(&refused, &id))?;
        let summary = format!("Install the speech model {}?", entry.display_name);
        let lines = vec![
            format!(
                "{}, downloaded from Biorouter's model releases and checked before use.",
                capitalized(&size_words(entry.size_bytes))
            ),
            "Dictation runs it on this computer.".to_string(),
        ];
        let proven = self
            .approve(call, summary, lines)
            .await?
            .ok_or_else(|| anyhow!(NO_PROVEN_ALLOW))?;
        let (_, started) = dictation::start_install_as(
            &self.state,
            SpeechModelChanger::ApprovedCard(&proven),
            entry.id,
        )
        .await
        .map_err(|refused| speech_refusal(&refused, entry.id))?;
        if started.phase == DictationInstallPhase::Installed {
            return Ok(json!({ "id": entry.id, "installed": true }));
        }
        let deadline = tokio::time::Instant::now() + within_call(DOWNLOAD_WAIT);
        let mut shown = None;
        loop {
            let Some(job) = dictation::install_view(&self.state, entry.id) else {
                bail!("The install ended before it could be followed. models__read status shows where it stands.");
            };
            match job.phase {
                DictationInstallPhase::Installed => {
                    return Ok(json!({ "id": entry.id, "installed": true }))
                }
                DictationInstallPhase::Failed => bail!(
                    "The install did not finish: {}",
                    job.error.as_deref().unwrap_or("the download failed")
                ),
                DictationInstallPhase::Downloading | DictationInstallPhase::Verifying => {}
            }
            let line = format!(
                "{} {}{}",
                if job.phase == DictationInstallPhase::Verifying {
                    "Checking"
                } else {
                    "Downloading"
                },
                entry.display_name,
                share(job.bytes_done, job.bytes_total)
            );
            if shown.as_ref() != Some(&line) {
                Self::say(call, line.clone());
                shown = Some(line);
            }
            tokio::select! {
                () = call.cancel.cancelled() => bail!(
                    "The chat was stopped. The install goes on; the Models page shows it."
                ),
                () = tokio::time::sleep_until(deadline) => {
                    return Ok(json!({
                        "id": entry.id,
                        "installing": true,
                        "note": "It is still installing. models__read status shows it once it is done.",
                    }));
                }
                () = tokio::time::sleep(DOWNLOAD_POLL) => {}
            }
        }
    }

    /// `select_speech_model {id}`.
    pub(super) async fn select_speech_model(&self, call: &ModelsToolCall) -> Result<Value> {
        let id = tool_host::model_param(&call.params, "id")?;
        let entry =
            dictation::speech_entry(&id).map_err(|refused| speech_refusal(&refused, &id))?;
        let summary = format!("Use the speech model {} for dictation?", entry.display_name);
        let lines = vec!["Dictation uses it from the next recording.".to_string()];
        let proven = self
            .approve(call, summary, lines)
            .await?
            .ok_or_else(|| anyhow!(NO_PROVEN_ALLOW))?;
        let selection = dictation::select_as(
            &self.state,
            SpeechModelChanger::ApprovedCard(&proven),
            DictationSelectRequest {
                model: Some(entry.id.to_string()),
                language: None,
            },
        )
        .await
        .map_err(|refused| speech_refusal(&refused, entry.id))?;
        Ok(json!({
            "id": selection.active_model,
            "language": selection.language,
        }))
    }
}

/// Where an installed decision model is used: a chat's monitors are chosen in that chat
/// (DR-33), never by this tool.
const CHOSEN_PER_CHAT: &str = "A chat uses it once it is chosen in that chat's Monitors dialog.";

/// The answer for a decision model whose install finished.
fn installed(model: &InstallableDecisionModel) -> Value {
    json!({
        "name": model.name,
        "runtime": model.runtime.as_str(),
        "installed": true,
        "note": CHOSEN_PER_CHAT,
    })
}

/// The answer for a decision model that was installed before the call.
fn already_installed(model: &InstallableDecisionModel) -> Value {
    json!({
        "name": model.name,
        "runtime": model.runtime.as_str(),
        "installed": true,
        "already_installed": true,
        "note": CHOSEN_PER_CHAT,
    })
}

/// The lines of a Clef install card: the download with its image projector, how it fits this
/// computer, and that it runs on the bundled Llama Server.
fn llama_server_card_lines(
    model: &InstallableDecisionModel,
    catalog: &DecisionCatalogEntry,
    suitability: String,
) -> Vec<String> {
    let download = match &catalog.projector {
        Some(projector) => format!(
            "{} from Hugging Face: {} for the model plus a {} image projector, each file checked \
             before use.",
            capitalized(model.approx_size),
            gigabytes(catalog.model_file.size_bytes),
            gigabytes(projector.size_bytes)
        ),
        None => format!(
            "{} from Hugging Face, checked before use.",
            capitalized(model.approx_size)
        ),
    };
    vec![
        download,
        suitability,
        "It runs on this computer, on the Llama Server bundled with Biorouter.".to_string(),
    ]
}

/// `bytes` in GB, as the Models design writes a Clef file's size: 19.5 GB, 0.63 GB.
fn gigabytes(bytes: u64) -> String {
    let gb = bytes as f64 / 1_000_000_000.0;
    if gb < 1.0 {
        format!("{gb:.2} GB")
    } else {
        format!("{gb:.1} GB")
    }
}

/// A dictation refusal as a sentence: its own, or one for the codes that carry none.
fn speech_refusal(refused: &dictation::Refusal, id: &str) -> anyhow::Error {
    if !refused.body.message.is_empty() {
        return anyhow!(refused.body.message.clone());
    }
    match refused.body.code.as_str() {
        "badRequest" => anyhow!(
            "Biorouter has no speech model {id}, or it cannot be used here. models__read status lists them."
        ),
        "installBusy" => anyhow!("Another speech model is installing. Wait for it to finish."),
        code => anyhow!("Nothing was changed ({code})."),
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_size_reads_in_gb_or_mb() {
        assert_eq!(size_words(1_500_000_000), "about 1.5 GB");
        assert_eq!(size_words(148_000_000), "about 148 MB");
        assert_eq!(share(25, 100), " (25%)");
        assert_eq!(share(5, 0), "");
        assert_eq!(capitalized("about 12 GB"), "About 12 GB");
    }

    /// A Clef card names the download, the model and its projector, the fit for this computer
    /// and the bundled Llama Server, with the sizes the Models design gives.
    #[test]
    fn a_clef_card_names_the_size_the_projector_the_fit_and_llama_server() {
        let model = install::installable("clef-27b").unwrap();
        let catalog = decision_catalog_entry("clef-27b").unwrap();
        let lines = llama_server_card_lines(model, catalog, "Fits this computer.".to_string());
        assert_eq!(
            lines,
            [
                "About 20.2 GB from Hugging Face: 19.5 GB for the model plus a 0.63 GB image \
                 projector, each file checked before use.",
                "Fits this computer.",
                "It runs on this computer, on the Llama Server bundled with Biorouter.",
            ]
        );
        let flash = llama_server_card_lines(
            install::installable("clef-flash-9b").unwrap(),
            decision_catalog_entry("clef-flash-9b").unwrap(),
            String::new(),
        );
        assert!(
            flash[0].starts_with(
                "About 7.4 GB from Hugging Face: 6.7 GB for the model plus a 0.62 GB image"
            ),
            "{flash:?}"
        );
    }

    #[test]
    fn a_dictation_refusal_says_a_sentence() {
        let refused = dictation::Refusal {
            status: axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            body: dictation::DictationErrorBody {
                code: "badRequest".into(),
                message: String::new(),
                expected_seq: None,
            },
            retry_after: None,
        };
        assert!(speech_refusal(&refused, "nope")
            .to_string()
            .contains("no speech model nope"));
    }
}
