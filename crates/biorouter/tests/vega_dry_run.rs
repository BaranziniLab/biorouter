//! The figure worker's vega role against Node: every case of `engine-cases.json`, drawn in Boa, gives the answer
//! `scripts/figure-vega-reference.mjs` recorded from Node in `engine-cases.node.json`, field by field. Also: the
//! spawned worker is the same code path, a spec that never settles is stopped, the vega context refuses code made
//! from strings, and the published Vega-Lite still fails in Boa, which is why the worker loads the lowered build.
//!
//! This binary is its own worker: the constructor below answers `__br-figure-worker vega` before the harness
//! starts, as `biorouterd`'s `main` does, so the spawned worker is the real code path with no binary to build.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use biorouter::figure_worker::{self, Role, LOOP, WORKER_MARKER};
use biorouter_mcp::autovisualiser::plot_runner::{self, Runner};
use serde_json::{json, Value};

biorouter::sandbox_this_test_binary!();

#[ctor::ctor]
fn answer_the_worker_role() {
    figure_worker::run_if_invoked();
}

fn figure_folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../biorouter-mcp/src/autovisualiser/figure")
}

fn read_json(path: PathBuf) -> Value {
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap()
}

/// `[(name, spec)]` from `engine-cases.json`.
fn cases() -> Vec<(String, Value)> {
    let file = read_json(figure_folder().join("vega/engine-cases.json"));
    file["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| {
            (
                case["name"].as_str().unwrap().to_owned(),
                case["spec"].clone(),
            )
        })
        .collect()
}

/// Node's recorded answers: `{published: {case, answer}, cases: {name: answer}}`.
fn node() -> Value {
    read_json(figure_folder().join("vega/engine-cases.node.json"))
}

fn spec_of(name: &str) -> Value {
    cases()
        .into_iter()
        .find(|(case, _)| case == name)
        .unwrap_or_else(|| panic!("no case {name}"))
        .1
}

fn dry(spec: &Value) -> Result<Value, String> {
    figure_worker::dry_vega(&spec.to_string()).map(|text| serde_json::from_str(&text).unwrap())
}

fn bounds(item: &Value) -> [f64; 4] {
    std::array::from_fn(|i| item[i].as_f64().unwrap())
}

fn assert_clear(label: &Value, obstacle: &Value) {
    let [l, t, r, b] = bounds(label);
    let [x1, y1, x2, y2] = bounds(obstacle);
    assert!(
        r < x1 || l > x2 || b < y1 || t > y2,
        "label {label} overlaps {obstacle}"
    );
}

fn preview_image(preview: &Value) -> resvg::tiny_skia::Pixmap {
    use base64::{engine::general_purpose::STANDARD, Engine as _};

    let bytes = STANDARD
        .decode(preview["preview_png"].as_str().unwrap())
        .unwrap();
    resvg::tiny_skia::Pixmap::decode_png(&bytes).unwrap()
}

// These fixtures use red only for text, zero padding and a viewport small enough
// for a 1:1 PNG. Check the exported pixels as well as the pre-export scenegraph.
fn preview_labels(spec: Value, names: &[&str]) -> (Value, Value) {
    let original = dry(&spec).unwrap();
    let request = json!({"biorouter_preview_v1": true, "spec": spec});
    let preview = dry(&request).unwrap();
    assert_eq!(preview["drawn"], true, "{}", preview["problems"]);
    let before = &original["marks"];
    let after = &preview["marks"];
    for (kind, items) in before.as_object().unwrap() {
        if kind != "text" {
            assert_eq!(&after[kind], items, "layout moved {kind}");
        }
    }
    let image = preview_image(&preview);
    let labels = after["text"].as_array().unwrap();
    assert_eq!(labels.len(), names.len());
    for (i, label) in labels.iter().enumerate() {
        assert_eq!(label[4], names[i]);
        for other in &labels[..i] {
            assert_clear(label, other);
        }
        let [l, t, r, b] = bounds(label);
        assert!(l >= 0.0 && t >= 0.0 && r <= image.width() as f64 && b <= image.height() as f64);
        let red = (t as u32..b as u32).any(|y| {
            (l as u32..r as u32).any(|x| {
                let pixel = image.pixel(x, y).unwrap();
                pixel.red() > 180 && pixel.green() < 100 && pixel.blue() < 100
            })
        });
        assert!(red, "label {label} missing from exported pixels");
    }
    let replay = dry(&request).unwrap();
    assert_eq!(replay["marks"], *after, "layout changed on replay");
    assert!(
        replay["preview_png"] == preview["preview_png"],
        "export changed on replay"
    );
    (before.clone(), after.clone())
}

