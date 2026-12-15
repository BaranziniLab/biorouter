//! Internal figure renderers for the Biorouter A2UI capability.
//!
//! Reuse the original templates, input guards and sandboxed HTML resources for
//! existing figure and dashboard calls. Only the public entry points attach a surface.

mod common;
mod legacy_dashboard;
pub(crate) mod look;
mod spread;
mod survival;

pub use common::{html_from_result, inline_pinned_cdn_assets};

/// Source compatibility for callers that still import the old router name.
pub use crate::a2ui::tools::A2uiRouter as AutoVisualiserRouter;
use crate::a2ui::tools::{attach_figure, is_plain_text, A2uiRouter};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use common::{
    check_limit, html_escape, invalid, js_data, js_value, render, Asset, MAX_LABELS, MAX_LINKS,
    MAX_MARKERS, MAX_MATRIX_DIM, MAX_MERMAID_LEN, MAX_NODES, MAX_TREE_DEPTH, MAX_VALUES,
};
use indoc::indoc;
use rmcp::{
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ErrorData, ResourceContents},
    tool, tool_router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;

// ===========================================================================
// Shared enums (lenient parsing: accept any case / surrounding whitespace).
// ===========================================================================

/// Chart type for `show_chart`.
#[derive(Debug, Serialize, rmcp::schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ChartType {
    Line,
    Scatter,
    Bar,
}

impl<'de> Deserialize<'de> for ChartType {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Ok(
            match common::parse_keyword::<D::Error>(&s, &["line", "scatter", "bar"])?.as_str() {
                "scatter" => ChartType::Scatter,
                "bar" => ChartType::Bar,
                _ => ChartType::Line,
            },
        )
    }
}

impl ChartType {
    fn uri_slug(&self) -> &'static str {
        match self {
            ChartType::Line => "line",
            ChartType::Scatter => "scatter",
            ChartType::Bar => "bar",
        }
    }
}

/// Chart type for `render_donut`.
#[derive(Debug, Serialize, rmcp::schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DonutChartType {
    Doughnut,
    Pie,
}

impl<'de> Deserialize<'de> for DonutChartType {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Ok(
            match common::parse_keyword::<D::Error>(&s, &["doughnut", "pie", "donut"])?.as_str() {
                "pie" => DonutChartType::Pie,
                _ => DonutChartType::Doughnut,
            },
        )
    }
}

// ===========================================================================
// Parameter / data structs
// ===========================================================================

/// Sankey node structure
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct SankeyNode {
    /// The name of the node
    pub name: String,
    /// Optional category for the node
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
}

/// Sankey link structure
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct SankeyLink {
    /// Source node name
    pub source: String,
    /// Target node name
    pub target: String,
    /// Flow value
    pub value: f64,
}

/// Sankey data structure
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct SankeyData {
    /// Array of nodes
    pub nodes: Vec<SankeyNode>,
    /// Array of links between nodes
    pub links: Vec<SankeyLink>,
}

/// Parameters for render_sankey tool
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct RenderSankeyParams {
    /// The data for the Sankey diagram
    #[serde(deserialize_with = "common::de_flexible")]
    pub data: SankeyData,
}

/// Radar dataset structure
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct RadarDataset {
    /// Label for this dataset
    pub label: String,
    /// Data values for each category
    pub data: Vec<f64>,
}

/// Radar chart data structure
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct RadarData {
    /// Category labels
    pub labels: Vec<String>,
    /// Datasets to compare
    pub datasets: Vec<RadarDataset>,
}

/// Parameters for render_radar tool
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct RenderRadarParams {
    /// The data for the radar chart
    #[serde(deserialize_with = "common::de_flexible")]
    pub data: RadarData,
}

/// Data item for donut/pie charts - can be a number or labeled value
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
#[serde(untagged)]
pub enum DonutDataItem {
    /// Simple numeric value
    Number(f64),
    /// Labeled value with explicit label
    LabeledValue {
        /// Label for this data point
        label: String,
        /// Numeric value
        value: f64,
    },
}

/// Single donut/pie chart data
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct SingleDonutChart {
    /// Data values - can be numbers or objects with label and value
    pub data: Vec<DonutDataItem>,
    /// Optional chart title
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional chart type (doughnut or pie)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "type")]
    pub chart_type: Option<DonutChartType>,
    /// Optional labels array (used when data is just numbers)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<String>>,
}

/// Donut chart data wrapper - matches the old schema structure
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
#[serde(untagged)]
pub enum DonutChartData {
    /// Single donut chart
    Single(SingleDonutChart),
    /// Multiple donut charts
    Multiple(Vec<SingleDonutChart>),
}

/// Root structure for donut chart data - matches old schema
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct DonutData {
    /// The chart data (single or multiple charts)
    #[serde(deserialize_with = "common::de_flexible")]
    pub data: DonutChartData,
}

