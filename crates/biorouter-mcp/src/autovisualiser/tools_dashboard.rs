// Dashboard: compose several figures into a single, documented report artifact.
//
// Why this exists: every other tool returns one figure as one `ui://` resource.
// When an analysis produces six of them the user has to open six artifacts to
// see one story. `render_dashboard` renders the same figures — through the very
// same tools, unchanged — into one scrollable report with a title, contents,
// section prose, and a numbered caption under each figure.
//
// How the panels get in there: each figure is rendered in *fragment mode*
// (see `common::render_fragment`), which leaves a placeholder where the figure's
// libraries would be inlined and reports which libraries it wanted. The report
// stores each library's source exactly once and its own JS splices the sources
// back into each panel's `srcdoc`. Without this, a report containing a Mermaid
// diagram plus two D3 charts would carry ~4 MB of duplicated library code.

/// How wide a panel sits in the report grid.
const WIDTH_FULL: &str = "full";
const WIDTH_HALF: &str = "half";

/// Guard rails. Generous — a report beyond this is unreadable anyway.
const MAX_PANELS: usize = 24;
const MAX_RECEIPT_FAILURES: usize = 8;
const MAX_PROSE_LEN: usize = 8_000;

/// One `render_figure` call: which figure to draw in this panel, and with what.
///
/// Write it as `{"tool": "render_figure", "params": {"kind": …, "data": …}}`.
// ⚠ Everything below this line is a `//` comment on purpose: this doc comment
// ships to the model inside `render_dashboard`'s advertised schema, and the
// shapes recorded here are BACK-COMPAT, not recommendations. Naming a retired
// tool in the advertised schema is the very thing #142/#150 are about — a model
// that copies `render_volcano` out of a schema has been handed a tool it cannot
// call. The deserializer below still accepts all of them:
//
//   `{"tool": "render_figure", "params": {"kind": "volcano", "data": {…}}}`  ← canonical
//   `{"tool": "render_figure", "kind": "volcano", "data": {…}}`   ← flattened
//   `{"kind": "volcano", "data": {…}}`      ← `kind` alone; no `tool` key at all
//   `{"type": "volcano", "params": {…}}`    ← the kind under another name
//   `{"tool": "render_volcano", "params": {…}}`  ← the retired per-kind tool name
//   `{"tool": "render_volcano", "data": {…}}`    ← bare tool args, no `params`
//
// The last four resolve to the per-kind tool DIRECTLY (`normalize_tool_name`
// turns `volcano` into `render_volcano`), so they never reach the
// `render_figure` unwrap in `call_figure_tool` and their `params` are that
// tool's own arguments, not `{kind, data}`. That is why the two doc comments
// below describe only the canonical shape: a field doc that tried to describe
// both would contradict itself, which is exactly what it used to do.
#[derive(Debug, Serialize, rmcp::schemars::JsonSchema)]
pub struct DashboardFigure {
    /// `render_figure` — the one tool that draws a figure.
    pub tool: String,
    /// A legacy figure kind and its payload as data. Call describe_figure for that kind's schema.
    pub params: Value,
}

impl<'de> Deserialize<'de> for DashboardFigure {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error as DeError;

        // Some models stringify nested tool-call arguments; accept that too.
        let value = match Value::deserialize(d)? {
            Value::String(s) => common::open_json_text("figure", &s).map_err(D::Error::custom)?,
            other => other,
        };

        let mut map = match value {
            Value::Object(map) => map,
            _ => return Err(D::Error::custom("`figure` must be a JSON object")),
        };

        let tool = ["tool", "type", "name", "kind"]
            .iter()
            .find_map(|key| map.remove(*key))
            .ok_or_else(|| {
                D::Error::custom("`figure` needs a `tool` naming the visualization to render")
            })?;
        let tool = match tool {
            Value::String(s) => s,
            other => return Err(D::Error::custom(format!("`figure.tool` must be a string, got {other}"))),
        };

        // An explicit `params`/`arguments` wins; otherwise whatever else is on
        // the object *is* the tool's arguments.
        let params = ["params", "arguments", "args", "input"]
            .iter()
            .find_map(|key| map.remove(*key));
        let params = match (params.map(de_stringified), map.remove("look")) {
            // A look written beside `params` is still this figure's.
            (Some(Value::Object(mut params)), Some(look)) => {
                params.entry("look").or_insert(look);
                Value::Object(params)
            }
            (Some(params), _) => params,
            (None, look) => {
                map.extend(look.map(|look| ("look".to_owned(), look)));
                Value::Object(map)
            }
        };

        Ok(DashboardFigure { tool, params })
    }
}

/// One figure in the report, with the prose that explains it.
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct DashboardPanel {
    /// Short heading for this figure, shown above it. Strongly recommended.
    #[serde(default)]
    pub title: Option<String>,
    /// One or two sentences saying what the figure shows and what to look at.
    /// Supports `**bold**`, `*italic*`, `` `code` ``. Citations stay plain text.
    #[serde(default)]
    pub caption: Option<String>,
    /// Longer methods / interpretation text, shown in a collapsed "Notes &
    /// methods" disclosure under the figure.
    #[serde(default)]
    pub notes: Option<String>,
    /// `full` (default, one figure per row) or `half` (two side by side).
    #[serde(default)]
    pub width: Option<String>,
    /// Fixed panel height in CSS px. Omit to let the figure size itself.
    #[serde(default)]
    pub height: Option<u32>,
    /// The visualization to render here.
    pub figure: DashboardFigure,
    /// A look written beside the figure and not in it.
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    look: Option<Value>,
}

/// A titled group of panels.
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct DashboardSection {
    /// Section heading, e.g. "Quality control".
    #[serde(default)]
    pub title: Option<String>,
    /// Prose introducing the section. Blank lines separate paragraphs; lines
    /// starting with `- ` become bullets.
    #[serde(default)]
    pub description: Option<String>,
    /// The figures in this section.
    #[serde(default)]
    pub panels: Vec<DashboardPanel>,
}

/// Report color theme. `Auto` (default) follows the desktop app's light/dark
/// setting so the report matches the rest of the UI (and stays identical in the
/// side-panel preview and the expanded view); `Light`/`Dark` force a look
/// regardless of the host — set one when the user asks for a specific background.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DashboardTheme {
    #[default]
    Auto,
    Light,
    Dark,
}

impl DashboardTheme {
    /// The value to bake into `window.__BR_VIZ_THEME__`, or `None` to follow the host.
    fn forced(self) -> Option<&'static str> {
        match self {
            DashboardTheme::Auto => None,
            DashboardTheme::Light => Some("light"),
            DashboardTheme::Dark => Some("dark"),
        }
    }
}

/// Bake a locked theme into an assembled report: `window.__BR_VIZ_THEME__` runs
/// before the report's `{{FIGURE}}` (right after `<head>`), so the figure runtime
/// honours it and the report propagates it down to every panel.
fn inject_forced_theme(html: String, theme: &str) -> String {
    let tag = format!("<script>window.__BR_VIZ_THEME__=\"{theme}\";</script>");
    match html.split_once("<head>") {
        Some((before, after)) => {
            let mut out = String::with_capacity(html.len() + tag.len());
            out.push_str(before);
            out.push_str("<head>");
            out.push_str(&tag);
            out.push_str(after);
            out
        }
        None => format!("{tag}{html}"),
    }
}

/// Parameters for `render_dashboard`.
#[derive(Debug, Serialize, rmcp::schemars::JsonSchema)]
pub struct RenderDashboardParams {
    /// Only to change a report already in this chat: its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The report's title, e.g. "Gene Expression: Tumor vs Normal".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// Optional one-line standfirst under the title.
    #[serde(default)]
    pub subtitle: Option<String>,
    /// Opening prose: what this report covers and the headline findings.
    /// Blank lines separate paragraphs; lines starting with `- ` become bullets.
    #[serde(default)]
    pub summary: Option<String>,
    /// Grouped figures. Use this when the report has distinct parts.
    #[serde(default)]
    pub sections: Option<Vec<DashboardSection>>,
    /// Shorthand for a single unnamed section. Use `sections` or `panels`, not both.
    #[serde(default)]
    pub panels: Option<Vec<DashboardPanel>>,
    /// Closing prose: caveats, data provenance, next steps.
    #[serde(default)]
    pub footer: Option<String>,
    /// Report color theme: `auto` (default, follows the app's light/dark setting),
    /// `light`, or `dark`. Set `light` or `dark` when the user asks for a specific
    /// background; leave it `auto` to match whatever theme the app is in.
    #[serde(default)]
    pub theme: DashboardTheme,
    /// A look at the top applies to every panel; a panel's own look wins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "serde_json::Map<String, Value>")]
    pub look: Option<Value>,
    /// What the report with this `id` already was.
    #[serde(skip)]
    earlier: EarlierReport,
}

/// The report an `id` names, where the caller has found it (see [`FIGURE_SOURCE`]).
#[derive(Debug, Default)]
struct EarlierReport {
    look: Option<Value>,
    /// Each figure's tool and look, in order.
    figures: Vec<(String, Option<Value>)>,
    /// The figures drawn are the earlier ones: only looks or words were sent.
    redrawn: bool,
    /// Looks sent by figure number, as the report prints it: `{"2": {"look": {…}}}`.
    changes: std::collections::BTreeMap<usize, Value>,
}

/// The argument that carries what a figure already is: `{kind, data, look}`, the `source` this server put
/// in the earlier result's `_meta`. The agent adds it when a call names an `id` of its own chat; a model
/// is never shown it.
pub const FIGURE_SOURCE: &str = "stored";

/// A source larger than this is not kept: it would travel and be saved with every copy of the result.
const MAX_FIGURE_SOURCE: usize = 512 * 1024;

/// What `_meta` keeps of a figure, so that a later look can be applied without its data being sent again.
fn figure_source(kind: &str, data: Value, look: Option<Value>) -> Option<Value> {
    let mut source = json!({ "kind": kind, "data": data });
    if let Some(look) = look {
        source["look"] = look;
    }
    (source.to_string().len() <= MAX_FIGURE_SOURCE).then_some(source)
}

// Only the authenticated source of this figure can supply rows. Keep the
// merged compact input as the next source so edits compose across turns.
fn revise_table(mut changes: Value, stored: &mut Value) -> Result<Value, ErrorData> {
    let Some(patch) = changes.as_object_mut() else {
        return Err(invalid("Send the revised chart as an object."));
    };
    if patch.remove("reuse") != Some(Value::Bool(true))
        || patch.is_empty()
        || patch.contains_key("rows")
        || patch.contains_key("fields")
    {
        return Err(invalid("Use reuse:true only to edit a compact chart without changing fields or rows. Otherwise send a complete spec."));
    }
    let Some(previous) = stored.get_mut("data").filter(|d| d.get("layers").is_some()) else {
        return Err(invalid("No compact table is stored for this figure. Send the complete spec."));
    };
    let mut chart = previous.take();
    if let Some(fields) = chart.as_object_mut() {
        fields.append(patch);
    }
    Ok(chart)
}

/// Looks by figure number, from `{"2": {"look": {…}}}` in place of the list of panels.
fn panel_changes(
    panels: serde_json::Map<String, Value>,
) -> Result<std::collections::BTreeMap<usize, Value>, String> {
    let mut changes = std::collections::BTreeMap::new();
    for (name, panel) in panels {
        let number = panel_number(&name)
            .ok_or_else(|| format!("`panels` names a figure by its number, not {name:?}"))?;
        let look = match panel {
            Value::Object(mut panel) if panel.len() == 1 => panel.remove("look"),
            _ => None,
        };
        let look = look.ok_or_else(|| {
            format!(
                "for figure {number}, send {{\"look\": {{…}}}} and nothing else; to change its data or \
                 words, send the whole report"
            )
        })?;
        if changes.insert(number, look).is_some() {
            return Err(format!("`panels` names figure {number} twice"));
        }
    }
    Ok(changes)
}