#[test]
fn preview_labels_clear_dashed_rules_and_line_segments() {
    let spec = json!({
        "width": 500, "height": 300, "padding": 0,
        "layer": [
            {
                "data": {"values": [{"x": 35}]},
                "mark": {"type": "rule", "strokeDash": [6, 4], "strokeWidth": 2},
                "encoding": {"x": {"field": "x", "type": "quantitative", "axis": null}}
            },
            {
                "data": {"values": [{"x": 5, "y": 40}, {"x": 95, "y": 40}]},
                "mark": {"type": "line", "strokeWidth": 3},
                "encoding": {
                    "x": {"field": "x", "type": "quantitative", "axis": null},
                    "y": {"field": "y", "type": "quantitative", "axis": null}
                }
            },
            {
                "data": {"values": [
                    {"x": 25, "y": 82, "name": "Maximum 82"},
                    {"x": 60, "y": 40, "name": "Plateau 40"}
                ]},
                "mark": {"type": "text", "align": "left", "baseline": "middle", "dx": 8,
                         "fontSize": 14, "color": "red"},
                "encoding": {
                    "x": {"field": "x", "type": "quantitative", "axis": null, "scale": {"domain": [0, 100]}},
                    "y": {"field": "y", "type": "quantitative", "axis": null, "scale": {"domain": [0, 100]}},
                    "text": {"field": "name"}
                }
            }
        ]
    });
    let (_, after) = preview_labels(spec, &["Maximum 82", "Plateau 40"]);
    for label in after["text"].as_array().unwrap() {
        assert_clear(label, &after["rule"][0]);
        // A straight horizontal segment occupies its entire bounding box.
        assert_clear(label, &after["line"][0]);
    }
}

fn point_center(point: &Value) -> (f64, f64) {
    let [l, t, r, b] = bounds(point);
    (l.midpoint(r), t.midpoint(b))
}

fn label_distance(label: &Value, point: &Value) -> f64 {
    let [l, t, r, b] = bounds(label);
    let (x, y) = point_center(point);
    (x - x.clamp(l, r)).hypot(y - y.clamp(t, b))
}

#[test]
fn preview_labels_long_peak_annotations_clear_the_trace_and_intervening_rule() {
    let heights = [76, 84, 86, 85, 80, 50, 32, 48, 57, 58, 56, 51, 41];
    let samples: Vec<_> = heights
        .iter()
        .enumerate()
        .map(|(i, y)| json!({"x": 10 + i, "y": y}))
        .collect();
    let names = [
        "First maximum 86 at sample 12",
        "Second maximum 58 at sample 19",
    ];
    let peaks = json!([
        {"x": 12, "y": 86, "name": names[0]},
        {"x": 19, "y": 58, "name": names[1]}
    ]);
    let x =
        json!({"field": "x", "type": "quantitative", "scale": {"domain": [0, 32]}, "axis": null});
    let y =
        json!({"field": "y", "type": "quantitative", "scale": {"domain": [0, 100]}, "axis": null});
    let spec = json!({
        "width": 640, "height": 320, "padding": 0,
        "layer": [
            {"data": {"values": samples}, "mark": {"type": "line", "point": true, "strokeWidth": 3},
             "encoding": {"x": x, "y": y}},
            {"data": {"values": [{"x": 15}]}, "mark": {"type": "rule", "strokeDash": [5, 3], "strokeWidth": 2},
             "encoding": {"x": x}},
            {"data": {"values": peaks}, "mark": {"type": "point", "size": 120, "filled": true},
             "encoding": {"x": x, "y": y}},
            {"data": {"values": peaks},
             "mark": {"type": "text", "align": "left", "baseline": "middle", "dx": 8,
                      "fontSize": 14, "fontWeight": "bold", "color": "red"},
             "encoding": {"x": x, "y": y, "text": {"field": "name"}}}
        ]
    });
    let (_, after) = preview_labels(spec, &names);
    let points = after["symbol"].as_array().unwrap();
    assert_eq!(points.len(), heights.len() + names.len());
    assert!(after["line"].is_array());
    for label in after["text"].as_array().unwrap() {
        assert_clear(label, &after["rule"][0]);
        for point in points {
            assert_clear(label, point);
        }
        // The line bounds include empty space. Test the stroke over the horizontal
        // span shared by each segment and the padded label.
        let [l, t, r, b] = bounds(label);
        for pair in points[..heights.len()].windows(2) {
            let (x1, y1) = point_center(&pair[0]);
            let (x2, y2) = point_center(&pair[1]);
            assert!(x1 < x2);
            let left = x1.max(l - 2.0);
            let right = x2.min(r + 2.0);
            if left <= right {
                let at = |x: f64| y1 + (x - x1) * (y2 - y1) / (x2 - x1);
                assert!(
                    at(left).max(at(right)) < t - 2.0 || at(left).min(at(right)) > b + 2.0,
                    "segment {pair:?} crosses {label}"
                );
            }
        }
    }
}

