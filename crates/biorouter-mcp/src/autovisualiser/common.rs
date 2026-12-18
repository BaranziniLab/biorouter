//! Shared infrastructure for the A2UI figure renderers.
//!
//! The render pipeline is deliberately uniform: each tool validates its input,
//! turns it into a JSON string, and hands a template + the libraries it needs to
//! [`finish`]. This module centralises the parts that used to be copy-pasted into
//! every tool (asset injection, HTML/JSON escaping, the debug dump, the
//! `CallToolResult` shape) plus the robustness guards (size limits, semantic
//! checks, lenient enum parsing helpers).

use super::look::{self, Checked, ReportLook};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use rmcp::model::{CallToolResult, Content, ErrorCode, ErrorData, ResourceContents, Role};
use serde_json::{json, Map, Value};
use std::sync::{Arc, LazyLock, Mutex};

// ---------------------------------------------------------------------------
// Limits — guard against pathological payloads that would freeze the renderer.
// They are generous (well beyond any sensible figure) and only exist to turn an
// out-of-memory / hung-iframe into a clear, actionable error.
// ---------------------------------------------------------------------------

pub const MAX_NODES: usize = 10_000;
pub const MAX_LINKS: usize = 50_000;
pub const MAX_MATRIX_DIM: usize = 500;
pub const MAX_MARKERS: usize = 100_000;
pub const MAX_VALUES: usize = 500_000;
pub const MAX_TREE_DEPTH: usize = 100;
pub const MAX_MERMAID_LEN: usize = 200_000;
pub const MAX_LABELS: usize = 10_000;

/// Build an `INVALID_PARAMS` error with a helpful, model-actionable message.
pub fn invalid(msg: impl Into<String>) -> ErrorData {
    ErrorData::new(ErrorCode::INVALID_PARAMS, msg.into(), None)
}

// ---------------------------------------------------------------------------
// Input validation
// ---------------------------------------------------------------------------

/// Validates that the `data` field of a serialized params value is a real JSON
/// object/array rather than a stringified blob. Retained as a reusable guard for
/// any future loosely-typed (`serde_json::Value`) tool and exercised by tests.
#[allow(dead_code)]
pub fn validate_data_param(params: &Value, allow_array: bool) -> Result<Value, ErrorData> {
    let data_value = params
        .get("data")
        .ok_or_else(|| invalid("Missing 'data' parameter"))?;

    if data_value.is_string() {
        return Err(invalid(
            "The 'data' parameter must be a JSON object, not a JSON string. \
             Please provide valid JSON without comments.",
        ));
    }

    if allow_array {
        if !data_value.is_object() && !data_value.is_array() {
            return Err(invalid(
                "The 'data' parameter must be a JSON object or array.",
            ));
        }
    } else if !data_value.is_object() {
        return Err(invalid("The 'data' parameter must be a JSON object."));
    }

    Ok(data_value.clone())
}

