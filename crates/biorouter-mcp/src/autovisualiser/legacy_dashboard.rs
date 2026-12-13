//! Read-only repair for the historical dashboard store. Only encoded panel
//! bodies and an existing inert library entry change. The outer document is
//! never evaluated here, and the host's sandbox and policy still apply.

use super::common::{
    leaflet_css, ASSET_PLACEHOLDER, LEAFLET_CSS, LEAFLET_JS, MARKERCLUSTER_JS, OFFLINE_MAP,
};
use super::{asset_store_entry, MAX_PANELS};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use std::sync::LazyLock;

const LIMIT: usize = 16 * 1024 * 1024;
const ASSETS: &str =
    "<!-- Shared library sources: stored once, spliced into every panel at render time. -->\n";
const PANELS: &str =
    "\n<!-- Panel documents (base64; each carries an asset placeholder, not the libraries). -->\n";
const RUNTIME: &str = "\n\n<script>\n(function () {\n  'use strict';\n\n  var DATA = ";
const POPUP: &str = "marker.bindPopup(point.popup);";

#[derive(serde::Deserialize)]
struct Layers {
    marker: String,
    region: String,
}

// Exact historical initializers, including whitespace. Only used for matching.
static OLD: LazyLock<Layers> = LazyLock::new(|| {
    serde_json::from_str(include_str!("legacy-leaflet.json")).expect("legacy layer signatures")
});

fn leaflet_bundle(css: &str, cluster: &str) -> String {
    [
        asset_store_entry("leaflet", "css", css),
        asset_store_entry("leaflet", "js", LEAFLET_JS),
        asset_store_entry("leaflet", "js", cluster),
    ]
    .concat()
}

fn panel(html: &str) -> Option<String> {
    if !html.starts_with("<!DOCTYPE html>\n<html lang=\"en\">\n<head>")
        || !html.ends_with("</html>\n")
        || !html.contains(ASSET_PLACEHOLDER)
        || !html.contains("BioRouterViz.")
        || html.contains("autovis-panel-")
    {
        return None;
    }
    if html.contains("<title>Interactive Map Visualization</title>")
        && html.contains("\n        const mapData = {")
    {
        let (before, after) = html.split_once(&OLD.marker)?;
        let (middle, end) = after.split_once(POPUP)?;
        Some(format!(
            "{before}map = offlineMap().setView([initialLat, initialLng], initialZoom);{middle}\
             marker.bindPopup(Object.assign(document.createElement('div'), {{ textContent: point.popup }}));{end}"
        ))
    } else if html.contains("<title>Choropleth Map</title>")
        && html.contains("\n        const choroplethData = {")
        && html.contains(&OLD.region)
    {
        Some(html.replacen(&OLD.region, "const map = offlineMap();", 1))
    } else {
        None
    }
}

pub(super) fn restore(html: &str) -> Option<String> {
    if html.len() > LIMIT || !html.contains("data-autovis-asset=\"leaflet\"") {
        return None;
    }
    let (prefix, tail) = html.split_once(ASSETS)?;
    let (assets, tail) = tail.split_once(PANELS)?;
    let (store, runtime) = tail.split_once(RUNTIME)?;
    let original = leaflet_bundle(LEAFLET_CSS, MARKERCLUSTER_JS);
    if assets.matches(&original).count() != 1
        || assets.matches("data-autovis-asset=\"leaflet\"").count() != 3
    {
        return None;
    }
    if !store.ends_with('\n') {
        return None;
    }
    let mut output = String::new();
    let mut changed = false;
    for (index, line) in store.split_terminator('\n').enumerate() {
        if index >= MAX_PANELS {
            return None;
        }
        let start = format!("<script type=\"text/plain\" id=\"autovis-panel-{index}\">");
        let encoded = line.strip_prefix(&start)?.strip_suffix("</script>")?;
        let bytes = STANDARD.decode(encoded).ok()?;
        let decoded = std::str::from_utf8(&bytes).ok()?;
        if decoded.is_empty() {
            return None;
        }
        if let Some(updated) = panel(decoded) {
            output.push_str(&start);
            STANDARD.encode_string(updated, &mut output);
            output.push_str("</script>");
            changed = true;
        } else {
            output.push_str(line);
        }
        output.push('\n');
    }
    if !changed {
        return None;
    }
    let local = leaflet_bundle(leaflet_css(), &format!("{MARKERCLUSTER_JS}\n{OFFLINE_MAP}"));
    let assets = assets.replacen(&original, &local, 1);
    let result = format!("{prefix}{ASSETS}{assets}{PANELS}{output}{RUNTIME}{runtime}");
    (result.len() <= LIMIT).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(panels: &[&str]) -> String {
        let store = panels
            .iter()
            .enumerate()
            .map(|(i, document)| {
                format!(
                    "<script type=\"text/plain\" id=\"autovis-panel-{i}\">{}</script>\n",
                    STANDARD.encode(document)
                )
            })
            .collect::<String>();
        format!("<html><head></head><body>{ASSETS}{}{PANELS}{store}{RUNTIME}{{}};</script></body></html>",
            leaflet_bundle(LEAFLET_CSS, MARKERCLUSTER_JS))
    }

    fn map(heading: &str, name: &str, layers: &str) -> String {
        format!("<!DOCTYPE html>\n<html lang=\"en\">\n<head><title>{heading}</title>{ASSET_PLACEHOLDER}</head><body><script>\n        const {name} = {{\"title\":\"東京\"}};\nBioRouterViz.autoResize();\n{layers}\n{POPUP}\n</script></body></html>\n")
    }

    #[test]
    fn restores_only_known_maps_once_with_a_shared_offline_layer() {
        let marker = map("Interactive Map Visualization", "mapData", &OLD.marker);
        let region = map("Choropleth Map", "choroplethData", &OLD.region);
        let html = report(&[&marker, "Other panel", &region]);
        let repaired = restore(&html).unwrap();
        assert_eq!(repaired.matches(OFFLINE_MAP).count(), 1);
        assert_eq!(
            repaired.matches("<script").count(),
            html.matches("<script").count()
        );
        assert!(repaired.contains(&STANDARD.encode("Other panel")));
        assert!(repaired.contains(&STANDARD.encode(panel(&marker).unwrap())));
        assert!(repaired.contains(&STANDARD.encode(panel(&region).unwrap())));
        assert!(!panel(&marker).unwrap().contains("tile.openstreetmap.org"));
        assert!(panel(&marker).unwrap().contains("東京"));
        assert!(restore(&repaired).is_none());
    }

    #[test]
    fn malformed_oversized_or_unknown_stores_do_not_trigger_a_repair() {
        let marker = map("Interactive Map Visualization", "mapData", &OLD.marker);
        let html = report(&[&marker]);
        assert!(restore(&html.replace("autovis-panel-0", "autovis-panel-3")).is_none());
        assert!(restore(&html.replace(&STANDARD.encode(&marker), "bad!")).is_none());
        assert!(restore(&html.replace(LEAFLET_JS, "unknown")).is_none());
        assert!(restore(&report(&[
            &marker.replace("tile.openstreetmap.org", "example.invalid")
        ]))
        .is_none());
        assert!(restore(&report(&[marker.as_str(); MAX_PANELS + 1])).is_none());
    }
}