/// Parameters for render_donut tool
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct RenderDonutParams {
    /// The data for the donut/pie chart(s) - wrapped in data property
    #[serde(flatten)]
    pub data: DonutData,
}

/// Treemap node structure
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct TreemapNode {
    /// Name of the node
    pub name: String,
    /// Value for leaf nodes
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    /// Category for coloring
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// Children nodes
    #[serde(skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<TreemapNode>>,
}

/// Parameters for render_treemap tool
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct RenderTreemapParams {
    /// The hierarchical data for the treemap
    #[serde(deserialize_with = "common::de_flexible")]
    pub data: TreemapNode,
}

/// Chord diagram data structure
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct ChordData {
    /// Labels for each entity
    pub labels: Vec<String>,
    /// 2D matrix of flows (matrix[i][j] = flow from i to j)
    pub matrix: Vec<Vec<f64>>,
}

/// Parameters for render_chord tool
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct RenderChordParams {
    /// The data for the chord diagram
    #[serde(deserialize_with = "common::de_flexible")]
    pub data: ChordData,
}

/// Map marker structure
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct MapMarker {
    /// Latitude (required)
    pub lat: f64,
    /// Longitude (required)
    pub lng: f64,
    /// Location name
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Numeric value for sizing/coloring
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    /// Description text
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Text of the readout
    #[serde(skip_serializing_if = "Option::is_none")]
    pub popup: Option<String>,
    /// Only when the person asks for this color.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Custom marker label
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Map center point
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct MapCenter {
    /// Latitude
    pub lat: f64,
    /// Longitude
    pub lng: f64,
}

/// Map data structure
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct MapData {
    /// Array of markers
    pub markers: Vec<MapMarker>,
    /// Optional title for the map
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional subtitle
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// Optional center point
    #[serde(skip_serializing_if = "Option::is_none")]
    pub center: Option<MapCenter>,
    /// Optional initial zoom level
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zoom: Option<f64>,
    /// Optional boolean to auto-fit map to markers
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "autoFit")]
    pub auto_fit: Option<bool>,
}

/// Parameters for render_map tool
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct RenderMapParams {
    /// The data for the map visualization
    #[serde(deserialize_with = "common::de_flexible")]
    pub data: MapData,
}

/// Chart data point for scatter charts
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct ChartPoint {
    /// X coordinate
    pub x: f64,
    /// Y coordinate
    pub y: f64,
}

/// Chart dataset structure
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct ChartDataset {
    /// Label for this dataset
    pub label: String,
    /// Data points - can be numbers or x/y points
    pub data: ChartDataValues,
    /// Only when the person asks for this color.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "backgroundColor")]
    pub background_color: Option<String>,
    /// Only when the person asks for this color.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "borderColor")]
    pub border_color: Option<String>,
    /// Optional fill setting for area under the line
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill: Option<bool>,
    /// Error bars, one number for each value: the length of one side, such as its SD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Vec<f64>")]
    pub error: Option<Vec<Option<f64>>>,
    /// Or where each error bar ends on the value axis: `low` and `high`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Vec<f64>")]
    pub low: Option<Vec<Option<f64>>>,
    /// See `low`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Vec<f64>")]
    pub high: Option<Vec<Option<f64>>>,
    /// The raw values behind each value, one list for each label, drawn as small points. `data` and `error` may then be left out: the mean and the spread `error_is` names are worked out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points: Option<Vec<Vec<f64>>>,
}

/// Chart data values - can be simple numbers or x/y points
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
#[serde(untagged)]
pub enum ChartDataValues {
    /// Simple numeric values (for line/bar charts with labels)
    Numbers(Vec<f64>),
    /// X/Y points (for scatter charts or line charts without labels)
    Points(Vec<ChartPoint>),
}

/// Move the first present alias onto `to`, if `to` is not already there.
fn adopt_alias(map: &mut serde_json::Map<String, Value>, aliases: &[&str], to: &str) {
    if map.contains_key(to) {
        return;
    }
    if let Some(value) = aliases.iter().find_map(|key| map.remove(*key)) {
        map.insert(to.to_string(), value);
    }
}

/// Read a long-form row: `{"label": "a", "value": 1}` and its spellings.
fn long_form_row(row: &Value) -> Option<(Value, Value)> {
    let row = row.as_object()?;
    let label = ["label", "name", "category", "x", "group"]
        .iter()
        .find_map(|key| row.get(*key))?;
    let value = ["value", "y", "count", "mean"]
        .iter()
        .find_map(|key| row.get(*key).cloned())
        // Raw values stand for their mean.
        .or_else(|| spread::has_raw(row).then_some(Value::Null))?;
    Some((label.clone(), value))
}