/// Enforce that a count does not exceed a limit, with a clear message.
pub fn check_limit(count: usize, limit: usize, what: &str) -> Result<(), ErrorData> {
    if count > limit {
        return Err(invalid(format!(
            "Too many {what}: {count} exceeds the maximum of {limit}. \
             Aggregate or sample the data before visualizing."
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Escaping — both data-into-<script> and text-into-HTML are user/LLM influenced.
// ---------------------------------------------------------------------------

/// Serialize a JSON value for safe embedding inside a `<script>` block.
///
/// JSON is valid JS, but a literal `</script>` (or `<!--`) inside a string would
/// terminate the script element and allow markup injection. We neutralise the
/// `<` so the payload can never break out of the script context, and escape the
/// Unicode line separators that are valid in JSON strings but illegal in JS.
pub fn js_data(v: &Value) -> Result<String, ErrorData> {
    let s = serde_json::to_string(v).map_err(|e| invalid(format!("Invalid JSON data: {e}")))?;
    Ok(s.replace('<', "\\u003c")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029"))
}

/// Serialize an already-typed value to a JS-safe JSON literal.
pub fn js_value<T: serde::Serialize>(v: &T) -> Result<String, ErrorData> {
    let value = serde_json::to_value(v).map_err(|e| invalid(format!("Invalid data: {e}")))?;
    js_data(&value)
}

/// Escape a plain string for safe embedding in HTML text / attribute context.
pub fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

// ---------------------------------------------------------------------------
// Assets — both standalone figures and dashboards use the same local bytes.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asset {
    D3,
    D3Sankey,
    ChartJs,
    Leaflet,
    /// The coastlines and `offlineMap()`, which draws them in a figure's own picture.
    Land,
    Mermaid,
    /// The plot kit and its page side, `plotKit` and `plotPage` (generic-plot.md 6.3). Both are only functions
    /// that read no global when they load, so a report holds them once in its head, before `figure.js` runs.
    Plot,
}

impl Asset {
    /// Stable key used to name this asset in a dashboard's shared asset store.
    pub fn key(&self) -> &'static str {
        match self {
            Asset::D3 => "d3",
            Asset::D3Sankey => "d3-sankey",
            Asset::ChartJs => "chartjs",
            Asset::Leaflet => "leaflet",
            Asset::Land => "land",
            Asset::Mermaid => "mermaid",
            Asset::Plot => "plot",
        }
    }

    /// The raw library sources this asset injects, in load order.
    ///
    /// Dashboards store each source once, then inline it in every panel that uses it.
    pub fn sources(&self) -> Vec<(&'static str, &'static str)> {
        match self {
            Asset::D3 => vec![("js", D3_MIN)],
            Asset::D3Sankey => vec![("js", D3_SANKEY)],
            Asset::ChartJs => vec![("js", CHART_MIN)],
            Asset::Leaflet => vec![
                ("css", leaflet_css()),
                ("js", LEAFLET_JS),
                ("js", MARKERCLUSTER_JS),
                ("js", OFFLINE_MAP),
            ],
            Asset::Land => vec![("js", OFFLINE_MAP)],
            Asset::Mermaid => vec![("js", MERMAID_MIN)],
            Asset::Plot => vec![("js", PLOT_ASSET.as_str())],
        }
    }
}

// Vendored libraries (compiled into the binary for offline use).
const D3_MIN: &str = include_str!("templates/assets/d3.min.js");
const D3_SANKEY: &str = include_str!("templates/assets/d3.sankey.min.js");
const CHART_MIN: &str = include_str!("templates/assets/chart.min.js");
pub(super) const LEAFLET_JS: &str = include_str!("templates/assets/leaflet.min.js");
pub(super) const OFFLINE_MAP: &str = concat!(
    "const offlineLand = ",
    include_str!("templates/assets/ne_110m_land.geojson"),
    ";\n",
    include_str!("templates/_map.js"),
);
pub(super) const LEAFLET_CSS: &str = include_str!("templates/assets/leaflet.min.css");
pub(super) const MARKERCLUSTER_JS: &str =
    include_str!("templates/assets/leaflet.markercluster.min.js");
const MERMAID_MIN: &str = include_str!("templates/assets/mermaid.min.js");

/// An ES module of the figure folder as a page runs it: its one export becomes a plain `const`.
pub fn plain_script(text: &str, name: &str) -> String {
    text.trim()
        .replacen(&format!("export const {name}"), &format!("const {name}"), 1)
}

/// [`Asset::Plot`]'s source: the kit, then the page side that paints what the kit lays out.
static PLOT_ASSET: LazyLock<String> = LazyLock::new(|| {
    [
        plain_script(include_str!("figure/plot.mjs"), "plotKit"),
        plain_script(include_str!("figure/plot-page.js"), "plotPage"),
    ]
    .join("\n")
});

/// Path (relative to the repository root) of the file holding the copyright
/// lines and full licence texts for everything in `templates/assets/`.
pub const LICENSES_PATH: &str =
    "crates/biorouter-mcp/src/autovisualiser/templates/assets/LICENSES.md";

/// Attribution notice injected into the `<head>` of every generated document.
///
/// The vendored libraries are inlined into each figure, so every figure is a
/// redistribution of them, and MIT / BSD / ISC all require the notice to travel
/// with the copy. Three of the seven files carry a banner of their own inside
/// the minified source and four carry nothing at all, so the notice cannot rely
/// on a comment surviving inside a blob.
///
/// It names the whole bundled set rather than only the libraries a particular
/// figure loaded. That keeps it a single constant that cannot drift per figure,
/// and naming a library the document does not embed costs a reader nothing,
/// whereas omitting one that it does embed is the gap this closes. The full
/// texts stay in [`LICENSES_PATH`] so a 3 MB Mermaid figure does not also carry
/// six licences.
///
/// No `--` may appear inside the text: that sequence is illegal in an HTML
/// comment. `attribution_comment_is_a_well_formed_html_comment` pins it.
pub const ATTRIBUTION_COMMENT: &str = concat!(
    "<!--\n",
    "  Third-party libraries bundled in this figure, each under its own licence:\n",
    "    Chart.js 4.5.0 (MIT), D3 7.9.0 (ISC), d3-sankey 0.12.3 (BSD-3-Clause),\n",
    "    Leaflet 1.9.4 (BSD-2-Clause), Leaflet.markercluster 1.5.3 (MIT),\n",
    "    Mermaid 11.17.2 (MIT).\n",
    "    Maps use Natural Earth 1:110m land v5.1.2 (public domain).\n",
    "  Copyright lines and the full licence texts ship with the BioRouter source at\n",
    "  crates/biorouter-mcp/src/autovisualiser/templates/assets/LICENSES.md\n",
    "-->\n"
);

// ---------------------------------------------------------------------------
// Historical figures referenced these pins. Rehydrate from local assets only.
// The desktop rewriter also recognizes older versions of these package paths.
// ---------------------------------------------------------------------------
pub(crate) const CDN_D3: &str = "https://cdn.jsdelivr.net/npm/d3@7.9.0/dist/d3.min.js";
pub(crate) const CDN_D3_SANKEY: &str =
    "https://cdn.jsdelivr.net/npm/d3-sankey@0.12.3/dist/d3-sankey.min.js";
pub(crate) const CDN_CHART: &str =
    "https://cdn.jsdelivr.net/npm/chart.js@4.5.0/dist/chart.umd.min.js";
pub(crate) const CDN_LEAFLET_JS: &str =
    "https://cdn.jsdelivr.net/npm/leaflet@1.9.4/dist/leaflet.js";
pub(crate) const CDN_LEAFLET_CSS: &str =
    "https://cdn.jsdelivr.net/npm/leaflet@1.9.4/dist/leaflet.css";
pub(crate) const CDN_MARKERCLUSTER_JS: &str =
    "https://cdn.jsdelivr.net/npm/leaflet.markercluster@1.5.3/dist/leaflet.markercluster.js";
pub(crate) const CDN_MERMAID: &str =
    "https://cdn.jsdelivr.net/npm/mermaid@11.17.2/dist/mermaid.min.js";

/// A vendored library together with the CDN pin that stands in for it.
///
/// Test-only: it exists so the drift guard has one list to walk, and nothing in
/// the rendering path reads it.
#[cfg(test)]
pub(crate) struct PinnedLibrary {
    /// File name inside `templates/assets/`, which is also its `LICENSES.md` key.
    pub file: &'static str,
    /// Locally bundled source before any offline adaptation.
    pub vendored: &'static str,
    /// The historical URL for this version.
    pub cdn_url: &'static str,
    /// How [`ATTRIBUTION_COMMENT`] names the library.
    pub notice_name: &'static str,
}

/// Keep local assets and their historical references in sync.
///
/// Adding a library to `Asset::sources` and `asset_html` without adding it here
/// fails `every_shipped_library_has_a_pinned_cdn_row`, which walks the assets
/// directory rather than this table.
#[cfg(test)]
pub(crate) const PINNED_LIBRARIES: &[PinnedLibrary] = &[
    PinnedLibrary {
        file: "chart.min.js",
        vendored: CHART_MIN,
        cdn_url: CDN_CHART,
        notice_name: "Chart.js",
    },
    PinnedLibrary {
        file: "d3.min.js",
        vendored: D3_MIN,
        cdn_url: CDN_D3,
        notice_name: "D3",
    },
    PinnedLibrary {
        file: "d3.sankey.min.js",
        vendored: D3_SANKEY,
        cdn_url: CDN_D3_SANKEY,
        notice_name: "d3-sankey",
    },
    PinnedLibrary {
        file: "leaflet.min.js",
        vendored: LEAFLET_JS,
        cdn_url: CDN_LEAFLET_JS,
        notice_name: "Leaflet",
    },
    PinnedLibrary {
        file: "leaflet.min.css",
        vendored: LEAFLET_CSS,
        cdn_url: CDN_LEAFLET_CSS,
        notice_name: "Leaflet",
    },
    PinnedLibrary {
        file: "leaflet.markercluster.min.js",
        vendored: MARKERCLUSTER_JS,
        cdn_url: CDN_MARKERCLUSTER_JS,
        notice_name: "Leaflet.markercluster",
    },
    PinnedLibrary {
        file: "mermaid.min.js",
        vendored: MERMAID_MIN,
        cdn_url: CDN_MERMAID,
        notice_name: "Mermaid",
    },
];

// Leaflet's default sprite and icon paths are relative to its stylesheet.
// We draw our own marker and have no remote tile or layer picker.
pub(super) fn leaflet_css() -> &'static str {
    static CSS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        LEAFLET_CSS
            .replace("url(images/layers.png)", "none")
            .replace("url(images/layers-2x.png)", "none")
            .replace("url(images/marker-icon.png)", "none")
    });
    CSS.as_str()
}

fn script_inline(src: &str) -> String {
    format!("<script>{src}</script>\n")
}

#[cfg(test)]
fn script_src(url: &str) -> String {
    format!("<script src=\"{url}\" crossorigin=\"anonymous\"></script>\n")
}

// ---------------------------------------------------------------------------
// Fragment mode — how `render_dashboard` reuses the 34 single-figure tools.
//
// A dashboard is a page of `<iframe srcdoc>` panels, one per figure. Naively it
// would call each tool and embed the returned document, but each document
// inlines its own copy of D3/Chart.js/Mermaid (Mermaid alone is 3.6 MB), so a
// six-panel dashboard would weigh tens of megabytes.
//
// Instead the dashboard runs each tool inside `render_fragment`, which swaps
// `asset_html` for a sentinel comment and records which libraries the tool asked
// for. The dashboard then stores each library's source exactly once and has the
// page's JS splice it back into every panel at render time. Tools are untouched.
// ---------------------------------------------------------------------------

/// Sentinel left in a figure's `<head>` where its libraries would have gone.
pub const ASSET_PLACEHOLDER: &str = "<!--AUTOVIS_ASSETS-->";

tokio::task_local! {
    /// Present only while a figure is being rendered in fragment mode.
    static ASSET_SINK: std::sync::Arc<std::sync::Mutex<Vec<Asset>>>;
}

fn fragment_mode() -> bool {
    ASSET_SINK.try_with(|_| ()).is_ok()
}

/// Render `fut` (a single-figure tool call) in fragment mode.
///
/// Returns the tool's own result plus the de-duplicated, load-ordered list of
/// libraries it requested. The HTML inside the result carries
/// [`ASSET_PLACEHOLDER`] instead of the inlined library sources.
pub async fn render_fragment<F, T>(fut: F) -> (T, Vec<Asset>)
where
    F: std::future::Future<Output = T>,
{
    let sink = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let out = ASSET_SINK.scope(sink.clone(), fut).await;
    let captured = std::mem::take(&mut *sink.lock().expect("asset sink poisoned"));

    let mut assets = Vec::new();
    for asset in captured {
        if !assets.contains(&asset) {
            assets.push(asset);
        }
    }
    (out, assets)
}

/// Render the `<head>` asset tags (scripts + stylesheets) for the given libraries.
pub fn asset_html(assets: &[Asset]) -> String {
    // Fragment mode: record what was asked for, emit a placeholder instead.
    if ASSET_SINK
        .try_with(|sink| {
            sink.lock()
                .expect("asset sink poisoned")
                .extend_from_slice(assets)
        })
        .is_ok()
    {
        return ASSET_PLACEHOLDER.to_string();
    }

    let mut out = String::new();
    for asset in assets {
        for (kind, source) in asset.sources() {
            if kind == "css" {
                out.push_str(&format!("<style>{source}</style>\n"));
            } else {
                out.push_str(&script_inline(source));
            }
        }
    }
    out
}

// A saved file can also be opened outside the host sandbox. The dashboard's
// child frames are all srcdoc. Data URIs are reserved for local marker icons
// and for the app's own font, which the host writes into the page.
const OFFLINE_POLICY: &str = r#"<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:; frame-src about:; connect-src 'none'; base-uri 'none'; form-action 'none'">"#;

/// How every version of the policy opens, so a figure saved with an earlier one
/// is not given a second.
const OFFLINE_POLICY_START: &str =
    r#"<meta http-equiv="Content-Security-Policy" content="default-src 'none';"#;

// Old sessions pinned different releases, including a single known ESM
// bootstrap for Mermaid. Match only generated tags and known package paths.
// Neither markup nor asset content is ever taken from the URL.
fn historical_tag_pattern(url: &str) -> regex::Regex {
    let (package, release) = url.split_once('@').expect("versioned pin");
    let (_, path) = release.split_once('/').expect("asset path");
    let package = regex::escape(package);
    let path = regex::escape(path);
    let pin = format!(r"{package}@[a-zA-Z0-9_.-]{{1,48}}/{path}");
    let mut pattern = if url == CDN_LEAFLET_CSS {
        format!(r#"<link rel="stylesheet" href="{pin}"\s*/?>"#)
    } else {
        format!(r#"<script src="{pin}"(?: crossorigin="anonymous")?>\s*</script>"#)
    };
    if url == CDN_MERMAID {
        pattern.push_str(&format!(
            r#"|<script type="module">import mermaid from '{package}@[a-zA-Z0-9_.-]{{1,48}}/(?:{path}/)?\+esm';window\.mermaid=mermaid;</script>"#
        ));
    }
    regex::Regex::new(&pattern).expect("asset tag")
}

fn historical_tags() -> &'static [(regex::Regex, &'static str)] {
    static TAGS: std::sync::LazyLock<Vec<(regex::Regex, &'static str)>> =
        std::sync::LazyLock::new(|| {
            [
                (CDN_D3, D3_MIN),
                (CDN_D3_SANKEY, D3_SANKEY),
                (CDN_CHART, CHART_MIN),
                (CDN_LEAFLET_JS, LEAFLET_JS),
                (CDN_MARKERCLUSTER_JS, MARKERCLUSTER_JS),
                (CDN_MERMAID, MERMAID_MIN),
                (CDN_LEAFLET_CSS, leaflet_css()),
            ]
            .into_iter()
            .map(|(url, source)| (historical_tag_pattern(url), source))
            .collect()
        });
    &TAGS
}

// The standalone repair only recognizes generated map initialization blocks.
fn restore_basemap(html: &mut String) {
    if !html.contains("BioRouterViz.") || !html.contains("tile.openstreetmap.org") {
        return;
    }
    const MARKERS: &str = "map = L.map('map').setView([initialLat, initialLng], initialZoom);";
    const REGIONS: &str = "const map = L.map('map');";
    const REGION_TILES: &str = "L.tileLayer('https://{s}.tile.openstreetmap.org/{z}/{x}/{y}.png', { attribution: '© OpenStreetMap', maxZoom: 18 }).addTo(map);";
    let (view, tiles, last) = if html.contains(MARKERS) {
        (
            MARKERS,
            "const osmLayer = L.tileLayer('https://{s}.tile.openstreetmap.org/{z}/{x}/{y}.png', {",
            "L.control.layers(baseLayers).addTo(map);",
        )
    } else {
        (REGIONS, REGION_TILES, REGION_TILES)
    };
    let Some(start) = html.find(view) else { return };
    let Some(offset) = html
        .get(start..)
        .and_then(|s| s.find(tiles))
        .filter(|i| *i < 256)
    else {
        return;
    };
    let Some(length) = html
        .get(start + offset..)
        .and_then(|s| s.find(last))
        .filter(|i| *i < 2048)
    else {
        return;
    };
    let end = start + offset + length + last.len();
    if html
        .get(start..end)
        .is_none_or(|block| block.contains("</script"))
    {
        return;
    }
    let local = format!("(() => {{ {OFFLINE_MAP}\nreturn offlineMap(); }})()");
    html.replace_range(start..end, &view.replace("L.map('map')", &local));
    const POPUP: &str = "marker.bindPopup(point.popup);";
    if let Some(start) = html.find(POPUP) {
        html.replace_range(start..start + POPUP.len(),
            "marker.bindPopup(Object.assign(document.createElement('div'), { textContent: point.popup }));");
    }
}

/// Rehydrate known historical library references without connecting to a CDN.
/// Replace each library at most once even in an untrusted, repeated-tag input.
pub fn inline_pinned_cdn_assets(html: &str) -> String {
    let mut out = html.to_owned();
    let mut recognized = html.contains("Third-party libraries bundled in this figure");
    if html.contains("https://cdn.jsdelivr.net/npm/") {
        for (pattern, source) in historical_tags() {
            if !pattern.is_match(&out) {
                continue;
            }
            let mut first = true;
            out = pattern
                .replace_all(&out, |tag: &regex::Captures<'_>| {
                    if !std::mem::take(&mut first) {
                        return String::new();
                    }
                    if tag[0].starts_with("<link") {
                        format!("<style>{source}</style>")
                    } else {
                        format!("<script>{source}</script>")
                    }
                })
                .into_owned();
            recognized = true;
        }
    }
    if recognized {
        if out.contains("id=\"autovis-panel-0\"") {
            if let Some(repaired) = super::legacy_dashboard::restore(&out) {
                out = repaired;
            }
        } else {
            restore_basemap(&mut out);
        }
        if !out.contains(OFFLINE_POLICY_START) {
            out = out.replacen("<head>", &format!("<head>{OFFLINE_POLICY}\n"), 1);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Template assembly + result construction
// ---------------------------------------------------------------------------

/// The figure runtime injected via `{{FIGURE}}`, the same for every figure: the one style file, the look
/// layer's words, the drawing core the app shares, the look layer, the page side and the css.
///
/// `ui/desktop/src/a2ui/figures.browser.test.ts` puts the same files together in the same order and draws
/// every figure with them, so a change here is a change there. It must begin with the style: a report takes
/// its own runtime from there on for every panel (see [`FIGURE_MARK`]).
pub static FIGURE_JS: LazyLock<String> = LazyLock::new(|| {
    let json = |text: &str| {
        let value: Value = serde_json::from_str(text).expect("bundled figure table");
        js_data(&value).expect("figure table as JSON")
    };
    // The app imports these files as modules; a page runs them as plain scripts.
    let plain = |text: &str, name: &str| {
        text.trim()
            .replacen(&format!("export const {name}"), &format!("const {name}"), 1)
    };
    let css = js_data(&Value::from(include_str!("figure/figure.css").trim())).expect("css as JSON");
    [
        format!(
            "window.__BR_VIZ_STYLE__={};",
            json(include_str!("figure/figure-style.json"))
        ),
        format!("window.__BR_VIZ_LOOK_WORDS__={};", json(look::WORDS_JSON)),
        plain(include_str!("figure/figure-core.mjs"), "figureCore"),
        plain(include_str!("figure/look.mjs"), "lookLayer"),
        include_str!("figure/figure.js").trim().to_owned(),
        format!("document.head.append(Object.assign(document.createElement('style'),{{textContent:{css}}}));"),
    ]
    .join("\n")
});

/// What a report's panel holds in place of [`FIGURE_JS`]. A report of six figures would otherwise carry the
/// same 200 KB six times: it holds the runtime once, in its own head, and its page puts it back here. The
/// mark stands right before the script's end, and nothing a figure is given can spell that: its `<` is
/// escaped.
pub const FIGURE_MARK: &str = "/*AUTOVIS_FIGURE*/";

/// The title and caption the model gave with the figure's `data`. Every kind
/// takes both, whatever its own payload is, and the page prints them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FigureText {
    pub title: Option<String>,
    pub caption: Option<String>,
}

/// What a figure's page is told besides its payload.
#[derive(Clone, Debug, Default)]
pub struct Figure {
    pub text: FigureText,
    /// The kind, whose marks a look may name.
    pub kind: &'static str,
    /// The look sent with this call, as it was written.
    pub look: Option<Value>,
    /// The look the figure already had, which this one is laid over.
    pub stored_look: Option<Value>,
    /// The look of the report the figure is in, which lies under both.
    pub report_look: Option<Arc<ReportLook>>,
    /// The data is what the figure already had, so what its earlier look did not do was said before.
    pub redrawn: bool,
}

tokio::task_local! {
    static FIGURE: (Figure, Mutex<Checked>);
}

/// Run one figure tool with what its page will be told. The look is checked where the page is put together,
/// against the payload the page draws, so the second answer says exactly what the page will do with it.
pub async fn with_figure<F: std::future::Future>(figure: Figure, fut: F) -> (F::Output, Checked) {
    FIGURE
        .scope((figure, Mutex::default()), async {
            let out = fut.await;
            let checked = FIGURE.with(|(_, checked)| {
                std::mem::take(&mut *checked.lock().unwrap_or_else(|held| held.into_inner()))
            });
            (out, checked)
        })
        .await
}

/// The kind a page gives its look layer, and the payload in the shape it gives it.
fn look_payload(kind: &'static str, payload: Value) -> (String, Value) {
    match kind {
        "chart" => {
            let which = payload["type"].as_str().unwrap_or("line");
            (format!("chart.{which}"), payload)
        }
        "donut" => (kind.to_owned(), json!({ "data": payload })),
        // A plot is judged against the marks its dry run drew (6.1). With no dry run there are none to judge,
        // so its look is judged as a custom figure's that follows the look (the plot page calls `useLook`):
        // deferred to the page.
        "plot" => match payload.get("seen") {
            Some(seen) => {
                let main = seen["main"].as_str().unwrap_or("point");
                (format!("plot.{main}"), seen.clone())
            }
            None => (
                "custom".to_owned(),
                json!({ "script": "V.useLook('plot')" }),
            ),
        },
        _ => (kind.to_owned(), payload),
    }
}

/// The marks a page's look may name: its kind's entries, and its types' (`chart.bar`, `chart.line`). A
/// custom figure that starts from another kind's drawing names that kind, so it gets those entries too.
fn look_marks(kind: &str, payload: &Value) -> Value {
    static ADAPTERS: LazyLock<Map<String, Value>> =
        LazyLock::new(|| serde_json::from_str(look::ADAPTERS_JSON).expect("bundled look marks"));
    static NAMED: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"\buseLook\(\s*['"`]([a-z_]+)"#).expect("look call pattern")
    });
    let mut kinds = vec![kind];
    if kind == "custom" {
        for part in ["script", "html"] {
            let text = payload[part].as_str().unwrap_or_default();
            kinds.extend(
                NAMED
                    .captures_iter(text)
                    .filter_map(|named| named.get(1))
                    .map(|named| named.as_str()),
            );
        }
    }
    ADAPTERS
        .iter()
        .filter(|(name, _)| {
            let own = name.split_once('.').map_or(name.as_str(), |(own, _)| own);
            kinds.contains(&own)
        })
        .map(|(name, marks)| (name.clone(), marks.clone()))
        .collect::<Map<_, _>>()
        .into()
}

/// What `{{FIGURE}}` becomes: what this one figure is told, then the runtime every figure shares.
fn figure_runtime(template: &str, subs: &[(&str, &str)]) -> String {
    let told = FIGURE
        .try_with(|(figure, checked)| told_of(figure, checked, template, subs))
        // Outside a figure this is a report's page, which prints its own words.
        .unwrap_or_else(|_| {
            vec![
                ("TEXT", json!({})),
                ("LOOK_ADAPTERS", look_marks("dashboard", &Value::Null)),
            ]
        });
    let mut lines: Vec<String> = told
        .iter()
        .map(|(name, value)| {
            // The page's own data is substituted next: words that spell a slot must not be read as one.
            let json = js_data(value).expect("figure words as JSON");
            format!(
                "window.__BR_VIZ_{name}__={};",
                json.replace("{{", "{\\u007b")
            )
        })
        .collect();
    lines.push(if fragment_mode() {
        FIGURE_MARK.to_owned()
    } else {
        FIGURE_JS.clone()
    });
    lines.join("\n")
}

/// The words, the marks, the look and, where the template has no place for it, the payload of one figure.
fn told_of(
    figure: &Figure,
    checked: &Mutex<Checked>,
    template: &str,
    subs: &[(&str, &str)],
) -> Vec<(&'static str, Value)> {
    // A report prints each figure's title and caption itself.
    let words: Map<String, Value> = [
        ("title", &figure.text.title),
        ("caption", &figure.text.caption),
    ]
    .into_iter()
    .filter(|_| !fragment_mode())
    .filter_map(|(key, words)| Some((key.to_owned(), Value::from(words.clone()?))))
    .collect();
    let unprinted: Vec<&'static str> = ["title", "caption"]
        .into_iter()
        .filter(|key| !words.contains_key(*key))
        .collect();
    let mut told = vec![("TEXT", Value::Object(words))];
    let asked =
        figure.look.is_some() || figure.stored_look.is_some() || figure.report_look.is_some();
    let payload = subs.iter().find(|(slot, _)| slot.ends_with("_DATA}}"));
    // A diagram's page is handed its source, so its payload is told beside it.
    let beside = payload.is_some_and(|(slot, _)| !template.contains(slot));
    // A chart's bars may turn on their side by themselves, which is said even with no look.
    // So may its series run past the palette's colors, which is said too.
    let parse = asked || beside || matches!(figure.kind, "custom" | "chart") || crowds(figure.kind);
    let data = payload
        .filter(|_| parse)
        .and_then(|(_, json)| serde_json::from_str(json).ok())
        .unwrap_or(Value::Null);
    told.push(("LOOK_ADAPTERS", look_marks(figure.kind, &data)));
    if asked {
        let (kind, data) = look_payload(figure.kind, data.clone());
        let asked = look::Asked {
            given: figure.look.as_ref(),
            stored: figure.stored_look.as_ref(),
            report: figure.report_look.as_deref(),
            redrawn: figure.redrawn,
            unprinted: &unprinted,
        };
        let read = look::check_panel(&asked, &kind, &data);
        told.extend(read.look.clone().map(|look| ("LOOK", look)));
        *checked.lock().unwrap_or_else(|held| held.into_inner()) = read;
    } else if figure.kind == "chart" {
        let (kind, data) = look_payload(figure.kind, data.clone());
        *checked.lock().unwrap_or_else(|held| held.into_inner()) = Checked::chosen(&kind, &data);
    }
    // A chart's data may say which way its bars run, as a look may: its page draws that as the look's `bars`, and
    // a look that says it wins. A chart whose bars do not turn says so, once.
    if figure.kind == "chart" {
        let (kind, data) = look_payload(figure.kind, data.clone());
        match look::data_bars(&kind, &data) {
            Ok(Some(way)) => match told.iter_mut().find(|(name, _)| *name == "LOOK") {
                Some((_, Value::Object(look))) => {
                    look.entry("bars").or_insert_with(|| way.into());
                }
                Some(_) => {}
                None => told.push(("LOOK", json!({ "bars": way }))),
            },
            Ok(None) => {}
            Err(said) if !figure.redrawn => {
                checked
                    .lock()
                    .unwrap_or_else(|held| held.into_inner())
                    .not_done(said);
            }
            Err(_) => {}
        }
    }
    // Past the palette's tenth color a series is gray. That is said, unless a look gives the page other colors.
    let painted = told
        .iter()
        .any(|(name, look)| *name == "LOOK" && look::gives_colors(look));
    if let Some(said) = crowded(figure.kind, &data).filter(|_| !painted) {
        checked
            .lock()
            .unwrap_or_else(|held| held.into_inner())
            .crowded = Some(said);
    }
    if beside {
        told.push(("PAYLOAD", data));
    }
    told
}

/// The kinds whose page gives each series a color of the palette in turn, and gray past the tenth.
fn crowds(kind: &str) -> bool {
    matches!(
        kind,
        "chart" | "area" | "bubble" | "radar" | "kaplan_meier" | "network"
    )
}

/// What a figure says when it has more series than colors, read from the payload its page draws: the names the
/// page colors, in the order it colors them. A series given its own color is not gray, so it is not named.
fn crowded(kind: &str, data: &Value) -> Option<String> {
    let own = |set: &Value, keys: &[&str]| {
        keys.iter()
            .any(|key| set[*key].as_str().is_some_and(|c| !c.trim().is_empty()))
    };
    let sets = |list: &Value, keys: &[&str]| -> Vec<(String, bool)> {
        (list.as_array().into_iter().flatten())
            .map(|set| {
                (
                    set["label"].as_str().unwrap_or_default().to_owned(),
                    own(set, keys),
                )
            })
            .collect()
    };
    let (what, series) = match kind {
        "chart" => (
            "Series",
            sets(&data["datasets"], &["borderColor", "backgroundColor"]),
        ),
        "area" | "bubble" => ("Series", sets(&data["datasets"], &["color"])),
        "radar" => ("Series", sets(&data["datasets"], &[])),
        "kaplan_meier" => ("Series", sets(&data["groups"], &["color"])),
        // As the page names them: a node's group, "Other" for one with none, and "Nodes" when none has one.
        "network" => {
            let group = |n: &Value| {
                n["group"]
                    .as_str()
                    .filter(|g| !g.is_empty())
                    .map(str::to_owned)
            };
            let nodes = data["nodes"].as_array()?;
            let grouped = nodes.iter().any(|n| group(n).is_some());
            let mut seen: Vec<(String, bool)> = Vec::new();
            for n in nodes {
                let g = group(n).unwrap_or_else(|| if grouped { "Other" } else { "Nodes" }.into());
                if !seen.iter().any(|(s, _)| *s == g) {
                    seen.push((g, false));
                }
            }
            ("Groups", seen)
        }
        _ => return None,
    };
    let names: Vec<String> = series.iter().map(|(name, _)| name.clone()).collect();
    let past: Vec<String> = (look::past_the_palette(&names).into_iter())
        .filter(|at| !series[*at].1)
        .map(|at| look::series_name(&names[at]))
        .collect();
    look::past_the_palette_sentence(what, &past)
}

/// Put [`ATTRIBUTION_COMMENT`] at the top of a template's `<head>`.
///
/// Every template opens its head with a literal `<head>`, so the notice lands
/// before the library tags. A template without one still gets the notice, at the
/// top of the document. Running twice is a no-op, so a document can never end up
/// with two copies.
///
/// This runs on the template, before any substitution, and the notice carries no
/// `{{KEY}}` of its own, so it cannot swallow or be rewritten by one.
fn with_attribution(template: &str) -> String {
    const HEAD: &str = "<head>";
    debug_assert!(
        ATTRIBUTION_COMMENT.contains(LICENSES_PATH),
        "the notice must name the file holding the full licence texts"
    );
    if template.contains(ATTRIBUTION_COMMENT) {
        return template.to_string();
    }
    let mut out = String::with_capacity(template.len() + ATTRIBUTION_COMMENT.len() + 1);
    match template.split_once(HEAD) {
        Some((before, after)) => {
            out.push_str(before);
            out.push_str(HEAD);
            out.push('\n');
            out.push_str(ATTRIBUTION_COMMENT);
            out.push_str(OFFLINE_POLICY);
            out.push('\n');
            out.push_str(after);
        }
        None => {
            out.push_str(ATTRIBUTION_COMMENT);
            out.push_str(template);
        }
    }
    out
}

/// Assemble a template: inject the attribution notice, `{{ASSETS}}` and
/// `{{FIGURE}}`, then any extra `{{KEY}}` substitutions (which callers must have
/// already escaped appropriately).
pub fn assemble(template: &str, assets: &[Asset], subs: &[(&str, &str)]) -> String {
    let mut html = with_attribution(template).replace("{{ASSETS}}", &asset_html(assets));
    if template.contains("{{FIGURE}}") {
        html = html.replace("{{FIGURE}}", &figure_runtime(template, subs));
    }
    for (key, val) in subs {
        html = html.replace(key, val);
    }
    html
}

/// Optionally dump the generated HTML to the cache dir for debugging.
///
/// Only runs when `BIOROUTER_AUTOVIS_DEBUG` is explicitly set. Writes to
/// a per-process unique file in the app cache dir (never the world-writable,
/// race-prone, Windows-nonexistent `/tmp`).
pub fn debug_dump(name: &str, html: &str) {
    // Panels rendered inside a dashboard are intermediates, not figures a user
    // ever sees on their own — dumping one file per panel is just noise.
    if fragment_mode() {
        return;
    }
    let enabled = matches!(
        std::env::var("BIOROUTER_AUTOVIS_DEBUG").ok().as_deref(),
        Some("1") | Some("true")
    );
    if !enabled {
        return;
    }
    let Some(dir) = debug_dump_dir() else {
        return;
    };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let file = dir.join(format!("{}-{}.html", name, std::process::id()));
    if std::fs::write(&file, html).is_err() {
        tracing::warn!("Failed to save figure debug output");
    }
}

/// `<cache>/autovisualiser`, the cache folder following `BIOROUTER_PATH_ROOT`
/// like every other app folder: a dump holds every value a figure was given, so
/// a sandboxed run must not write it into the person's real cache.
fn debug_dump_dir() -> Option<std::path::PathBuf> {
    crate::paths::app_dir(crate::paths::AppDir::Cache).map(|cache| cache.join("autovisualiser"))
}

/// Build the standard two-part tool result: a `ui://` HTML resource for the user
/// and an assistant-audience text confirmation (so the model gets a non-empty
/// result and does not loop retrying). The compact structured receipt also serves
/// clients that prefer structured content but do not honor audience annotations.
pub fn finish(uri: &str, debug_name: &str, label: &str, html: String) -> CallToolResult {
    debug_dump(debug_name, &html);
    let blob = STANDARD.encode(html.as_bytes());
    let resource = ResourceContents::BlobResourceContents {
        uri: uri.to_string(),
        mime_type: Some("text/html".to_string()),
        blob,
        meta: None,
    };
    let mut result = CallToolResult::success(vec![
        Content::resource(resource).with_audience(vec![Role::User]),
        Content::text(label.to_string()).with_audience(vec![Role::Assistant]),
    ]);
    result.structured_content = Some(serde_json::json!({
        "status": "created",
        "uri": uri,
        "mimeType": "text/html",
        "summary": label.chars().take(512).collect::<String>(),
    }));
    result
}

/// Decode the first HTML figure for a dashboard panel or the app's sandbox.
/// A result can also contain structured A2UI siblings, in either order.
pub fn html_from_result(result: &CallToolResult) -> Result<String, ErrorData> {
    for content in result.content.iter() {
        if let rmcp::model::RawContent::Resource(embedded) = &content.raw {
            if let ResourceContents::BlobResourceContents {
                uri,
                mime_type: Some(mime),
                blob,
                ..
            } = &embedded.resource
            {
                if !uri.starts_with("ui://")
                    || uri.starts_with("ui://biorouter/a2ui/")
                    || !mime
                        .split(';')
                        .next()
                        .is_some_and(|m| m.trim().eq_ignore_ascii_case("text/html"))
                {
                    continue;
                }
                let bytes = STANDARD
                    .decode(blob)
                    .map_err(|e| invalid(format!("figure produced an unreadable blob: {e}")))?;
                return String::from_utf8(bytes)
                    .map_err(|e| invalid(format!("figure produced invalid UTF-8: {e}")));
            }
        }
    }
    Err(invalid("figure produced no HTML resource"))
}

/// Convenience: assemble a template and build the result in one step.
pub fn render(
    uri: &str,
    debug_name: &str,
    label: &str,
    template: &str,
    assets: &[Asset],
    subs: &[(&str, &str)],
) -> Result<CallToolResult, ErrorData> {
    let html = assemble(template, assets, subs);
    Ok(finish(uri, debug_name, label, html))
}

// ---------------------------------------------------------------------------
// Lenient enum parsing — accept any case/whitespace for small closed vocabularies
// so "Line"/"LINE"/" line " all work instead of failing at the rmcp layer
// (a primary cause of "visualization cannot be generated" on live generation).
// ---------------------------------------------------------------------------

/// Deserialize a `data` field that may arrive either as a real JSON object/array
/// **or** as a JSON string containing that object (some models — e.g. Xiaomi
/// MiMo — stringify nested tool-call arguments). Without this, a stringified
/// `data` fails to deserialize into the typed struct and the tool is rejected at
/// the rmcp layer ("interpreted as a string rather than a structured object").
///
/// Use via `#[serde(deserialize_with = "common::de_flexible")]` on `data` fields.
pub fn de_flexible<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    use serde::Deserialize;
    let value = Value::deserialize(deserializer)?;
    let value = match value {
        Value::String(text) => open_json_text("data", &text).map_err(serde::de::Error::custom)?,
        other => other,
    };
    serde_json::from_value(value).map_err(serde::de::Error::custom)
}

/// A field a model sent as JSON in a string, opened, or the one sentence it is told when that text holds no object or
/// list: "`data` is a JSON string that does not parse (it ends before its last }); send the object itself, not a
/// string." Models stringify nested arguments, and some drop the last brace when they do.
pub fn open_json_text(field: &str, text: &str) -> Result<Value, String> {
    let error = match serde_json::from_str::<Value>(text) {
        Ok(opened @ (Value::Object(_) | Value::Array(_))) => return Ok(opened),
        Ok(_) => None,
        Err(error) => Some(error),
    };
    let what = if text.trim_start().starts_with('[') {
        "list"
    } else {
        "object"
    };
    let Some(error) = error else {
        return Err(format!(
            "`{field}` is a JSON string that holds no {what}; send the {what} itself, not a string."
        ));
    };
    let place = if text.trim().is_empty() {
        "it is empty".to_owned()
    } else if error.is_eof() {
        match unclosed(text) {
            Unclosed::String => "it ends inside a quoted string".to_owned(),
            Unclosed::Brackets(closers) if !closers.is_empty() => {
                format!("it ends before its last {closers}")
            }
            Unclosed::Brackets(_) => "it ends early".to_owned(),
        }
    } else {
        format!("line {}, column {}", error.line(), error.column())
    };
    Err(format!(
        "`{field}` is a JSON string that does not parse ({place}); send the {what} itself, not a string."
    ))
}

/// What JSON text that stops early leaves open: a quoted string, or the brackets that would close it, innermost first.
enum Unclosed {
    String,
    Brackets(String),
}

fn unclosed(text: &str) -> Unclosed {
    let (mut open, mut quoted, mut escaped) = (Vec::new(), false, false);
    for c in text.chars() {
        if quoted {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => quoted = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            '{' => open.push('}'),
            '[' => open.push(']'),
            '}' | ']' => {
                open.pop();
            }
            _ => {}
        }
    }
    if quoted {
        Unclosed::String
    } else {
        Unclosed::Brackets(open.into_iter().rev().collect())
    }
}

/// Deserialize a string field leniently against a set of accepted lowercase
/// keywords, returning the canonical form. Use from a manual `Deserialize` impl.
pub fn parse_keyword<E: serde::de::Error>(raw: &str, accepted: &[&str]) -> Result<String, E> {
    let norm = raw.trim().to_lowercase();
    if accepted.contains(&norm.as_str()) {
        Ok(norm)
    } else {
        Err(E::custom(format!(
            "unknown value '{raw}', expected one of: {}",
            accepted.join(", ")
        )))
    }
}

#[cfg(test)]
mod inline_cdn_tests {
    use super::*;

    /// A figure rendered in CDN mode leaves this function with no remote
    /// reference at all, and with the vendored bytes in its place: an app's
    /// figure frame allows no remote host, so a tag left behind is a blank chart.
    #[test]
    fn repeated_historical_tags_are_bounded_and_old_pins_stay_offline() {
        let old = script_src(&CDN_CHART.replace("@4.5.0/", "@4/"));
        let page = format!("<html><head>{}</head></html>", old.repeat(128));
        let output = inline_pinned_cdn_assets(&page);
        assert_eq!(output.matches(CHART_MIN).count(), 1);
        assert!(!output.contains("cdn.jsdelivr.net"));
        assert!(output.contains(OFFLINE_POLICY));
        let foreign = old.replace("cdn.jsdelivr.net", "example.invalid");
        assert_eq!(inline_pinned_cdn_assets(&foreign), foreign);
        let esm = r#"<head><script type="module">import mermaid from 'https://cdn.jsdelivr.net/npm/mermaid@11/+esm';window.mermaid=mermaid;</script></head>"#;
        let output = inline_pinned_cdn_assets(esm);
        assert!(output.contains(MERMAID_MIN));
        assert!(!output.contains("cdn.jsdelivr.net"));
    }

    #[test]
    fn known_legacy_map_gets_a_local_basemap_and_inert_popups() {
        let page = format!(
            r#"<head>{}</head><script>
        BioRouterViz.autoResize();
        map = L.map('map').setView([initialLat, initialLng], initialZoom);
        const osmLayer = L.tileLayer('https://{{s}}.tile.openstreetmap.org/{{z}}/{{x}}/{{y}}.png', {{ attribution: '© OpenStreetMap' }});
        L.control.layers(baseLayers).addTo(map);
        marker.bindPopup(point.popup);
        </script>"#,
            script_src(CDN_LEAFLET_JS)
        );
        let output = inline_pinned_cdn_assets(&page);
        assert!(output.contains(OFFLINE_MAP));
        assert!(output.contains("textContent: point.popup"));
        assert!(!output.contains("openstreetmap.org"));
        assert!(!output.contains("L.tileLayer("));
    }

    #[test]
    fn every_cdn_tag_becomes_its_vendored_copy() {
        let cdn_page = format!(
            "<html><head>{}{}{}{}<link rel=\"stylesheet\" href=\"{CDN_LEAFLET_CSS}\"/>\n{}{}{}</head>\
             <body><div id=chart></div></body></html>",
            script_src(CDN_D3),
            script_src(CDN_D3_SANKEY),
            script_src(CDN_CHART),
            script_src(CDN_MERMAID),
            script_src(CDN_LEAFLET_JS),
            script_src(CDN_MARKERCLUSTER_JS),
            "<script>draw()</script>",
        );
        let inlined = inline_pinned_cdn_assets(&cdn_page);
        assert!(
            !inlined.contains("cdn.jsdelivr.net"),
            "a remote reference survived"
        );
        assert!(
            !inlined.contains("<script src="),
            "a remote reference survived"
        );
        for source in [
            D3_MIN,
            D3_SANKEY,
            CHART_MIN,
            MERMAID_MIN,
            LEAFLET_JS,
            MARKERCLUSTER_JS,
        ] {
            assert!(inlined.contains(&script_inline(source)));
        }
        assert!(inlined.contains(&format!("<style>{}</style>", leaflet_css())));
        assert!(inlined.contains(OFFLINE_POLICY));
        assert_eq!(inline_pinned_cdn_assets(&inlined), inlined);
        assert!(inlined.contains("<script>draw()</script>"));

        // A document with nothing to inline comes back unchanged.
        let plain = "<html><body><script>1</script></body></html>";
        assert_eq!(inline_pinned_cdn_assets(plain), plain);
    }
}

#[cfg(test)]
mod debug_dump_dir_tests {
    /// A figure debug dump goes inside this binary's sandbox root
    /// (`test_sandbox.rs`), never into the person's real cache folder.
    #[test]
    fn debug_dumps_follow_the_path_root() {
        let root =
            crate::paths::path_root_override().expect("the lib test binary has a sandbox root");
        assert_eq!(
            super::debug_dump_dir(),
            Some(
                std::path::PathBuf::from(root)
                    .join("cache")
                    .join("autovisualiser")
            )
        );
    }
}