#[test]
fn preview_labels_long_annotation_keeps_its_anchor_nearest_the_label_edge() {
    let name = "Parallel reference reading";
    let x = json!({"field": "x", "type": "quantitative", "scale": {"domain": [0, 100]}});
    let y = json!({"field": "y", "type": "quantitative", "scale": {"domain": [0, 100]}});
    let spec = json!({
        "width": 500, "height": 300, "padding": 0,
        "layer": [
            {"data": {"values": [{"x": 50, "y": 50}, {"x": 40, "y": 51}]},
             "mark": {"type": "point", "size": 16, "filled": true}, "encoding": {"x": x, "y": y}},
            {"data": {"values": [{"x": 60}]}, "mark": {"type": "rule", "strokeDash": [4, 4]},
             "encoding": {"x": x}},
            {"data": {"values": [{"x": 50, "y": 50, "name": name}]},
             "mark": {"type": "text", "fontSize": 14, "color": "red"},
             "encoding": {"x": x, "y": y, "text": {"field": "name"}}}
        ]
    });
    let (_, after) = preview_labels(spec, &[name]);
    let label = &after["text"][0];
    let target = &after["symbol"][0];
    let neighbor = &after["symbol"][1];
    assert_clear(label, target);
    assert_clear(label, neighbor);
    assert_clear(label, &after["rule"][0]);
    assert!(
        label_distance(label, target) < label_distance(label, neighbor),
        "annotation {label} appears to label the neighboring point {neighbor}"
    );
}

#[test]
fn preview_labels_clear_neighbors_without_moving_an_isolated_label() {
    let spec = json!({
        "width": 420, "height": 235, "padding": 0,
        "data": {"values": [
            {"x": 48, "y": 60, "name": "Sample A"},
            {"x": 50, "y": 60, "name": "Sample B"},
            {"x": 52, "y": 60, "name": "Sample C"},
            {"x": 85, "y": 30, "name": "Control"}
        ]},
        "encoding": {
            "x": {"field": "x", "type": "quantitative", "scale": {"domain": [0, 100]}},
            "y": {"field": "y", "type": "quantitative", "scale": {"domain": [0, 100]}}
        },
        "layer": [
            {"mark": {"type": "point", "filled": true, "size": 75}},
            {"mark": {"type": "text", "fontSize": 15, "dy": -16, "color": "red"},
             "encoding": {"text": {"field": "name"}}}
        ]
    });
    let (before, after) = preview_labels(spec, &["Sample A", "Sample B", "Sample C", "Control"]);
    assert_eq!(after["symbol"].as_array().unwrap().len(), 4);
    for label in after["text"].as_array().unwrap() {
        for point in after["symbol"].as_array().unwrap() {
            assert_clear(label, point);
        }
    }
    assert_eq!(after["text"][3], before["text"][3]);
}

#[test]
fn preview_labels_stay_centered_in_matrix_cells() {
    let spec = json!({
        "width": 180, "height": 80, "padding": 0,
        "data": {"values": [{"col": "X", "row": "A", "n": 14}, {"col": "Y", "row": "A", "n": 31}]},
        "encoding": {
            "x": {"field": "col", "type": "nominal"},
            "y": {"field": "row", "type": "nominal"}
        },
        "layer": [
            {"mark": "rect", "encoding": {"color": {"field": "n", "type": "quantitative"}}},
            {"mark": {"type": "text", "color": "red"}, "encoding": {"text": {"field": "n"}}}
        ]
    });
    let (before, after) = preview_labels(spec, &["14", "31"]);
    assert_eq!(after["text"], before["text"]);
}

#[test]
fn preview_labels_do_not_move_data_in_a_text_only_panel() {
    let spec = json!({
        "hconcat": [
            {
                "width": 180, "height": 100,
                "data": {"values": [{"name": "A"}, {"name": "B"}]},
                "mark": "text",
                "encoding": {"x": {"value": 90}, "y": {"value": 50}, "text": {"field": "name"}}
            },
            {
                "width": 180, "height": 100, "data": {"values": [{}]},
                "mark": "point", "encoding": {"x": {"value": 90}, "y": {"value": 50}}
            }
        ]
    });
    let original = dry(&spec).unwrap();
    let preview = dry(&json!({"biorouter_preview_v1": true, "spec": spec})).unwrap();
    let labels = &preview["marks"]["text"];
    assert_eq!(labels.as_array().unwrap().len(), 2);
    assert_eq!(labels, &original["marks"]["text"]);
    assert!(preview["problems"]
        .as_array()
        .unwrap()
        .iter()
        .any(|problem| problem["kind"] == "layout" && problem["level"] == "check"));
}

#[test]
fn preview_labels_ignore_invisible_points_when_text_encodes_position() {
    let spec = json!({
        "width": 180, "height": 100,
        "data": {"values": [{"name": "A"}, {"name": "B"}]},
        "encoding": {"x": {"value": 90}, "y": {"value": 50}},
        "layer": [
            {"mark": {"type": "point", "opacity": 0}},
            {"mark": "text", "encoding": {"text": {"field": "name"}}}
        ]
    });
    let original = dry(&spec).unwrap();
    let preview = dry(&json!({"biorouter_preview_v1": true, "spec": spec})).unwrap();
    assert_eq!(preview["counts"]["symbol"], 2);
    assert_eq!(preview["counts"]["text"], 2);
    assert_eq!(preview["marks"]["text"], original["marks"]["text"]);
}

