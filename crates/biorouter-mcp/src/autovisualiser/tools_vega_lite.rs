use super::{common, plot_runner};
use crate::a2ui::tools::ARTIFACT_META;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use rmcp::model::{CallToolResult, Content, Meta, RawContent, ResourceContents, Role};
use serde_json::{json, Value};

const PREVIEW_META: &str = "io.biorouter/figure-preview";

pub(super) async fn render_vega_lite(
    data: &Value,
    id: Option<&str>,
    title: Option<&str>,
) -> CallToolResult {
    let Some(fields) = data.as_object() else {
        return refusal("Send a Vega-Lite spec object with inline data.");
    };
    if ![
        "mark", "layer", "facet", "repeat", "concat", "hconcat", "vconcat",
    ]
    .iter()
    .any(|key| fields.contains_key(*key))
    {
        if fields.contains_key("id") && fields.contains_key("spec") {
            return refusal(
                r#"Pass the previous figure's id at the top-level: render_figure({kind:"vega-lite",id:previousId,data:spec}). Put the complete revised spec directly in data."#,
            );
        }
        return refusal(
            "Send a Vega-Lite spec with a mark or a composition such as layer or facet.",
        );
    }
    if let Err(message) = check_inline(data, 0) {
        return refusal(message);
    }
    if ignored_text_placement(data, false) {
        return refusal(
            r#"Vega-Lite ignores dx, dy and align in encoding. Move them to the text mark, e.g. mark:{type:"text",dy:-14}. Use separate layers for different offsets. Retry with the full spec in data and the same id if revising."#,
        );
    }
    let mut spec = data.clone();
    // Preview always compiles as Vega-Lite. The legacy runner recognizes the
    // raw Vega schema as a request to bypass compilation.
    spec.as_object_mut()
        .expect("validated spec object")
        .remove("$schema");
    apply_defaults(&mut spec);
    let answer = match plot_runner::run_vega_preview(&spec).await {
        Some(Ok(answer)) if answer.drawn => answer,
        Some(Ok(answer)) => return refusal(draw_failure(&answer)),
        Some(Err(_)) => return refusal("The offline renderer stopped before it could draw. Try fewer rows or panels, simpler transforms, or smaller dimensions."),
        None => return refusal("The offline Vega-Lite renderer is unavailable. Retry when it is available."),
    };
    let Some(png) = answer.preview_png else {
        return refusal("Vega-Lite drew a scene without a usable PNG. Check the chart size and retry with a smaller or simpler spec.");
    };
    let Some((width, height)) = preview_dimensions(&png) else {
        return refusal("The Vega-Lite renderer returned an unreadable preview. Retry with a smaller or simpler spec.");
    };

    let id = id
        .map(str::to_owned)
        .unwrap_or_else(|| format!("fig-{}", uuid::Uuid::new_v4()));
    let uri = format!("ui://vega-lite/{id}");
    let title = title
        .or_else(|| data.get("title").and_then(Value::as_str))
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or("Vega-Lite figure")
        .chars()
        .take(160)
        .collect::<String>();
    let title = common::html_escape(&title);
    let html = format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<style>body{{margin:0}}img{{display:block;max-width:100%;height:auto;margin-inline:auto}}</style>
</head><body><img src="data:image/png;base64,{png}" alt="{title}" width="{width}" height="{height}"></body></html>"#
    );
    let problems = answer.problems.len();
    let placement = placement_hint(&answer.marks);
    let label = format!(
        "Figure {id} ({width} × {height} px).{}",
        placement.revision(&id)
    );

    // Preview pixels must not be written by the legacy debug dump.
    let (mut result, _) =
        common::render_fragment(async { common::finish(&uri, "vega-lite", &label, html) }).await;
    if let (Some(rendered_title), RawContent::Resource(page)) = (
        rendered_title(&spec, &answer.marks),
        &mut result.content[0].raw,
    ) {
        if let ResourceContents::BlobResourceContents { meta, .. } = &mut page.resource {
            meta.get_or_insert_default().0.insert(
                ARTIFACT_META.to_owned(),
                json!({ "renderedTitle": rendered_title }),
            );
        }
    }
    if let Some(Value::Object(receipt)) = result.structured_content.as_mut() {
        receipt.extend([
            ("id".into(), json!(id)),
            ("width".into(), json!(width)),
            ("height".into(), json!(height)),
            ("problemCount".into(), json!(problems)),
        ]);
    }
    result.content.push(marked_preview(png, &id, placement));
    result
}