/// `2`, `panel 2` or `Figure 2`, and nothing that only has a number in it: `-1` and `x1` name no figure.
fn panel_number(name: &str) -> Option<usize> {
    let name = name.trim().to_lowercase();
    let number = ["panel", "figure"]
        .iter()
        .find_map(|word| name.strip_prefix(word))
        .map_or(name.as_str(), |rest| rest.trim_start_matches([' ', '-', '_']));
    let digits = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    digits
        .then(|| number.parse().ok())
        .flatten()
        .filter(|number| *number > 0)
}

/// The exact shape, deserialized once [`normalize_dashboard_args`] has coaxed the
/// model's arguments into it.
#[derive(Deserialize)]
struct RenderDashboardParamsRaw {
    #[serde(default)]
    id: Option<Value>,
    title: String,
    #[serde(default)]
    subtitle: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    sections: Option<Vec<DashboardSection>>,
    #[serde(default)]
    panels: Option<Vec<DashboardPanel>>,
    #[serde(default)]
    footer: Option<String>,
    #[serde(default)]
    theme: DashboardTheme,
    #[serde(default)]
    look: Option<Value>,
}

/// Parse a value that may have arrived as a JSON string instead of JSON.
fn de_stringified(value: Value) -> Value {
    match value {
        Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::String(s)),
        other => other,
    }
}

/// Reshape the arguments a model actually sends into the documented shape.
///
/// Every *other* Auto Visualiser tool takes a single `data` argument, so models
/// generalise and wrap the whole report in one — observed with GPT-5.5, which
/// sent `{"data": {"title": …, "sections": […]}}` and then retried identically
/// after the rejection. Some models also stringify nested arguments. Rejecting
/// either costs the user a wasted turn for no reason, so accept both.
fn normalize_dashboard_args(value: Value) -> Value {
    let mut value = de_stringified(value);

    // Unwrap a `data` (or `dashboard`/`report`) envelope that carries the report.
    if let Value::Object(map) = &value {
        if !map.contains_key("title") {
            if let Some(inner) = ["data", "dashboard", "report"]
                .iter()
                .find_map(|key| map.get(*key))
            {
                if let Value::Object(mut unwrapped) = de_stringified(inner.clone()) {
                    // An id or a look written beside the envelope is still the report's.
                    for key in ["id", "look"] {
                        if let Some(beside) = map.get(key) {
                            unwrapped.entry(key).or_insert_with(|| beside.clone());
                        }
                    }
                    // The caller puts what the report already is beside the envelope, never in it.
                    unwrapped.shift_remove(FIGURE_SOURCE);
                    if let Some(stored) = map.get(FIGURE_SOURCE) {
                        unwrapped.insert(FIGURE_SOURCE.to_owned(), stored.clone());
                    }
                    value = Value::Object(unwrapped);
                }
            }
        }
    }

    // `sections` / `panels` may themselves arrive stringified.
    if let Value::Object(map) = &mut value {
        for key in ["sections", "panels"] {
            if let Some(entry) = map.get_mut(key) {
                *entry = de_stringified(entry.clone());
            }
        }
    }
    value
}

/// The sentence for the first part of a report a model sent as JSON in a string that [`normalize_dashboard_args`]
/// could not open: the arguments, their envelope, or `sections` or `panels`.
fn unopened_text(value: &Value) -> Result<(), String> {
    let fields = match value {
        Value::String(text) => return common::open_json_text("arguments", text).map(drop),
        Value::Object(fields) => fields,
        _ => return Ok(()),
    };
    let envelope: &[&str] = if fields.contains_key("title") {
        &[]
    } else {
        &["data", "dashboard", "report"]
    };
    for key in envelope.iter().chain(&["sections", "panels"]) {
        if let Some(Value::String(text)) = fields.get(*key) {
            common::open_json_text(key, text)?;
        }
    }
    Ok(())
}

/// Take the earlier report out of a call's arguments. A call with no figures of its own is a change to that
/// report: its figures and the words the call does not give are then the earlier ones.
fn take_earlier(value: &mut Value) -> Result<EarlierReport, String> {
    let mut earlier = EarlierReport::default();
    let Value::Object(map) = value else {
        return Ok(earlier);
    };
    if let Some(Value::Object(panels)) = map.get("panels") {
        earlier.changes = panel_changes(panels.clone())?;
        map.remove("panels");
    }
    // A report kept by another version, or damaged since, may no longer read: then there is none here.
    let stored = map
        .remove(FIGURE_SOURCE)
        .filter(|stored| stored["kind"] == "dashboard" && stored["data"].is_object())
        .and_then(|stored| {
            let report = RenderDashboardParamsRaw::deserialize(&stored["data"]).ok()?;
            Some((stored, report))
        });
    map.retain(|_, given| !given.is_null());
    earlier.redrawn = !map.contains_key("panels") && !map.contains_key("sections");
    let Some((mut stored, report)) = stored else {
        let id = map.get("id").cloned().and_then(id_text);
        return match id.filter(|_| earlier.redrawn) {
            Some(id) => Err(format!(
                "No report {} in this chat; send the whole report.",
                figure_id(Some(&id))
            )),
            None => Ok(earlier),
        };
    };
    earlier.look = stored.get_mut("look").map(Value::take);
    let data = stored["data"].take();
    let sections = report.sections.into_iter().flatten();
    earlier.figures = sections
        .flat_map(|section| section.panels)
        .chain(report.panels.into_iter().flatten())
        .map(|panel| {
            FigureCall::of_panel(&panel).map_or_else(|_| Default::default(), |call| (call.tool, call.look))
        })
        .collect();
    if let Value::Object(data) = data {
        for (key, value) in data.into_iter().filter(|_| earlier.redrawn) {
            map.entry(key).or_insert(value);
        }
    }
    Ok(earlier)
}

impl<'de> Deserialize<'de> for RenderDashboardParams {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error as DeError;
        let mut value = normalize_dashboard_args(Value::deserialize(d)?);
        unopened_text(&value).map_err(DeError::custom)?;
        let earlier = take_earlier(&mut value).map_err(DeError::custom)?;
        let raw: RenderDashboardParamsRaw = serde_json::from_value(value).map_err(|e| {
            DeError::custom(format!(
                "{e}. `render_dashboard` takes the report directly \
                 (title, summary, sections/panels), not wrapped in a `data` argument."
            ))
        })?;
        Ok(RenderDashboardParams {
            id: raw.id.and_then(id_text),
            title: raw.title,
            subtitle: raw.subtitle,
            summary: raw.summary,
            sections: raw.sections,
            panels: raw.panels,
            footer: raw.footer,
            theme: raw.theme,
            look: raw.look,
            earlier,
        })
    }
}

/// Canonicalise a model-supplied tool name: `Volcano`, `volcano`,
/// `render-volcano` and `render_volcano` all mean the same tool.
fn normalize_tool_name(raw: &str) -> String {
    let base = raw
        .trim()
        .to_lowercase()
        .replace([' ', '-', '.'], "_")
        .replace("__", "_");
    match base.as_str() {
        // The one tool that isn't `render_*`.
        "chart" | "show_chart" | "render_chart" => "show_chart".to_string(),
        other if other.starts_with("render_") => other.to_string(),
        other => format!("render_{other}"),
    }
}

/// Lower case words joined by single hyphens, at most `max` characters: "Tumor
/// vs Normal" -> "tumor-vs-normal". Empty when nothing usable is left.
fn slug(text: &str, max: usize) -> String {
    let dashed: String = text
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let mut slug = dashed
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    slug.truncate(max);
    slug.truncate(slug.trim_end_matches('-').len());
    slug
}

/// Turn a report's title into the end of its address.
fn slugify(title: &str) -> String {
    let slug = slug(title, 60);
    if slug.is_empty() {
        "report".to_string()
    } else {
        slug
    }
}