/// Reshape one dataset, lifting anything that belongs to the chart out of it.
///
/// Returns the labels the dataset's own points carried, if it turned out to be
/// holding the category axis (`[{"x": "a", "y": 1}]` with a NON-numeric `x` is
/// a labelled series written as points, not a scatter).
fn normalize_chart_dataset(entry: &mut Value, lifted_type: &mut Option<Value>) -> Option<Value> {
    let map = entry.as_object_mut()?;
    adopt_alias(map, &["name", "title", "series"], "label");
    adopt_alias(map, &["values", "y", "mean", "means"], "data");
    // One list for each label is the raw values behind the series, which `spread` reads.
    if !map.get("points").is_some_and(spread::is_raw) {
        adopt_alias(map, &["points"], "data");
    }
    // A per-dataset `type` is Chart.js's per-series override, but a model that
    // wrote it INSTEAD of the chart's own `type` meant the chart's.
    if let Some(kind) = map.remove("type").or_else(|| map.remove("chart_type")) {
        lifted_type.get_or_insert(kind);
    }
    map.entry("label")
        .or_insert_with(|| Value::String("Value".to_string()));

    let points = map.get("data")?.as_array()?.clone();
    if points.is_empty() || !points.iter().all(|p| long_form_row(p).is_some()) {
        return None;
    }
    spread::carry(&points, map);
    // Numeric `x` really is a scatter; leave `ChartDataValues::Points` to it.
    if points
        .iter()
        .all(|p| p.get("x").is_some_and(Value::is_number))
    {
        return None;
    }
    let (labels, values): (Vec<Value>, Vec<Value>) =
        points.iter().filter_map(long_form_row).unzip();
    map.insert("data".to_string(), Value::Array(values));
    Some(Value::Array(labels))
}

/// Reshape the chart payload a model actually sends into the documented one.
///
/// ⚠ Every rule below is a payload MEASURED coming out of Versa GPT-5.5 on the
/// prompt "render a bar chart of three values a=1, b=2, c=3" — ten rejected
/// calls over six runs, not a guess at what a model might do. The shapes, by
/// frequency: the whole series written long-form as `data: [{label, value}]`
/// with no `datasets` at all (5); `chart_type` for `type` (4); `{x, y}` points
/// whose `x` is a CATEGORY string rather than a number (3); `name` for a
/// dataset's `label` and `values` for its `data` (1 each); and `x_label` /
/// `xLabel` for `xAxisLabel`. That last one was not one of the ten rejections
/// and could not be: `ChartData` sets no `deny_unknown_fields`, so serde drops
/// the key and leaves `x_axis_label` at `None`. It is a silent QUALITY loss on a
/// payload that is otherwise valid — the axis titles the model wrote simply do
/// not reach the figure — which is why it is fixed here but carries no count.
///
/// ⚠ It never GUESSES the chart type. Every measured payload stated it —
/// under `chart_type`, or inside a dataset — so this moves it rather than
/// choosing one. A payload that names no type anywhere is still refused, with
/// the message that names the kind and `describe_figure`: drawing the wrong
/// chart is worse than one more round trip.
fn normalize_chart_data(value: Value) -> Value {
    let mut value = match de_stringified(value) {
        Value::Object(map) => map,
        other => return other,
    };

    adopt_alias(&mut value, &["chart_type", "chartType"], "type");
    adopt_alias(&mut value, &["series", "dataSets"], "datasets");
    adopt_alias(
        &mut value,
        &["x_axis_label", "xLabel", "x_label", "xaxis_label"],
        "xAxisLabel",
    );
    adopt_alias(
        &mut value,
        &["y_axis_label", "yLabel", "y_label", "yaxis_label"],
        "yAxisLabel",
    );

    // Long form: one series written as rows, with `data` where `datasets` goes.
    if !value.contains_key("datasets") {
        if let Some(rows) = value.get("data").and_then(Value::as_array) {
            if !rows.is_empty() && rows.iter().all(|row| long_form_row(row).is_some()) {
                let (labels, values): (Vec<Value>, Vec<Value>) =
                    rows.iter().filter_map(long_form_row).unzip();
                let label = value
                    .get("yAxisLabel")
                    .and_then(Value::as_str)
                    .unwrap_or("Value")
                    .to_string();
                let mut dataset = serde_json::Map::new();
                spread::carry(rows, &mut dataset);
                dataset.insert("label".to_string(), label.into());
                dataset.insert("data".to_string(), Value::Array(values));
                value.remove("data");
                value
                    .entry("labels")
                    .or_insert_with(|| Value::Array(labels));
                value.insert("datasets".to_string(), json!([dataset]));
            }
        }
    }

    let mut lifted_type = None;
    let mut lifted_labels = None;
    if let Some(Value::Array(datasets)) = value.get_mut("datasets") {
        for entry in datasets.iter_mut() {
            if let Some(labels) = normalize_chart_dataset(entry, &mut lifted_type) {
                lifted_labels.get_or_insert(labels);
            }
        }
    }
    if let Some(kind) = lifted_type {
        value.entry("type").or_insert(kind);
    }
    if let Some(labels) = lifted_labels {
        value.entry("labels").or_insert(labels);
    }
    Value::Object(value)
}

