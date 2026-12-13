import { inlineArtifactCdnAssets } from './artifactCdnAssets';

// These are the exact files embedded by the Rust templates. Vite's raw
// imports keep the source inert in both the Electron host and the served app.
// Do not turn a stored document's URL into an import or a network request.
const libraries = new Map<string, () => Promise<{ default: string }>>([
  [
    'd3.min.js',
    () =>
      import('../../../../crates/biorouter-mcp/src/autovisualiser/templates/assets/d3.min.js?raw'),
  ],
  [
    'd3-sankey.min.js',
    () =>
      import('../../../../crates/biorouter-mcp/src/autovisualiser/templates/assets/d3.sankey.min.js?raw'),
  ],
  [
    'chart.umd.min.js',
    () =>
      import('../../../../crates/biorouter-mcp/src/autovisualiser/templates/assets/chart.min.js?raw'),
  ],
  [
    'leaflet.js',
    () =>
      import('../../../../crates/biorouter-mcp/src/autovisualiser/templates/assets/leaflet.min.js?raw'),
  ],
  [
    'leaflet.css',
    () =>
      import('../../../../crates/biorouter-mcp/src/autovisualiser/templates/assets/leaflet.min.css?raw'),
  ],
  [
    'leaflet.markercluster.js',
    () =>
      import('../../../../crates/biorouter-mcp/src/autovisualiser/templates/assets/leaflet.markercluster.min.js?raw'),
  ],
  [
    'mermaid.min.js',
    () =>
      import('../../../../crates/biorouter-mcp/src/autovisualiser/templates/assets/mermaid.min.js?raw'),
  ],
]);

function offlineLeafletCss(source: string): string {
  return source.replace(/url\(images\/(?:layers|layers-2x|marker-icon)\.png\)/g, 'none');
}

async function librarySource(pin: string): Promise<string> {
  const name = pin.slice(pin.lastIndexOf('/') + 1);
  const load = libraries.get(name);
  if (!load) throw new Error('Missing bundled figure library.');
  const source = (await load()).default;
  // The legacy tile picker is gone and we draw our own markers. As in Rust's
  // leaflet_css(), leave no relative stylesheet requests for unused sprites.
  return name === 'leaflet.css' ? offlineLeafletCss(source) : source;
}

// A short-lived legacy template used jsDelivr's ESM transform, with a
// window.mermaid assignment. Replace only that complete generated script.
const legacyMermaid =
  /<script type="module">import mermaid from 'https:\/\/cdn\.jsdelivr\.net\/npm\/mermaid@[\w.-]{1,48}\/(?:dist\/mermaid\.min\.js\/)?\+esm';window\.mermaid=mermaid;<\/script>/g;
const classicMermaidTag =
  '<script src="https://cdn.jsdelivr.net/npm/mermaid@11/dist/mermaid.min.js"></script>';

const mapView = "map = L.map('map').setView([initialLat, initialLng], initialZoom);";
const mapTiles =
  "const osmLayer = L.tileLayer('https://{s}.tile.openstreetmap.org/{z}/{x}/{y}.png', {";
const mapEnd = 'L.control.layers(baseLayers).addTo(map);';
const regionView = "const map = L.map('map');";
const regionTiles =
  "L.tileLayer('https://{s}.tile.openstreetmap.org/{z}/{x}/{y}.png', { attribution: '© OpenStreetMap', maxZoom: 18 }).addTo(map);";

/** Repair only the two historical Leaflet initializers. Other documents
 * retain their source and run under the same network-denying policy. */
async function restoreBasemap(html: string): Promise<string> {
  if (!html.includes('BioRouterViz.') || !html.includes('tile.openstreetmap.org')) return html;
  const marker = html.includes(mapView);
  const view = marker ? mapView : regionView;
  const start = html.indexOf(view);
  if (start < 0) return html;
  const tiles = html.indexOf(marker ? mapTiles : regionTiles, start + view.length);
  if (tiles < 0 || tiles - start > 256) return html;
  const end = marker ? html.indexOf(mapEnd, tiles) : tiles;
  if (end < 0 || end - tiles > 2048 || html.slice(start, end).includes('</script')) return html;
  const tail = end + (marker ? mapEnd : regionTiles).length;

  const local = '(() => { ' + (await offlineMapSource()) + '\nreturn offlineMap(); })()';
  const remainder = html.slice(tail);
  const body = marker
    ? remainder.replace(
        'marker.bindPopup(point.popup);',
        "marker.bindPopup(Object.assign(document.createElement('div'), { textContent: point.popup }));"
      )
    : remainder;
  return html.slice(0, start) + view.replace("L.map('map')", () => local) + body;
}

async function offlineMapSource(): Promise<string> {
  const [land, script] = await Promise.all([
    import('../../../../crates/biorouter-mcp/src/autovisualiser/templates/assets/ne_110m_land.geojson?raw'),
    import('../../../../crates/biorouter-mcp/src/autovisualiser/templates/_map.js?raw'),
  ]);
  return 'const offlineLand = ' + land.default + ';\n' + script.default;
}

const dashboardLimit = 16 * 1024 * 1024;
const assetHeader =
  '<!-- Shared library sources: stored once, spliced into every panel at render time. -->\n';
const panelHeader =
  '\n<!-- Panel documents (base64; each carries an asset placeholder, not the libraries). -->\n';