/// An id as the model wrote it. A number is a fair id; anything else is none.
fn id_text(value: Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// The id a figure answers to. A later figure with the same id takes its place
/// in the chat, so a given id is kept (made safe first) and a missing or
/// unusable one is replaced by a new one. It is never an error.
fn figure_id(given: Option<&str>) -> String {
    // No i, l, o or u: the model copies these ids, and a person may read one out.
    const LETTERS: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
    let id = slug(given.unwrap_or_default(), 40);
    if !id.is_empty() {
        return id;
    }
    let random = uuid::Uuid::new_v4();
    let tail = random.as_bytes()[..6]
        .iter()
        .map(|byte| LETTERS[usize::from(byte % 32)] as char);
    "fig-".chars().chain(tail).collect()
}

/// The id that a call to `render_figure` or `render_dashboard` names, read as the call itself will read it.
/// The agent looks that figure up in its own chat before the call (see [`FIGURE_SOURCE`]).
pub fn named_figure(tool: &str, args: &serde_json::Map<String, Value>) -> Option<String> {
    let args = Value::Object(args.clone());
    let id = if tool == RENDER_FIGURE {
        render_figure_call(args, FigureVocabulary::RenderFigure)
            .ok()?
            .id?
    } else {
        id_text(normalize_dashboard_args(args).get_mut("id")?.take())?
    };
    Some(slug(&id, 40)).filter(|id| !id.is_empty())
}

pub fn requests_vega_lite(args: &serde_json::Map<String, Value>) -> bool {
    render_figure_call(Value::Object(args.clone()), FigureVocabulary::RenderFigure)
        .is_ok_and(|call| call.kind == Some(FigureKind::VegaLite))
}

/// The title and caption given with a figure's `data`, whatever the kind. A
/// subtitle is printed as the start of the caption, and what a chart's error bars
/// show as its end, unless those words or the ones `around` it say it already, or
/// its look hides every error bar (`hidden`, from [`look::Checked::hides`]).
fn figure_text(
    tool: &str,
    params: &Value,
    around: &[Option<&str>],
    hidden: &[String],
) -> common::FigureText {
    let parsed;
    let data = match params.get("data") {
        Some(Value::String(text)) => {
            parsed = serde_json::from_str(text).unwrap_or_default();
            &parsed
        }
        Some(data) => data,
        // The retired Mermaid call carries its source beside its title.
        None => params,
    };
    let words = |key: &str| {
        data.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    let caption = joined(words("subtitle"), words("caption"));
    let note = (tool == FigureKind::Chart.tool_name())
        .then(|| spread::note(data, &[around, &[words("caption")]].concat(), hidden))
        .flatten();
    common::FigureText {
        title: words("title").map(str::to_owned),
        caption: joined(caption.as_deref(), note.as_deref()),
    }
}

/// Two pieces of one caption, as sentences. The same words twice are said once.
fn joined(first: Option<&str>, then: Option<&str>) -> Option<String> {
    let (Some(first), Some(then)) = (first, then) else {
        return first.or(then).map(str::to_owned);
    };
    if first == then {
        return Some(first.to_owned());
    }
    let stop = if first.ends_with(['.', '!', '?', ':', ';', ',']) {
        ""
    } else {
        "."
    };
    Some(format!("{first}{stop} {then}"))
}

fn check_prose(value: &Option<String>, what: &str) -> Result<(), ErrorData> {
    if let Some(text) = value {
        if text.len() > MAX_PROSE_LEN {
            return Err(invalid(format!(
                "{what} is too long ({} chars, max {MAX_PROSE_LEN}). Summarize it.",
                text.len()
            )));
        }
    }
    Ok(())
}

/// Embed a library source in the report as an inert, readable text block.
///
/// The HTML tokenizer ends a `<script>` at the first `</script`, even in a
/// `text/plain` block, so a source containing that sequence is base64-encoded
/// instead. Our vendored libraries don't, but a future asset bump might.
fn asset_store_entry(key: &str, kind: &str, src: &str) -> String {
    if src.to_lowercase().contains("</script") {
        format!(
            "<script type=\"text/plain\" data-autovis-asset=\"{key}\" data-kind=\"{kind}\" data-b64=\"1\">{}</script>\n",
            STANDARD.encode(src.as_bytes())
        )
    } else {
        format!(
            "<script type=\"text/plain\" data-autovis-asset=\"{key}\" data-kind=\"{kind}\">{src}</script>\n"
        )
    }
}

/// One figure to draw: the tool that draws it, that tool's own arguments, and the look, taken off them.
struct FigureCall {
    tool: String,
    args: Value,
    look: Option<Value>,
}

impl FigureCall {
    /// `render_figure` is the ONLY figure tool a chat model is offered, so it
    /// is also the name it reaches for inside a dashboard panel — measured
    /// live on Versa, which sent `{"tool": "render_figure", "params":
    /// {"kind": …, "data": …}}` and was told the visualization did not exist
    /// (#142).
    //
    // Two callers write that name here: a dashboard panel, and
    // `render_standalone_figure` (Application Drafter's `ui_figure`, whose `tool`
    // argument a model also fills in). The declared `render_figure` does
    // NOT — it resolves its own `kind` and calls in as `kind.tool_name()`,
    // which is why one unwrap is always enough.
    fn new(name: &str, args: Value, vocab: FigureVocabulary) -> Result<Self, ErrorData> {
        if name == RENDER_FIGURE {
            let call = render_figure_call(args, vocab)?;
            let kind = call
                .kind
                .ok_or_else(|| invalid(missing_kind_error(vocab)))?;
            if kind == FigureKind::VegaLite {
                return Err(invalid(
                    "Draw a Vega-Lite specification with a direct render_figure call.",
                ));
            }
            return Ok(Self {
                tool: kind.tool_name().to_owned(),
                args: figure_arguments(call.data.unwrap_or_else(|| json!({}))),
                look: call.look,
            });
        }
        let mut args = args;
        let look = args.as_object_mut().and_then(take_look);
        Ok(Self {
            tool: name.to_owned(),
            args,
            look,
        })
    }

    /// A panel is written by a chat agent, whose figure vocabulary is
    /// `render_figure` + `kind` — the per-kind names it may also have used
    /// are back-compat, not something it can look up.
    fn of_panel(panel: &DashboardPanel) -> Result<Self, ErrorData> {
        let name = normalize_tool_name(&panel.figure.tool);
        let params = panel.figure.params.clone();
        let mut call = Self::new(&name, params, FigureVocabulary::RenderFigure)?;
        call.look = call.look.or_else(|| panel.look.clone());
        Ok(call)
    }

    fn kind(&self) -> Option<FigureKind> {
        FigureKind::ALL
            .iter()
            .copied()
            .find(|kind| kind.tool_name() == self.tool)
    }

    /// The call as a report's source keeps it.
    fn stored(mut self, look: Option<Value>) -> DashboardFigure {
        let (tool, mut params) = match (self.kind(), self.args.get_mut("data").map(Value::take)) {
            (Some(kind), Some(data)) => (RENDER_FIGURE, json!({ "kind": kind.slug(), "data": data })),
            _ => (self.tool.as_str(), self.args),
        };
        if let (Some(look), Some(params)) = (look, params.as_object_mut()) {
            params.insert("look".into(), look);
        }
        DashboardFigure {
            tool: tool.to_owned(),
            params,
        }
    }
}

/// A figure's look, from beside its payload or from inside it.
fn take_look(args: &mut serde_json::Map<String, Value>) -> Option<Value> {
    let inside = args
        .get_mut("data")
        .and_then(Value::as_object_mut)
        .and_then(|data| data.shift_remove("look"));
    args.shift_remove("look").or(inside).filter(|look| !look.is_null())
}

/// The outcome of rendering one panel's figure.
#[derive(Default)]
struct BuiltPanel {
    /// The figure's HTML, still carrying `ASSET_PLACEHOLDER`. `None` on failure.
    html: Option<String>,
    /// The libraries this figure needs.
    assets: Vec<Asset>,
    /// The title and caption given with the figure's own payload.
    text: common::FigureText,
    /// What came of the figure's look.
    look: look::Checked,
    /// Why the figure could not be rendered.
    error: Option<String>,
}

#[tool_router(router = dashboard_router)]
impl A2uiRouter {
    /// Render one panel, keeping a failure local to it.
    ///
    /// The real figure tool draws it in fragment mode, so every panel inherits
    /// that tool's validation, limits and template verbatim — a dashboard
    /// volcano plot is byte-for-byte the same figure as a standalone one, minus
    /// the duplicated libraries and runtime.
    ///
    /// `around` is the title and caption the report prints with it.
    async fn build_panel(
        &self,
        tool: &str,
        args: Value,
        figure: common::Figure,
        around: &[Option<&str>],
    ) -> BuiltPanel {
        let params = args.clone();
        let draw = self.draw_figure(tool, args, figure, FigureVocabulary::RenderFigure);
        let ((result, look), assets) = common::render_fragment(draw).await;
        // Written after the drawing, so that what its look hides it does not speak of.
        let text = figure_text(tool, &params, around, &look.hides);
        match result.and_then(|result| common::html_from_result(&result)) {
            Ok(html) => BuiltPanel {
                html: Some(html),
                assets,
                text,
                look,
                error: None,
            },
            Err(e) => BuiltPanel {
                error: Some(e.message.to_string()),
                ..BuiltPanel::default()
            },
        }
    }

    /// Dispatch a normalized single-figure tool name to its implementation.
    ///
    /// This is the one table mapping `render_*`/`show_chart` names onto the real
    /// tool methods and their parameter structs. Both the dashboard (which wraps
    /// this in [`common::render_fragment`]) and the standalone embedding API
    /// ([`render_standalone_figure`]) go through here, so a figure is
    /// byte-for-byte identical however it is reached. `render_dashboard` is not in
    /// this table — it composes these figures rather than being one.
    ///
    /// `vocab` says which figure names the *caller's* model can actually emit, and
    /// only the error paths read it. The two doors have different rosters, so a
    /// single phrasing is wrong for one of them however it is written — see
    /// [`FigureVocabulary`].
    async fn call_figure_tool(
        &self,
        name: &str,
        params: Value,
        vocab: FigureVocabulary,
    ) -> Result<CallToolResult, ErrorData> {
        let call = FigureCall::new(name, params, vocab)?;
        let figure = common::Figure {
            look: call.look,
            ..common::Figure::default()
        };
        self.draw_figure(&call.tool, call.args, figure, vocab).await.0
    }

    /// Draw a figure with the look it was given, and say what came of the look.
    async fn draw_figure(
        &self,
        name: &str,
        params: Value,
        mut figure: common::Figure,
        vocab: FigureVocabulary,
    ) -> (Result<CallToolResult, ErrorData>, look::Checked) {
        let params = match opened_arguments(name, params) {
            Ok(params) => params,
            Err(refused) => return (Err(refused), look::Checked::default()),
        };
        figure.kind = FigureKind::ALL
            .iter()
            .find(|kind| kind.tool_name() == name)
            .map_or("", |kind| kind.slug());
        figure.text = figure_text(name, &params, &[], &[]);
        // Deserialize into the tool's own parameter struct, then call it.
        macro_rules! dispatch {
            ($($tool:literal => ($method:ident, $params_ty:ty)),+ $(,)?) => {
                match name {
                    $(
                        $tool => {
                            let typed: $params_ty = serde_json::from_value(params)
                                .map_err(|e| invalid(figure_argument_error(vocab, $tool, &e.to_string())))?;
                            self.$method(Parameters(typed)).await
                        }
                    )+
                    other => Err(invalid(unknown_figure_error(vocab, other))),
                }
            };
        }

        common::with_figure(figure, async move { dispatch! {
            "show_chart"             => (show_chart, ShowChartParams),
            "render_sankey"          => (render_sankey, RenderSankeyParams),
            "render_radar"           => (render_radar, RenderRadarParams),
            "render_donut"           => (render_donut, RenderDonutParams),
            "render_treemap"         => (render_treemap, RenderTreemapParams),
            "render_chord"           => (render_chord, RenderChordParams),
            "render_map"             => (render_map, RenderMapParams),
            "render_mermaid"         => (render_mermaid, RenderMermaidParams),
            "render_histogram"       => (render_histogram, RenderHistogramParams),
            "render_bubble"          => (render_bubble, RenderBubbleParams),
            "render_area"            => (render_area, RenderAreaParams),
            "render_gauge"           => (render_gauge, RenderGaugeParams),
            "render_volcano"         => (render_volcano, RenderVolcanoParams),
            "render_manhattan"       => (render_manhattan, RenderManhattanParams),
            "render_network"         => (render_network, RenderNetworkParams),
            "render_heatmap"         => (render_heatmap, RenderHeatmapParams),
            "render_sunburst"        => (render_sunburst, RenderSunburstParams),
            "render_dendrogram"      => (render_dendrogram, RenderDendrogramParams),
            "render_calendar_heatmap"=> (render_calendar_heatmap, RenderCalendarParams),
            "render_boxplot"         => (render_boxplot, RenderBoxplotParams),
            "render_wordcloud"       => (render_wordcloud, RenderWordcloudParams),
            "render_kaplan_meier"    => (render_kaplan_meier, RenderKaplanMeierParams),
            "render_forest"          => (render_forest, RenderForestParams),
            "render_flowchart"       => (render_flowchart, RenderFlowchartParams),
            "render_gantt"           => (render_gantt, RenderGanttParams),
            "render_sequence"        => (render_sequence, RenderSequenceParams),
            "render_mindmap"         => (render_mindmap, RenderMindmapParams),
            "render_timeline"        => (render_timeline, RenderTimelineParams),
            "render_er_diagram"      => (render_er_diagram, RenderErParams),
            "render_state_diagram"   => (render_state_diagram, RenderStateParams),
            "render_class_diagram"   => (render_class_diagram, RenderClassParams),
            "render_choropleth"      => (render_choropleth, RenderChoroplethParams),
            "render_custom"          => (render_custom, RenderCustomParams),
            "render_plot"            => (render_plot, RenderPlotParams),
        } })
        .await
    }

    /// Combine several figures into one documented, self-contained report.
    #[tool(
        name = "render_dashboard",
        description = r#"Combine two or more figures into one report, drawn in the answer: title, summary, sections and a numbered caption under each figure. Call it once for the whole answer instead of render_figure several times.

Example:
{"title": "Cost of two workflows", "summary": "B costs 20 more a month.", "panels": [{"title": "Monthly cost", "caption": "A costs 100 and B 120.", "figure": {"tool": "render_figure", "params": {"kind": "chart", "data": {"type": "bar", "labels": ["A", "B"], "yAxisLabel": "Cost (units/month)", "datasets": [{"label": "Cost", "data": [100, 120]}]}}}}]}

A panel's `figure` is a render_figure call. `width` is full (default) or half. Group panels with `sections`. Write captions from the supplied values only; never invent sample sizes, sources or significance. The result gives the report an id; to change it or fix a failed panel, call again with that `id` and the whole report."#
    )]
    pub async fn render_dashboard(
        &self,
        params: Parameters<RenderDashboardParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let mut p = params.0;
        let mut earlier = std::mem::take(&mut p.earlier);
        // Copy out the theme before `p`'s other fields are moved below.
        let forced_theme = p.theme.forced();

        if p.title.trim().is_empty() {
            return Err(invalid("Dashboard requires a non-empty `title`."));
        }
        check_prose(&p.summary, "`summary`")?;
        check_prose(&p.footer, "`footer`")?;

        // `sections` and `panels` are two spellings of the same thing.
        let mut sections = match (p.sections, p.panels) {
            (Some(sections), None) => sections,
            (None, Some(panels)) => vec![DashboardSection {
                title: None,
                description: None,
                panels,
            }],
            (Some(sections), Some(panels)) if panels.is_empty() => sections,
            (Some(_), Some(_)) => {
                return Err(invalid(
                    "Provide either `sections` or `panels`, not both.",
                ));
            }
            (None, None) => {
                return Err(invalid(
                    "Dashboard requires at least one figure: pass `panels` or `sections`.",
                ));
            }
        };
        sections.retain(|section| !section.panels.is_empty());

        let total_panels: usize = sections.iter().map(|s| s.panels.len()).sum();
        if total_panels == 0 {
            return Err(invalid(
                "Dashboard requires at least one figure: every section was empty.",
            ));
        }
        check_limit(total_panels, MAX_PANELS, "dashboard panels")?;
        if let Some((number, _)) = earlier.changes.iter().find(|(n, _)| !(1..=total_panels).contains(*n)) {
            return Err(invalid(format!(
                "There is no figure {number} in this report. Its figures are numbered 1 to {total_panels}."
            )));
        }

        // A report sent whole says every look it wants, so a look it repeats must not be laid over itself.
        // What it leaves out stays as it was.
        let keeps = earlier.redrawn || p.look.is_none();
        let report_look = Arc::new(look::ReportLook::read(
            p.look.as_ref(),
            earlier.look.as_ref().filter(|_| keeps),
        ));

        for section in &sections {
            check_prose(&section.description, "a section `description`")?;
            for panel in &section.panels {
                check_prose(&panel.caption, "a panel `caption`")?;
                check_prose(&panel.notes, "a panel `notes`")?;
                if let Some(width) = &panel.width {
                    let w = width.trim().to_lowercase();
                    if w != WIDTH_FULL && w != WIDTH_HALF {
                        return Err(invalid(format!(
                            "Panel `width` must be '{WIDTH_FULL}' or '{WIDTH_HALF}', got '{width}'."
                        )));
                    }
                }
            }
        }

        // --- render every figure -------------------------------------------
        let mut panel_store = String::new();
        let mut asset_store = String::new();
        let mut stored_assets: Vec<Asset> = Vec::new();
        let mut failures: Vec<String> = Vec::new();
        let mut failure_receipts = Vec::new();
        let mut json_sections = Vec::with_capacity(sections.len());
        let mut panel_index = 0usize;
        let mut figure_number = 0usize;
        let mut looks = Vec::new();

        for section in &mut sections {
            let mut json_panels = Vec::with_capacity(section.panels.len());

            for panel in &mut section.panels {
                figure_number += 1;
                let tool = panel.figure.tool.clone();
                let changed = earlier.changes.remove(&figure_number);
                let built = match FigureCall::of_panel(panel) {
                    Ok(mut call) => {
                        let own = call.look.take();
                        let (given, stored) = if earlier.redrawn {
                            (changed, own)
                        } else {
                            let given = changed.or(own);
                            let before = earlier.figures.get(figure_number - 1);
                            let stored = before
                                .filter(|(tool, _)| given.is_none() && *tool == call.tool)
                                .and_then(|(_, look)| look.clone());
                            (given, stored)
                        };
                        let written = given.clone().or_else(|| stored.clone());
                        let figure = common::Figure {
                            look: given,
                            stored_look: stored,
                            report_look: report_look.asks().then(|| Arc::clone(&report_look)),
                            redrawn: earlier.redrawn,
                            ..common::Figure::default()
                        };
                        let args = call.args.clone();
                        let around = [panel.title.as_deref(), panel.caption.as_deref()];
                        let built = self.build_panel(&call.tool, args, figure, &around).await;
                        panel.figure = call.stored(if built.error.is_none() {
                            built.look.own.clone()
                        } else {
                            written
                        });
                        built
                    }
                    Err(e) => BuiltPanel {
                        error: Some(e.message.to_string()),
                        ..BuiltPanel::default()
                    },
                };
                // The report prints what the figure itself was given, or its page would lose it.
                let title = panel.title.as_ref().or(built.text.title.as_ref());
                let caption = joined(panel.caption.as_deref(), built.text.caption.as_deref());

                let mut entry = serde_json::Map::new();
                entry.insert("title".into(), json!(title));
                entry.insert("caption".into(), json!(caption));
                entry.insert("notes".into(), json!(panel.notes));
                entry.insert("height".into(), json!(panel.height));
                entry.insert(
                    "width".into(),
                    json!(panel
                        .width
                        .as_deref()
                        .map(|w| w.trim().to_lowercase())
                        .unwrap_or_else(|| WIDTH_FULL.to_string())),
                );

                match built.html {
                    Some(html) => {
                        // Share one local copy even across many panels.
                        for asset in &built.assets {
                            if !stored_assets.contains(asset) {
                                stored_assets.push(*asset);
                                for (kind, src) in asset.sources() {
                                    asset_store.push_str(&asset_store_entry(asset.key(), kind, src));
                                }
                            }
                        }
                        let keys: Vec<&str> = built.assets.iter().map(Asset::key).collect();

                        panel_store.push_str(&format!(
                            "<script type=\"text/plain\" id=\"autovis-panel-{panel_index}\">{}</script>\n",
                            STANDARD.encode(html.as_bytes())
                        ));
                        entry.insert("index".into(), json!(panel_index));
                        entry.insert("assets".into(), json!(keys));
                        entry.insert("error".into(), Value::Null);
                        panel_index += 1;
                        looks.push((figure_number, built.look));
                    }
                    None => {
                        let message = built.error.unwrap_or_else(|| "unknown error".to_string());
                        if failure_receipts.len() < MAX_RECEIPT_FAILURES {
                            failure_receipts.push(json!({
                                "figure": figure_number,
                                "tool": tool.chars().take(64).collect::<String>(),
                                "error": message.chars().take(128).collect::<String>(),
                                "detailsTruncated": tool.chars().nth(64).is_some()
                                    || message.chars().nth(128).is_some(),
                            }));
                        }
                        failures.push(format!(
                            "Figure {figure_number} ({}): {message}",
                            title.unwrap_or(&tool)
                        ));
                        entry.insert("index".into(), Value::Null);
                        entry.insert("assets".into(), json!([] as [&str; 0]));
                        entry.insert("error".into(), json!(message));
                    }
                }
                json_panels.push(Value::Object(entry));
            }

            json_sections.push(json!({
                "title": section.title,
                "description": section.description,
                "panels": json_panels,
            }));
        }

        if failures.len() == total_panels {
            return Err(invalid(format!(
                "Every figure in the dashboard failed to render:\n{}",
                failures.join("\n")
            )));
        }

        // --- assemble the report --------------------------------------------
        let data = json!({
            "title": p.title,
            "subtitle": p.subtitle,
            "summary": p.summary,
            "footer": p.footer,
            "sections": json_sections,
        });
        let data_json = js_data(&data)?;
        let placeholder_literal = js_data(&Value::String(common::ASSET_PLACEHOLDER.to_string()))?;
        // `assemble` substitutes in order, so any `{{…}}` surviving inside a
        // user-supplied value would be treated as a later placeholder. Titles are
        // the only user text substituted before the end, so neutralise braces.
        let title_html = html_escape(&p.title).replace('{', "&#123;");

        let html = common::assemble(
            include_str!("templates/dashboard_template.html"),
            &[],
            &[
                // The template does `html.replace('{{ASSET_PLACEHOLDER}}', …)`;
                // this substitutes the quoted JS string it matches against.
                ("'{{ASSET_PLACEHOLDER}}'", &placeholder_literal),
                ("{{ASSET_STORE}}", &asset_store),
                ("{{PANEL_STORE}}", &panel_store),
                ("{{TITLE}}", &title_html),
                // Last: user prose lands here, so nothing can rewrite it.
                ("{{DASHBOARD_DATA}}", &data_json),
            ],
        );

        // When the user asked for a specific look, lock it in so both the preview
        // and the expanded view honour it; otherwise the report follows the host.
        let html = match forced_theme {
            Some(theme) => inject_forced_theme(html, theme),
            None => html,
        };

        let (own_look, said) = report_look.close(&looks);
        let mut kept = json!({
            "title": p.title,
            "subtitle": p.subtitle,
            "summary": p.summary,
            "sections": sections,
            "footer": p.footer,
            "theme": forced_theme,
        });
        drop_nulls(&mut kept);
        let source = figure_source("dashboard", kept, own_look);

        let rendered = total_panels - failures.len();
        let id = figure_id(p.id.as_deref());
        let figures = |count: usize| if count == 1 { "figure" } else { "figures" };
        let count = match failures.len() {
            0 => format!("{rendered} {}", figures(rendered)),
            _ => format!("{rendered} of {total_panels} figures"),
        };
        // Discourage duplicate generation without claiming that the client has
        // rendered or visually verified the HTML this function returns.
        let mut receipt = format!(
            "Report {id} is in the answer with {count}. {} Do not call it again to show, finalize \
             or confirm it.",
            match source {
                Some(_) => format!(
                    "To change how it looks, call render_dashboard with id \"{id}\" and a look only, \
                     or for one figure \"panels\": {{\"2\": {{\"look\": {{...}}}}}}; to change its data, \
                     send the whole report too."
                ),
                None => format!(
                    "To change how it looks or its data, call render_dashboard again with id \"{id}\" \
                     and the whole report."
                ),
            }
        );
        if !said.is_empty() {
            receipt.push_str(&format!("\n{said}"));
        }
        for (number, look) in &looks {
            if let Some(crowded) = &look.crowded {
                receipt.push_str(&format!("\nFigure {number}: {crowded}"));
            }
        }
        if !failures.is_empty() {
            // render_dashboard is stateless and re-renders the WHOLE report, so ask
            // for every panel, not only the failed ones: otherwise a retry drops the
            // panels that rendered fine.
            receipt.push_str(&format!(
                "\n\n{} {} failed and {} an error card. Send the whole report again with the same \
                 id, keep the figures that worked, and fix:\n{}",
                failures.len(),
                figures(failures.len()),
                if failures.len() == 1 { "shows" } else { "show" },
                failures.join("\n")
            ));
        }

        let uri = format!("ui://dashboard/{}", slugify(&p.title));
        let mut result = common::finish(&uri, "dashboard", &receipt, html);
        // Keep recovery outside user-controlled titles and bounded error text.
        // Clients preferring structured content must still see partial failures.
        result.structured_content = Some(json!({
            "status": if failures.is_empty() { "created" } else { "created_with_errors" },
            "uri": uri,
            "mimeType": "text/html",
            "summary": format!("Report created with {rendered} figures; {} failed.", failures.len()),
            "figuresCreated": rendered,
            "figuresFailed": failures.len(),
            "failuresOmitted": failures.len().saturating_sub(failure_receipts.len()),
            "failures": failure_receipts,
            "recovery": if failures.is_empty() {
                "To change the report, call render_dashboard again with this id and a look or the whole report. Do not call it again to show or confirm it."
            } else {
                "Send the whole report again with this id. Keep the figures that worked and fix the ones in `failures`."
            },
        }));

        // Reports are pages, not figures: ask for a reading-pane frame.
        if let Some(content) = result.content.first_mut() {
            if let rmcp::model::RawContent::Resource(embedded) = &mut content.raw {
                if let ResourceContents::BlobResourceContents { meta, .. } = &mut embedded.resource {
                    let mut meta_obj = serde_json::Map::new();
                    meta_obj.insert(
                        "mcpui.dev/ui-preferred-frame-size".to_string(),
                        json!(["1200px", "860px"]),
                    );
                    *meta = Some(rmcp::model::Meta(meta_obj));
                }
            }
        }
        attach_figure(
            result,
            "dashboard",
            Some(&p.title),
            format!("{rendered} of {total_panels} figures created. {} failed.", failures.len()),
            &id,
            &said,
            source,
        )
    }
}