#[test]
fn preview_labels_can_clear_a_point_inside_a_translucent_ribbon() {
    let spec = json!({
        "width": 300, "height": 180, "padding": 0,
        "data": {"values": [{"x": 50, "y": 50, "name": "Estimate"}]},
        "encoding": {
            "x": {"field": "x", "type": "quantitative", "scale": {"domain": [0, 100]}},
            "y": {"field": "y", "type": "quantitative", "scale": {"domain": [0, 100]}}
        },
        "layer": [
            {
                "data": {"values": [{"x": 0, "y": 90, "lo": 10}, {"x": 100, "y": 90, "lo": 10}]},
                "mark": {"type": "area", "opacity": 0.23},
                "encoding": {"y2": {"field": "lo"}}
            },
            {"mark": {"type": "point", "filled": true, "size": 80}},
            {"mark": {"type": "text", "fontSize": 15, "color": "red"},
             "encoding": {"text": {"field": "name"}}}
        ]
    });
    let (before, after) = preview_labels(spec, &["Estimate"]);
    let label = &after["text"][0];
    assert_ne!(label, &before["text"][0]);
    assert_clear(label, &after["symbol"][0]);
    let [x1, y1, x2, y2] = bounds(&after["area"][0]);
    let [l, t, r, b] = bounds(label);
    assert!(l > x1 && t > y1 && r < x2 && b < y2);
}

fn assert_cell_ink(image: &resvg::tiny_skia::Pixmap, label: &Value, light: bool) {
    let [l, t, r, b] = bounds(label);
    let contrast = (t as u32..b as u32).any(|y| {
        (l as u32..r as u32).any(|x| {
            let p = image.pixel(x, y).unwrap();
            if light {
                p.red().min(p.green()).min(p.blue()) > 200
            } else {
                p.red().max(p.green()).max(p.blue()) < 80
            }
        })
    });
    assert!(contrast, "low contrast on {label}");
}

#[test]
fn preview_labels_use_contrasting_ink_for_dark_and_light_cells() {
    let spec = json!({
        "width": 180, "height": 80, "padding": 0,
        "config": {"text": {"color": "#2a2520", "fontSize": 24}},
        "data": {"values": [{"col": "X", "row": "A", "n": 14}, {"col": "Y", "row": "A", "n": 31}]},
        "encoding": {
            "x": {"field": "col", "type": "nominal", "axis": null},
            "y": {"field": "row", "type": "nominal", "axis": null}
        },
        "layer": [
            {"mark": "rect", "encoding": {"color": {
                "field": "col", "type": "nominal", "legend": null,
                "scale": {"domain": ["X", "Y"], "range": ["#3A6797", "#fffdf9"]}
            }}},
            {"mark": "text", "encoding": {"text": {"field": "n"}}}
        ]
    });
    let preview = dry(&json!({"biorouter_preview_v1": true, "spec": spec})).unwrap();
    let image = preview_image(&preview);
    for (i, name) in ["14", "31"].iter().enumerate() {
        let label = &preview["marks"]["text"][i];
        assert_eq!(label[4], *name);
        assert_cell_ink(&image, label, i == 0);
    }
}

#[test]
fn preview_labels_keep_contrast_beyond_the_annotation_limit() {
    let cells: Vec<_> = (0..144)
        .map(|i| json!({"col": i % 12, "row": i / 12, "n": i % 9 + 1}))
        .collect();
    let spec = json!({
        "width": 360, "height": 360, "padding": 0,
        "config": {"text": {"color": "#2a2520", "fontSize": 17}},
        "data": {"values": cells},
        "encoding": {
            "x": {"field": "col", "type": "ordinal", "axis": null},
            "y": {"field": "row", "type": "ordinal", "axis": null}
        },
        "layer": [
            {"mark": {"type": "rect", "color": "#3A6797"}},
            {"mark": "text", "encoding": {"text": {"field": "n"}}}
        ]
    });
    let preview = dry(&json!({"biorouter_preview_v1": true, "spec": spec})).unwrap();
    let image = preview_image(&preview);
    let labels = preview["marks"]["text"].as_array().unwrap();
    assert_eq!(labels.len(), 144);
    for label in labels {
        assert_cell_ink(&image, label, true);
    }
}

fn darkest_label_pixel(image: &resvg::tiny_skia::Pixmap, label: &Value) -> [u8; 3] {
    let [l, t, r, b] = bounds(label);
    let pixel = (t as u32..b as u32)
        .flat_map(|y| (l as u32..r as u32).map(move |x| image.pixel(x, y).unwrap()))
        .min_by_key(|p| p.green())
        .unwrap();
    [pixel.red(), pixel.green(), pixel.blue()]
}

