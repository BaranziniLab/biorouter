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
//!
//! A Vega-Lite or Vega spec is dry-run the same way by the worker's `vega` role ([`run_vega`]): compiled, parsed
//! and run in a headless view, its scenegraph read back as a [`VegaAnswer`]. The worker loads the three scripts
//! below around the vendored libraries (`figure_libraries`).

use std::sync::{Arc, OnceLock};

use base64::{engine::general_purpose::STANDARD, Engine};
use image::{codecs::png::PngDecoder, ImageDecoder};
use serde::{Deserialize, Serialize};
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
        let receipt = cut(&raw.receipt, MAX_RECEIPT);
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
    match ran(runner, data.to_string()).await? {
        Ok(answer) => Some(Answer::read(&answer)),
        Err(sentence) => Some(Err(sentence)),
    }
}

/// `runner` on `text` off the async threads: `None` when it could not start, `Err` the sentence a stopped run is
/// told.
async fn ran(runner: Arc<Runner>, text: String) -> Option<Result<String, String>> {
    match tokio::task::spawn_blocking(move || runner(&text)).await {
        Ok(ran) => ran,
        Err(_) => Some(Err(STOPPED.to_owned())),
    }
}

/// What the worker's `vega` role loads before the libraries: what Boa lacks (a console that keeps nothing,
/// `performance.now`, timers the host runs, `structuredClone`, `String.prototype.substr`, `escape`).
pub const VEGA_SHIMS: &str = include_str!("figure/vega/shims.js");
/// ... a small software canvas, for the label transform only.
pub const VEGA_CANVAS_SHIM: &str = include_str!("figure/vega/canvas-shim.js");
/// ... and after them, the dry run: a function of the font width table returning `{start(spec), take()}`.
pub const VEGA_DRY: &str = include_str!("figure/vega/dry.js");

static VEGA_RUNNER: OnceLock<Arc<Runner>> = OnceLock::new();

tokio::task_local! {
    /// A spec runner for one task, in place of the process's own.
    static VEGA_SCOPED: Option<Arc<Runner>>;
}

/// Install the process's spec runner: the spec as JSON text in, the worker's answer out. The first install wins.
pub fn install_vega(runner: Arc<Runner>) -> bool {
    VEGA_RUNNER.set(runner).is_ok()
}

/// Run `fut` with `runner` in place of the installed spec runner, or with none.
pub async fn scoped_vega<F: std::future::Future>(runner: Option<Arc<Runner>>, fut: F) -> F::Output {
    VEGA_SCOPED.scope(runner, fut).await
}

/// The most problems passed on, and the longest message of one.
const PROBLEMS_UP_TO: usize = 20;
const MAX_MESSAGE: usize = 300;
/// The most words `seen` passes on a list, and the longest of one.
const SEEN_UP_TO: usize = 500;
const MAX_WORD: usize = 200;

const MAX_PREVIEW_BYTES: usize = 384 * 1024;
const MAX_PREVIEW_BASE64: usize = MAX_PREVIEW_BYTES / 3 * 4;
const MAX_PREVIEW_WIDTH: u32 = 900;
const MAX_PREVIEW_HEIGHT: u32 = 800;

/// One thing the dry run of a spec found: an `error` means nothing was drawn, a `check` is worth a look, a
/// `fixed` was put right.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub level: String,
    /// The step that found it: `read`, `compile`, `parse`, `view`, `run`, or `vega` for what Vega reported.
    pub kind: String,
    /// Where in the spec, when known; empty otherwise.
    pub path: String,
    pub message: String,
}

/// What the `vega` role answers for a spec, read as untrusted text: every field is checked before it is used.
#[derive(Debug, Clone, PartialEq)]
pub struct VegaAnswer {
    /// Whether no error was found and a mark drew at least one item.
    pub drawn: bool,
    /// One plain line: "Drawn in 400 by 300 px: 24 symbols; 2 axes, 1 title." or "This figure could not be drawn. ...".
    pub receipt: String,
    pub problems: Vec<Problem>,
    /// The box of each visible item per mark type and role (`symbol`, `text:axis-label`), `[x1, y1, x2, y2]` with
    /// a text's words last.
    pub marks: Value,
    /// Items per mark type and role, visible or not.
    pub counts: Value,
    /// `{texts, titles}`: the words the figure shows, and which of them are axis, legend and figure titles.
    pub seen: Value,
    /// An opt-in, validated, static PNG as standard base64.
    pub preview_png: Option<String>,
}

