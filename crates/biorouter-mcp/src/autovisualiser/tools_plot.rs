// The `plot` kind: the model's table and a short script of layers, drawn by the plot kit (generic-plot.md).
//
// This file is `include!`d into mod.rs and shares its imports. The checks below run before anything else and
// turn a call that could only fail into a sentence the model can act on. They are not the boundary: the page
// runs in the figure sandbox under the offline policy, and the dry run in a worker process (9.1, 9.3).

const MAX_PLOT_TITLE: usize = 160;
const MAX_PLOT_SUBTITLE: usize = 200;
const MAX_PLOT_CAPTION: usize = 600;
/// So the whole stored source `{kind, data, look}` stays under `MAX_FIGURE_SOURCE` (section 8).
const MAX_PLOT_TABLE: usize = 256 * 1024;
const MAX_PLOT_SCRIPT: usize = 32 * 1024;
const MAX_PLOT_LAYERS: usize = 64;
const MAX_PLOT_CONTROLS: usize = 4;
/// The layers spelling holds what a script would, so it has the script's limit. These three, as JSON, keep a layer, a
/// control or a field beside them from carrying what belongs in the table: the stored source stays under
/// `MAX_FIGURE_SOURCE`, and the dry run's input under the worker's.
const MAX_PLOT_LAYERS_JSON: usize = MAX_PLOT_SCRIPT;
const MAX_PLOT_CONTROLS_JSON: usize = 16 * 1024;
/// `plot`, `x`, `y`, `colors`, `height` and any other field, together.
const MAX_PLOT_OTHER_JSON: usize = 16 * 1024;

/// What a plot is told with no worker to dry-run it: the page says what was drawn (9.3).
const PLOT_UNCHECKED: &str = "Plot created. The page says what was drawn.";
/// Where a refused plot's words are, said once after the refusal, so the next call is written from them.
const PLOT_WORDS: &str = "`describe_figure` with kind `plot` gives its words.";

/// A plot the dry run did not draw, refused with its receipt and, once, where the plot's words are.
fn refused_plot(receipt: String) -> ErrorData {
    if receipt.contains(PLOT_WORDS) {
        invalid(receipt)
    } else {
        invalid(format!("{receipt} {PLOT_WORDS}"))
    }
}
/// The key the page's data holds the dry run's marks under (`look_payload` reads it).
const SEEN: &str = "seen";

/// A plot's `data`, read the way the server and the secret guard both read it (9.2): the lenient forms are
/// aliases on this one type, so the two cannot read a call differently.
#[derive(Debug, Clone, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct PlotData {
    /// What the figure shows, in 1 to 160 characters.
    pub title: String,
    /// Source, sample size or uncertainty, at most 200 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// What the reader needs to read the figure, at most 600 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// CSV text, rows [{...}], columns {"name": [...]}, several of those by name, or {"from": "<figure id>"}.
    /// `input` is the older spelling.
    #[serde(default, alias = "input", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Value")]
    pub table: Option<Value>,
    /// JavaScript that reads TABLE and chains layers, as plot({x: "dose", y: "viability"}).points().
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    /// The spelling with no code: [{"mark": "bars", "of": "mean"}, ...], with `plot`, `x`, `y` and `colors`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layers: Option<Vec<Value>>,
    /// Up to four controls under the figure, as a list or an object keyed by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Value")]
    pub controls: Option<Value>,
    /// What else the kit reads: `plot`, `x`, `y` and `colors` beside `layers`, and `height`.
    #[serde(flatten)]
    #[schemars(skip)]
    pub rest: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct RenderPlotParams {
    #[serde(deserialize_with = "common::de_flexible")]
    pub data: PlotData,
}

/// The figure a table borrows, while the agent has not put its data in: `{"from": "<figure id>"}`.
fn borrowed_figure(table: &Value) -> Option<&str> {
    fn link(value: &Value) -> Option<&str> {
        let map = value.as_object().filter(|map| map.len() == 1)?;
        map.get("from")?.as_str()
    }
    link(table).or_else(|| table.as_object()?.values().find_map(link))
}

/// What an offline page cannot load, as the script spells it.
fn plot_request(script: &str) -> Option<String> {
    use std::sync::LazyLock;
    static REQUEST: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r#"(?m)\bfetch\(|\bnew\s+(?:window\.)?(?:XMLHttpRequest|WebSocket|EventSource)\b|\bimport\s*\(|^\s*import\s[^(;\n]*["']"#,
        )
        .expect("request pattern")
    });
    let found = REQUEST.find(script)?.as_str().trim();
    Some(
        if found.starts_with("import") && !found.starts_with("import(") {
            "import".to_owned()
        } else {
            found.split_whitespace().collect::<Vec<_>>().join(" ")
        },
    )
}