#[test]
fn preview_labels_darken_only_opaque_nominal_series_text_on_paper() {
    let orange = [242, 142, 43];
    let color = json!({
        "field": "arm", "type": "nominal", "legend": null,
        "scale": {"range": ["#F28E2B"]}
    });
    let mut spec = json!({
        "width": 200, "height": 120, "padding": 0, "background": "#ffffff",
        "data": {"values": [{"arm":"B","x":1,"v":2},{"arm":"B","x":3,"v":2}]},
        "encoding": {
            "x": {"field":"x", "type":"quantitative", "axis":null, "scale":{"domain":[0,4]}},
            "y": {"value":60}
        },
        "layer": [
            {"mark":{"type":"line","strokeWidth":4}, "encoding":{"color":color}},
            {"mark":{"type":"text","fontSize":24,"dy":-25},
                "encoding":{"color":color, "text":{"value":"Peak"}}},
            {"mark":{"type":"text","fontSize":24,"dy":25,"color":"#F28E2B"},
                "encoding":{"text":{"value":"Ref"}}}
        ]
    });
    let render = |spec: &Value| {
        let answer = dry(&json!({"biorouter_preview_v1": true, "spec": spec})).unwrap();
        let image = preview_image(&answer);
        let line = image.pixel(100, 60).unwrap();
        assert_eq!([line.red(), line.green(), line.blue()], orange);
        let labels = answer["marks"]["text"].as_array().unwrap();
        assert_eq!(labels.len(), 4);
        assert_eq!(darkest_label_pixel(&image, &labels[2]), orange);
        darkest_label_pixel(&image, &labels[0])
    };
    let ink = render(&spec);
    assert!(
        ink[0] > ink[1] && ink[1] > ink[2],
        "lost the orange hue {ink:?}"
    );
    let [r, g, b] = ink.map(|channel| {
        let v = f64::from(channel) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    let contrast = 1.05 / (0.05 + 0.2126 * r + 0.7152 * g + 0.0722 * b);
    assert!(
        contrast >= 4.5,
        "series text {ink:?} only achieved {contrast}:1"
    );

    let mut grid = spec.clone();
    grid["config"] = json!({"axis":{"gridColor":"#e4e4e0"}});
    grid["encoding"]["x"]["axis"] = json!({
        "grid":true, "values":[2], "ticks":false, "domain":false, "labels":false, "title":null
    });
    grid["layer"][2]["encoding"]["color"] = json!({"value":"#F28E2B"});
    let on_grid = render(&grid);
    assert!(
        on_grid[1] < ink[1],
        "light grid needs darker ink {on_grid:?}"
    );
    grid["config"]["axis"]["gridColor"] = json!("#202020");
    assert_eq!(render(&grid), orange);

    spec["layer"][1]["mark"]["opacity"] = json!(0.5);
    assert!(render(&spec)[1] > 190, "translucent text must keep its ink");
    spec["layer"][1]["mark"]["opacity"] = json!(1.0);
    for i in 0..2 {
        spec["layer"][i]["encoding"]["color"] = json!({
            "field":"v", "type":"quantitative", "legend":null,
            "scale":{"domain":[1,3], "range":["#F28E2B","#F28E2B"]}
        });
    }
    assert_eq!(render(&spec), orange);
}

#[test]
fn preview_labels_match_default_points_to_literal_lines_and_keep_styled_points() {
    let panel = |point: Value| {
        json!({
            "width":200, "height":80,
            "mark":{"type":"line", "color":"#F58518", "point":point},
            "encoding":{
                "x":{"field":"x", "type":"quantitative", "axis":null, "scale":{"domain":[0,4]}},
                "y":{"value":40}
            }
        })
    };
    let spec = json!({
        "padding":0, "data":{"values":[{"x":1},{"x":3}]},
        "config":{"mark":{"color":"#5083B2"}, "point":{"filled":true, "size":120}},
        "vconcat":[panel(json!(true)), panel(json!({"color":"#54A24B"}))]
    });
    let answer = dry(&json!({"biorouter_preview_v1": true, "spec": spec})).unwrap();
    let image = preview_image(&answer);
    let points = answer["marks"]["symbol"].as_array().unwrap();
    assert_eq!(points.len(), 4);
    for (i, point) in points.iter().enumerate() {
        let (x, y) = point_center(point);
        let pixel = image.pixel(x as u32, y as u32).unwrap();
        let expected = if i < 2 { [245, 133, 24] } else { [84, 162, 75] };
        assert_eq!([pixel.red(), pixel.green(), pixel.blue()], expected);
    }
}

fn temporal_series(intervals: bool) -> Value {
    let mut spec = json!({
        "width":540, "height":310,
        "config":{"axisX":{"labelFlush":false}, "point":{"filled":true,"size":71}},
        "data":{"values":[
            {"date":"2025-01-01","mean":3,"low":2,"high":4},
            {"date":"2025-01-02","mean":5,"low":3,"high":7},
            {"date":"2025-01-03","mean":4,"low":3,"high":5}
        ]}
    });
    let date = json!({
        "field":"date","type":"temporal","title":"Date (UTC)","scale":{"type":"utc"},
        "axis":{"tickCount":"day","format":"%b %d, %Y"}
    });
    let mean = json!({"field":"mean","type":"quantitative","title":"Speed (m/s)"});
    if intervals {
        spec["layer"] = json!([
            {"mark":"rule","encoding":{"x":date,
                "y":{"field":"low","type":"quantitative","title":"Speed (m/s)"},
                "y2":{"field":"high"}}},
            {"mark":"point","encoding":{"x":date,"y":mean}}
        ]);
    } else {
        spec["encoding"] = json!({"x":date});
        spec["layer"] = json!([
            {"data":{"values":[{"date":"2025-01-02"}]},"mark":{"type":"rule","strokeDash":[5,4]}},
            {"mark":{"type":"line","point":true},"encoding":{"y":mean}}
        ]);
    }
    spec
}

#[test]
fn preview_labels_inset_temporal_observations_and_keep_date_ticks() {
    for intervals in [true, false] {
        let spec = temporal_series(intervals);
        let preview = dry(&json!({"biorouter_preview_v1": true, "spec": spec})).unwrap();
        assert_eq!(preview["drawn"], true, "{}", preview["problems"]);
        assert!(preview["preview_png"].is_string());
        let marks = &preview["marks"];
        let points = marks["symbol"].as_array().unwrap();
        let rules = marks["rule"].as_array().unwrap();
        assert_eq!(points.len(), 3);
        assert_eq!(rules.len(), if intervals { 3 } else { 1 });
        let [left, _, right, _] = marks["rule:axis-domain"]
            .as_array()
            .unwrap()
            .iter()
            .map(bounds)
            .find(|[l, t, r, b]| r - l > b - t)
            .unwrap();
        assert!(
            bounds(&points[0])[0] > left + 5.0,
            "first point touches axis"
        );
        assert!(bounds(&points[2])[2] < right - 5.0, "last point at edge");
        for (i, rule) in rules.iter().enumerate() {
            let point = &points[if intervals { i } else { 1 }];
            assert!((point_center(rule).0 - point_center(point).0).abs() < 0.2);
        }
        let ticks: Vec<_> = marks["text:axis-label"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|label| label[4].as_str().unwrap().contains("2025"))
            .collect();
        assert_eq!(ticks.len(), 3);
        for (i, tick) in ticks.iter().enumerate() {
            assert_eq!(tick[4], format!("Jan 0{}, 2025", i + 1));
            assert!((point_center(tick).0 - point_center(&points[i]).0).abs() < 1.1);
        }
        let titles = preview["seen"]["titles"].as_array().unwrap();
        assert!(titles.contains(&json!("Date (UTC)")));
        assert!(titles.contains(&json!("Speed (m/s)")));
    }
}

#[test]
fn preview_labels_respect_explicit_temporal_scale_settings() {
    let mut padded = temporal_series(true);
    padded["layer"][0]["encoding"]["x"]["scale"]["padding"] = json!(0);
    let mut domain = temporal_series(false);
    domain["encoding"]["x"]["scale"]["domain"] = json!(["2025-01-01", "2025-01-03"]);
    let mut config = temporal_series(false);
    config["config"]["scale"] = json!({"continuousPadding": 4});
    for spec in [padded, domain, config] {
        let original = dry(&spec).unwrap();
        let preview = dry(&json!({"biorouter_preview_v1": true, "spec": spec})).unwrap();
        assert!(original["marks"]["symbol"].is_array());
        assert_eq!(preview["marks"], original["marks"], "{spec}");
    }
}

fn category_bars() -> Value {
    json!({
        "width": 180, "height": 100, "config": {"axis": {"labelFontSize": 14}},
        "data": {"values": [{"name": "Alpha", "n": 4}, {"name": "Delta", "n": 8}]},
        "mark": "bar",
        "encoding": {
            "x": {"field": "name", "type": "nominal"},
            "y": {"field": "n", "type": "quantitative", "axis": null}
        }
    })
}

#[test]
fn preview_labels_short_categories_read_horizontally_when_they_fit() {
    let preview = dry(&json!({"biorouter_preview_v1": true, "spec": category_bars()})).unwrap();
    let labels = preview["marks"]["text:axis-label"].as_array().unwrap();
    assert_eq!(labels.len(), 2);
    for label in labels {
        let [l, t, r, b] = bounds(label);
        assert!(r - l > b - t, "rotated short label {label}");
    }
    assert_clear(&labels[0], &labels[1]);
}

#[test]
fn preview_labels_preserve_explicit_domains_axis_values_and_angle() {
    let mut domain = category_bars();
    domain["encoding"]["x"]["scale"] =
        json!({"domain": ["Alpha", "Extended reference group", "Delta"]});
    let mut values = category_bars();
    values["encoding"]["x"]["axis"] = json!({"values": ["Delta"]});
    let mut angle = category_bars();
    angle["config"]["axis"]["labelAngle"] = json!(-45);
    let mut large = category_bars();
    large["config"]["axisX"] = json!({"labelFontSize": 48});
    for spec in [domain, values, angle, large] {
        let original = dry(&spec).unwrap();
        let preview = dry(&json!({"biorouter_preview_v1": true, "spec": spec})).unwrap();
        let labels = &original["marks"]["text:axis-label"];
        assert!(labels.is_array(), "{spec}");
        assert_eq!(&preview["marks"]["text:axis-label"], labels, "{spec}");
    }
}

/// Where `boa` and `node` differ, as paths into the answer (`marks.symbol[3][1]: 12.5 != 12.6`). Numbers are
/// compared as numbers, so `2` and `2.0` are one value; everything else must be equal as JSON.
fn differences(boa: &Value, node: &Value) -> Vec<String> {
    fn walk(boa: &Value, node: &Value, at: &str, out: &mut Vec<String>) {
        match (boa, node) {
            (Value::Object(b), Value::Object(n)) => {
                let keys: BTreeSet<&String> = b.keys().chain(n.keys()).collect();
                for key in keys {
                    let path = if at.is_empty() {
                        key.clone()
                    } else {
                        format!("{at}.{key}")
                    };
                    match (b.get(key), n.get(key)) {
                        (Some(b), Some(n)) => walk(b, n, &path, out),
                        (Some(_), None) => out.push(format!("{path}: only in Boa's answer")),
                        (None, _) => out.push(format!("{path}: only in Node's answer")),
                    }
                }
            }
            (Value::Array(b), Value::Array(n)) => {
                if b.len() != n.len() {
                    out.push(format!("{at}: {} items != {} items", b.len(), n.len()));
                }
                for (i, (b, n)) in b.iter().zip(n).enumerate() {
                    walk(b, n, &format!("{at}[{i}]"), out);
                }
            }
            (Value::Number(b), Value::Number(n)) if b.as_f64() == n.as_f64() => {}
            (b, n) if b == n => {}
            (b, n) => out.push(format!("{at}: {b} != {n}")),
        }
    }
    let mut out = Vec::new();
    walk(boa, node, "", &mut out);
    out
}

/// The heart of it: each case drawn in Boa equals Node's answer. The cases run a few at a time, each in a fresh
/// context, as the worker runs one spec in a fresh process.
#[test]
fn every_engine_case_draws_in_boa_as_it_draws_in_node() {
    let cases = cases();
    let node = node();
    let recorded: BTreeSet<&str> = node["cases"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let named: BTreeSet<&str> = cases.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        recorded, named,
        "engine-cases.node.json is stale: run node scripts/figure-vega-reference.mjs"
    );
    let lanes = std::thread::available_parallelism()
        .map_or(2, |n| n.get())
        .clamp(1, 6);
    let next = Mutex::new(cases.iter());
    let found: Vec<(String, Vec<String>)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..lanes)
            .map(|_| {
                scope.spawn(|| {
                    let mut found = Vec::new();
                    loop {
                        let Some((name, spec)) = next.lock().unwrap().next() else {
                            return found;
                        };
                        let differ = match dry(spec) {
                            Ok(boa) => differences(&boa, &node["cases"][name.as_str()]),
                            Err(sentence) => vec![format!("stopped: {sentence}")],
                        };
                        found.push((name.clone(), differ));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap())
            .collect()
    });
    assert_eq!(found.len(), cases.len());
    let failed: Vec<String> = found
        .into_iter()
        .filter(|(_, differ)| !differ.is_empty())
        .map(|(name, differ)| {
            let shown: Vec<&String> = differ.iter().take(12).collect();
            format!("{name} ({} differences): {shown:#?}", differ.len())
        })
        .collect();
    assert!(
        failed.is_empty(),
        "Boa and Node differ:\n{}",
        failed.join("\n")
    );
}

/// The cases between them reach every way a figure ends: drawn, refused by Vega-Lite, refused by Vega's parser,
/// warned about, and run with nothing drawn. A case list that lost one would test less with nothing failing.
#[test]
fn the_engine_cases_reach_every_ending() {
    let node = node();
    let answers: Vec<&Value> = node["cases"].as_object().unwrap().values().collect();
    let kinds: BTreeSet<String> = answers
        .iter()
        .flat_map(|answer| answer["problems"].as_array().unwrap())
        .map(|problem| {
            format!(
                "{}:{}",
                problem["level"].as_str().unwrap(),
                problem["kind"].as_str().unwrap()
            )
        })
        .collect();
    for kind in ["error:compile", "error:parse", "check:vega"] {
        assert!(kinds.contains(kind), "no case ends with {kind}: {kinds:?}");
    }
    assert!(answers.iter().any(|a| a["drawn"] == true));
    assert!(answers.iter().any(|a| a["drawn"] == false
        && a["problems"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["level"] != "error")));
    // The label transform drew into the small canvas and placed labels.
    assert!(
        node["cases"]["labels"]["marks"]["text"]
            .as_array()
            .unwrap()
            .len()
            > 10
    );
}

/// One case through the spawned worker, the path a chat takes: the process, the pipe and the parent's reader.
#[tokio::test]
async fn a_case_drawn_by_the_spawned_worker_matches_node() {
    let exe = std::env::current_exe().unwrap();
    let spawned: Arc<Runner> =
        Arc::new(move |spec: &str| figure_worker::spawn_vega_worker(&exe, spec));
    let spec = spec_of("layered");
    let node = node();
    let expected = &node["cases"]["layered"];
    let read = plot_runner::scoped_vega(Some(spawned), plot_runner::run_vega(&spec))
        .await
        .expect("the worker started")
        .expect("the worker answered");
    assert!(read.drawn);
    assert_eq!(read.receipt, expected["receipt"].as_str().unwrap());
    assert_eq!(read.counts, expected["counts"]);
    assert!(differences(&read.marks, &expected["marks"]).is_empty());
    assert!(differences(&read.seen, &expected["seen"]).is_empty());
    assert!(read.problems.is_empty());
}

/// A spec that never settles: one data loop of a billion turns is ended by the loop limit, in this process and
/// through the worker; a worker that is still loading when its time is up is told the time sentence.
#[test]
fn a_spec_that_never_settles_is_stopped() {
    let endless = json!({
        "$schema": "https://vega.github.io/schema/vega/v6.json",
        "data": [{"name": "n", "transform": [{"type": "sequence", "start": 0, "stop": 1_000_000_000}]}],
        "marks": [{"type": "symbol", "from": {"data": "n"}}]
    });
    assert_eq!(dry(&endless), Err(LOOP.to_owned()));
    let exe = std::env::current_exe().unwrap();
    let spawned = figure_worker::spawn_vega_worker(&exe, &endless.to_string());
    assert_eq!(spawned, Some(Err(LOOP.to_owned())));

    let limit = Duration::from_millis(50);
    let late =
        figure_worker::spawn_role_within(&exe, Role::Vega, &spec_of("tree").to_string(), limit);
    assert_eq!(late, Some(Err(figure_worker::timed_out(limit))));
}

/// The vega context keeps the sandbox: no `eval`, no `Function`, whichever way they are reached, and nothing of
/// the host. Vega's own expressions run through vega-interpreter, which is why the cases that filter and test
/// (`layered`, `slider`) draw at all. One context, since building one takes seconds in a debug build.
#[test]
fn eval_and_function_are_refused_in_the_vega_context() {
    let ran = figure_worker::in_vega_context(
        None,
        r#"JSON.stringify({
          refused: [
            () => eval('1 + 1'),
            () => (0, eval)('1 + 1'),
            () => Function('return 1')(),
            () => new Function('return 1')(),
            () => (function () {}).constructor('return 1')(),
            () => (async function () {}).constructor('return 1'),
          ].map((f) => { try { f(); return 'ran'; } catch (e) { return String(e.message); } }),
          interpreter: typeof vegaInterpreter.expressionInterpreter.encode,
          outside: [typeof fetch, typeof require, typeof process, typeof XMLHttpRequest].join(),
        })"#,
    )
    .unwrap();
    let ran: Value = serde_json::from_str(&ran).unwrap();
    let refused = "eval and dynamic Function compilation are disabled";
    assert_eq!(ran["refused"], json!(vec![refused; 6]), "{ran}");
    assert_eq!(ran["interpreter"], "function");
    assert_eq!(ran["outside"], "undefined,undefined,undefined,undefined");
}

/// The worker takes exactly a role and nothing after it.
#[test]
fn the_vega_role_with_anything_after_it_exits_2() {
    let exe = std::env::current_exe().unwrap();
    for args in [
        vec![WORKER_MARKER, "vega", "extra"],
        vec![WORKER_MARKER, "plot", "vega"],
        vec![WORKER_MARKER, "vegas"],
        vec![WORKER_MARKER],
    ] {
        let status = Command::new(&exe)
            .args(&args)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(2), "{args:?}");
    }
}

