//! Shared infrastructure for the A2UI figure renderers.
//!
//! The render pipeline is deliberately uniform: each tool validates its input,
//! turns it into a JSON string, and hands a template + the libraries it needs to
//! [`finish`]. This module centralises the parts that used to be copy-pasted into
//! every tool (asset injection, HTML/JSON escaping, the debug dump, the
//! `CallToolResult` shape) plus the robustness guards (size limits, semantic
//! checks, lenient enum parsing helpers).

use base64::{engine::general_purpose::STANDARD, Engine as _};
use rmcp::model::{CallToolResult, Content, ErrorCode, ErrorData, ResourceContents, Role};
use serde_json::Value;
use std::sync::LazyLock;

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
    Mermaid,
}

impl Asset {
    /// Stable key used to name this asset in a dashboard's shared asset store.
    pub fn key(&self) -> &'static str {
        match self {
            Asset::D3 => "d3",
            Asset::D3Sankey => "d3-sankey",
            Asset::ChartJs => "chartjs",
            Asset::Leaflet => "leaflet",
            Asset::Mermaid => "mermaid",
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
            Asset::Mermaid => vec![("js", MERMAID_MIN)],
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
// Fragment mode — how `render_dashboard` reuses the 33 single-figure tools.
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

/// Shared client runtime (theme, palette, auto-resize, error card) injected via `{{COMMON}}`.
pub const COMMON_JS: &str = include_str!("templates/_common.js");

/// The figure runtime injected via `{{FIGURE}}`: the one style file, the drawing
/// core the app shares, the page side, and the css. `{{COMMON}}` is the older
/// runtime, kept for the templates that still name it.
pub static FIGURE_JS: LazyLock<String> = LazyLock::new(|| {
    let style: Value = serde_json::from_str(include_str!("figure/figure-style.json"))
        .expect("bundled figure style");
    let style = js_data(&style).expect("figure style as JSON");
    let css = js_data(&Value::from(include_str!("figure/figure.css"))).expect("css as JSON");
    // The app imports this file as a module; a page runs it as a plain script.
    let core = include_str!("figure/figure-core.mjs").replacen(
        "export const figureCore",
        "const figureCore",
        1,
    );
    let page = include_str!("figure/figure.js");
    format!(
        "window.__BR_VIZ_STYLE__={style};\n{core}\n{page}\n\
         document.head.append(Object.assign(document.createElement('style'),{{textContent:{css}}}));"
    )
});

/// The title and caption the model gave with the figure's `data`. Every kind
/// takes both, whatever its own payload is, and the page prints them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FigureText {
    pub title: Option<String>,
    pub caption: Option<String>,
}

tokio::task_local! {
    static FIGURE_TEXT: FigureText;
}

/// Run one figure tool with the words its page will print.
pub async fn with_figure_text<F: std::future::Future>(text: FigureText, fut: F) -> F::Output {
    FIGURE_TEXT.scope(text, fut).await
}

/// What `{{FIGURE}}` becomes. A report prints each panel's title and caption
/// itself, so a panel is given neither.
fn figure_runtime() -> String {
    let mut words = serde_json::Map::new();
    if !fragment_mode() {
        let _ = FIGURE_TEXT.try_with(|text| {
            for (key, value) in [("title", &text.title), ("caption", &text.caption)] {
                if let Some(value) = value {
                    words.insert(key.to_owned(), Value::from(value.as_str()));
                }
            }
        });
    }
    // The page's own data is substituted next. Words that spell a placeholder
    // must not be read as one.
    let words = js_data(&Value::Object(words))
        .expect("figure text as JSON")
        .replace("{{", "{\\u007b");
    format!("window.__BR_VIZ_TEXT__={words};\n{}", *FIGURE_JS)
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

/// Assemble a template: inject the attribution notice and `{{ASSETS}}`,
/// `{{COMMON}}` and `{{FIGURE}}`, then any extra `{{KEY}}` substitutions (which
/// callers must have already escaped appropriately).
pub fn assemble(template: &str, assets: &[Asset], subs: &[(&str, &str)]) -> String {
    let mut html = with_attribution(template)
        .replace("{{ASSETS}}", &asset_html(assets))
        .replace("{{COMMON}}", COMMON_JS);
    if template.contains("{{FIGURE}}") {
        html = html.replace("{{FIGURE}}", &figure_runtime());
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
    let Ok(dirs) = crate::paths::platform_dirs() else {
        return;
    };
    let dir = dirs.cache.join("autovisualiser");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let file = dir.join(format!("{}-{}.html", name, std::process::id()));
    if std::fs::write(&file, html).is_err() {
        tracing::warn!("Failed to save figure debug output");
    }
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
    match value {
        Value::String(s) => serde_json::from_str(&s).map_err(|e| {
            serde::de::Error::custom(format!(
                "the 'data' argument was a JSON string that could not be parsed \
                 into the expected structure: {e}. Pass it as a JSON object, not a string."
            ))
        }),
        other => serde_json::from_value(other).map_err(serde::de::Error::custom),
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