/// Leave out of a report's source what was never given.
fn drop_nulls(value: &mut Value) {
    if let Value::Object(map) = value {
        map.retain(|key, value| !value.is_null() || key == "data");
    }
    let parts: Vec<&mut Value> = match value {
        Value::Object(map) => map
            .iter_mut()
            .filter(|(key, _)| ["sections", "panels"].contains(&key.as_str()))
            .map(|(_, value)| value)
            .collect(),
        Value::Array(list) => list.iter_mut().collect(),
        _ => Vec::new(),
    };
    parts.into_iter().for_each(drop_nulls);
}

/// Render one named Auto Visualiser figure as a complete, self-contained
/// HTML document (inlined assets), for embedding in a sandboxed iframe.
/// `tool` is the tool name with or without the `render_`/`show_` prefix
/// (e.g. "kaplan_meier", "render_kaplan_meier", "show_chart").
/// Returns Err with a human-fixable message for unknown tools or invalid args.
///
/// `render_dashboard` is accepted too — a report embedded in an app is
/// legitimate. `args` are exactly the arguments the tool takes on its own
/// (e.g. `{"data": …}`).
///
/// ⚠ The caller here is Application Drafter's `ui_figure`, and an app agent's
/// vocabulary is the per-kind TOOL NAMES its description lists
/// (`render_volcano`, `render_manhattan`, …). It has neither `render_figure` nor
/// `describe_figure`: `configure_agent` never injects autovisualiser into an app
/// agent. So this door keeps [`FigureVocabulary::ToolName`] — an error phrased
/// in the chat agent's vocabulary would tell it to fix a call it never made,
/// using two tools it does not have.
///
/// Embed local libraries directly for the sandboxed srcdoc frame.
pub async fn render_standalone_figure(tool: &str, args: Value) -> Result<String, String> {
    let router = A2uiRouter::new();
    let name = normalize_tool_name(tool);
    let result = if name == "render_dashboard" {
        let params: RenderDashboardParams = serde_json::from_value(args)
            .map_err(|e| format!("`render_dashboard` arguments are invalid: {e}"))?;
        router.render_dashboard(Parameters(params)).await
    } else {
        router
            .call_figure_tool(&name, args, FigureVocabulary::ToolName)
            .await
    }
    .map_err(|e| e.message.to_string())?;
    common::html_from_result(&result).map_err(|e| e.message.to_string())
}