fn marked_preview(png: String, id: &str, placement: Placement) -> Content {
    let mut preview = Content::image(png, "image/png").with_audience(vec![Role::Assistant]);
    if let RawContent::Image(image) = &mut preview.raw {
        let mut review = json!(placement);
        review["id"] = json!(id);
        image.meta = Some(Meta(
            [
                (PREVIEW_META.to_owned(), json!(true)),
                (FIGURE_REVIEW_META.to_owned(), review),
            ]
            .into_iter()
            .collect(),
        ));
    }
    preview
}

pub const FIGURE_REVIEW_META: &str = "io.biorouter/figure-review";

#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
#[serde(tag = "hint", rename_all = "snake_case")]
enum Placement {
    Clear,
    Labels,
    Point,
    VerticalRule { label: u8, left: u16, right: u16 },
    HorizontalRule { label: u8, above: u16, below: u16 },
}

impl Placement {
    fn advice(self) -> String {
        match self {
            Self::Clear => String::new(),
            Self::Labels => " Check whether labels overlap. If so, separate them.".into(),
            Self::Point => {
                " Check whether a label covers a point. If so, offset the text mark.".into()
            }
            Self::VerticalRule { label, left, right } => format!(
                r#" Check visible data label {label} (scene order). Its box spans {left} px left and {right} px right of a vertical rule. If unintended, move only that label clear. For an anchor left of the rule, try align:"right", dx:-8 on that text mark."#
            ),
            Self::HorizontalRule {
                label,
                above,
                below,
            } => format!(
                r#" Check visible data label {label} (scene order). Its box spans {above} px above and {below} px below a horizontal rule. If unintended, move only that label clear. For an anchor above the rule, try baseline:"bottom", dy:-8 on that text mark."#
            ),
        }
    }

    fn revision(self, id: &str) -> String {
        format!(
            r#"{} Only if needed and revisions remain, use render_figure({{kind:"vega-lite",id:"{id}",data:spec}}) with the complete revised spec."#,
            self.advice()
        )
    }
}

/// A script may return only its own values. Recover the revision call from its
/// preview without ever incorporating arbitrary tool text into the instruction.
pub fn preview_revision_instruction(review: &Value) -> Option<String> {
    let id = review.get("id")?.as_str()?;
    if id.is_empty()
        || id.len() > 40
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return None;
    }
    if review
        .get("label")
        .is_some_and(|label| !matches!(label.as_u64(), Some(1..=128)))
    {
        return None;
    }
    let placement: Placement = serde::Deserialize::deserialize(review).ok()?;
    Some(placement.revision(id))
}

fn visible_boxes(items: &Value) -> impl Iterator<Item = ([f64; 4], Option<&str>)> {
    // Bound pairwise checks on dense plots. The preview remains the source of truth.
    items
        .as_array()
        .into_iter()
        .flatten()
        .take(128)
        .filter_map(|item| {
            let left = item.get(0)?.as_f64()?;
            let top = item.get(1)?.as_f64()?;
            let right = item.get(2)?.as_f64()?;
            let bottom = item.get(3)?.as_f64()?;
            (right > left && bottom > top).then(|| {
                (
                    [left, top, right, bottom],
                    item.get(4).and_then(Value::as_str),
                )
            })
        })
}

fn crossing_extents(
    [left, top, right, bottom]: [f64; 4],
    [l, t, r, b]: [f64; 4],
) -> Option<(u16, u16)> {
    let width = right - left;
    let height = bottom - top;
    let center_x = left.midpoint(right);
    let label_height = b - t;
    (width <= 4.0
        && height >= 4.0 * width
        && center_x >= l + 3.0
        && center_x <= r - 3.0
        && top <= t + 0.25 * label_height
        && bottom >= b - 0.25 * label_height)
        .then(|| ((center_x - l).round() as u16, (r - center_x).round() as u16))
}