/// The refusals of section 8, in its words.
fn check_plot(data: &PlotData) -> Result<(), ErrorData> {
    if data.title.trim().is_empty() {
        return Err(invalid("`title` is empty. Say what the figure shows."));
    }
    for (field, text, max) in [
        ("title", Some(&data.title), MAX_PLOT_TITLE),
        ("subtitle", data.subtitle.as_ref(), MAX_PLOT_SUBTITLE),
        ("caption", data.caption.as_ref(), MAX_PLOT_CAPTION),
    ] {
        let length = text.map_or(0, |text| text.chars().count());
        if length > max {
            return Err(invalid(format!(
                "`{field}` has {length} characters; the limit is {max}. Shorten it."
            )));
        }
    }
    let script = data.script.as_deref().map_or(0, str::len);
    if script > MAX_PLOT_SCRIPT {
        return Err(invalid(format!(
            "`script` is {} KiB; the limit is {} KiB. Shorten it or move data into `table`.",
            script.div_ceil(1024),
            MAX_PLOT_SCRIPT / 1024
        )));
    }
    let table = data
        .table
        .as_ref()
        .map_or(0, |table| table.to_string().len());
    if table > MAX_PLOT_TABLE {
        return Err(invalid(format!(
            "`table` is {} KiB; the limit is {} KiB. Summarize the data or leave out the columns the figure \
             does not use.",
            table.div_ceil(1024),
            MAX_PLOT_TABLE / 1024
        )));
    }
    let layers = data.layers.as_ref().map_or(0, Vec::len);
    if layers > MAX_PLOT_LAYERS {
        return Err(invalid(format!(
            "`layers` has {layers}; the limit is {MAX_PLOT_LAYERS}. Draw it with a script."
        )));
    }
    let controls = match &data.controls {
        None | Some(Value::Null) => 0,
        Some(Value::Array(list)) => list.len(),
        Some(Value::Object(named)) => named.len(),
        Some(_) => {
            return Err(invalid(
                "`controls` is a list of controls, or an object of them keyed by name.",
            ))
        }
    };
    if controls > MAX_PLOT_CONTROLS {
        return Err(invalid(format!(
            "controls: at most {MAX_PLOT_CONTROLS} fit under a figure, not {controls}."
        )));
    }
    check_plot_sizes(data)?;
    match (data.script.is_some(), data.layers.is_some()) {
        (true, true) => return Err(invalid("Give script or layers, not both.")),
        (false, false) => {
            return Err(invalid(
                "Give a script, as plot({x, y}).points(), or layers.",
            ))
        }
        _ => {}
    }
    if let Some(found) = data.script.as_deref().and_then(plot_request) {
        return Err(invalid(format!(
            "A figure runs offline: remove {found} and put the data in table."
        )));
    }
    // The agent puts a named figure's data here before the call; what is left names none of its own.
    if let Some(id) = data.table.as_ref().and_then(borrowed_figure) {
        return Err(invalid(format!(
            "No figure {} in this chat; send its data as `table`.",
            figure_id(Some(id))
        )));
    }
    Ok(())
}

/// How long a part of the call is as JSON.
fn json_len<T: Serialize + ?Sized>(value: &T) -> usize {
    serde_json::to_string(value).map_or(0, |text| text.len())
}

/// The size limits of the parts beside the table and the script, as JSON.
fn check_plot_sizes(data: &PlotData) -> Result<(), ErrorData> {
    let kib = |size: usize| size.div_ceil(1024);
    for (field, size, max, then) in [
        (
            "layers",
            data.layers.as_ref().map_or(0, json_len),
            MAX_PLOT_LAYERS_JSON,
            "Move data into `table`.",
        ),
        (
            "controls",
            data.controls.as_ref().map_or(0, json_len),
            MAX_PLOT_CONTROLS_JSON,
            "Give fewer options or values.",
        ),
    ] {
        if size > max {
            return Err(invalid(format!(
                "`{field}` is {} KiB as JSON; the limit is {} KiB. {then}",
                kib(size),
                max / 1024
            )));
        }
    }
    let other = json_len(&data.rest);
    if other <= MAX_PLOT_OTHER_JSON {
        return Ok(());
    }
    // The fields named largest first, so the one to shorten leads.
    let mut fields: Vec<(&String, usize)> = data
        .rest
        .iter()
        .map(|(name, value)| (name, json_len(value)))
        .collect();
    fields.sort_by_key(|(_, size)| std::cmp::Reverse(*size));
    let named = |name: &String| is_plain_text(name) && name.chars().count() <= 40;
    let said = match fields.as_slice() {
        [(name, _)] if named(name) => format!("`{name}` is"),
        [_] => "A field beside the table is".to_owned(),
        few if few.len() <= 4 && few.iter().all(|(name, _)| named(name)) => {
            let names: Vec<String> = few.iter().map(|(name, _)| format!("`{name}`")).collect();
            let (last, first) = names.split_last().expect("two or more fields");
            format!("{} and {last} are", first.join(", "))
        }
        [(name, _), rest @ ..] if named(name) => {
            format!("`{name}` and {} other fields are", rest.len())
        }
        _ => format!("The {} fields beside the table are", fields.len()),
    };
    let together = if fields.len() > 1 { " together" } else { "" };
    Err(invalid(format!(
        "{said} {} KiB as JSON{together}; the limit is {} KiB. Move data into `table`.",
        kib(other),
        MAX_PLOT_OTHER_JSON / 1024
    )))
}