/// The derived half of [`ChartData`]'s hand-written `Deserialize`.
#[derive(Deserialize)]
struct ChartDataRaw {
    #[serde(rename = "type")]
    chart_type: ChartType,
    datasets: Vec<ChartDataset>,
    #[serde(default)]
    labels: Option<Vec<String>>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    subtitle: Option<String>,
    #[serde(default, rename = "xAxisLabel")]
    x_axis_label: Option<String>,
    #[serde(default, rename = "yAxisLabel")]
    y_axis_label: Option<String>,
    #[serde(default)]
    error_is: Option<String>,
}

impl<'de> Deserialize<'de> for ChartData {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error as DeError;
        let mut chart = normalize_chart_data(Value::deserialize(d)?);
        let worked_out = match &mut chart {
            Value::Object(chart) => spread::settle(chart).map_err(DeError::custom)?,
            _ => None,
        };
        let raw: ChartDataRaw = serde_json::from_value(chart).map_err(DeError::custom)?;
        Ok(ChartData {
            chart_type: raw.chart_type,
            datasets: raw.datasets,
            labels: raw.labels,
            title: raw.title,
            subtitle: raw.subtitle,
            x_axis_label: raw.x_axis_label,
            y_axis_label: raw.y_axis_label,
            error_is: raw.error_is,
            worked_out,
        })
    }
}

/// Chart data structure
#[derive(Debug, Serialize, rmcp::schemars::JsonSchema)]
pub struct ChartData {
    /// Chart type
    #[serde(rename = "type")]
    pub chart_type: ChartType,
    /// Datasets to display
    pub datasets: Vec<ChartDataset>,
    /// Optional labels for x-axis (for line/bar charts)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<String>>,
    /// Optional chart title
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional subtitle
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// Optional x-axis label
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "xAxisLabel")]
    pub x_axis_label: Option<String>,
    /// Optional y-axis label
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "yAxisLabel")]
    pub y_axis_label: Option<String>,
    /// What the error bars show: "SD", "SEM", "95% CI" or your own words. The figure then says it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_is: Option<String>,
    /// Numbers worked out here from raw values, for the model that has not seen them.
    #[serde(skip)]
    #[schemars(skip)]
    pub worked_out: Option<String>,
}

/// Parameters for show_chart tool
#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct ShowChartParams {
    /// The data for the chart
    #[serde(deserialize_with = "common::de_flexible")]
    pub data: ChartData,
}

/// Parameters for render_mermaid tool
#[derive(Debug, Serialize, rmcp::schemars::JsonSchema)]
pub struct RenderMermaidParams {
    /// The Mermaid diagram code to render
    pub mermaid_code: String,
}

/// The keys a model reaches for when it hands over a Mermaid diagram.
///
/// `data` is on the list because `render_figure` documents every kind's payload
/// as `data`, and `mermaid` is the one kind whose underlying tool does not have
/// a field by that name — so a model that followed the instructions exactly
/// sends `{"data": "<source>"}` to a tool declaring `mermaid_code`.
const MERMAID_SOURCE_KEYS: [&str; 5] = ["mermaid_code", "code", "source", "diagram", "data"];

/// How far to dig for the source before giving up. Depth 0 is the whole payload,
/// so `{"data": {"mermaid_code": "<source>"}}` reaches the string at depth 2 and
/// a stringified wrapper around it adds one more. The cap is there so a
/// self-referential or deeply nested payload cannot recurse without bound.
const MERMAID_MAX_DEPTH: usize = 3;

/// Dig the diagram source out of whatever shape it arrived in.
///
/// Returns `None` when there is no string anywhere the source could be, which is
/// the only case that should be an error — rendering an empty diagram instead
/// would look like the tool worked.
fn mermaid_source(value: &Value, depth: usize) -> Option<String> {
    if depth > MERMAID_MAX_DEPTH {
        return None;
    }
    match value {
        // A Mermaid source is never a JSON object, so a string that parses as
        // one is a stringified payload (some models stringify nested tool-call
        // arguments) rather than a diagram. Anything else is the diagram.
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(inner @ Value::Object(_)) => mermaid_source(&inner, depth + 1),
            _ => Some(s.clone()),
        },
        Value::Object(map) => MERMAID_SOURCE_KEYS
            .iter()
            .find_map(|key| map.get(*key))
            .and_then(|inner| mermaid_source(inner, depth + 1)),
        _ => None,
    }
}