impl VegaAnswer {
    fn read(text: &str) -> Result<Self, String> {
        Self::read_with_preview(text, false)
    }

    fn read_with_preview(text: &str, include_preview: bool) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default)]
            drawn: bool,
            receipt: String,
            #[serde(default)]
            problems: Vec<Value>,
            #[serde(default)]
            marks: Option<Value>,
            #[serde(default)]
            counts: Option<Value>,
            #[serde(default)]
            seen: Option<Value>,
            #[serde(default)]
            preview_png: Option<Value>,
        }
        let raw: Raw = serde_json::from_str(text).map_err(|_| STOPPED.to_owned())?;
        let receipt = cut(&raw.receipt, MAX_RECEIPT);
        let word = |value: &Value| value.as_str().map(|text| cut(text, MAX_WORD));
        let problems = raw
            .problems
            .iter()
            .filter_map(|problem| {
                let field = |name: &str| problem.get(name).and_then(Value::as_str);
                let level =
                    field("level").filter(|level| ["error", "fixed", "check"].contains(level))?;
                Some(Problem {
                    level: level.to_owned(),
                    kind: cut(field("kind").unwrap_or(""), 20),
                    path: cut(field("path").unwrap_or(""), MAX_WORD),
                    message: cut(field("message")?, MAX_MESSAGE),
                })
            })
            .take(PROBLEMS_UP_TO)
            .collect();
        let marks = match raw.marks {
            Some(Value::Object(types)) => Value::Object(
                types
                    .into_iter()
                    .filter(|(_, items)| items.is_array())
                    .collect(),
            ),
            _ => json!({}),
        };
        let counts = match raw.counts {
            Some(Value::Object(types)) => Value::Object(
                types
                    .into_iter()
                    .filter(|(_, count)| count.is_u64())
                    .collect(),
            ),
            _ => json!({}),
        };
        let list = |name: &str| -> Vec<String> {
            raw.seen
                .as_ref()
                .and_then(|seen| seen.get(name))
                .and_then(Value::as_array)
                .map(|words| words.iter().filter_map(word).take(SEEN_UP_TO).collect())
                .unwrap_or_default()
        };
        let seen = json!({ "texts": list("texts"), "titles": list("titles") });
        let drawn = raw.drawn && !receipt.starts_with(NOT_DRAWN);
        let preview_png = match raw.preview_png {
            Some(Value::String(encoded)) if include_preview && drawn && valid_preview(&encoded) => {
                Some(encoded)
            }
            _ => None,
        };
        Ok(Self {
            drawn,
            receipt,
            problems,
            marks,
            counts,
            seen,
            preview_png,
        })
    }
}

fn valid_preview(encoded: &str) -> bool {
    if encoded.len() > MAX_PREVIEW_BASE64 {
        return false;
    }
    let Ok(bytes) = STANDARD.decode(encoded) else {
        return false;
    };
    if bytes.len() > MAX_PREVIEW_BYTES || !static_png(&bytes) {
        return false;
    }
    let mut limits = image::io::Limits::default();
    limits.max_image_width = Some(MAX_PREVIEW_WIDTH);
    limits.max_image_height = Some(MAX_PREVIEW_HEIGHT);
    limits.max_alloc = Some(8 * 1024 * 1024);
    let Ok(decoder) = PngDecoder::with_limits(bytes.as_slice(), limits) else {
        return false;
    };
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 {
        return false;
    }
    // The dimension limits bound the decoded buffer even for 16-bit RGBA.
    let mut pixels = vec![0; decoder.total_bytes() as usize];
    decoder.read_image(&mut pixels).is_ok()
}