fn placement_hint(marks: &Value) -> Placement {
    let labels: Vec<_> = visible_boxes(&marks["text"])
        .filter_map(|(bounds, text)| Some((bounds, text?)))
        .collect();
    if labels.is_empty() {
        return Placement::Clear;
    }
    // Prefer an actionable crossing over a less specific warning about nearby labels.
    // The scenegraph records guides under role-qualified keys such as rule:axis-grid.
    let rules: Vec<_> = visible_boxes(&marks["rule"])
        .map(|(bounds, _)| bounds)
        .collect();
    for (label, &([l, t, r, b], _)) in (1u8..).zip(&labels) {
        for &[x1, y1, x2, y2] in &rules {
            if let Some((left, right)) = crossing_extents([x1, y1, x2, y2], [l, t, r, b]) {
                return Placement::VerticalRule { label, left, right };
            }
            if let Some((above, below)) = crossing_extents([y1, x1, y2, x2], [t, l, b, r]) {
                return Placement::HorizontalRule {
                    label,
                    above,
                    below,
                };
            }
        }
    }
    let points: Vec<_> = visible_boxes(&marks["symbol"])
        .map(|(bounds, _)| bounds)
        .collect();
    for (index, &([l, t, r, b], text)) in labels.iter().enumerate() {
        // A second pass over the same words can be an intentional halo.
        if labels[..index].iter().any(|&([x1, y1, x2, y2], other)| {
            text != other && r.min(x2) - l.max(x1) > 2.0 && b.min(y2) - t.max(y1) > 2.0
        }) {
            return Placement::Labels;
        }
        if points.iter().any(|&[x1, y1, x2, y2]| {
            let x = (x1 + x2) / 2.0;
            let y = (y1 + y2) / 2.0;
            (x2 - x1).max(y2 - y1) <= b - t
                && x > l + 1.0
                && x < r - 1.0
                && y > t + 1.0
                && y < b - 1.0
        }) {
            return Placement::Point;
        }
    }
    Placement::Clear
}

fn ignored_text_placement(spec: &Value, inherited: bool) -> bool {
    let misplaced = inherited
        || spec
            .get("encoding")
            .and_then(Value::as_object)
            .is_some_and(|encoding| {
                ["dx", "dy", "align"]
                    .iter()
                    .any(|key| encoding.contains_key(*key))
            });
    let text = spec.get("mark").is_some_and(|mark| {
        mark.as_str()
            .or_else(|| mark.get("type").and_then(Value::as_str))
            == Some("text")
    });
    (misplaced && text)
        || spec
            .get("spec")
            .is_some_and(|child| ignored_text_placement(child, false))
        || ["layer", "concat", "hconcat", "vconcat"].iter().any(|key| {
            let shared = *key == "layer" && misplaced;
            spec.get(*key)
                .and_then(Value::as_array)
                .is_some_and(|panels| {
                    panels
                        .iter()
                        .any(|child| ignored_text_placement(child, shared))
                })
        })
}

fn rendered_title<'a>(spec: &'a Value, marks: &Value) -> Option<&'a str> {
    let title = &spec["title"];
    let text = title.as_str().or_else(|| title["text"].as_str())?;
    // Bounds report the text before Vega shortens it. Color can hide it against the plot.
    if [&spec["config"]["title"], title].into_iter().any(|style| {
        !style["color"].is_null()
            || (!style["limit"].is_null() && style["limit"].as_f64() != Some(0.0))
    }) {
        return None;
    }
    marks["text:title-text"]
        .as_array()?
        .iter()
        .any(|item| {
            item[4].as_str() == Some(text)
                && item[0]
                    .as_f64()
                    .zip(item[2].as_f64())
                    .is_some_and(|(left, right)| right > left)
                && item[1]
                    .as_f64()
                    .zip(item[3].as_f64())
                    .is_some_and(|(top, bottom)| bottom > top)
        })
        .then_some(text)
}

fn draw_failure(answer: &plot_runner::VegaAnswer) -> &'static str {
    let stage = answer
        .problems
        .iter()
        .filter(|problem| problem.level == "error")
        .find_map(|problem| match problem.kind.as_str() {
            "compile" => Some("Vega-Lite could not compile the spec. Check the mark or composition, encoding channel names, and encoding types against Vega-Lite."),
            "parse" | "view" => Some("Vega-Lite compiled the spec but could not set up the chart. Check transform and selection definitions, named references, and scale settings."),
            "run" | "vega" => Some("Vega could not run the chart. Check that encoding and transform fields exist in the inline rows, match the expected types, and have valid values."),
            "read" => Some("The renderer could not read the spec or its scene. Check the inline data shape and simplify custom configuration or nested composition."),
            _ => None,
        });
    if let Some(message) = stage {
        return message;
    }
    if answer.receipt.strip_prefix(plot_runner::NOT_DRAWN)
        == Some(" No mark drew anything; check the data and the field names.")
    {
        return "No mark drew anything. Check that the inline rows are nonempty after filtering and that the encodings name the fields exactly.";
    }
    "Vega-Lite could not draw this spec. Check the mark, data fields, encodings and dimensions, then retry."
}

