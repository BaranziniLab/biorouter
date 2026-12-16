//! Who dry-runs a plot before its page is made (generic-plot.md 9.3).
//!
//! A plot's script is the model's own JavaScript. Before the page is made, the plot kit runs it with no page at
//! the chat's two widths, and the answer says what was drawn and what went wrong: the receipt the model reads,
//! and the marks a look is judged against. That run happens in a worker process of the user's own binary
//! (`biorouter::figure_worker`), never in the daemon: Boa has no memory limit, and a busy loop would hold a
//! daemon thread. This crate does not link Boa, so the binary installs the runner once, at start.
//!
//! With no runner installed (this crate used as a library, or a test that asks for none), a plot is still drawn:
//! its page says what was drawn, and a look is judged as a custom figure's is.

use std::sync::{Arc, OnceLock};

use serde::Deserialize;
use serde_json::{json, Value};

/// A dry run: the call's `data` as JSON text in, the worker's answer as JSON text out, or the sentence the model
/// is told when the script was stopped (it ran too long or used too much memory). `None` when the run could not
/// start at all (the worker binary is gone after an update): the plot is then drawn as with no runner.
pub type Runner = dyn Fn(&str) -> Option<Result<String, String>> + Send + Sync;

static RUNNER: OnceLock<Arc<Runner>> = OnceLock::new();

tokio::task_local! {
    /// A runner for one task, in place of the process's own: tests draw with a fixed answer, or with none.
    static SCOPED: Option<Arc<Runner>>;
}

/// Install the process's runner. The first install wins, as the binary makes it at start; a later one is
/// ignored and answers `false`.
pub fn install(runner: Arc<Runner>) -> bool {
    RUNNER.set(runner).is_ok()
}

/// Run `fut` with `runner` in place of the installed one, or with no runner at all.
pub async fn scoped<F: std::future::Future>(runner: Option<Arc<Runner>>, fut: F) -> F::Output {
    SCOPED.scope(runner, fut).await
}

fn current() -> Option<Arc<Runner>> {
    SCOPED
        .try_with(Option::clone)
        .unwrap_or_else(|_| RUNNER.get().cloned())
}

/// The mark types a plot draws, which name its look entries (`plot.bar`). Any other main is read as `point`.
const MAINS: [&str; 6] = ["point", "bar", "line", "area", "cell", "box"];

/// The longest receipt passed on. The kit's own are a few hundred characters; the rest is the model's own
/// words echoed back, which it does not need twice.
const MAX_RECEIPT: usize = 4_000;

/// What the worker answers, read as untrusted text: every field is checked before it is used.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// Whether anything was drawn at the wider width. A call that drew nothing is refused with its receipt.
    pub drawn: bool,
    /// "Drawn: ..." with the problems after it, or "This figure could not be drawn. ...".
    pub receipt: String,
    /// The mark type of the first plot's first layer with a body.
    pub main: String,
    /// The look's mark list: `{<type>: [{name, group, rank, v}]}`.
    pub marks: Value,
}

impl Answer {
    /// What the page is given beside the call's data, and what a look is judged against.
    pub fn seen(&self) -> Value {
        json!({ "main": self.main, "marks": self.marks })
    }

    fn read(text: &str) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default)]
            drawn: bool,
            receipt: String,
            #[serde(default)]
            main: Option<String>,
            #[serde(default)]
            marks: Option<Value>,
        }
        let raw: Raw = serde_json::from_str(text).map_err(|_| STOPPED.to_owned())?;
        let main = raw
            .main
            .filter(|main| MAINS.contains(&main.as_str()))
            .unwrap_or_else(|| "point".to_owned());
        let marks = match raw.marks {
            Some(Value::Object(types)) => Value::Object(
                types
                    .into_iter()
                    .filter(|(_, items)| items.is_array())
                    .collect(),
            ),
            _ => json!({}),
        };
        let receipt = if raw.receipt.chars().count() > MAX_RECEIPT {
            let cut: String = raw.receipt.chars().take(MAX_RECEIPT).collect();
            format!("{cut} ...")
        } else {
            raw.receipt
        };
        Ok(Self {
            drawn: raw.drawn && !receipt.starts_with(NOT_DRAWN),
            receipt,
            main,
            marks,
        })
    }
}

/// How a receipt opens when the script failed.
pub const NOT_DRAWN: &str = "This figure could not be drawn.";

/// What the model is told when the worker answered nothing it could read.
pub const STOPPED: &str =
    "The figure check stopped before it finished; nothing was drawn. Try again, and if it \
                           stops again, make the script smaller.";

/// The dry run of one call's data, or `None` with no runner. An `Err` is the sentence a stopped run is told.
pub async fn dry(data: &Value) -> Option<Result<Answer, String>> {
    let runner = current()?;
    let text = data.to_string();
    let ran = tokio::task::spawn_blocking(move || runner(&text)).await;
    match ran {
        Ok(None) => None,
        Ok(Some(Ok(answer))) => Some(Answer::read(&answer)),
        Ok(Some(Err(sentence))) => Some(Err(sentence)),
        Err(_) => Some(Err(STOPPED.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_read_as_untrusted_text() {
        let read = Answer::read(
            &json!({"drawn": true, "receipt": "Drawn: 2 bars.", "main": "pie", "marks": {"bar": [], "x": 3}})
                .to_string(),
        )
        .unwrap();
        assert_eq!(read.main, "point");
        assert_eq!(read.marks, json!({"bar": []}));
        assert!(read.drawn);

        let failed = Answer::read(
            &json!({"drawn": true, "receipt": "This figure could not be drawn. No layer."})
                .to_string(),
        )
        .unwrap();
        assert!(!failed.drawn, "a failed receipt never counts as drawn");

        let long = "x".repeat(MAX_RECEIPT + 10);
        let cut = Answer::read(&json!({"drawn": true, "receipt": long}).to_string()).unwrap();
        assert_eq!(cut.receipt.chars().count(), MAX_RECEIPT + 4);

        assert_eq!(Answer::read("not json"), Err(STOPPED.to_owned()));
    }

    #[tokio::test]
    async fn a_scoped_runner_replaces_the_installed_one() {
        let fixed: Arc<Runner> =
            Arc::new(|_| Some(Ok(r#"{"drawn": true, "receipt": "Drawn: 1 point."}"#.into())));
        let ran = scoped(Some(fixed), dry(&json!({}))).await;
        assert_eq!(ran.unwrap().unwrap().receipt, "Drawn: 1 point.");
        assert!(scoped(None, dry(&json!({}))).await.is_none());
        let refused: Arc<Runner> = Arc::new(|_| Some(Err("stopped".into())));
        assert_eq!(
            scoped(Some(refused), dry(&json!({}))).await.unwrap(),
            Err("stopped".into())
        );
        let gone: Arc<Runner> = Arc::new(|_| None);
        assert!(scoped(Some(gone), dry(&json!({}))).await.is_none());
    }
}