// ===========================================================================
// The declared figure surface: one entry point, one describe tool
// ===========================================================================
//
// ⚠ **Why the 33 figure tools are no longer DECLARED, and why their Rust
// methods are untouched.**
//
// Azure and OpenAI reject any request whose `tools` array exceeds 128 entries,
// with a non-retryable 400 before the model sees anything. Measured on this
// tree: all built-in capabilities on and Code Execution off declared 130 tools,
// 33 of them Auto Visualiser's — so a chat could not take a single turn. This
// capability is where the headroom is, and it is also where consolidating is
// nearly free, because the 33 single-figure tools are one tool with a
// discriminator and the codebase already said so twice:
//
//   1. All 34 run the same pipeline in `common.rs` — validate, `js_data`,
//      `assemble`, `finish`.
//   2. `call_figure_tool` below is ALREADY a 34-way dispatcher keyed on exactly
//      these names, and `render_dashboard` already ships a production feature
//      where the model emits `{"tool": "render_volcano", "params": {…}}` per
//      panel. Kind-dispatched figure calls are therefore measured to work with
//      real models here, not a hypothesis.
//
// So this promotes the existing dispatcher to a declared tool. It moves no
// rendering code, and the 34 `#[tool]` methods keep their names, schemas and
// worked-example descriptions — they are simply routed into `figure_router`,
// which is held for metadata rather than advertised. That is what lets
// `describe_figure` hand back each kind's REAL schema and REAL example instead
// of a second copy that could drift.
//
// Three other callers reach the figures without going through the declaration,
// and none of them changes: `call_figure_tool` (dashboard panels),
// `render_standalone_figure` (Application Drafter's `ui_figure`), and every unit test
// via the `ok_render!`/`err_render!` macros, which call the inherent methods.

/// The one table. The `kind` enum, its slug, and the tool it dispatches to are
/// generated together, so the schema the model sees and the dispatcher it
/// reaches can never disagree — an invariant a test would otherwise have to
/// check, and would only check for the pairs someone remembered to list.
macro_rules! figure_kinds {
    ($($variant:ident => ($slug:literal, $tool:literal)),+ $(,)?) => {
        /// Which figure to draw.
        //
        // ⚠ `Deserialize` is HAND-WRITTEN, below this macro. The derive accepted
        // the 33 slugs and nothing else, so a model that answered with a chart
        // type (`"bar"`), the tool name `describe_figure`'s own guidance is
        // written in (`"show_chart"`) or a capitalised slug (`"Chart"`) was
        // refused by serde before a line of Auto Visualiser ran — with serde's
        // "unknown variant" text, which names neither `describe_figure` nor a
        // kind it could have used instead.
        //
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
        #[derive(rmcp::schemars::JsonSchema)]
        pub enum FigureKind {
            #[serde(rename = "vega-lite")]
            VegaLite,
            $(
                #[serde(rename = $slug)]
                $variant,
            )+
        }

        impl FigureKind {
            /// Legacy kinds backed by a per-kind tool declaration.
            pub const ALL: &'static [FigureKind] = &[$(FigureKind::$variant),+];

            /// The value the model passes as `kind`.
            pub fn slug(self) -> &'static str {
                match self { FigureKind::VegaLite => "vega-lite", $(FigureKind::$variant => $slug),+ }
            }

            /// The underlying tool whose schema, description and implementation
            /// this kind is.
            pub fn tool_name(self) -> &'static str {
                match self { FigureKind::VegaLite => "render_vega_lite", $(FigureKind::$variant => $tool),+ }
            }
        }
    };
}

figure_kinds! {
    // First: free drawing is the first route for a figure (generic-plot.md 4).
    Plot            => ("plot",             "render_plot"),
    Chart           => ("chart",            "show_chart"),
    Histogram       => ("histogram",        "render_histogram"),
    Boxplot         => ("boxplot",          "render_boxplot"),
    Bubble          => ("bubble",           "render_bubble"),
    Area            => ("area",             "render_area"),
    Radar           => ("radar",            "render_radar"),
    Donut           => ("donut",            "render_donut"),
    Gauge           => ("gauge",            "render_gauge"),
    Volcano         => ("volcano",          "render_volcano"),
    Manhattan       => ("manhattan",        "render_manhattan"),
    KaplanMeier     => ("kaplan_meier",     "render_kaplan_meier"),
    Forest          => ("forest",           "render_forest"),
    Network         => ("network",          "render_network"),
    Sankey          => ("sankey",           "render_sankey"),
    Chord           => ("chord",            "render_chord"),
    Heatmap         => ("heatmap",          "render_heatmap"),
    Treemap         => ("treemap",          "render_treemap"),
    Sunburst        => ("sunburst",         "render_sunburst"),
    Dendrogram      => ("dendrogram",       "render_dendrogram"),
    Wordcloud       => ("wordcloud",        "render_wordcloud"),
    CalendarHeatmap => ("calendar_heatmap", "render_calendar_heatmap"),
    Mermaid         => ("mermaid",          "render_mermaid"),
    Flowchart       => ("flowchart",        "render_flowchart"),
    Gantt           => ("gantt",            "render_gantt"),
    Sequence        => ("sequence",         "render_sequence"),
    Mindmap         => ("mindmap",          "render_mindmap"),
    Timeline        => ("timeline",         "render_timeline"),
    ErDiagram       => ("er_diagram",       "render_er_diagram"),
    StateDiagram    => ("state_diagram",    "render_state_diagram"),
    ClassDiagram    => ("class_diagram",    "render_class_diagram"),
    Map             => ("map",              "render_map"),
    Choropleth      => ("choropleth",       "render_choropleth"),
    Custom          => ("custom",           "render_custom"),
}

impl FigureKind {
    /// Resolve a figure name however a model spelled it.
    ///
    /// Every rung below is a spelling the model can discover: the slug
    /// is in the catalog, the tool name is in `describe_figure`'s `guidance`
    /// (it is the underlying tool's own description), and `bar`/`line`/
    /// `scatter`/`pie` are the words the server instructions use to say what
    /// `chart` and `donut` are FOR.
    ///
    /// ⚠ This resolves the figure's NAME. It is not a licence to guess: a word
    /// that names no figure still fails, because rendering the wrong figure is
    /// worse than one more round trip.
    pub fn from_alias(raw: &str) -> Option<FigureKind> {
        // Folds case, spaces, dashes and a missing `render_` prefix into the
        // dispatch table's own spelling — including `chart` → `show_chart`.
        let tool = normalize_tool_name(raw);
        if tool == Self::VegaLite.tool_name() {
            return Some(Self::VegaLite);
        }
        if let Some(kind) = Self::ALL.iter().copied().find(|k| k.tool_name() == tool) {
            return Some(kind);
        }
        // Word breaks a model put somewhere else, or nowhere: `kaplanmeier`,
        // `word cloud`, `ERdiagram`.
        let squashed = tool.replace('_', "");
        if let Some(kind) = Self::ALL
            .iter()
            .copied()
            .find(|k| k.tool_name().replace('_', "") == squashed)
        {
            return Some(kind);
        }
        let word = tool.trim_start_matches("render_").replace('_', "");
        if implied_chart_type(&word).is_some() {
            return Some(FigureKind::Chart);
        }
        match word.as_str() {
            // "donut: pie/donut charts for categorical proportions".
            "pie" | "piechart" | "doughnut" | "doughnutchart" => Some(FigureKind::Donut),
            _ => None,
        }
    }
}

/// The `ChartData` `type` a kind alias has already named.
///
/// `{"kind": "bar"}` states the chart type in the kind, so the payload beside it
/// usually carries no `type` of its own — and `ChartData::chart_type` is
/// required. Refusing that call would mean rejecting a model for saying what it
/// wanted twice rather than once.
fn implied_chart_type(word: &str) -> Option<&'static str> {
    match word {
        "bar" | "barchart" | "column" | "columnchart" => Some("bar"),
        "line" | "linechart" => Some("line"),
        "scatter" | "scatterplot" | "scatterchart" => Some("scatter"),
        _ => None,
    }
}

impl<'de> Deserialize<'de> for FigureKind {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error as DeError;
        let raw = String::deserialize(d)?;
        FigureKind::from_alias(&raw).ok_or_else(|| {
            DeError::custom(format!(
                "unknown figure kind {raw:?}; call describe_figure for the list of kinds"
            ))
        })
    }
}