fn static_png(bytes: &[u8]) -> bool {
    let Some(mut chunks) = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n") else {
        return false;
    };
    if !chunks.starts_with(b"\0\0\0\rIHDR") {
        return false;
    }
    chunks = match chunks.get(25..) {
        Some(rest) => rest,
        None => return false,
    };
    let mut image_data = false;
    while let Some(header) = chunks.get(..8) {
        let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let Some(next) = length.checked_add(12).and_then(|end| chunks.get(end..)) else {
            return false;
        };
        match &header[4..8] {
            b"IDAT" => image_data = true,
            b"IEND" => return image_data && chunks == b"\0\0\0\0IEND\xaeB`\x82",
            // The preview producer emits a static image without metadata.
            b"PLTE" | b"tRNS" if !image_data => {}
            _ => return false,
        }
        chunks = next;
    }
    false
}

/// `text` cut to `most` characters, marked when cut.
fn cut(text: &str, most: usize) -> String {
    if text.chars().count() > most {
        let kept: String = text.chars().take(most).collect();
        format!("{kept} ...")
    } else {
        text.to_owned()
    }
}

/// The dry run of a Vega-Lite or Vega spec, or `None` with no runner. An `Err` is the sentence a stopped run is
/// told.
pub async fn run_vega(spec: &Value) -> Option<Result<VegaAnswer, String>> {
    let runner = VEGA_SCOPED
        .try_with(Option::clone)
        .unwrap_or_else(|_| VEGA_RUNNER.get().cloned())?;
    match ran(runner, spec.to_string()).await? {
        Ok(answer) => Some(VegaAnswer::read(&answer)),
        Err(sentence) => Some(Err(sentence)),
    }
}

