use super::{children, Surface};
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
    match value {
        Value::String(s) => {
            let mut chars = s.chars();
            let mut clipped = chars.by_ref().take(240).collect::<String>();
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
    format!("{chart} · {} points · {preview}", points.len())
}

fn describe(c: &Value, surface: &Surface) -> String {
    match c["component"].as_str().unwrap_or_default() {
        "Text" | "Notice" => plain(&c["text"]),
        "Button" => {
            let child = &surface.components[c["child"].as_str().unwrap_or_default()];
            format!("Suggested reply · {}", plain(&child["text"]))
        }
        "Decision" => format!(
            "{} · {}",
            plain(&c["question"]),
            labels(&c["choices"], "label")
        ),
        "TextField" | "CheckBox" => {
            let label = plain(&c["label"]);
            let value = plain(&c["value"]);
            if value.is_empty() {
                label
            } else {
                format!("{label} · {value}")
            }
        }
        "ChoicePicker" => format!(
            "{} · {}",
            plain(&c["label"]),
            labels(&c["options"], "label")
        ),
        "Figure" => plain(&c["summary"]),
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
        "NetworkGraph" | "PipelineGraph" => format!(
            "{} · {} nodes, {} edges · {}",
            if c["component"] == "PipelineGraph" {
                "Pipeline"
            } else {
                "Network"
            },
            items(&c["nodes"]).len(),
            items(&c["edges"]).len(),
            labels(&c["nodes"], "label"),
        ),
        "ParameterForm" => format!("Parameters · {}", labels(&c["fields"], "label")),
        "CodePreview" => format!("{} code · {}", plain(&c["language"]), plain(&c["code"])),
        "ArtifactViewer" => {
            let excerpt = c.get("description").unwrap_or(&c["content"]);
            format!("{} {}", plain(&c["name"]), plain(excerpt))
        }
        "KaplanMeierPlot" => format!(
            "Kaplan–Meier · {} series · {}",
            items(&c["series"]).len(),
            labels(&c["series"], "label")
        ),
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

pub(super) fn render(surfaces: &[Surface]) -> String {
    if surfaces.is_empty() {
        return "[A2UI display removed]".into();
    }
    let mut lines = Vec::new();
    let mut remaining = 4096;
    for surface in surfaces {
        let mut stack = vec!["root"];
        while let Some(id) = stack.pop() {
            let c = &surface.components[id];
            if c["component"] != "Button" {
                let mut descendants: Vec<_> = children(c).collect();
                descendants.reverse();
                stack.extend(descendants);
            }
            for line in [
                plain(&c["title"]),
                describe(c, surface),
                plain(&c["caption"]),
            ] {
                let text = line.trim();
                if text.is_empty() {
                    continue;
                }
                if lines.len() == 64 || text.chars().count() > remaining {
                    lines.push(text.chars().take(remaining.min(256)).chain(['…']).collect());
                    return lines.join("\n");
                }
                remaining -= text.chars().count();
                lines.push(text.to_owned());
            }
        }
    }
    if lines.is_empty() {
        "[A2UI display]".into()
    } else {
        lines.join("\n")
    }
}