/// Accept a Mermaid diagram however the caller spelled it.
///
/// ⚠ This leniency lives on the parameter struct, not on one caller, because
/// `render_mermaid` has four doors and only one of them used to reshape the
/// payload: `render_figure` (which documents the payload as `data`), a dashboard
/// panel naming `render_mermaid` outright, a `kind`-only dashboard panel that
/// `DashboardFigure` resolves to `render_mermaid`, and Application Drafter's
/// `ui_figure`. Reshaping at a single door left the other three handing this
/// struct a `{"data": …}` it refused, and — once the refusal was rephrased
/// against `render_figure` — refused with advice to go and check a schema the
/// caller had already followed.
impl<'de> Deserialize<'de> for RenderMermaidParams {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error as DeError;
        let value = Value::deserialize(d)?;
        mermaid_source(&value, 0)
            .map(|mermaid_code| RenderMermaidParams { mermaid_code })
            .ok_or_else(|| {
                DeError::custom(
                    "a Mermaid diagram is its source text: pass the source string itself, or an \
                     object carrying it under `mermaid_code` (`code`, `source`, `diagram` and \
                     `data` are accepted too)",
                )
            })
    }
}

// ===========================================================================
// Router
// ===========================================================================

#[tool_router(router = tool_router)]
impl A2uiRouter {
    pub fn new() -> Self {
        let instructions = indoc! {r#"
            Put data in the answer itself, by the lightest route that fits:
            1. A table, simple chart, graph, form or choice: an A2UI Express block in your answer, or `present_surface` with raw `express` source. `describe_catalog` lists the components.
            2. One figure of a kind below: `render_figure`.
            3. Two or more figures that tell one story: call `render_dashboard` once, with a caption for every figure and a summary.
            4. A view no kind covers, such as linked charts or a model to explore: `render_figure` with kind `custom` and your own HTML, CSS and script.
            5. A page the person wants as a file: write an `.html` file with the file tools.
            6. Something with its own agent, saved data or several screens: an application, not a figure.

            Figures, reports and custom views appear in the answer where you make them. To change the data of one, call the same tool again with its `id` and the whole payload; a request about how it looks (color, size, a highlight, text) is a look: send the `id` and a `look`, never the data again. When the look line says something was not done as asked, tell the person. Do not draw a figure again to show or confirm it, and do not claim you looked at it unless you did.

            ## Style
            The defaults are right for scientific work; override them only when asked. Title says what is shown. A number axis carries a title with its unit; an axis of names needs none. Start bars at zero. Few groups: label them directly. Use color only for meaning, never red with green. One unit per figure. Prefer bars to pies. Put source, sample size or uncertainty in the subtitle, and never invent them.

            ## Kinds
            Call `describe_figure` with a kind for its exact `data` and an example.
            - Compare and distribute: chart (line, bar, scatter; error bars: `error`, or `low` and `high`), histogram, boxplot, bubble, area, radar, donut, gauge
            - Biomedical: volcano, manhattan, kaplan_meier (survival, number at risk), forest
            - Relations and matrices: network, sankey, chord, heatmap, treemap, sunburst, dendrogram, wordcloud, calendar_heatmap
            - Diagrams: flowchart, sequence, gantt, timeline, mindmap, er_diagram, state_diagram, class_diagram, mermaid (source)
            - Maps: map (points), choropleth (regions)
            - Your own: custom

            Views run offline in a sandbox. Never put links, remote files, credentials or permission requests in them.
        "#}
        .trim_end()
        .to_owned();

        Self {
            // Keep all 33 schemas available to `describe_figure` without
            // spending a provider tool slot on each underlying renderer.
            tool_router: Self::surface_router() + Self::dashboard_router() + Self::entry_router(),
            figure_router: Self::tool_router()
                + Self::diagrams_router()
                + Self::charts_router()
                + Self::d3_router()
                + Self::geo_router()
                + Self::custom_router(),
            instructions,
        }
    }

    /// show a Sankey diagram from flow data
    #[tool(
        name = "render_sankey",
        description = r#"show a Sankey diagram from flow data
The data must contain:
- nodes: Array of objects with 'name' and optional 'category' properties
- links: Array of objects with 'source', 'target', and 'value' properties

Example:
{
  "nodes": [
    {"name": "Source A", "category": "source"},
    {"name": "Target B", "category": "target"}
  ],
  "links": [
    {"source": "Source A", "target": "Target B", "value": 100}
  ]
}"#
    )]
    pub async fn render_sankey(
        &self,
        params: Parameters<RenderSankeyParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let data = &params.0.data;
        if data.nodes.is_empty() {
            return Err(invalid("Sankey diagram requires at least one node."));
        }
        if data.links.is_empty() {
            return Err(invalid("Sankey diagram requires at least one link."));
        }
        check_limit(data.nodes.len(), MAX_NODES, "nodes")?;
        check_limit(data.links.len(), MAX_LINKS, "links")?;
        // Every link must reference an existing node, else D3 sankey throws.
        let names: std::collections::HashSet<&str> =
            data.nodes.iter().map(|n| n.name.as_str()).collect();
        for link in &data.links {
            if !names.contains(link.source.as_str()) {
                return Err(invalid(format!(
                    "Sankey link references unknown source node '{}'. Add it to 'nodes'.",
                    link.source
                )));
            }
            if !names.contains(link.target.as_str()) {
                return Err(invalid(format!(
                    "Sankey link references unknown target node '{}'. Add it to 'nodes'.",
                    link.target
                )));
            }
        }
        let data_json = js_value(data)?;
        render(
            "ui://sankey/diagram",
            "sankey",
            "Sankey diagram created.",
            include_str!("templates/sankey_template.html"),
            &[Asset::D3, Asset::D3Sankey],
            &[("{{SANKEY_DATA}}", &data_json)],
        )
    }

    /// show a radar chart (spider chart) for multi-dimensional data comparison
    #[tool(
        name = "render_radar",
        description = r#"show a radar chart (spider chart) for multi-dimensional data comparison