/// Turn a `render_figure` payload into the arguments the underlying tool takes.
///
/// All thirty-four land on `{"data": …}` — including `donut`, whose
/// `#[serde(flatten)]` looks irregular in Rust but flattens a struct whose only
/// field is itself named `data`, so its wire shape is the same as the rest.
///
/// ⚠ `mermaid` used to be the one exception, reshaped here into
/// `{"mermaid_code": …}`. That leniency now lives on `RenderMermaidParams`'s own
/// `Deserialize` instead, and it had to move: `render_figure` is only ONE of the
/// four doors into `render_mermaid`. A panel written `{"kind": "mermaid",
/// "data": "<source>"}` carries no `tool` key, so `DashboardFigure` reads `kind`
/// as the tool name, resolves it straight to `render_mermaid` and never passes
/// through here — and the tool then refused a payload that was, by
/// `describe_figure`'s own account, correct.
fn figure_arguments(data: Value) -> Value {
    json!({ "data": data })
}

/// A figure tool's arguments with what a model sent as JSON in a string opened, at every door: the arguments
/// themselves, then their `data`. So the text, the stored source and a later look read the object, and text that
/// does not open is one sentence saying where. A Mermaid diagram is its source text, so its strings are left as
/// they are.
fn opened_arguments(tool: &str, params: Value) -> Result<Value, ErrorData> {
    if tool == FigureKind::Mermaid.tool_name() {
        return Ok(params);
    }
    let mut params = match params {
        Value::String(text) => common::open_json_text("params", &text).map_err(invalid)?,
        other => other,
    };
    if let Some(data) = params.get_mut("data").filter(|data| data.is_string()) {
        let text = data.take();
        *data =
            common::open_json_text("data", text.as_str().unwrap_or_default()).map_err(invalid)?;
    }
    Ok(params)
}

// Keep the fallback independent of the HTML template. A typed diagram and raw
// Mermaid share that template, but they must retain distinct catalog identities.
fn figure_summary(kind: FigureKind, data: &Value, caption: Option<&str>) -> String {
    use FigureKind::*;
    let fields: &[&str] = match kind {
        Chart | Radar | Bubble | Area => &["datasets", "labels"],
        Volcano | Manhattan => &["points"],
        Histogram | CalendarHeatmap => &["values"],
        Forest => &["rows"],
        Heatmap => &["yLabels", "xLabels"],
        Boxplot | KaplanMeier => &["groups"],
        Network | Sankey => &["nodes", "links"],
        Flowchart => &["nodes", "edges"],
        Map => &["markers"],
        Wordcloud => &["words"],
        Chord => &["labels"],
        Sequence => &["participants", "messages"],
        ErDiagram => &["entities", "relationships"],
        ClassDiagram => &["classes", "relationships"],
        StateDiagram => &["transitions"],
        Timeline => &["periods"],
        Gantt => &["sections"],
        _ => &[],
    };
    let mut details = vec![format!("Interactive {} figure", kind.slug().replace('_', " "))];
    for &field in fields {
        if let Some(items) = data.get(field).and_then(Value::as_array) {
            let noun = match (field, items.len()) {
                ("entities", 1) => "entity",
                ("classes", 1) => "class",
                ("yLabels", 1) => "row",
                ("xLabels", 1) => "column",
                ("yLabels", _) => "rows",
                ("xLabels", _) => "columns",
                (_, 1) => field.trim_end_matches('s'),
                _ => field,
            };
            details.push(format!("{} {noun}", items.len()));
        }
    }
    if kind == Chart {
        details.extend(
            spread::details(data)
                .into_iter()
                .filter(|text| is_plain_text(text)),
        );
    }
    if kind == KaplanMeier {
        details.extend(survival::details(data));
    }
    let summary = details.join(" · ");
    // The page prints the caption; text-only readers have it here. Markup in it
    // is harmless on the page but would refuse the whole description.
    match caption.filter(|text| is_plain_text(text)) {
        Some(caption) => format!("{summary}. {}", caption.chars().take(2_000).collect::<String>()),
        None => summary,
    }
}

/// The name of the one figure tool the model is actually offered.
const RENDER_FIGURE: &str = "render_figure";

/// Pull `{kind, data, id}` out of a `render_figure` call's arguments.
///
/// This is the nested, model-authored half of the call, so it matches
/// [`DashboardFigure`]'s own deserializer where that leniency is earned, and for
/// the same reason: a strict `serde_json::from_value::<RenderFigureParams>`
/// would refuse a payload whose only fault is that the model flattened `data`
/// away, spelled it `params` because that is the key the panel above it uses, or
/// stringified the whole object — all three are shapes models are recorded
/// sending in this codebase.
///
/// It stays narrower in the one place that matters: it hunts no aliases for
/// `kind`. Two reasons, and only the second holds in every case. When a panel
/// omitted `tool`, `DashboardFigure` will already have consumed `type`/`name`/
/// `kind` hunting for the tool name, so a second hunt here would be re-reading
/// keys that were meant as the tool. Independently — and this is the one that
/// bites when `tool` WAS present — a figure's own `type` field (`show_chart`
/// payloads have one) must not be able to decide which figure gets drawn.
fn render_figure_call(
    params: Value,
    vocab: FigureVocabulary,
) -> Result<RenderFigureParams, ErrorData> {
    // Some models stringify nested tool-call arguments; `DashboardFigure`
    // accepts that and this used to refuse it, so a stringified panel body
    // failed one level in with a message about `kind` rather than about the
    // string. (`normalize_dashboard_args` does the same for `sections`/`panels`.)
    let params = match params {
        Value::String(s) => common::open_json_text("params", &s).map_err(invalid)?,
        other => other,
    };
    let mut map = match params {
        Value::Object(map) => map,
        other => {
            return Err(invalid(format!(
                "`render_figure` takes an object with a `kind` and that kind's payload as \
                 `data`; got {other}."
            )))
        }
    };

    // Taken off first: whatever is left on the object can become the payload.
    let given_id = map.remove("id");
    let mut named = given_id.is_some();
    let mut id = given_id.and_then(id_text);
    let stored = map.remove(FIGURE_SOURCE);
    let mut look = take_look(&mut map);

    // A call wrapped the way a dashboard panel writes one:
    // `{"tool": "render_figure", "params": {"kind": …, "data": …}}`. Descend
    // before hunting `kind` — and note WHY this shape reaches the declared door
    // at all: until this change the missing-`kind` error handed every caller the
    // panel spelling as its worked example, so a direct caller that followed the
    // advice it was just given failed a second time on the shape the message
    // recommended.
    if !map.contains_key("kind") {
        if let Some(inner) = ["params", "arguments", "args", "data"]
            .iter()
            .filter_map(|key| map.get(*key))
            .find_map(|value| match de_stringified(value.clone()) {
                Value::Object(inner) if inner.contains_key("kind") => Some(inner),
                _ => None,
            })
        {
            map = inner;
            let given_id = map.remove("id");
            named |= given_id.is_some();
            id = given_id.and_then(id_text).or(id);
            look = take_look(&mut map).or(look);
        }
    }

    if map.contains_key("reuse") {
        return Err(invalid("Put reuse:true and changed options inside data."));
    }
    let raw_kind = map.remove("kind").filter(|kind| !kind.is_null());
    let Some(raw_kind) = raw_kind else {
        // An id can stand for both: the figure it names has a kind and data.
        if id.is_none() {
            return Err(invalid(missing_kind_error(vocab)));
        }
        let data = map.remove("data");
        return Ok(RenderFigureParams {
            id,
            kind: None,
            data,
            look,
            stored,
        });
    };
    let kind: FigureKind = serde_json::from_value(raw_kind.clone()).map_err(|_| {
        invalid(format!(
            "Unknown figure kind {raw_kind}. Call describe_figure for the list of kinds."
        ))
    })?;
    if kind == FigureKind::VegaLite && named && id.is_none() {
        return Err(invalid(
            "Use the id of an existing Vega-Lite figure to revise it.",
        ));
    }

    // An explicit payload key wins; otherwise whatever is left on the object IS
    // the payload, which is how a model that wrote `{"kind": "chart", "type":
    // "bar", "datasets": […]}` still lands on a figure.
    let mut data = ["data", "params", "arguments", "args"]
        .iter()
        .find_map(|key| map.remove(*key))
        .or_else(|| (!map.is_empty()).then_some(Value::Object(map)));

    // `{"kind": "bar", …}` already named the chart type; see `implied_chart_type`.
    if kind == FigureKind::Chart {
        if let (Some(implied), Some(Value::Object(fields))) = (
            raw_kind
                .as_str()
                .map(|raw| normalize_tool_name(raw).trim_start_matches("render_").replace('_', ""))
                .as_deref()
                .and_then(implied_chart_type),
            &mut data,
        ) {
            fields
                .entry("type")
                .or_insert_with(|| Value::String(implied.to_string()));
        }
    }
    Ok(RenderFigureParams {
        id,
        kind: Some(kind),
        data,
        look,
        stored,
    })
}

/// The example a missing `kind` is answered with, in the caller's own vocabulary.
///
/// ⚠ The two are NOT interchangeable, and the wrong one costs the round trip
/// this message exists to save. `render_figure`'s declared door takes
/// `{"kind": …, "data": …}` directly; a dashboard panel wraps that same object
/// as `{"tool": "render_figure", "params": {…}}`. Handing the panel spelling to
/// a direct caller told it to retry with a shape that door then refused. Both
/// are accepted now, but the example should still be the one the caller's own
/// surface documents — a model copies the example it is given.
fn missing_kind_error(vocab: FigureVocabulary) -> String {
    let example = match vocab {
        FigureVocabulary::RenderFigure => {
            "{\"kind\": \"chart\", \"data\": {\"type\": \"bar\", \
             \"labels\": [\"a\", \"b\"], \
             \"datasets\": [{\"label\": \"Value\", \"data\": [1, 2]}]}}"
        }
        FigureVocabulary::ToolName => {
            "{\"tool\": \"render_figure\", \"params\": {\"kind\": \"volcano\", \"data\": {…}}}"
        }
    };
    format!(
        "`render_figure` needs a `kind` naming the figure to draw, e.g. {example}. \
         Call describe_figure for the list of kinds."
    )
}

/// Which figure names the caller's model can actually emit.
///
/// `call_figure_tool` has two doors and they hand out different rosters, so an
/// error phrased for one is a dead end for the other. Only the error paths read
/// this — dispatch is identical either way, which is what keeps a figure
/// byte-for-byte the same however it is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FigureVocabulary {
    /// A chat agent with A2UI. It sees exactly three figure
    /// tools — `render_figure`, `describe_figure`, `render_dashboard` — so its
    /// figures are named by `kind`, and the per-kind tool names are back-compat
    /// it cannot look up.
    RenderFigure,
    /// Application Drafter's `ui_figure`, whose own description hands the app agent
    /// the per-kind tool names (`render_volcano`, `render_manhattan`, …) and
    /// which has neither `render_figure` nor `describe_figure` to call.
    ToolName,
}

/// Report a bad figure payload against a call the caller can actually make.
///
/// The 34 per-figure tools still dispatch, but they left the advertised roster
/// when `render_figure` took over. Handing one of their names back to a CHAT
/// agent — "`render_volcano` arguments are invalid: missing field `log2fc`" —
/// gives it an identifier it cannot call, so it either retries the rejected
/// shape or gives up (#150).
///
/// ⚠ "Left the roster" is true of Auto Visualiser's OWN advertised surface and
/// nothing wider — which is why this takes a vocabulary rather than rewriting
/// unconditionally. `ui_figure`'s description still lists eight of these names
/// (plus `render_dashboard`, which IS advertised) to an audience that has
/// nothing else to call. Auto Visualiser's own surface is now pinned clean by
/// `the_advertised_surface_names_no_retired_figure_tool`; the `render_dashboard`
/// back-compat shapes moved to `//` comments beside [`DashboardFigure`] to make
/// that true.
fn figure_argument_error(vocab: FigureVocabulary, tool: &str, detail: &str) -> String {
    let by_tool_name = || format!("`{tool}` arguments are invalid: {detail}");
    if vocab == FigureVocabulary::ToolName {
        return by_tool_name();
    }
    match FigureKind::ALL.iter().find(|kind| kind.tool_name() == tool) {
        Some(kind) => format!(
            "`render_figure` arguments are invalid for kind \"{slug}\": {detail}. \
             Call describe_figure with kind \"{slug}\" for the exact schema and a worked example.",
            slug = kind.slug(),
            detail = detail.trim_end_matches('.'),
        ),
        // A dispatch-table name that no kind claims. Not dead code, and not
        // pinned as such: `every_kind_resolves_to_a_real_figure_tool` joins
        // `figure_kinds!` to the ROUTER, not to the hand-written dispatch table,
        // so it cannot see an extra table entry. What is pinned is the branch
        // that matters — `every_kind_reports_bad_arguments_against_render_figure`
        // walks all 34 kinds through the real dispatcher and asserts none of
        // them lands here. A table entry outside `figure_kinds!` would be a tool
        // reached only by its own name, and naming it back is then correct.
        None => by_tool_name(),
    }
}