/// The tables a plot reads, for text-only readers: "Table: 36 rows (genotype, treatment, weight)."
fn plot_tables(data: &Value) -> Option<String> {
    let table = data.get("table").or_else(|| data.get("input"))?;
    let one = |table: &Value| -> Option<(usize, Vec<String>)> {
        match table {
            Value::String(text) => {
                let mut lines = text.lines().filter(|line| !line.trim().is_empty());
                let head = lines.next()?;
                let split = if head.contains('\t') {
                    '\t'
                } else if head.contains(';') && !head.contains(',') {
                    ';'
                } else {
                    ','
                };
                let names = head
                    .split(split)
                    .map(|name| name.trim().trim_matches('"').to_owned())
                    .collect();
                Some((lines.count(), names))
            }
            Value::Array(rows) => {
                let mut names: Vec<String> = Vec::new();
                for row in rows.iter().filter_map(Value::as_object) {
                    for key in row.keys() {
                        if !names.contains(key) {
                            names.push(key.clone());
                        }
                    }
                }
                Some((rows.len(), names))
            }
            Value::Object(columns) if columns.values().any(Value::is_array) => {
                let rows = columns
                    .values()
                    .find_map(Value::as_array)
                    .map_or(0, Vec::len);
                Some((rows, columns.keys().cloned().collect()))
            }
            _ => None,
        }
    };
    let said = |(rows, names): (usize, Vec<String>)| {
        let names: Vec<String> = names
            .into_iter()
            .filter(|name| is_plain_text(name))
            .take(12)
            .collect();
        let rows = if rows == 1 {
            "1 row".to_owned()
        } else {
            format!("{rows} rows")
        };
        if names.is_empty() {
            rows
        } else {
            format!("{rows} ({})", names.join(", "))
        }
    };
    if let Some(found) = one(table) {
        return Some(format!("Table: {}.", said(found)));
    }
    let several: Vec<String> = table
        .as_object()?
        .iter()
        .filter(|(name, _)| is_plain_text(name))
        .filter_map(|(name, table)| Some(format!("{name}, {}", said(one(table)?))))
        .collect();
    (!several.is_empty()).then(|| format!("Tables: {}.", several.join("; ")))
}

/// What a plot stands for in text (6.8): the counts of its receipt and its tables. `data` is the object, opened by
/// `opened_arguments` when the call sent it as JSON in a string.
fn plot_summary(data: &Value, receipt: &str, caption: Option<&str>) -> String {
    let counts = receipt
        .split_once("Drawn: ")
        .map(|(_, after)| after.split_once('.').map_or(after, |(counts, _)| counts))
        .filter(|counts| is_plain_text(counts));
    let mut summary = match counts {
        Some(counts) => format!("Plot: {counts}."),
        None => "Plot.".to_owned(),
    };
    if let Some(tables) = plot_tables(data) {
        summary.push(' ');
        summary.push_str(&tables);
    }
    match caption.filter(|text| is_plain_text(text)) {
        Some(caption) => format!(
            "{summary} {}",
            caption.chars().take(2_000).collect::<String>()
        ),
        None => summary,
    }
}

#[tool_router(router = plot_router)]
impl A2uiRouter {
    #[doc = include_str!("figure/text/plot-guide.md")]
    #[tool(name = "render_plot")]
    pub async fn render_plot(
        &self,
        params: Parameters<RenderPlotParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let data = params.0.data;
        check_plot(&data)?;
        let mut page = serde_json::to_value(&data)
            .map_err(|e| invalid(format!("the plot's data could not be read: {e}")))?;
        // `seen` is what the dry run drew, which a look is judged against: only the worker's answer may give it,
        // never the call, or a look would be judged against marks the model made up.
        if let Some(page) = page.as_object_mut() {
            page.remove(SEEN);
        }
        // The dry run comes before the page: a script that fails or runs too long makes none (9.3).
        let label = match plot_runner::dry(&page).await {
            None => PLOT_UNCHECKED.to_owned(),
            Some(Err(sentence)) => return Err(invalid(sentence)),
            Some(Ok(answer)) if !answer.drawn => return Err(refused_plot(answer.receipt)),
            Some(Ok(answer)) => {
                // What a look is judged against, beside the call's data (6.1).
                page[SEEN] = answer.seen();
                format!("Plot created. {}", answer.receipt)
            }
        };
        let payload = js_data(&page)?;
        render(
            "ui://plot/figure",
            "plot",
            &label,
            include_str!("templates/plot_template.html"),
            &[Asset::Plot],
            &[("{{PLOT_DATA}}", &payload)],
        )
    }
}