The data must contain:
- labels: Array of strings representing the dimensions/axes
- datasets: Array of dataset objects with 'label' and 'data' properties

Example:
{
  "labels": ["Speed", "Strength", "Endurance", "Agility", "Intelligence"],
  "datasets": [
    {"label": "Player 1", "data": [85, 70, 90, 75, 80]},
    {"label": "Player 2", "data": [75, 85, 80, 90, 70]}
  ]
}"#
    )]
    pub async fn render_radar(
        &self,
        params: Parameters<RenderRadarParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let data = &params.0.data;
        if data.labels.is_empty() {
            return Err(invalid("Radar chart requires at least one axis label."));
        }
        if data.datasets.is_empty() {
            return Err(invalid("Radar chart requires at least one dataset."));
        }
        check_limit(data.labels.len(), MAX_LABELS, "axes")?;
        for ds in &data.datasets {
            if ds.data.len() != data.labels.len() {
                return Err(invalid(format!(
                    "Dataset '{}' has {} values but there are {} axis labels; they must match.",
                    ds.label,
                    ds.data.len(),
                    data.labels.len()
                )));
            }
        }
        let data_json = js_value(data)?;
        render(
            "ui://radar/chart",
            "radar",
            "Radar chart created.",
            include_str!("templates/radar_template.html"),
            &[],
            &[("{{RADAR_DATA}}", &data_json)],
        )
    }

    /// show pie or donut charts for categorical data visualization
    #[tool(
        name = "render_donut",
        description = r#"show pie or donut charts for categorical data visualization
Supports single or multiple charts in a grid layout.

Each chart should contain:
- data: Array of values or objects with 'label' and 'value'
- type: Optional 'doughnut' (default) or 'pie'
- title: Optional chart title
- labels: Optional array of labels (if data is just numbers)

Example single chart:
{"title": "Budget", "type": "doughnut", "data": [
  {"label": "Marketing", "value": 25000},
  {"label": "Development", "value": 35000}
]}

Example multiple charts:
[{"title": "Q1 Sales", "labels": ["Product A", "Product B"], "data": [45000, 38000]}]"#
    )]
    pub async fn render_donut(
        &self,
        params: Parameters<RenderDonutParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let chart_data = &params.0.data.data;
        let charts: Vec<&SingleDonutChart> = match chart_data {
            DonutChartData::Single(c) => vec![c],
            DonutChartData::Multiple(v) => v.iter().collect(),
        };
        if charts.is_empty() {
            return Err(invalid("Donut chart requires at least one chart."));
        }
        for c in &charts {
            if c.data.is_empty() {
                return Err(invalid(
                    "Each donut/pie chart requires at least one data value.",
                ));
            }
            check_limit(c.data.len(), MAX_LABELS, "slices")?;
        }
        let data_json = js_value(chart_data)?;
        render(
            "ui://donut/chart",
            "donut",
            "Donut/pie chart created.",
            include_str!("templates/donut_template.html"),
            &[],
            &[("{{CHARTS_DATA}}", &data_json)],
        )
    }

    /// show a treemap visualization for hierarchical data
    #[tool(
        name = "render_treemap",
        description = r#"show a treemap visualization for hierarchical data with proportional area representation as boxes

The data should be a hierarchical structure with:
- name: Name of the node (required)
- value: Numeric value for leaf nodes (optional for parent nodes)
- children: Array of child nodes (optional)
- category: Category for coloring (optional)

