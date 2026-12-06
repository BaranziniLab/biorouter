//! `biorouter models status` and `biorouter models check`: the Models page's
//! rows and checks in the terminal. Both run in this process, against the same
//! `biorouter::model_setup` service the daemon's `/models/*` routes use, so a
//! result one keeps the other shows. The person at their own terminal has
//! private standing, as `biorouter configure` does: rows are shown whole.
//!
//! A check sends a saved key to its provider. Before it sends anything,
//! `check` prints each target's address and note, and asks y/N when any target
//! has a note (an address that is not the provider's default, or another
//! provider's key), unless `--yes`. It prints one line per step as it lands,
//! then the list, and exits 1 when any target failed.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, IsTerminal, Write};
use std::time::Duration;

use anyhow::{bail, Result};
use biorouter::model_setup::checks::{self, Outcome, StepResult, TargetPhase};
use biorouter::model_setup::status::{self, ModelRow, RowState};
use biorouter::model_setup::{CheckTarget, TargetKind};
use console::style;

/// The section a row belongs to on the Models page.
fn section(kind: TargetKind) -> &'static str {
    match kind {
        TargetKind::Chat | TargetKind::CodingAgent => "Chat models",
        TargetKind::Decision => "Decision models",
        TargetKind::Speech => "Speech models",
    }
}

/// A row's chip, in words.
pub fn state_label(state: RowState) -> &'static str {
    match state {
        RowState::NotSetUp => "Not set up",
        RowState::NotChecked => "Not checked",
        RowState::Checking => "Checking…",
        RowState::Works => "Works",
        RowState::Limited => "Limited",
        RowState::NeedsAttention => "Needs attention",
        RowState::SignedOut => "Signed out",
    }
}

fn glyph(outcome: Outcome) -> console::StyledObject<&'static str> {
    match outcome {
        Outcome::Passed => style("✓").green(),
        Outcome::Warning => style("!").yellow(),
        Outcome::Failed => style("✗").red(),
        Outcome::Skipped => style("·").dim(),
    }
}

fn age(at: chrono::DateTime<chrono::Utc>) -> String {
    let seconds = (chrono::Utc::now() - at).num_seconds().max(0);
    match seconds {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{} min ago", seconds / 60),
        3600..=86_399 => format!("{} h ago", seconds / 3600),
        _ => format!("{} days ago", seconds / 86_400),
    }
}

/// `biorouter models status`.
pub async fn handle_models_status(format: &str) -> Result<()> {
    let rows = status::rows().await;
    if format == "json" {
        println!(
            "{}",
            serde_json::to_string_pretty(&status::ModelStatus { rows })?
        );
        return Ok(());
    }
    let mut current = "";
    for row in &rows {
        let heading = section(row.target.kind);
        if heading != current {
            if !current.is_empty() {
                println!();
            }
            println!("{}", style(heading).bold());
            current = heading;
        }
        let mut line = format!(
            "  {:<32} {:<16} {}",
            row.display_name,
            state_label(row.state),
            style(&row.id).dim()
        );
        if let Some(check) = &row.last_check {
            line.push_str(&format!("  checked {}", age(check.checked_at)));
        }
        println!("{line}");
        if !row.needs_keys.is_empty() {
            println!("      needs {}", row.needs_keys.join(", "));
        }
        if let Some(reason) = &row.unavailable {
            println!("      {reason}");
        }
        if let Some(host) = row.destination.as_ref().and_then(|d| d.host.as_deref()) {
            println!("      sends to {host}");
        }
        if let Some(note) = row.destination.as_ref().and_then(|d| d.note.as_deref()) {
            println!("      {}", style(note).yellow());
        }
    }
    Ok(())
}

/// The targets `check` runs: the ids named, or every row Check all offers.
pub fn chosen_targets(named: &[String], rows: &[ModelRow]) -> Result<Vec<CheckTarget>> {
    if named.is_empty() {
        let targets = status::check_all_targets(rows);
        if targets.is_empty() {
            bail!(
                "Nothing to check: no model is set up. Run `biorouter models status` to see why."
            );
        }
        return Ok(targets);
    }
    named
        .iter()
        .map(|id| {
            CheckTarget::parse(id).ok_or_else(|| {
                anyhow::anyhow!("`{id}` names no model. Use an id from `biorouter models status`.")
            })
        })
        .collect()
}

