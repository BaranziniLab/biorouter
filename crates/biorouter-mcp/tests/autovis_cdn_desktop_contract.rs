//! New figures inline all assets even under a legacy desktop environment.
//! Historical fixtures still have to work with both local rewriters.

#[path = "support/path_sandbox.rs"]
mod path_sandbox;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use biorouter_mcp::autovisualiser::{
    inline_pinned_cdn_assets, AutoVisualiserRouter, RenderCustomParams, RenderMapParams,
    RenderMermaidParams, RenderNetworkParams, RenderSankeyParams,
};
use regex::Regex;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, RawContent, ResourceContents};
use serde_json::json;
use std::path::{Path, PathBuf};

/// `ui/desktop/src/utils/artifactCdnAssets.ts`, the desktop half of the contract.
const DESKTOP_ASSET_MODULE: &str = "ui/desktop/src/utils/artifactCdnAssets.ts";

/// The CDN-mode Mermaid document the browser-level regression test replays.
const BROWSER_FIXTURE: &str = "ui/desktop/src/utils/__fixtures__/autovis-mermaid-cdn.html";

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

fn read_repo_file(relative: &str) -> String {
    let path = repo_root().join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

fn html_of(result: &CallToolResult) -> String {
    if let RawContent::Resource(resource) = &*result.content[0] {
        if let ResourceContents::BlobResourceContents { blob, .. } = &resource.resource {
            return String::from_utf8(STANDARD.decode(blob).unwrap()).unwrap();
        }
    }
    panic!("expected a blob resource");
}

/// The URL list the desktop rewriter iterates, read from its own source.
fn desktop_asset_urls(module: &str) -> Vec<String> {
    let body = module
        .split_once("export const ARTIFACT_CDN_ASSETS = [")
        .expect("ARTIFACT_CDN_ASSETS declaration")
        .1
        .split_once("\n];")
        .expect("end of ARTIFACT_CDN_ASSETS")
        .0;
    Regex::new(r"'(https://[^']+)'")
        .unwrap()
        .captures_iter(body)
        .map(|c| c[1].to_string())
        .collect()
}

/// Rebuild one of the rewriter's regexes from the desktop source, so a change to
/// the tag shape it accepts is a change to what this test demands.
///
/// The TS side is a template literal, `` new RegExp(`…${<url expression>}…`, 'g') ``.
/// The interpolation is replaced with the URL, escaped, and the literal's
/// doubled backslashes are unescaped.
///
/// The desktop suite checks version tolerance separately.
fn rewriter_pattern(module: &str, function: &str, url: &str) -> Regex {
    let template = module
        .split_once(&format!("export const {function} = "))
        .unwrap_or_else(|| panic!("{function} declaration"))
        .1
        .split_once("new RegExp(`")
        .expect("RegExp template")
        .1
        .split_once('`')
        .expect("end of RegExp template")
        .0;
    let interpolation = Regex::new(r"\$\{[^}]*\}").unwrap();
    assert!(
        interpolation.is_match(template),
        "{function} no longer interpolates the URL into its pattern, so this \
         test would be asserting against a fixed string: {template}"
    );
    // `$` is a capture reference in a replacement string, so double it.
    let source = interpolation
        .replace_all(template, regex::escape(url).replace('$', "$$"))
        .replace("\\\\", "\\");
    Regex::new(&source).unwrap_or_else(|e| panic!("{function} is not a valid pattern: {e}"))
}

/// Every distinct CDN reference in a rendered figure.
fn cdn_urls_in(html: &str) -> Vec<String> {
    let mut urls: Vec<String> = Regex::new(r#"https://cdn\.jsdelivr\.net/[^"'\s>]+"#)
        .unwrap()
        .find_iter(html)
        .map(|m| m.as_str().to_string())
        .collect();
    urls.sort();
    urls.dedup();
    urls
}

/// Assert a figure's CDN references are all ones the desktop app can inline, in
/// a shape it can actually rewrite.
fn assert_reachable_from_the_desktop(figure: &str, html: &str, module: &str) {
    let known = desktop_asset_urls(module);
    let urls = cdn_urls_in(html);
    assert!(
        !urls.is_empty(),
        "{figure} referenced no CDN asset in CDN mode — the test is not exercising what it claims"
    );

    for url in urls {
        assert!(
            known.contains(&url),
            "{figure} references {url}, which is missing from ARTIFACT_CDN_ASSETS in \
             {DESKTOP_ASSET_MODULE}. The desktop app will not inline it, the artifact CSP will \
             block it, and the figure will fail in the packaged app while every Rust test passes."
        );

        let is_stylesheet = url.ends_with(".css");
        let function = if is_stylesheet {
            "artifactCdnStylePattern"
        } else {
            "artifactCdnScriptPattern"
        };
        assert!(
            rewriter_pattern(module, function, &url).is_match(html),
            "{figure} references {url} in a shape {function} cannot rewrite. Only \
             `<script src=\"URL\"></script>` and `<link href=\"URL\">` are understood — an ESM \
             `import` inside a module script is never matched, and never runs under the CSP."
        );
    }
}

#[tokio::test]
async fn even_legacy_cdn_settings_generate_fully_local_figures() {
    std::env::set_var("BIOROUTER_AUTOVIS_CDN", "1");
    let router = AutoVisualiserRouter::new();

    // One figure per library, so every asset arm of `asset_html` is exercised.
    let mermaid = html_of(
        &router
            .render_mermaid(Parameters(
                serde_json::from_value::<RenderMermaidParams>(
                    json!({"mermaid_code": "graph TD; A-->B; B-->C;"}),
                )
                .unwrap(),
            ))
            .await
            .unwrap(),
    );
    let chart = html_of(
        &router
            .render_custom(Parameters(
                serde_json::from_value::<RenderCustomParams>(json!({"data": {
                    "title": "Counts", "html": "<canvas id=\"c\"></canvas>",
                    "script": "new Chart(document.getElementById('c'), {})",
                    "libraries": ["chartjs"]
                }}))
                .unwrap(),
            ))
            .await
            .unwrap(),
    );
    let network = html_of(
        &router
            .render_network(Parameters(
                serde_json::from_value::<RenderNetworkParams>(json!({"data": {
                    "nodes": [{"id": "a"}, {"id": "b"}],
                    "links": [{"source": "a", "target": "b"}]
                }}))
                .unwrap(),
            ))
            .await
            .unwrap(),
    );
    let sankey = html_of(
        &router
            .render_sankey(Parameters(
                serde_json::from_value::<RenderSankeyParams>(json!({"data": {
                    "nodes": [{"name": "A"}, {"name": "B"}],
                    "links": [{"source": "A", "target": "B", "value": 10.0}]
                }}))
                .unwrap(),
            ))
            .await
            .unwrap(),
    );
    let map = html_of(
        &router
            .render_map(Parameters(
                serde_json::from_value::<RenderMapParams>(json!({"data": {
                    "markers": [{"lat": 37.76, "lng": -122.45, "title": "UCSF"}]
                }}))
                .unwrap(),
            ))
            .await
            .unwrap(),
    );
    std::env::remove_var("BIOROUTER_AUTOVIS_CDN");

    for html in [&chart, &network, &sankey, &map, &mermaid] {
        assert!(html.contains("default-src 'none'"));
        assert!(html.contains("connect-src 'none'"));
        assert!(cdn_urls_in(html).is_empty());
        assert!(!html.contains("<script src="));
        assert!(!html.contains("<link rel=\"stylesheet\""));
        assert!(!html.contains("url(images/"));
    }
    assert!(chart.contains("Chart.js v4.5.0"));
    assert!(network.contains("d3js.org"));
    assert!(sankey.contains("d3-sankey"));
    assert!(mermaid.contains(include_str!(
        "../src/autovisualiser/templates/assets/mermaid.min.js"
    )));
    assert!(map.contains("offlineMap().setView"));
    assert!(map.contains("const offlineLand = {"));
    assert!(!map.contains("L.tileLayer("));
    assert!(!map.contains("tile.openstreetmap.org"));
    assert!(!map.contains("arcgisonline.com"));
    assert!(!map.contains("opentopomap.org"));
    assert!(!map.contains("marker.bindPopup(point.popup)"));
}

#[test]
fn historical_pins_remain_readable_by_the_desktop_and_rust() {
    let module = read_repo_file(DESKTOP_ASSET_MODULE);
    let mut known = desktop_asset_urls(&module);
    known.sort();
    let pins = include_str!("../src/autovisualiser/common.rs")
        .split("#[cfg(test)]")
        .next()
        .unwrap();
    let urls = cdn_urls_in(pins);
    assert_eq!(urls, known);
    let mut legacy = String::from("<html><head>");
    for url in urls {
        if url.ends_with(".css") {
            legacy.push_str(&format!("<link rel=\"stylesheet\" href=\"{url}\"/>\n"));
        } else {
            legacy.push_str(&format!(
                "<script src=\"{url}\" crossorigin=\"anonymous\"></script>\n"
            ));
        }
    }
    legacy.push_str("</head><body></body></html>");
    for html in [legacy, read_repo_file(BROWSER_FIXTURE)] {
        assert_reachable_from_the_desktop("historical figure", &html, &module);
        let hydrated = inline_pinned_cdn_assets(&html);
        assert!(hydrated.contains("default-src 'none'"));
        assert!(cdn_urls_in(&hydrated).is_empty());
        assert!(!hydrated.contains("<script src="));
        assert!(hydrated.contains(include_str!(
            "../src/autovisualiser/templates/assets/mermaid.min.js"
        )));
    }
}