Example:
{
  "name": "Root",
  "children": [
    {"name": "Group A", "children": [
      {"name": "Item 1", "value": 100, "category": "Type1"},
      {"name": "Item 2", "value": 200, "category": "Type2"}
    ]},
    {"name": "Item 3", "value": 150, "category": "Type1"}
  ]
}"#
    )]
    pub async fn render_treemap(
        &self,
        params: Parameters<RenderTreemapParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let data = &params.0.data;
        let (count, depth) = treemap_stats(data, 1);
        check_limit(count, MAX_NODES, "nodes")?;
        if depth > MAX_TREE_DEPTH {
            return Err(invalid(format!(
                "Treemap nesting depth {depth} exceeds the maximum of {MAX_TREE_DEPTH}."
            )));
        }
        let data_json = js_value(data)?;
        render(
            "ui://treemap/visualization",
            "treemap",
            "Treemap created.",
            include_str!("templates/treemap_template.html"),
            &[],
            &[("{{TREEMAP_DATA}}", &data_json)],
        )
    }

    /// Show a chord diagram visualization for relationships and flows
    #[tool(
        name = "render_chord",
        description = r#"Show a chord diagram visualization for showing relationships and flows between entities.

The data must contain:
- labels: Array of strings representing the entities
- matrix: 2D array of numbers representing flows (matrix[i][j] = flow from i to j)

Example:
{
  "labels": ["North America", "Europe", "Asia", "Africa"],
  "matrix": [
    [0, 15, 25, 8],
    [18, 0, 20, 12],
    [22, 18, 0, 15],
    [5, 10, 18, 0]
  ]
}"#
    )]
    pub async fn render_chord(
        &self,
        params: Parameters<RenderChordParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let data = &params.0.data;
        let n = data.labels.len();
        if n == 0 {
            return Err(invalid("Chord diagram requires at least one label."));
        }
        check_limit(n, MAX_MATRIX_DIM, "labels")?;
        if data.matrix.len() != n {
            return Err(invalid(format!(
                "Chord matrix must be square: {} rows for {} labels.",
                data.matrix.len(),
                n
            )));
        }
        for (i, row) in data.matrix.iter().enumerate() {
            if row.len() != n {
                return Err(invalid(format!(
                    "Chord matrix row {i} has {} entries but must have {n} (one per label).",
                    row.len()
                )));
            }
        }
        let data_json = js_value(data)?;
        render(
            "ui://chord/diagram",
            "chord",
            "Chord diagram created.",
            include_str!("templates/chord_template.html"),
            &[Asset::D3],
            &[("{{CHORD_DATA}}", &data_json)],
        )
    }

    /// show an interactive map visualization with location markers
    #[tool(
        name = "render_map",
        description = r#"Show places on an offline map with coordinates and generalized coastlines. A readout gives each marker's name, value and text, which is plain text.

The data must contain:
- markers: Array of objects with 'lat', 'lng', and optional properties
- title/subtitle: Optional strings
- center: Optional center point {lat, lng}
- zoom: Optional initial zoom level (default 4)
- autoFit: Optional boolean (default true)

Marker properties: lat (required), lng (required), name, value, description, popup, color, label

Example:
{"title": "Store Locations", "markers": [
  {"lat": 37.7749, "lng": -122.4194, "name": "SF Store", "value": 150000},
  {"lat": 40.7128, "lng": -74.0060, "name": "NYC Store", "value": 200000}
]}"#
    )]
    pub async fn render_map(
        &self,
        params: Parameters<RenderMapParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let data = &params.0.data;
        if data.markers.is_empty() {
            return Err(invalid("Map requires at least one marker."));
        }
        check_limit(data.markers.len(), MAX_MARKERS, "markers")?;
        for m in &data.markers {
            if !m.lat.is_finite() || m.lat < -90.0 || m.lat > 90.0 {
                return Err(invalid(format!(
                    "Marker latitude {} is out of range (-90..90).",
                    m.lat
                )));
            }
            if !m.lng.is_finite() || m.lng < -180.0 || m.lng > 180.0 {
                return Err(invalid(format!(
                    "Marker longitude {} is out of range (-180..180).",
                    m.lng
                )));
            }
        }
        let data_json = js_value(data)?;
        render(
            "ui://map/visualization",
            "map",
            "Map created.",
            include_str!("templates/map_template.html"),
            &[Asset::Land],
            &[("{{MAP_DATA}}", &data_json)],
        )
    }

    /// show a Mermaid diagram from Mermaid syntax
    #[tool(
        name = "render_mermaid",
        description = r#"show a Mermaid diagram from raw Mermaid syntax

Provide the Mermaid code as a string. Supports flowcharts, sequence diagrams, Gantt charts, etc.
Use local, static diagrams without configuration, links, callbacks or image nodes.
Prefer structured figure kinds such as flowchart, gantt or sequence.

Example:
graph TD;
    A-->B;
    A-->C;
    B-->D;
    C-->D;
"#
    )]
    pub async fn render_mermaid(
        &self,
        params: Parameters<RenderMermaidParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.render_mermaid_source(&params.0.mermaid_code, "Mermaid Diagram", None)
    }

    /// show interactive line, scatter, or bar charts
    #[tool(
        name = "show_chart",
        description = r#"show interactive line, scatter, or bar charts

