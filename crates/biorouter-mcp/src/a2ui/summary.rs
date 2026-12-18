use super::answer::{self, Place};
use super::{children, Surface};
use crate::autovisualiser::look;
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

// Some text-only clients subsequently render their transcript as Markdown.
// Escape link and code delimiters, including GFM's bare URL forms, so a
// citation stays readable without creating an active link or image.
fn inert(text: &str) -> String {
    static MARKUP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\[\]<>\\\x60@~]|://").unwrap());
    static WWW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(www)\.").unwrap());
    let escaped = MARKUP.replace_all(text, r"\$0");
    WWW.replace_all(&escaped, r"$1\.").into_owned()
}

fn plain(value: &Value) -> String {
    clipped(value, 240)
}

fn clipped(value: &Value, limit: usize) -> String {
    match value {
        Value::String(s) => {
            let mut chars = s.chars();
            let mut clipped = chars.by_ref().take(limit).collect::<String>();
            if chars.next().is_some() {
                clipped.push('…');
            }
            inert(&clipped.split_whitespace().collect::<Vec<_>>().join(" "))
        }
        Value::Number(n) => n.to_string(),
        Value::Bool(true) => "Yes".into(),
        Value::Bool(false) => "No".into(),
        _ => String::new(),
    }
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn labels(values: &Value, field: &str) -> String {
    let list = items(values);
    let mut s = list
        .iter()
        .take(8)
        .map(|v| {
            if field.is_empty() {
                plain(v)
            } else {
                plain(&v[field])
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    if list.len() > 8 {
        s.push_str(", …");
    }
    s
}

/// The names the app gives a color each, in turn, as its charts name them: each point's series in the order
/// they come, "Unlabeled" for none when there are several.
fn series_names(points: &[Value]) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for point in points {
        let name = point["series"].as_str().unwrap_or_default();
        if !seen.iter().any(|s| s == name) {
            seen.push(name.to_owned());
        }
    }
    let many = seen.len() > 1;
    seen.into_iter()
        .map(|s| {
            if s.is_empty() && many {
                "Unlabeled".into()
            } else {
                s
            }
        })
        .collect()
}

/// Past the palette's tenth color the app draws a series in its gray. One sentence says which, unless a look gives
/// other colors or a highlight that names a series makes the others gray on purpose.
fn crowded(c: &Value, what: &str, names: &[String]) -> Option<String> {
    let highlight = c["highlight"].as_str().map(str::trim).unwrap_or_default();
    if look::gives_colors(&c["look"])
        || names
            .iter()
            .any(|name| !highlight.is_empty() && name == highlight)
    {
        return None;
    }
    let past: Vec<String> = look::past_the_palette(names)
        .into_iter()
        .map(|at| inert(&look::series_name(&names[at])))
        .collect();
    look::past_the_palette_sentence(what, &past)
}

/// A line of text, and the sentence on series past the palette on its own line after it.
fn with_crowded(text: String, crowded: Option<String>) -> String {
    match crowded {
        Some(said) => format!("{text}\n{said}"),
        None => text,
    }
}

fn chart_points(c: &Value, chart: &str) -> String {
    let points = items(&c["points"]);
    let preview = points
        .iter()
        .take(3)
        .map(|p| {
            let name = plain(&p["label"]);
            let (x, y) = match c["component"].as_str() {
                Some("VolcanoPlot") => ("log2FoldChange", "pValue"),
                Some("ManhattanPlot") => ("position", "pValue"),
                _ => ("x", "y"),
            };
            format!("{name} ({}, {})", plain(&p[x]), plain(&p[y]))
                .trim_start()
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join(", ");
    let said = format!("{chart} · {} points · {preview}", points.len());
    match c["component"].as_str() {
        Some("LineChart" | "BarChart" | "ScatterPlot") => {
            with_crowded(said, crowded(c, "Series", &series_names(points)))
        }
        _ => said,
    }
}

fn describe(c: &Value, surface: &Surface) -> String {
    match c["component"].as_str().unwrap_or_default() {
        "Text" | "Notice" => plain(&c["text"]),
        "Button" => {
            let child = &surface.components[c["child"].as_str().unwrap_or_default()];
            format!("Suggested reply · {}", plain(&child["text"]))
        }
        "TextField" | "CheckBox" => {
            let label = plain(&c["label"]);
            let value = plain(&c["value"]);
            if value.is_empty() {
                label
            } else {
                format!("{label} · {value}")
            }
        }
        // It ends with the figure's caption, which only its page prints.
        "Figure" => clipped(&c["summary"], 1_000),
        "Heatmap" | "DataFrameViewer" => {
            let matrix = c["component"] == "Heatmap";
            let rows = items(if matrix { &c["values"] } else { &c["rows"] });
            let kind = if matrix { "Heatmap" } else { "Table" };
            let mut text = format!(
                "{kind} · {} rows × {} columns · {}",
                rows.len(),
                items(&c["columns"]).len(),
                labels(&c["columns"], "")
            );
            for (i, row) in rows.iter().take(3).enumerate() {
                text.push('\n');
                if matrix {
                    text.push_str(&plain(&c["rows"][i]));
                    text.push_str(" · ");
                }
                text.push_str(&labels(row, ""));
            }
            text
        }
        "NetworkGraph" | "PipelineGraph" => {
            let said = format!(
                "{} · {} nodes, {} edges · {}",
                if c["component"] == "PipelineGraph" {
                    "Pipeline"
                } else {
                    "Network"
                },
                items(&c["nodes"]).len(),
                items(&c["edges"]).len(),
                labels(&c["nodes"], "label"),
            );
            // As the app names its groups: a node's group, "Other" for one with none, "Nodes" when none has one.
            let nodes = items(&c["nodes"]);
            let group = |n: &Value| {
                n["group"]
                    .as_str()
                    .filter(|g| !g.is_empty())
                    .map(str::to_owned)
            };
            let grouped = nodes.iter().any(|n| group(n).is_some());
            let mut names: Vec<String> = Vec::new();
            for node in nodes {
                let name =
                    group(node).unwrap_or_else(|| if grouped { "Other" } else { "Nodes" }.into());
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            with_crowded(said, crowded(c, "Groups", &names))
        }
        "CodePreview" => format!("{} code · {}", plain(&c["language"]), plain(&c["code"])),
        "ArtifactViewer" => {
            let excerpt = c.get("description").unwrap_or(&c["content"]);
            format!("{} {}", plain(&c["name"]), plain(excerpt))
        }
        "KaplanMeierPlot" => {
            let said = format!(
                "Kaplan–Meier · {} series · {}",
                items(&c["series"]).len(),
                labels(&c["series"], "label")
            );
            let names: Vec<String> = (items(&c["series"]).iter())
                .map(|s| s["label"].as_str().unwrap_or_default().to_owned())
                .collect();
            with_crowded(said, crowded(c, "Series", &names))
        }
        "VolcanoPlot" => chart_points(c, "Volcano plot"),
        "ManhattanPlot" => chart_points(c, "Manhattan plot"),
        "LineChart" => chart_points(c, "Line chart"),
        "BarChart" => chart_points(c, "Bar chart"),
        "ScatterPlot" => chart_points(c, "Scatter plot"),
        "Histogram" => format!(
            "Histogram · {} values · {}",
            items(&c["values"]).len(),
            labels(&c["values"], "")
        ),
        _ => String::new(),
    }
}

fn parameter(field: &Value) -> String {
    let mut kind = plain(&field["type"]);
    if kind == "boolean" {
        kind.push_str(" (Yes or No)");
    }
    let requirement = if field["required"].as_bool().unwrap_or(false) {
        "required"
    } else {
        "optional"
    };
    let mut text = format!("{} · {kind} · {requirement}", plain(&field["label"]));
    for (key, label) in [("min", "minimum"), ("max", "maximum"), ("value", "default")] {
        if let Some(value) = field.get(key) {
            let value = plain(value);
            text.push_str(" · ");
            text.push_str(label);
            text.push(' ');
            text.push_str(if value.is_empty() { "empty" } else { &value });
        }
    }
    text
}

const MAX_CHARS: usize = 4096;
const MAX_LINES: usize = 64;
const OMITTED: &str = "… More content omitted.";

#[derive(Default)]
struct Summary {
    text: String,
    chars: usize,
    lines: usize,
}

impl Summary {
    // Charge separators and reserve space for the notice. Keep each option or
    // field intact so a cutoff cannot change a bound or split a Markdown escape.
    fn append(&mut self, separator: &str, text: &str) -> Option<()> {
        let chars = self.chars + separator.chars().count() + text.chars().count();
        if chars + 1 + OMITTED.chars().count() > MAX_CHARS {
            return None;
        }
        self.text.push_str(separator);
        self.text.push_str(text);
        self.chars = chars;
        Some(())
    }

    fn line(&mut self, text: &str) -> Option<()> {
        for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
            if self.lines == MAX_LINES {
                return None;
            }
            self.append(if self.lines == 0 { "" } else { "\n" }, line)?;
            self.lines += 1;
        }
        Some(())
    }

    fn choices(&mut self, options: &[Value]) -> Option<()> {
        self.append(" · ", "Choose one")?;
        for (index, option) in options.iter().enumerate() {
            // Select fields hold plain strings. A picker exposes only the
            // visible label, never its internal value or event context.
            let label = plain(option.get("label").unwrap_or(option));
            self.append(" · ", &format!("{}. {label}", index + 1))?;
        }
        Some(())
    }

    fn component(&mut self, c: &Value, surface: &Surface) -> Option<()> {
        self.line(&plain(&c["title"]))?;
        match c["component"].as_str() {
            Some("ParameterForm") => {
                self.line("Parameters · Reply with field values")?;
                for field in items(&c["fields"]) {
                    self.line(&parameter(field))?;
                    if let Some(options) = field.get("options") {
                        self.choices(items(options))?;
                    }
                }
            }
            Some("Decision") => {
                self.line(&plain(&c["question"]))?;
                self.choices(items(&c["choices"]))?;
            }
            Some("ChoicePicker") => {
                let options = items(&c["options"]);
                self.line(&plain(&c["label"]))?;
                if let Some(selected) = options.iter().find(|o| o["value"] == c["value"]) {
                    self.append(" · selected ", &plain(&selected["label"]))?;
                }
                self.choices(options)?;
            }
            Some("Question") => {
                let ask = answer::question(c, Place::Alone);
                self.line(&inert(&ask.map(|ask| ask.text).unwrap_or_default()))?;
            }
            Some("Form" | "Controls") => {
                for field in answer::fields(c) {
                    self.line(&inert(&field.text))?;
                }
                self.line(&plain(&c["note"]))?;
            }
            _ => self.line(&describe(c, surface))?,
        }
        self.line(&plain(&c["caption"]))
    }
}

pub(super) fn render(surfaces: &[Surface]) -> String {
    if surfaces.is_empty() {
        return "[A2UI display removed]".into();
    }
    let mut summary = Summary::default();
    for surface in surfaces {
        let mut stack = vec!["root"];
        while let Some(id) = stack.pop() {
            let c = &surface.components[id];
            if c["component"] != "Button" {
                let mut descendants: Vec<_> = children(c).collect();
                descendants.reverse();
                stack.extend(descendants);
            }
            if summary.component(c, surface).is_none() {
                if !summary.text.is_empty() {
                    summary.text.push(' ');
                }
                summary.text.push_str(OMITTED);
                return summary.text;
            }
        }
    }
    if summary.text.is_empty() {
        "[A2UI display]".into()
    } else {
        summary.text
    }
}