/// The row that describes `target`: the same id, or for a chat provider asked
/// about with another model, the provider's row.
fn row_for<'a>(rows: &'a [ModelRow], target: &CheckTarget) -> Option<&'a ModelRow> {
    rows.iter().find(|row| row.id == target.id()).or_else(|| {
        rows.iter().find(|row| {
            row.target.kind == target.kind
                && row.target.provider == target.provider
                && matches!(target.kind, TargetKind::Chat | TargetKind::CodingAgent)
        })
    })
}

/// Print where each target's key goes; true when any has a note.
fn print_destinations(rows: &[ModelRow], targets: &[CheckTarget]) -> bool {
    let mut any_note = false;
    for target in targets {
        let row = row_for(rows, target);
        let name = row.map_or_else(|| target.id(), |row| row.display_name.clone());
        let destination = row.and_then(|row| row.destination.as_ref());
        match destination.and_then(|d| d.host.as_deref()) {
            Some(host) => println!("  {name}: sends to {host}"),
            None => println!("  {name}"),
        }
        if let Some(note) = destination.and_then(|d| d.note.as_deref()) {
            any_note = true;
            println!("      {}", style(note).yellow());
        }
    }
    any_note
}

/// Ask y/N on the terminal. Reads one line from standard input, so a script
/// can answer; no answer, or end of input, is no.
fn confirm(question: &str) -> Result<bool> {
    eprint!("{question} [y/N] ");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}

fn step_line(name: &str, step: &StepResult) -> String {
    format!(
        "  {} {name} · {}: {}",
        glyph(step.outcome),
        step.name,
        step.sentence
    )
}

/// Print one line per target, with its fix or note, and return how many failed.
fn print_summary(view: &checks::CheckJobView, names: &HashMap<String, String>) -> usize {
    println!();
    let mut failed = 0;
    for progress in &view.targets {
        let key = progress.target.id();
        let name = names.get(&key).cloned().unwrap_or(key);
        let (outcome, line) = match &progress.result {
            Some(check) => (
                check.outcome,
                match check.outcome {
                    Outcome::Passed => "Works".to_string(),
                    Outcome::Warning => "Limited".to_string(),
                    Outcome::Failed => "Needs attention".to_string(),
                    Outcome::Skipped => "Stopped".to_string(),
                },
            ),
            None => (Outcome::Skipped, "Stopped".to_string()),
        };
        if outcome == Outcome::Failed {
            failed += 1;
        }
        println!("{} {name}: {line}", glyph(outcome));
        if let Some(fix) = progress
            .result
            .as_ref()
            .and_then(|check| check.fix.as_deref())
        {
            println!("    {fix}");
        }
        if let Some(note) = &progress.note {
            println!("    {note}");
        }
    }
    failed
}

/// `biorouter models setup <provider>` (Models PR 4): the key at a hidden prompt, saved once
/// the provider accepts it (`biorouter configure --provider … --secret-stdin`), then the check.
/// A chat in the terminal names this command, because a key is never typed into a chat.
pub async fn handle_models_setup(provider: String) -> Result<()> {
    set_up_then_check(
        provider,
        super::configure::handle_configure_provider_secret,
        handle_models_check,
    )
    .await
}

/// [`handle_models_setup`]'s order, apart from the two commands it runs: the key is saved
/// first (`configure`, which checks it with the provider before saving), and only a save is
/// followed by the check of that one provider (`check`), which still asks before sending a key
/// to an address that is not the provider's default (`yes` is false).
async fn set_up_then_check<C, CF, K, KF>(provider: String, configure: C, check: K) -> Result<()>
where
    C: FnOnce(String) -> CF,
    CF: std::future::Future<Output = Result<()>>,
    K: FnOnce(Vec<String>, bool) -> KF,
    KF: std::future::Future<Output = Result<()>>,
{
    configure(provider.clone()).await?;
    check(vec![provider], false).await
}