/// Where Node and Boa disagree on purpose. The published `vega-lite.min.js` declares class fields Boa reads as
/// used before they are set, so loading it throws; Node draws the same case with it exactly as with the lowered
/// build. When a Boa update loads it, the worker can load the published file, and this test says so.
#[test]
fn the_published_vega_lite_still_fails_in_boa() {
    let published = figure_folder().join("lib/vega-lite/upstream/vega-lite.min.js");
    let published = std::fs::read_to_string(published).unwrap();
    let loaded = figure_worker::in_vega_context(Some(&published), "typeof vegaLite.compile");
    let error = loaded.expect_err("the published Vega-Lite now loads in Boa");
    assert!(
        error.starts_with("loading: ReferenceError") && error.contains("uninitialized binding"),
        "{error}"
    );
    // The lowered build loads, and Node drew the published one.
    assert_eq!(
        figure_worker::in_vega_context(None, "typeof vegaLite.compile"),
        Ok("function".to_owned())
    );
    let node = node();
    let first = node["published"]["case"].as_str().unwrap();
    assert_eq!(node["published"]["answer"]["drawn"], true);
    assert!(differences(&node["published"]["answer"], &node["cases"][first]).is_empty());
}

/// The comparison is not vacuous: a changed, missing or extra field in the reference is found, at its path.
#[test]
fn a_changed_reference_field_fails_the_comparison() {
    let node = node();
    let answer = &node["cases"]["layered"];
    assert!(differences(answer, answer).is_empty());

    let mut changed = answer.clone();
    let x = changed["marks"]["symbol"][3][0].as_f64().unwrap();
    changed["marks"]["symbol"][3][0] = json!(x + 0.1);
    changed["receipt"] = json!("Drawn: something else.");
    changed["counts"].as_object_mut().unwrap().remove("symbol");
    changed["seen"]["texts"].as_array_mut().unwrap().pop();
    changed["extra"] = json!(1);
    let found = differences(answer, &changed);
    let paths: Vec<&str> = found.iter().map(|d| d.split(':').next().unwrap()).collect();
    assert_eq!(
        paths,
        [
            "counts.symbol",
            "extra",
            "marks.symbol[3][0]",
            "receipt",
            "seen.texts"
        ],
        "{found:#?}"
    );
    // 2 and 2.0 are one number.
    assert!(differences(&json!({"a": 2}), &json!({"a": 2.0})).is_empty());
}