const runtimeHeader = "\n\n<script>\n(function () {\n  'use strict';\n\n  var DATA = ";
const popup = 'marker.bindPopup(point.popup);';

function panelMap(source: string, old: { marker: string; region: string }): string {
  if (
    !source.startsWith('<!DOCTYPE html>\n<html lang="en">\n<head>') ||
    !source.endsWith('</html>\n') ||
    !source.includes('<!--AUTOVIS_ASSETS-->') ||
    !source.includes('BioRouterViz.') ||
    source.includes('autovis-panel-')
  )
    return source;
  if (
    source.includes('<title>Interactive Map Visualization</title>') &&
    source.includes('\n        const mapData = {')
  ) {
    const start = source.indexOf(old.marker);
    if (start < 0) return source;
    const after = source.slice(start + old.marker.length);
    if (!after.includes(popup)) return source;
    return (
      source.slice(0, start) +
      'map = offlineMap().setView([initialLat, initialLng], initialZoom);' +
      after.replace(
        popup,
        "marker.bindPopup(Object.assign(document.createElement('div'), { textContent: point.popup }));"
      )
    );
  }
  if (
    source.includes('<title>Choropleth Map</title>') &&
    source.includes('\n        const choroplethData = {')
  ) {
    return source.replace(old.region, 'const map = offlineMap();');
  }
  return source;
}

function encodePanel(data: Uint8Array): string {
  const pieces: string[] = [];
  for (let i = 0; i < data.length; i += 8192)
    pieces.push(String.fromCharCode(...data.subarray(i, i + 8192)));
  return btoa(pieces.join(''));
}

// Match Rust's legacy_dashboard.rs. A historical report is a bounded, ordered
// series of inert base64 panels. Repair only the generated Leaflet store and
// exact tile initializers without running or recursively interpreting any HTML.
async function restoreDashboard(html: string): Promise<string> {
  if (
    html.length > dashboardLimit ||
    !html.includes('data-autovis-asset="leaflet"') ||
    !html.includes('url(images/layers.png)')
  )
    return html;
  const encoder = new TextEncoder();
  if (encoder.encode(html).length > dashboardLimit) return html;
  const assets = html.indexOf(assetHeader);
  const panels = html.indexOf(panelHeader, assets + assetHeader.length);
  const runtime = html.indexOf(runtimeHeader, panels + panelHeader.length);
  if (assets < 0 || panels < 0 || runtime < 0) return html;
  const store = html.slice(assets + assetHeader.length, panels);
  if (store.split('data-autovis-asset="leaflet"', 5).length !== 4) return html;
  const rows = html.slice(panels + panelHeader.length, runtime).split('\n', 26);
  if (rows.length > 25 || rows.pop() !== '') return html;

  const [css, leaflet, cluster, signatures] = await Promise.all([
    import('../../../../crates/biorouter-mcp/src/autovisualiser/templates/assets/leaflet.min.css?raw'),
    import('../../../../crates/biorouter-mcp/src/autovisualiser/templates/assets/leaflet.min.js?raw'),
    import('../../../../crates/biorouter-mcp/src/autovisualiser/templates/assets/leaflet.markercluster.min.js?raw'),
    import('../../../../crates/biorouter-mcp/src/autovisualiser/legacy-leaflet.json'),
  ]);
  const bundle = (style: string, markers: string) =>
    '<script type="text/plain" data-autovis-asset="leaflet" data-kind="css">' +
    style +
    '</script>\n' +
    '<script type="text/plain" data-autovis-asset="leaflet" data-kind="js">' +
    leaflet.default +
    '</script>\n' +
    '<script type="text/plain" data-autovis-asset="leaflet" data-kind="js">' +
    markers +
    '</script>\n';
  const original = bundle(css.default, cluster.default);
  if (!store.includes(original)) return html;

  let changed = false;
  const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
  for (const [index, row] of rows.entries()) {
    const start = '<script type="text/plain" id="autovis-panel-' + index + '">';
    if (!row.startsWith(start) || !row.endsWith('</script>')) return html;
    const encoded = row.slice(start.length, -9);
    let source: string;
    try {
      const binary = atob(encoded);
      if (!binary || btoa(binary) !== encoded) return html;
      const bytes = new Uint8Array(binary.length);
      for (let i = 0; i < bytes.length; i++) bytes[i] = binary.charCodeAt(i);
      source = decoder.decode(bytes);
    } catch {
      return html;
    }
    const updated = panelMap(source, signatures.default);
    if (updated !== source) {
      rows[index] = start + encodePanel(encoder.encode(updated)) + '</script>';
      changed = true;
    }
  }
  if (!changed) return html;
  const local = bundle(
    offlineLeafletCss(css.default),
    cluster.default + '\n' + (await offlineMapSource())
  );
  const repaired =
    html.slice(0, assets + assetHeader.length) +
    store.replace(original, () => local) +
    panelHeader +
    rows.join('\n') +
    '\n' +
    html.slice(runtime);
  return encoder.encode(repaired).length <= dashboardLimit ? repaired : html;
}

export async function prepareArtifactHtml(html: string): Promise<string> {
  const restored = html.includes('id="autovis-panel-0"')
    ? await restoreDashboard(html)
    : await restoreBasemap(html);
  return inlineArtifactCdnAssets(restored.replace(legacyMermaid, classicMermaidTag), librarySource);
}