/// Report an unrecognised figure name in a vocabulary the caller has.
///
/// The old text named `render_volcano`, `render_heatmap` and `show_chart` to
/// every caller. For a chat agent all three are unreachable (#142): it is being
/// told to retry with tools that are not in its roster, which is the same
/// dead end #150 describes for argument errors, one layer up.
fn unknown_figure_error(vocab: FigureVocabulary, name: &str) -> String {
    match vocab {
        FigureVocabulary::RenderFigure => {
            let kinds: Vec<&str> = FigureKind::ALL.iter().map(|kind| kind.slug()).collect();
            format!(
                "Unknown visualization '{name}'. Figures are drawn with `render_figure`, \
                 passing one of these kinds as `kind`: {}. Call describe_figure with a kind \
                 for its exact schema and a worked example.",
                kinds.join(", ")
            )
        }
        // `ui_figure` really does take a tool name, so this half is unchanged.
        FigureVocabulary::ToolName => format!(
            "Unknown visualization '{name}'. Use one of the A2UI render_* tool \
             names, e.g. render_volcano, render_heatmap, show_chart."
        ),
    }
}

/// Parameters for `render_figure`.
#[derive(Debug, Default, Serialize, rmcp::schemars::JsonSchema)]
pub struct RenderFigureParams {
    /// Only to change a figure already in this chat: its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Figure kind, for example "vega-lite".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "String")]
    pub kind: Option<FigureKind>,
    /// The figure's payload. Its shape depends on `kind` — call
    /// `describe_figure` with that kind for the exact schema and a worked
    /// example.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Value")]
    pub data: Option<Value>,
    /// Legacy appearance controls. See describe_figure with that kind and look: true.
    /// For Vega-Lite, set appearance within the specification.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "serde_json::Map<String, Value>")]
    pub look: Option<Value>,
    /// What the figure with this `id` already is (see [`FIGURE_SOURCE`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub stored: Option<Value>,
}

/// ⚠ **Hand-written, and this is the fix.** The declared `render_figure` had a
/// DERIVED `Deserialize`, so `rmcp` refused a model's arguments inside
/// `Parameters::from_context_part` — `serde_json::from_value::<RenderFigureParams>`
/// — and answered with its own "failed to deserialize parameters: missing field
/// `data`". That message names no kind and no `describe_figure`, and it arrives
/// before any Auto Visualiser code runs, so none of the careful phrasing in
/// `figure_argument_error` could reach the model.
///
/// Meanwhile `render_figure_call` — which unwraps exactly the shapes models are
/// recorded sending — sat one door over, wired only to dashboard panels and
/// Application Drafter's `ui_figure`. Two doors, two behaviours, and the lenient one
/// was not the door a chat agent uses. Measured on Versa GPT-5.5: "render a bar
/// chart of three values" cost four or five tool-call cards, two or three of
/// them rejections, before the model gave in and called `describe_figure`.
///
/// This routes the declared door through the same parser, so the two agree.
/// `render_figure`'s body then calls in as `kind.tool_name()`, which is never
/// `render_figure`, so `call_figure_tool`'s own unwrap is not re-entered and the
/// payload is unwrapped exactly once.
impl<'de> Deserialize<'de> for RenderFigureParams {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error as DeError;
        render_figure_call(Value::deserialize(d)?, FigureVocabulary::RenderFigure)
            .map_err(|e| DeError::custom(e.message))
    }
}

/// Every kind takes a `title` and a `caption`: the page prints them whatever the
/// payload is. Say so in the schema of a kind whose own fields do not.
///
/// They go beside the payload's `$ref` and not into the shared definition, which
/// a recursive kind (a treemap's node) uses for every level.
fn with_figure_words(mut schema: serde_json::Map<String, Value>) -> Value {
    let own = schema
        .get("properties")
        .and_then(|fields| fields["data"]["$ref"].as_str())
        .and_then(|target| target.strip_prefix("#/$defs/"))
        .and_then(|name| schema.get("$defs")?.get(name)?.get("properties"))
        .cloned()
        .unwrap_or_default();
    let mut words = serde_json::Map::new();
    for (key, meaning) in [
        ("title", "What the figure shows, printed above it."),
        ("caption", "How to read it or how it was made, printed below it."),
    ] {
        if own.get(key).is_none() {
            words.insert(key.into(), json!({ "type": "string", "description": meaning }));
        }
    }
    if let Some(Value::Object(data)) = schema
        .get_mut("properties")
        .and_then(|fields| fields.get_mut("data"))
    {
        if !words.is_empty() {
            data.insert("properties".into(), Value::Object(words));
        }
    }
    Value::Object(schema)
}

/// The words a look takes, for a kind. A chart's types have marks of their own and share the rest.
fn look_words(kind: Option<FigureKind>) -> String {
    let marks = |text: &str| text.lines().nth(1).unwrap_or_default().to_owned();
    match kind {
        Some(FigureKind::Chart) => {
            let bar = look::reference("chart.bar");
            let types = ["bar", "line", "scatter"].map(|kind| {
                format!("{kind}: {}", marks(&look::reference(&format!("chart.{kind}"))))
            });
            // What all three have beside their own marks is said once, after the last.
            let shared = types[2].find(" Also ").and_then(|at| types[2].get(at..)).unwrap_or_default();
            let own = [&types[0], &types[1]].map(|line| line.strip_suffix(shared).unwrap_or(line));
            bar.replacen("chart.bar", "chart", 1).replacen(
                &marks(&bar),
                &format!("{}\n{}\n{}", own[0], own[1], types[2]),
                1,
            )
        }
        // A plot's marks are the kit's ten types, the same under every main mark (`plot.point`, `plot.bar` ...).
        Some(FigureKind::Plot) => look::reference("plot.point").replacen("plot.point", "plot", 1),
        Some(FigureKind::VegaLite) => "Set appearance in the Vega-Lite specification, then send it as data with the same figure id.".to_string(),
        Some(kind) => look::reference(kind.slug()),
        None => look::reference_any(),
    }
}

/// The drawing of a standard kind as the start of a `custom` figure, or why there is none.
fn drawing(kind: FigureKind) -> Value {
    use FigureKind::*;
    let (template, libraries): (&str, &[&str]) = match kind {
        VegaLite => {
            return json!({"kind": kind.slug(), "usage": "The drawing is the inline Vega-Lite specification."})
        }
        Chart => (include_str!("templates/chart_template.html"), &[]),
        Histogram => (include_str!("templates/histogram_template.html"), &[]),
        Boxplot => (include_str!("templates/boxplot_template.html"), &[]),
        Bubble => (include_str!("templates/bubble_template.html"), &[]),
        Area => (include_str!("templates/area_template.html"), &[]),
        Radar => (include_str!("templates/radar_template.html"), &[]),
        Donut => (include_str!("templates/donut_template.html"), &[]),
        Gauge => (include_str!("templates/gauge_template.html"), &[]),
        Volcano => (include_str!("templates/volcano_template.html"), &[]),
        Manhattan => (include_str!("templates/manhattan_template.html"), &[]),
        KaplanMeier => (include_str!("templates/kaplan_meier_template.html"), &[]),
        Forest => (include_str!("templates/forest_template.html"), &[]),
        Network => (include_str!("templates/network_template.html"), &["d3"]),
        Sankey => (include_str!("templates/sankey_template.html"), &["d3"]),
        Chord => (include_str!("templates/chord_template.html"), &["d3"]),
        Heatmap => (include_str!("templates/heatmap_template.html"), &[]),
        Treemap => (include_str!("templates/treemap_template.html"), &[]),
        Sunburst => (include_str!("templates/sunburst_template.html"), &[]),
        Dendrogram => (include_str!("templates/dendrogram_template.html"), &[]),
        Wordcloud => (include_str!("templates/wordcloud_template.html"), &[]),
        CalendarHeatmap => (include_str!("templates/calendar_template.html"), &[]),
        Timeline => (include_str!("templates/timeline_template.html"), &[]),
        // `offlineMap()` comes with Leaflet.
        Map => (include_str!("templates/map_template.html"), &["leaflet"]),
        Choropleth => (include_str!("templates/choropleth_template.html"), &["leaflet"]),
        Mermaid | Flowchart | Gantt | Sequence | Mindmap | ErDiagram | StateDiagram | ClassDiagram => {
            return json!({
                "kind": kind.slug(),
                "source": Value::Null,
                "usage": "Mermaid draws this kind. In kind `custom`, put a diagram's source in `html` as \
                          <pre class=\"mermaid\">...</pre> and name `mermaid` in `libraries`.",
            });
        }
        Custom => {
            return json!({
                "kind": kind.slug(),
                "source": Value::Null,
                "usage": "A custom figure's drawing is the `script` you gave. Ask for a standard kind's \
                          source to start from it.",
            });
        }
        Plot => {
            return json!({
                "kind": kind.slug(),
                "source": Value::Null,
                "usage": "A plot's drawing is the `script` you gave. Call describe_figure with kind `plot` \
                          for its words.",
            });
        }
    };
    let script = template
        .rsplit_once("<script>")
        .and_then(|(_, rest)| rest.split_once("</script>"))
        .map_or("", |(script, _)| script.trim());
    static DATA: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"\{\{[A-Z_]+_DATA\}\}").expect("payload slot pattern")
    });
    let script = DATA
        .replace(script, "INPUT")
        .replace("document.querySelector('main')", "document.getElementById('plot')");
    json!({
        "kind": kind.slug(),
        "source": {
            "kind": "custom",
            "data": {
                "title": "What the figure shows",
                "html": "<div id=\"plot\"></div>",
                "libraries": libraries,
                "input": { "from": "the figure's id" },
                "script": script,
            },
        },
        "usage": "Change `script`, then send `source` to render_figure. The script reads its payload as INPUT: \
                  name a figure of this chat with {\"from\": \"<its id>\"}, or give the payload itself with the \
                  fields describe_figure lists. The same look works there.",
    })
}

/// Parameters for `describe_figure`.
#[derive(Debug, Default, Serialize, rmcp::schemars::JsonSchema)]
pub struct DescribeFigureParams {
    /// A single kind, for example "vega-lite". Omit for the legacy catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "String")]
    pub kind: Option<FigureKind>,
    /// true: the look words for this kind (its marks, fields and every setting).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub look: bool,
    /// true: this kind's drawing script, to start a custom figure from.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub source: bool,
}

/// `kind` named as a look ("look", "looks", "style") asks for the words of a look, as `look: true` does, rather
/// than failing as an unknown kind: a model that wants the look grammar reaches for it there first.
fn names_a_look(kind: &str) -> bool {
    matches!(
        kind.trim().to_ascii_lowercase().as_str(),
        "look" | "looks" | "style" | "styles" | "look words"
    )
}