/// `biorouter models check [--yes] [TARGET...]`.
pub async fn handle_models_check(named: Vec<String>, yes: bool) -> Result<()> {
    let rows = status::rows().await;
    let targets = chosen_targets(&named, &rows)?;

    let any_note = print_destinations(&rows, &targets);
    if any_note && !yes && !confirm("Send these keys to the addresses above?")? {
        println!("Nothing was sent.");
        return Ok(());
    }

    let names: HashMap<String, String> = targets
        .iter()
        .map(|target| {
            let name =
                row_for(&rows, target).map_or_else(|| target.id(), |row| row.display_name.clone());
            (target.id(), name)
        })
        .collect();
    let jobs = checks::jobs();
    let id = jobs.start(targets, None);

    let interactive = std::io::stdout().is_terminal();
    let mut printed: HashMap<String, usize> = HashMap::new();
    let mut waiting: HashSet<String> = HashSet::new();
    let interrupted = tokio::signal::ctrl_c();
    tokio::pin!(interrupted);
    let mut stopping = false;
    let view = loop {
        let Some(view) = jobs.view(&id) else {
            bail!("The check ended before it reported.");
        };
        for progress in &view.targets {
            let key = progress.target.id();
            let name = names.get(&key).cloned().unwrap_or_else(|| key.clone());
            if progress.phase == TargetPhase::Waiting && waiting.insert(key.clone()) {
                if let Some(note) = &progress.note {
                    println!("  {} {name}: {note}", style("…").dim());
                }
            }
            let seen = printed.entry(key).or_default();
            for step in progress.steps.iter().skip(*seen) {
                println!("{}", step_line(&name, step));
            }
            *seen = progress.steps.len();
        }
        if view.done {
            break view;
        }
        tokio::select! {
            _ = &mut interrupted, if !stopping => {
                stopping = true;
                jobs.cancel(&id);
                if interactive {
                    println!("Stopped.");
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
    };

    let failed = print_summary(&view, &names);
    if failed > 0 {
        bail!(
            "{failed} of {} {} failed.",
            view.targets.len(),
            if view.targets.len() == 1 {
                "check"
            } else {
                "checks"
            }
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_id_that_names_nothing_is_refused() {
        let error = chosen_targets(&["bogus/x".to_string()], &[]).unwrap_err();
        assert!(error.to_string().contains("biorouter models status"));
        let targets =
            chosen_targets(&["openai".to_string(), "speech/base.en".to_string()], &[]).unwrap();
        assert_eq!(targets[0], CheckTarget::chat("openai", None));
        assert_eq!(targets[1], CheckTarget::speech("base.en"));
    }

    /// `biorouter models setup` saves first and checks after: a key the provider refused (or
    /// a prompt the person left) runs no check, and a saved key is checked for that provider
    /// alone, without `--yes`, so a non-default address still asks before a key is sent.
    #[tokio::test]
    async fn setup_checks_only_after_a_save_and_never_says_yes_for_the_person() {
        use std::sync::{Arc, Mutex};
        let ran: Arc<Mutex<Vec<String>>> = Arc::default();

        let log = Arc::clone(&ran);
        let checked = Arc::clone(&ran);
        let refused = set_up_then_check(
            "openai".to_string(),
            move |provider| async move {
                log.lock().unwrap().push(format!("configure {provider}"));
                anyhow::bail!("OpenAI did not accept this key.")
            },
            move |named, yes| async move {
                checked
                    .lock()
                    .unwrap()
                    .push(format!("check {named:?} {yes}"));
                Ok(())
            },
        )
        .await;
        assert_eq!(
            refused.unwrap_err().to_string(),
            "OpenAI did not accept this key."
        );
        assert_eq!(*ran.lock().unwrap(), ["configure openai"]);

        ran.lock().unwrap().clear();
        let log = Arc::clone(&ran);
        let checked = Arc::clone(&ran);
        set_up_then_check(
            "versa_azure".to_string(),
            move |provider| async move {
                log.lock().unwrap().push(format!("configure {provider}"));
                Ok(())
            },
            move |named, yes| async move {
                checked
                    .lock()
                    .unwrap()
                    .push(format!("check {named:?} {yes}"));
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(
            *ran.lock().unwrap(),
            ["configure versa_azure", "check [\"versa_azure\"] false"]
        );
    }

    #[test]
    fn nothing_set_up_is_said() {
        let error = chosen_targets(&[], &[]).unwrap_err();
        assert!(error.to_string().starts_with("Nothing to check"));
    }
}