Required: type ('line', 'scatter', or 'bar'), datasets array
Optional: labels, title, subtitle, xAxisLabel, yAxisLabel
Error bars, in each dataset: error (one number for each value), or low and high (where they end). Say what they show in error_is: "SD", "SEM", "95% CI". points: the raw values, one list for each label.
Use an informative title, meaningful series names, and axis titles in Title Case with the unit in parentheses: "Concentration (mg/L)".
The default is a minimal academic figure with readable text and restrained colors.
Keep different units in separate figures; omit a subtitle if it adds no evidence or context.

Example:
{
  "type": "line",
  "title": "Monthly Sales",
  "labels": ["Jan", "Feb", "Mar"],
  "datasets": [{"label": "Product A", "data": [65, 59, 80]}]
}
With error bars: {"type": "bar", "labels": ["Control", "Treated"], "error_is": "SD", "datasets": [{"label": "IL-6", "data": [4.2, 6.8], "error": [0.6, 0.9]}]}"#
    )]
    pub async fn show_chart(
        &self,
        params: Parameters<ShowChartParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let data = &params.0.data;
        if data.datasets.is_empty() {
            return Err(invalid("Chart requires at least one dataset."));
        }
        let raw = data.datasets.iter().flat_map(|d| d.points.iter().flatten());
        check_limit(raw.map(Vec::len).sum(), MAX_VALUES, "raw points")?;
        let mut label = "Chart created.".to_owned();
        if let Some(worked_out) = &data.worked_out {
            label = format!("{label} {worked_out}");
        }
        let unsaid = data.error_is.is_none() && data.datasets.iter().any(|d| d.low.is_some());
        if unsaid {
            label.push_str(" The figure does not say what its error bars show: add error_is.");
        }
        let data_json = js_value(data)?;
        let uri = format!("ui://{}/chart", data.chart_type.uri_slug());
        render(
            &uri,
            "chart",
            &label,
            include_str!("templates/chart_template.html"),
            &[],
            &[("{{CHART_DATA}}", &data_json)],
        )
    }

    // -- internal helpers ---------------------------------------------------

    /// Render Mermaid source through the mermaid template (shared by every
    /// Mermaid-backed tool). `source` is injected as a safely-escaped JS string.
    /// `payload` is what the source was written from, as JSON: the page finds the
    /// marks a look names in it.
    fn render_mermaid_source(
        &self,
        source: &str,
        title: &str,
        payload: Option<&str>,
    ) -> Result<CallToolResult, ErrorData> {
        let trimmed = source.trim();
        if trimmed.is_empty() {
            return Err(invalid("Mermaid diagram requires non-empty source."));
        }
        if trimmed.len() > MAX_MERMAID_LEN {
            return Err(invalid(format!(
                "Mermaid source is too large ({} bytes, max {MAX_MERMAID_LEN}).",
                trimmed.len()
            )));
        }
        // Directives and YAML front matter can reconfigure the renderer.
        // Exclude interactive directives and external assets before Mermaid
        // parses them, including image nodes and user-supplied CSS URLs.
        static ACTIVE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(
                r"(?im)^\s*---\s*$|%%\s*\{|(?:^|;)\s*(?:click|link|links|href|callback)\s+|[,{]\s*img\s*:|@import\b|\burl\s*\(|!\[[^\]]*\]\(",
            ).expect("diagram directive pattern")
        });
        if ACTIVE.is_match(trimmed) {
            return Err(invalid("Use an offline Mermaid diagram without configuration, external assets, links or callbacks."));
        }
        let code_json = js_data(&Value::String(trimmed.to_string()))?;
        let title = html_escape(title).replace('{', "&#123;");
        // The payload has no slot in the page, so it goes first: the diagram's words may spell one.
        let mut subs: Vec<(&str, &str)> = Vec::new();
        subs.extend(payload.map(|json| ("{{DIAGRAM_DATA}}", json)));
        subs.extend([
            ("{{TITLE}}", title.as_str()),
            ("{{MERMAID_CODE}}", &code_json),
        ]);
        render(
            "ui://mermaid/diagram",
            "mermaid",
            "Diagram created.",
            include_str!("templates/mermaid_template.html"),
            &[Asset::Mermaid],
            &subs,
        )
    }
}

/// Count nodes and maximum depth of a treemap tree.
fn treemap_stats(node: &TreemapNode, depth: usize) -> (usize, usize) {
    let mut count = 1;
    let mut max_depth = depth;
    if let Some(children) = &node.children {
        for child in children {
            let (c, d) = treemap_stats(child, depth + 1);
            count += c;
            max_depth = max_depth.max(d);
        }
    }
    (count, max_depth)
}

include!("tools_extra.rs");
include!("tools_custom.rs");
include!("tools_dashboard.rs");

#[cfg(test)]
mod tests;