impl<'de> Deserialize<'de> for DescribeFigureParams {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error as DeError;
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default)]
            kind: Option<Value>,
            #[serde(default)]
            look: bool,
            #[serde(default)]
            source: bool,
        }
        let raw = Raw::deserialize(d)?;
        let asks_look = raw.kind.as_ref().and_then(Value::as_str).is_some_and(names_a_look);
        let kind = match raw.kind {
            Some(given) if !asks_look && !given.is_null() => {
                Some(FigureKind::deserialize(given).map_err(DeError::custom)?)
            }
            _ => None,
        };
        Ok(Self {
            kind,
            look: raw.look || asks_look,
            source: raw.source,
        })
    }
}

#[tool_router(router = entry_router)]
impl A2uiRouter {
    // The declared entry point for every single-figure visualization. Its description is
    // `figure/text/render-figure.md` (generic-plot.md 4.2).
    //
    // ⚠ Keep this description SHORT. Azure/OpenAI cap
    // `tools[n].function.description` at 1024 characters and reject the whole
    // request — a second non-retryable 400 on the same provider this
    // consolidation exists to avoid. Per-kind documentation belongs in
    // `describe_figure`, which has no such budget because it is a RESULT.
    #[doc = include_str!("figure/text/render-figure.md")]
    #[tool(name = "render_figure")]
    pub async fn render_figure(
        &self,
        Parameters(params): Parameters<RenderFigureParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let RenderFigureParams {
            id,
            kind,
            data,
            look,
            stored,
        } = params;
        let named = id.is_some();
        let usable_id = id.as_deref().is_some_and(|id| !slug(id, 40).is_empty());
        let id = figure_id(id.as_deref());
        // What the figure already is, when the caller has found it.
        let mut stored = stored.filter(Value::is_object).unwrap_or_default();
        let before = serde_json::from_value::<FigureKind>(stored["kind"].take()).ok();
        if before == Some(FigureKind::VegaLite)
            && kind.is_some_and(|kind| kind != FigureKind::VegaLite)
        {
            return Err(invalid(
                "To revise a Vega-Lite figure, send its Vega-Lite specification with the same id.",
            ));
        }
        if kind.or(before) == Some(FigureKind::VegaLite) {
            if named && (!usable_id || before != Some(FigureKind::VegaLite)) {
                return Err(invalid(format!(
                    "No figure {id} in this chat to revise as Vega-Lite."
                )));
            }
            if look.is_some() {
                return Err(invalid("For Vega-Lite appearance changes, edit the specification and send it as data with the same id."));
            }
            let data = data
                .or_else(|| stored.get_mut("data").map(Value::take))
                .filter(Value::is_object)
                .ok_or_else(|| {
                    invalid("Send the full inline Vega-Lite specification as a data object.")
                })?;
            let data = if data.get("reuse").is_some() {
                if !named {
                    return Err(invalid("Use reuse:true with the id of a compact chart in this chat."));
                }
                revise_table(data, &mut stored)?
            } else {
                data
            };
            let compact = data.get("layers").is_some() || data.get("rows").is_some();
            let expanded;
            let spec = if compact {
                expanded = scientific::compile(&data).map_err(invalid)?;
                &expanded
            } else {
                &data
            };
            let title = match &spec["title"] {
                Value::String(title) => Some(title.as_str()),
                Value::Object(title) => title.get("text").and_then(Value::as_str),
                _ => None,
            };
            let result = tools_vega_lite::render_vega_lite(spec, Some(&id), title).await;
            if result.is_error == Some(true) {
                return Ok(result);
            }
            let source = figure_source("vega-lite", data.clone(), None)
                .or_else(|| Some(json!({"kind": "vega-lite"})));
            return attach_figure(
                result,
                "vega-lite",
                title,
                "Static Vega-Lite figure".to_owned(),
                &id,
                "",
                source,
            );
        }
        let same = kind.is_none() || kind == before;
        let missing = || invalid(format!("No figure {id} in this chat; send kind and data."));
        let redrawn = data.is_none() && named;
        let data = data.or_else(|| {
            same.then(|| stored.get_mut("data").map(Value::take))
                .flatten()
        });
        let (Some(kind), Some(data)) = (
            kind.or(before),
            data.or_else(|| (!named).then(|| json!({}))),
        ) else {
            return Err(missing());
        };
        // A figure of another kind starts from the default look.
        let stored_look = stored.get_mut("look").map(Value::take).filter(|_| same);

        // Resolved here, so the dispatcher is entered as e.g. `render_volcano`
        // and the `render_figure` unwrap inside it is never reached from this
        // door. It is reached from the two doors whose `tool` is model-written.
        let arguments = opened_arguments(kind.tool_name(), figure_arguments(data))
            .map_err(|e| if redrawn { missing() } else { e })?;
        let figure = common::Figure {
            look,
            stored_look,
            redrawn,
            ..common::Figure::default()
        };
        let vocab = FigureVocabulary::RenderFigure;
        let (result, look) = self
            .draw_figure(kind.tool_name(), arguments.clone(), figure, vocab)
            .await;
        // Data the chat kept that no longer draws, after an update or damage, is as good as none.
        let mut result = result.map_err(|e| if redrawn { missing() } else { e })?;
        let said = look.say();
        // The words the figure stands for in text say nothing of what its look hides.
        let text = figure_text(kind.tool_name(), &arguments, &[], &look.hides);
        let summary = match kind {
            // What a plot drew is in its receipt, which only the dry run knows (6.8).
            FigureKind::Plot => {
                let receipt = result.content.get(1).and_then(|content| content.as_text());
                let receipt = receipt.map_or("", |receipt| receipt.text.as_str());
                plot_summary(&arguments["data"], receipt, text.caption.as_deref())
            }
            _ => figure_summary(kind, &arguments["data"], text.caption.as_deref()),
        };
        let source = figure_source(kind.slug(), arguments["data"].clone(), look.own);
        // `finish` puts the receipt after the page. A report writes its own.
        if let Some(receipt) = result.content.get_mut(1) {
            // What the kind worked out from the data, such as means, after its own "Chart created."
            let own = receipt
                .as_text()
                .map(|text| text.text.clone())
                .unwrap_or_default();
            let own = own
                .split_once(". ")
                .map(|(_, more)| format!(" {more}"))
                .unwrap_or_default();
            let change = match source {
                Some(_) => format!(
                    "To change how it looks, call render_figure with id \"{id}\" and a look only; to \
                     change its data, send kind and data too."
                ),
                None => "To change how it looks, send kind and data again with the look.".to_owned(),
            };
            let line = if said.is_empty() {
                said.clone()
            } else {
                format!("\n{said}")
            };
            let crowded = look
                .crowded
                .as_ref()
                .map(|c| format!("\n{c}"))
                .unwrap_or_default();
            *receipt = rmcp::model::Content::text(format!(
                "Figure {id} is in the answer. {change} Do not draw it again to show or confirm it.{own}{line}{crowded}"
            ))
            .with_audience(vec![rmcp::model::Role::Assistant]);
        }
        attach_figure(
            result,
            kind.slug(),
            text.title.as_deref(),
            summary,
            &id,
            &said,
            source,
        )
    }

    // The per-kind schema and worked example, read off the real tool; for `plot`, the plot guide. Its
    // description is `figure/text/describe-figure.md` (generic-plot.md 4.3).
    #[doc = include_str!("figure/text/describe-figure.md")]
    #[tool(name = "describe_figure")]
    pub async fn describe_figure(
        &self,
        Parameters(params): Parameters<DescribeFigureParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let text = |text: String| CallToolResult::success(vec![rmcp::model::Content::text(text)]);
        if params.look {
            return Ok(text(look_words(params.kind)));
        }
        let Some(kind) = params.kind else {
            let catalog: Vec<Value> = FigureKind::ALL
                .iter()
                .map(|kind| match kind {
                    FigureKind::Plot => json!({
                        "kind": kind.slug(),
                        "usage": "your table and a script of layers; see kind plot",
                    }),
                    _ => json!({ "kind": kind.slug() }),
                })
                .collect();
            return Ok(CallToolResult::success(vec![rmcp::model::Content::text(
                serde_json::to_string_pretty(&json!({
                    "kinds": catalog,
                    "usage": "Use render_figure with kind vega-lite and an inline specification, or call \
                              describe_figure with one legacy kind for its own schema and example.",
                }))
                .unwrap_or_default(),
            )]));
        };

        if kind == FigureKind::VegaLite {
            return Ok(text(json!({
                "kind": "vega-lite",
                "usage": "Use the compact table below or a native inline Vega-Lite spec as data. Biorouter supplies the light theme and places annotations. Label units, give interval meaning when known, preserve the data and inspect the image.",
                "compact": {
                    "kind": "vega-lite",
                    "data": {
                        "fields": ["time", "value", "note"],
                        "rows": [[0, 2, null], [1, 5, "Peak"], [2, 3, null]],
                        "labels": {"time":"Time (s)", "value":"Velocity (m/s)"},
                        "layers": [
                            {"mark":"line", "x":"time", "y":"value"},
                            {"mark":"text", "x":"time", "y":"value", "text":"note"}
                        ]
                    }
                },
                "bindings": "Layer marks: point, line, bar, area, rect, rule, tick, text. Bind x, y, color, shape, size, dash and text to field names as applicable. Use x2 or y2 for supplied upper bounds. Optional types maps fields to nominal, ordinal, quantitative or temporal (ISO dates). Numbers default to quantitative. A subtitle requires a title. Set width and height in px. Use facet with a field and columns for small multiples.",
                "revision": "Same id. For a compact chart send data:{reuse:true, ...changed options} to retain its table. Replace layers, labels or types in full when changing them. Otherwise send the complete spec.",
                "example": {
                    "kind": "vega-lite",
                    "data": {
                        "data": {"values": [{"group": "A", "value": 4}, {"group": "B", "value": 6}]},
                        "mark": "bar",
                        "encoding": {"x": {"field": "group", "type": "nominal"}, "y": {"field": "value", "type": "quantitative"}}
                    }
                }
            }).to_string()));
        }
        if params.source {
            return Ok(text(drawing(kind).to_string()));
        }
        // The plot's words, as plain text: a JSON string would escape them for 50 more tokens (4.4).
        if kind == FigureKind::Plot {
            return Ok(text(
                include_str!("figure/text/plot-guide.md")
                    .trim_end()
                    .to_owned(),
            ));
        }

        // Read the REAL declaration rather than a second copy of it. The 34
        // tools keep their `#[tool]` attributes precisely so this cannot drift.
        let tool_name = kind.tool_name();
        let described = self
            .figure_router
            .list_all()
            .into_iter()
            .find(|tool| tool.name.as_ref() == tool_name)
            .ok_or_else(|| {
                invalid(format!(
                    "`{}` has no underlying figure tool; this is a Biorouter bug.",
                    kind.slug()
                ))
            })?;

        let payload = json!({
            "kind": kind.slug(),
            // `mermaid` is the one kind whose payload is not the underlying
            // tool's `data` field, so say what `data` means for it rather than
            // handing back a schema keyed on a name the caller cannot use.
            "dataIs": if kind == FigureKind::Mermaid {
                "the Mermaid diagram source as a string, or an object with `code`, `title` and `caption`"
            } else {
                "the value of the underlying tool's `data` argument"
            },
            "schema": with_figure_words((*described.input_schema).clone()),
            "guidance": described.description.as_deref().unwrap_or_default(),
        });
        // On one line: a model reads it as well, for two thirds of the tokens.
        Ok(text(payload.to_string()))
    }
}