fn refusal(message: &str) -> CallToolResult {
    CallToolResult::error(vec![Content::text(message)])
}

fn check_inline(value: &Value, depth: usize) -> Result<(), &'static str> {
    if depth > 64 {
        return Err("The Vega-Lite spec is nested too deeply. Simplify it and try again.");
    }
    if let Some(fields) = value.as_object() {
        for (key, child) in fields {
            match key.as_str() {
                "url" | "href" => {
                    return Err("Use inline data and marks without external images or links.")
                }
                "mark" | "type" if child.as_str() == Some("image") => {
                    return Err(
                        "Image marks are unavailable. Use native Vega-Lite marks with inline data.",
                    );
                }
                "data" if child.is_object() => {
                    for (option, value) in child.as_object().expect("data object") {
                        if option == "url" {
                            return Err("Use data.values or inline datasets instead of data.url.");
                        }
                        if option != "values" {
                            check_inline(value, depth + 1)?;
                        }
                    }
                }
                "$schema" if depth == 0 => {
                    let schema = child.as_str().unwrap_or_default();
                    if !schema.starts_with("https://vega.github.io/schema/vega-lite/")
                        && !schema.starts_with("http://vega.github.io/schema/vega-lite/")
                    {
                        return Err("Use a Vega-Lite spec and its standard schema.");
                    }
                }
                "datasets" if depth == 0 => {}
                "__proto__" | "constructor" | "prototype" => {
                    return Err("The Vega-Lite spec has an unsupported structural key.");
                }
                _ => check_inline(child, depth + 1)?,
            }
        }
    } else if let Some(items) = value.as_array() {
        for item in items {
            check_inline(item, depth + 1)?;
        }
    }
    Ok(())
}

fn apply_defaults(spec: &mut Value) {
    let fields = spec.as_object_mut().expect("validated spec object");
    if fields.contains_key("mark") || fields.contains_key("layer") {
        fields.entry("width").or_insert(json!(540));
        fields.entry("height").or_insert(json!(310));
    }
    let config = fields.entry("config").or_insert_with(|| json!({}));
    let font = config
        .get("font")
        .and_then(Value::as_str)
        .unwrap_or("Schibsted Grotesk")
        .to_owned();
    merge_defaults(
        config,
        json!({
            "font": font,
            "view": {"stroke": null},
            "mark": {"color": "#537a9a"},
            "range": {"category": ["#537a9a", "#bc745c", "#698b7d", "#9d83a8", "#c3985c", "#708696"]},
            "axis": {
                "labelFont": font, "titleFont": font,
                "labelFontSize": 12, "titleFontSize": 13
            },
            "legend": {"labelFontSize": 12, "titleFontSize": 13}
        }),
    );
}

fn merge_defaults(target: &mut Value, defaults: Value) {
    if let (Some(target), Value::Object(defaults)) = (target.as_object_mut(), defaults) {
        for (key, value) in defaults {
            match target.entry(key) {
                serde_json::map::Entry::Vacant(entry) => {
                    entry.insert(value);
                }
                serde_json::map::Entry::Occupied(mut entry) => {
                    merge_defaults(entry.get_mut(), value)
                }
            }
        }
    }
}