/// Run the same worker with a request for an inline plot preview.
pub async fn run_vega_preview(spec: &Value) -> Option<Result<VegaAnswer, String>> {
    let runner = VEGA_SCOPED
        .try_with(Option::clone)
        .unwrap_or_else(|_| VEGA_RUNNER.get().cloned())?;
    let request = json!({"biorouter_preview_v1": true, "spec": spec}).to_string();
    match ran(runner, request).await? {
        Ok(answer) => Some(
            tokio::task::spawn_blocking(move || VegaAnswer::read_with_preview(&answer, true))
                .await
                .unwrap_or_else(|_| Err(STOPPED.to_owned())),
        ),
        Err(sentence) => Some(Err(sentence)),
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

    #[test]
    fn a_vega_answer_is_read_as_untrusted_text() {
        let read = VegaAnswer::read(
            &json!({
                "drawn": true,
                "receipt": "Drawn in 10 by 10 px: 1 symbol.",
                "problems": [
                    {"level": "check", "kind": "vega", "message": "m".repeat(MAX_MESSAGE + 5)},
                    {"level": "panic", "kind": "vega", "message": "an unknown level"},
                    {"level": "error", "kind": "parse"},
                    "not a problem"
                ],
                "marks": {"symbol": [[0, 0, 1, 1]], "text": "not a list"},
                "counts": {"symbol": 1, "text": -1, "rect": "2"},
                "seen": {"texts": ["a", 3, "w".repeat(MAX_WORD + 1)], "titles": "not a list"},
                "extra": true
            })
            .to_string(),
        )
        .unwrap();
        assert!(read.drawn);
        assert_eq!(read.problems.len(), 1, "{:?}", read.problems);
        assert_eq!(read.problems[0].path, "");
        assert_eq!(read.problems[0].message.chars().count(), MAX_MESSAGE + 4);
        assert_eq!(read.marks, json!({"symbol": [[0, 0, 1, 1]]}));
        assert_eq!(read.counts, json!({"symbol": 1}));
        assert_eq!(read.seen["texts"].as_array().unwrap().len(), 2);
        assert_eq!(read.seen["titles"], json!([]));

        let failed = VegaAnswer::read(
            &json!({"drawn": true, "receipt": format!("{NOT_DRAWN} Vega reported: no data.")})
                .to_string(),
        )
        .unwrap();
        assert!(!failed.drawn, "a failed receipt never counts as drawn");
        assert_eq!(VegaAnswer::read("[]"), Err(STOPPED.to_owned()));
    }

    fn test_png(width: u32, height: u32) -> Vec<u8> {
        use image::ImageEncoder;
        let mut bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut bytes)
            .write_image(
                &vec![0; (width * height) as usize],
                width,
                height,
                image::ColorType::L8,
            )
            .unwrap();
        bytes
    }

    #[test]
    fn vega_preview_drops_invalid_images_without_losing_the_receipt() {
        let png = test_png(2, 2);
        let mut trailing = png.clone();
        trailing.push(0);
        let mut damaged = png.clone();
        damaged[42] ^= 0xff;
        for preview in [
            json!("/tmp/figure.png"),
            json!({"path": "figure.png"}),
            json!("eA=="),
            json!(STANDARD.encode(&png[..24])),
            json!(STANDARD.encode(trailing)),
            json!(STANDARD.encode(damaged)),
            json!(STANDARD.encode(test_png(901, 1))),
            json!(STANDARD.encode(test_png(1, 801))),
            json!(STANDARD.encode(vec![0; MAX_PREVIEW_BYTES + 1])),
        ] {
            let answer = VegaAnswer::read_with_preview(
                &json!({"drawn": true, "receipt": "Drawn.", "preview_png": preview}).to_string(),
                true,
            )
            .unwrap();
            assert_eq!(answer.receipt, "Drawn.");
            assert!(answer.preview_png.is_none());
        }
        let failed = VegaAnswer::read_with_preview(
            &json!({
                "drawn": true,
                "receipt": NOT_DRAWN,
                "preview_png": STANDARD.encode(png)
            })
            .to_string(),
            true,
        )
        .unwrap();
        assert!(!failed.drawn);
        assert!(failed.preview_png.is_none());
    }

    #[tokio::test]
    async fn vega_preview_is_requested_only_on_the_opt_in_path() {
        let spec = json!({"mark": "point"});
        let preview = STANDARD.encode(test_png(900, 800));
        let runner: Arc<Runner> = Arc::new({
            let preview = preview.clone();
            let spec = spec.clone();
            move |input| {
                let input: Value = serde_json::from_str(input).unwrap();
                let receipt = if input == spec {
                    "legacy"
                } else {
                    assert_eq!(input, json!({"biorouter_preview_v1": true, "spec": spec}));
                    "preview"
                };
                Some(Ok(json!({
                    "drawn": true,
                    "receipt": receipt,
                    "preview_png": preview
                })
                .to_string()))
            }
        });
        let (legacy, opt_in) = scoped_vega(Some(runner), async {
            (run_vega(&spec).await, run_vega_preview(&spec).await)
        })
        .await;
        let legacy = legacy.unwrap().unwrap();
        assert_eq!(legacy.receipt, "legacy");
        assert!(legacy.preview_png.is_none());
        let opt_in = opt_in.unwrap().unwrap();
        assert_eq!(opt_in.receipt, "preview");
        assert_eq!(opt_in.preview_png.as_deref(), Some(preview.as_str()));
        assert!(scoped_vega(None, run_vega_preview(&spec)).await.is_none());
    }

    /// The dry run's own failure receipt opens with the sentence this crate reads as not drawn.
    #[test]
    fn the_vega_dry_run_opens_a_failed_receipt_as_this_crate_reads_it() {
        assert!(VEGA_DRY.contains(&format!("const NOT_DRAWN = '{NOT_DRAWN}';")));
    }

    #[tokio::test]
    async fn a_scoped_vega_runner_replaces_the_installed_one() {
        let fixed: Arc<Runner> = Arc::new(|_| {
            Some(Ok(
                r#"{"drawn": true, "receipt": "Drawn in 1 by 1 px: 1 rect."}"#.into(),
            ))
        });
        let ran = scoped_vega(Some(fixed), run_vega(&json!({}))).await;
        assert_eq!(ran.unwrap().unwrap().receipt, "Drawn in 1 by 1 px: 1 rect.");
        assert!(scoped_vega(None, run_vega(&json!({}))).await.is_none());
        // The plot's scoped runner is not the spec's.
        let plot: Arc<Runner> = Arc::new(|_| Some(Err("plot".into())));
        assert!(scoped(Some(plot), scoped_vega(None, run_vega(&json!({}))))
            .await
            .is_none());
    }
}