fn preview_dimensions(png: &str) -> Option<(u32, u32)> {
    // The runner validated the PNG and its IHDR. Decode only the header.
    let header = STANDARD.decode(png.get(..32)?).ok()?;
    let width = u32::from_be_bytes(header.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(header.get(20..24)?.try_into().ok()?);
    Some((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autovisualiser::plot_runner::{scoped_vega, Runner};
    use image::ImageEncoder;
    use std::sync::Arc;

    #[tokio::test]
    async fn chart_title_metadata_requires_a_matching_drawn_title() {
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[40, 60, 80], 1, 1, image::ColorType::Rgb8)
            .unwrap();
        let preview = STANDARD.encode(png);
        let runner: Arc<Runner> = Arc::new(move |_| {
            Some(Ok(json!({
                "drawn": true, "receipt": "Drawn.",
                "preview_png": preview,
                "marks": {
                    "text:title-text": [[0, 0, 120, 20, "Station readings"]],
                    "text:axis-title": [[0, 0, 80, 20, "Station index"]]
                }
            })
            .to_string()))
        });
        scoped_vega(Some(runner), async {
            for (title, expected) in [
                (json!("Station readings"), json!("Station readings")),
                (
                    json!({"text": "Station readings"}),
                    json!("Station readings"),
                ),
                (
                    json!({"text": "Station readings", "limit": 10}),
                    Value::Null,
                ),
                (
                    json!({"text": "Station readings", "color": "transparent"}),
                    Value::Null,
                ),
                (json!("Station index"), Value::Null),
                (Value::Null, Value::Null),
            ] {
                let spec = json!({"mark": "point", "title": title});
                let answer = render_vega_lite(&spec, Some("fig-test"), None).await;
                let answer = crate::a2ui::tools::attach_figure(
                    answer,
                    "vega-lite",
                    None,
                    "Static Vega-Lite figure".to_owned(),
                    "fig-test",
                    "",
                    None,
                )
                .unwrap();
                let RawContent::Resource(resource) = &answer.content[0].raw else {
                    panic!("expected a figure resource");
                };
                let ResourceContents::BlobResourceContents { meta, .. } = &resource.resource else {
                    panic!("expected a figure blob");
                };
                let found = meta
                    .as_ref()
                    .and_then(|meta| meta.get(ARTIFACT_META))
                    .and_then(|artifact| artifact.get("renderedTitle"));
                assert_eq!(found, (!expected.is_null()).then_some(&expected));
            }
        })
        .await;
    }

    #[test]
    fn vega_revision_flags_placement_inherited_only_by_text_layers() {
        let mut chart = json!({
            "encoding":{"dy":{"value":8}},
            "layer":[{"mark":"point"}, {"layer":[{"mark":{"type":"text"}}]}]
        });
        assert!(ignored_text_placement(&chart, false));
        chart["layer"][1]["layer"][0]["mark"] = json!("circle");
        assert!(!ignored_text_placement(&chart, false));
    }

    #[tokio::test]
    async fn vega_revision_receipt_gives_the_call_shape_and_only_relevant_offset_advice() {
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[40, 60, 80], 1, 1, image::ColorType::Rgb8)
            .unwrap();
        let preview = STANDARD.encode(png);
        let runner: Arc<Runner> = Arc::new(move |_| {
            Some(Ok(json!({
                "drawn": true, "receipt": "PRIVATE-RECEIPT", "preview_png": preview,
                "problems": [{"level":"warning", "kind":"compile", "message":"PRIVATE-FIELD"}]
            })
            .to_string()))
        });
        scoped_vega(Some(runner), async {
            for spec in [
                json!({"mark":"point","encoding":{"dx":{"value":2}}}),
                json!({"mark":{"type":"text","dx":10,"align":"right"},
                    "data":{"values":[{"mark":"text","encoding":{"dy":{"value":1}}}]}}),
                json!({"mark":"text", "encoding":{"xOffset":{"value":8}}}),
            ] {
                let answer = render_vega_lite(&spec, Some("fig-test"), None).await;
                let receipt = answer.structured_content.unwrap();
                let summary = receipt["summary"].as_str().unwrap();
                assert!(
                    summary
                        .contains(r#"render_figure({kind:"vega-lite",id:"fig-test",data:spec})"#),
                    "{summary}"
                );
                assert!(!summary.contains("text mark"), "{summary}");
                assert!(!summary.contains("PRIVATE"));
                assert_eq!(answer.content[1].as_text().unwrap().text, summary);
            }
        })
        .await;
    }

    #[tokio::test]
    async fn vega_revision_invalid_text_offsets_never_replace_a_previous_chart() {
        let runner: Arc<Runner> = Arc::new(|_| panic!("invalid text offsets reached renderer"));
        scoped_vega(Some(runner), async {
            let bad = json!({"mark":"text","encoding":{"dy":{"field":"PRIVATE-FIELD"}}});
            for spec in [
                json!({"mark":{"type":"text"},"encoding":{"align":{"field":"side"}}}),
                json!({"layer":[bad.clone()]}),
                json!({"facet":{"field":"group"}, "spec":{"vconcat":[bad]}}),
                json!({"encoding":{"dx":{"value":2}}, "layer":[{"mark":"point"}, {"mark":"text"}]}),
            ] {
                let result = render_vega_lite(&spec, Some("fig-test"), None).await;
                assert_eq!(result.is_error, Some(true));
                let [message] = result.content.as_slice() else {
                    panic!("unexpected card or preview")
                };
                let error = &message.as_text().unwrap().text;
                assert!(
                    error.contains("text mark") && error.contains("same id"),
                    "{error}"
                );
                assert!(!error.contains("PRIVATE"));
            }
        })
        .await;
    }

    #[tokio::test]
    async fn vega_revision_visual_checks_use_geometry_without_echoing_chart_text() {
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[40, 60, 80], 1, 1, image::ColorType::Rgb8)
            .unwrap();
        for (marks, hint) in [
            (
                json!({"text":[[0,0,50,12,"PRIVATE-A"],[25,2,80,12,"PRIVATE-B"]]}),
                "labels overlap",
            ),
            (
                json!({"text":[[0,0,50,12,"PRIVATE-A"]],"symbol":[[20,2,28,10]]}),
                "label covers a point",
            ),
            (
                json!({"text":[[0,0,50,12,"a"],[50,1,80,12,"b"]],"symbol":[[45,5,53,13]]}),
                "",
            ),
            (
                json!({"text":[[0,0,50,12,"a"],[0,0,50,12,"a"]],"symbol":[[0,-19,50,31]]}),
                "",
            ),
            (
                json!({"text":[null,[-1,"bad"],[0,0,50,12,"a"]],"text:axis-label":[[0,0,50,12,"b"]]}),
                "",
            ),
        ] {
            let preview = STANDARD.encode(&png);
            let runner: Arc<Runner> = Arc::new(move |_| {
                Some(Ok(json!({
                    "drawn":true,"receipt":"Drawn.","preview_png":preview,"marks":marks
                })
                .to_string()))
            });
            let spec = json!({"mark":"text"});
            let result = scoped_vega(
                Some(runner),
                render_vega_lite(&spec, Some("fig-test"), None),
            )
            .await;
            assert!(result.is_error != Some(true));
            let text = &result.content[1].as_text().unwrap().text;
            assert_eq!(text.contains("Check whether"), !hint.is_empty(), "{text}");
            assert!(text.contains(hint) && !text.contains("PRIVATE"), "{text}");
            let preview = result.content[2].as_image().unwrap();
            let meta = preview.meta.as_ref().unwrap();
            let review = &meta.0["io.biorouter/figure-review"];
            assert_eq!(review["id"], "fig-test");
            let expected = match hint {
                "labels overlap" => "labels",
                "label covers a point" => "point",
                _ => "clear",
            };
            assert_eq!(review["hint"], expected);
            assert!(!review.to_string().contains("PRIVATE"));
        }
    }

    #[test]
    fn vega_revision_rule_crossings_suggest_the_matching_mark_offsets() {
        let label = json!([10, 10, 30, 30, "sample"]);
        for rule in [json!([18, 0, 22, 40]), json!([19.5, 15, 20.5, 25])] {
            let marks = json!({"text": [label], "rule": [rule]});
            let advice = placement_hint(&marks).advice();
            assert!(
                advice.contains("vertical rule") && advice.contains("dx:-8"),
                "{advice}"
            );
        }
        for rule in [json!([0, 18, 40, 22]), json!([15, 19.5, 25, 20.5])] {
            let marks = json!({"text": [label], "rule": [rule]});
            let advice = placement_hint(&marks).advice();
            assert!(
                advice.contains("horizontal rule") && advice.contains("dy:-8"),
                "{advice}"
            );
        }
    }

    #[test]
    fn vega_revision_rule_crossings_remain_actionable_near_crowded_labels() {
        let marks = json!({
            "text": [[40, 5, 140, 17, "event"], [0, 14, 60, 26, "peak"]],
            "rule": [[33, 0, 35, 100]],
        });
        assert!(matches!(
            placement_hint(&marks),
            Placement::VerticalRule { label: 2, .. }
        ));
    }

    #[test]
    fn vega_revision_rule_crossings_locate_the_label_without_copying_its_text() {
        let marks = json!({
            "text": [null, [40, 5, 140, 17, "PRIVATE-NOTE"], [0, 14, 60, 26, "PRIVATE-PEAK"]],
            "rule": [[33, 0, 35, 100]],
        });
        let image = marked_preview("png".into(), "fig-label", placement_hint(&marks));
        let meta = image.as_image().unwrap().meta.as_ref().unwrap();
        let review = meta.0.get(FIGURE_REVIEW_META).unwrap();
        let guidance = preview_revision_instruction(review).unwrap();
        assert!(
            guidance.contains("label 2")
                && guidance.contains("34 px left")
                && guidance.contains("26 px right"),
            "{guidance}"
        );
        assert!(guidance.contains("fig-label") && !guidance.contains("PRIVATE"));
        assert!(!review.to_string().contains("PRIVATE"));
        for label in [0, 129] {
            let mut forged = review.clone();
            forged["label"] = json!(label);
            assert!(preview_revision_instruction(&forged).is_none());
        }
        for invalid in [json!(-1), json!(999_999), json!("PRIVATE"), Value::Null] {
            let mut forged = review.clone();
            forged["left"] = invalid;
            assert!(preview_revision_instruction(&forged).is_none());
        }
    }

    #[test]
    fn vega_revision_rule_crossings_ignore_clear_labels_and_other_geometry() {
        let label = json!([10, 10, 30, 30, "sample"]);
        for rule in [
            json!([2, 0, 4, 40]),
            json!([8, 0, 10, 40]),
            json!([20, 0, 20, 40]),
            json!([0, 20, 40, 20]),
            json!([11.5, 0, 12.5, 40]),
            json!([19.5, 0, 20.5, 10]),
            json!([19.5, 16, 20.5, 34]),
            json!([20, 20, 20, 20]),
            json!([18, 13, 22, 27]),
            json!([16, 0, 24, 40]),
            json!([0, 0, 40, 40]),
            json!([22, 0, 18, 40]),
            json!([20, 0, null, 40]),
            json!([20, 0, 20]),
            json!({"x": 20}),
        ] {
            let marks = json!({"text": [label], "rule": [rule]});
            assert_eq!(placement_hint(&marks).advice(), "", "{marks}");
        }
        let marks = json!({
            "text": [label, [38, 10, 38, 30, "collapsed label"]],
            "symbol": [[20, 20, 20, 20]],
            "rule": [[37.5, 0, 38.5, 40]],
            "rule:axis-grid": [[19, 0, 21, 40], [0, 19, 40, 21]],
        });
        assert_eq!(placement_hint(&marks).advice(), "");
    }

    #[tokio::test]
    async fn vega_revision_rejects_wrapped_spec_without_treating_its_id_as_authority() {
        let runner: Arc<Runner> = Arc::new(|_| panic!("invalid wrapper reached renderer"));
        let spec = json!({"id":"PRIVATE-ID","spec":{"mark":"point"}});
        let answer = scoped_vega(Some(runner), render_vega_lite(&spec, None, None)).await;
        assert_eq!(answer.is_error, Some(true));
        let text = &answer.content[0].as_text().unwrap().text;
        assert!(text.contains("top-level"), "{text}");
        assert!(text.contains("data:spec"), "{text}");
        assert!(!text.contains("PRIVATE-ID"), "{text}");
    }

    #[tokio::test]
    async fn inline_preview_returns_the_same_pixels_to_user_and_assistant() {
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[40, 60, 80, 190, 90, 70], 2, 1, image::ColorType::Rgb8)
            .unwrap();
        let preview = STANDARD.encode(png);
        let runner: Arc<Runner> = Arc::new({
            let preview = preview.clone();
            move |input| {
                let request: Value = serde_json::from_str(input).unwrap();
                let spec = &request["spec"];
                assert_eq!(spec["width"], 383);
                assert_eq!(spec["height"], 310);
                assert_eq!(spec["config"]["axis"]["labelFontSize"], 15);
                assert_eq!(spec["config"]["axis"]["labelFont"], "Schibsted Grotesk");
                Some(Ok(json!({
                    "drawn": true, "receipt": "PRIVATE-ROW",
                    "preview_png": preview,
                })
                .to_string()))
            }
        });
        let spec = json!({
            "mark": "point", "width": 383,
            "data": {"values": [{"url":"PRIVATE-ROW","x":1}]},
            "config": {"axis": {"labelFontSize": 15}}
        });
        let answer = scoped_vega(
            Some(runner),
            render_vega_lite(&spec, Some("fig-test"), Some("<tag>")),
        )
        .await;
        assert_ne!(answer.is_error, Some(true));
        let html = common::html_from_result(&answer).unwrap();
        assert!(html.contains(&format!("data:image/png;base64,{preview}")));
        assert!(html.contains("&lt;tag&gt;"));
        assert!(!html.contains("<script"));
        assert_eq!(answer.content.len(), 3);
        assert!(answer.content[1]
            .as_text()
            .unwrap()
            .text
            .contains("fig-test"));
        let RawContent::Image(image) = &answer.content[2].raw else {
            panic!("missing assistant image")
        };
        assert_eq!(image.data, preview);
        assert_eq!(image.mime_type, "image/png");
        assert_eq!(
            image.meta.as_ref().unwrap().get(PREVIEW_META),
            Some(&json!(true))
        );
        for (content, role) in
            answer
                .content
                .iter()
                .zip([Role::User, Role::Assistant, Role::Assistant])
        {
            assert_eq!(
                content.annotations.as_ref().unwrap().audience.as_deref(),
                Some([role].as_slice())
            );
        }
        let receipt = answer.structured_content.unwrap().to_string();
        assert!(!receipt.contains("PRIVATE-ROW"));
        assert!(!receipt.contains(&preview));
    }

    #[tokio::test]
    async fn external_sources_links_and_image_marks_never_reach_the_runner() {
        let runner: Arc<Runner> = Arc::new(|_| panic!("invalid spec reached the preview runner"));
        for spec in [
            json!({"layer":[{"data":{"url":"fixture.csv"},"mark":"bar"}]}),
            json!({"facet":{"field":"a"},"spec":{"mark":{"type":"image"}}}),
            json!({"mark":"point","encoding":{"href":{"field":"target"}}}),
            json!({"$schema":"https://vega.github.io/schema/vega/v5.json","mark":"point"}),
            json!({"marks":[{"type":"rect"}]}),
            json!({"mark":"point","transform":[{"lookup":"id","from":{"data":{"url":"fixture.csv"},"key":"id"}}]}),
        ] {
            let answer =
                scoped_vega(Some(runner.clone()), render_vega_lite(&spec, None, None)).await;
            assert_eq!(answer.is_error, Some(true));
        }
    }

    #[tokio::test]
    async fn compiler_failures_offer_schema_guidance_without_echoing_renderer_text() {
        let spec = json!({"mark":"point"});
        let runner: Arc<Runner> = Arc::new(|_| {
            Some(Ok(json!({
                "drawn": false,
                "receipt": "UNTRUSTED-RECEIPT",
                "problems": [
                    {"level":"error","kind":"compile","message":"UNTRUSTED-MESSAGE","path":"UNTRUSTED-PATH"},
                    {"level":"error","kind":"UNTRUSTED-KIND","message":"UNTRUSTED-DETAIL"}
                ]
            })
            .to_string()))
        });
        let result = scoped_vega(
            Some(runner),
            render_vega_lite(&spec, Some("fig-test"), None),
        )
        .await;
        assert_eq!(result.is_error, Some(true));
        let text = &result.content[0].as_text().unwrap().text;
        assert!(text.contains("could not compile"), "{text}");
        assert!(text.contains("encoding"), "{text}");
        assert!(!text.contains("UNTRUSTED"), "{text}");
        assert!(result.structured_content.is_none());
    }

    #[tokio::test]
    async fn missing_preview_does_not_create_a_figure() {
        let spec = json!({"mark":"point", "data":{"values":[{"x":1}]}});
        let runner: Arc<Runner> = Arc::new(|_| {
            Some(Ok(
                json!({"drawn":true,"receipt":"A scene without pixels"}).to_string()
            ))
        });
        for runner in [None, Some(runner)] {
            let answer = scoped_vega(runner, render_vega_lite(&spec, None, None)).await;
            assert_eq!(answer.is_error, Some(true));
            assert!(answer.structured_content.is_none());
            assert!(answer
                .content
                .iter()
                .all(|content| content.as_text().is_some()));
        }
    }
}
