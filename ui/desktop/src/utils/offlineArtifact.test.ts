// @vitest-environment node
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ARTIFACT_CDN_ASSETS } from './artifactCdnAssets';
import { prepareArtifactHtml } from './offlineArtifact';

const here = dirname(fileURLToPath(import.meta.url));
const assets = resolve(
  here,
  '../../../../crates/biorouter-mcp/src/autovisualiser/templates/assets'
);
const read = (name: string) => readFileSync(resolve(assets, name), 'utf8');

describe('offline figure preparation', () => {
  const network = vi.fn(async () => {
    throw new Error('Unexpected external request');
  });
  beforeEach(() => {
    vi.stubGlobal('fetch', network);
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    expect(network).not.toHaveBeenCalled();
  });

  it('restores all seven historical pins using the Rust templates and omits relative Leaflet sprites', async () => {
    const files = [
      'd3.min.js',
      'd3.sankey.min.js',
      'chart.min.js',
      'leaflet.min.js',
      'leaflet.min.css',
      'leaflet.markercluster.min.js',
      'mermaid.min.js',
    ];
    expect(ARTIFACT_CDN_ASSETS).toHaveLength(files.length);
    for (const [i, pin] of ARTIFACT_CDN_ASSETS.entries()) {
      const css = pin.endsWith('.css');
      const tag = css
        ? '<link rel="stylesheet" href="' + pin + '"/>'
        : '<script src="' + pin + '"></script>';
      const name = css ? 'style' : 'script';
      const output = await prepareArtifactHtml(tag.repeat(3));
      const source = read(files[i]);
      const expectedSource = css
        ? source
            .replace('url(images/layers.png)', 'none')
            .replace('url(images/layers-2x.png)', 'none')
            .replace('url(images/marker-icon.png)', 'none')
        : source;
      const expected = '<' + name + '>' + expectedSource + '</' + name + '>';
      expect(output === expected, files[i]).toBe(true);
      expect((await prepareArtifactHtml(output)) === output, 'reopening ' + files[i]).toBe(true);
    }
  });

  it('upgrades the exact old Mermaid import and leaves unrelated scripts alone', async () => {
    const expected = '<script>' + read('mermaid.min.js') + '</script>';
    for (const path of ['11/dist/mermaid.min.js/+esm', '11.17.2/+esm']) {
      const source =
        '<script type="module">import mermaid from \'https://cdn.jsdelivr.net/npm/mermaid@' +
        path +
        "';window.mermaid=mermaid;</script>";
      expect((await prepareArtifactHtml(source)) === expected).toBe(true);
    }
    const custom =
      '<script type="module">import mermaid from \'https://example.invalid/+esm\';window.mermaid=mermaid;</script>';
    expect(await prepareArtifactHtml(custom)).toBe(custom);
  });

  it('keeps the historical markers, viewport and region layers while replacing the tile source', async () => {
    const marker = [
      "map = L.map('map').setView([initialLat, initialLng], initialZoom);",
      "const osmLayer = L.tileLayer('https://{s}.tile.openstreetmap.org/{z}/{x}/{y}.png', {maxZoom:18});",
      'osmLayer.addTo(map); L.control.layers(baseLayers).addTo(map);',
      'drawMarkers(map); marker.bindPopup(point.popup);',
    ].join('\n');
    const region = [
      "const map = L.map('map');",
      "L.tileLayer('https://{s}.tile.openstreetmap.org/{z}/{x}/{y}.png', { attribution: '© OpenStreetMap', maxZoom: 18 }).addTo(map);",
      'drawRegions(map);',
    ].join('\n');
    for (const original of [marker, region]) {
      const output = await prepareArtifactHtml(
        '<script>BioRouterViz.applyPageTheme();\n' + original + '</script>'
      );
      expect(output).toContain('Natural Earth');
      expect(output).toContain(read('ne_110m_land.geojson'));
      expect(output).not.toContain('tile.openstreetmap.org');
      if (original === marker) {
        expect(output).toContain('setView([initialLat, initialLng], initialZoom)');
        expect(output).toContain('drawMarkers(map)');
        expect(output).toContain('textContent: point.popup');
        expect(output).not.toContain('marker.bindPopup(point.popup);');
      } else {
        expect(output).toContain('drawRegions(map)');
      }
      expect(await prepareArtifactHtml(output)).toBe(output);
      expect(await prepareArtifactHtml(original)).toBe(original);
    }
  });

  it('restores recognized report maps with one local layer and leaves other panel bytes alone', async () => {
    const old = JSON.parse(read('../../legacy-leaflet.json')) as { marker: string; region: string };
    const panel = (heading: string, name: string, layers: string) =>
      '<!DOCTYPE html>\n<html lang="en">\n<head><title>' +
      heading +
      '</title><!--AUTOVIS_ASSETS--></head><body><script>\n        const ' +
      name +
      ' = {"title":"東京"};\nBioRouterViz.autoResize();\n' +
      layers +
      '\nmarker.bindPopup(point.popup);\n</script></body></html>\n';
    const marker = panel('Interactive Map Visualization', 'mapData', old.marker);
    const region = panel('Choropleth Map', 'choroplethData', old.region);
    const leaflet = ['leaflet.min.css', 'leaflet.min.js', 'leaflet.markercluster.min.js']
      .map(
        (file) =>
          '<script type="text/plain" data-autovis-asset="leaflet" data-kind="' +
          (file.endsWith('.css') ? 'css' : 'js') +
          '">' +
          read(file) +
          '</script>\n'
      )
      .join('');
    const report = (panels: string[]) =>
      read('../dashboard_template.html')
        .replace('{{ASSET_STORE}}', () => leaflet)
        .replace('{{PANEL_STORE}}', () =>
          panels
            .map(
              (body, index) =>
                '<script type="text/plain" id="autovis-panel-' +
                index +
                '">' +
                Buffer.from(body).toString('base64') +
                '</script>\n'
            )
            .join('')
        );
    const documents = (html: string) =>
      [
        ...html.matchAll(/<script type="text\/plain" id="autovis-panel-\d+">([^<]+)<\/script>/g),
      ].map((match) => Buffer.from(match[1], 'base64').toString('utf8'));
    const original = report([marker, 'unchanged', region]);
    const output = await prepareArtifactHtml(original);
    expect(output.split('const offlineLand = ').length).toBe(2);
    expect(output.split('<script').length).toBe(original.split('<script').length);
    expect(output).not.toContain('url(images/');
    const [points, unchanged, shading] = documents(output);
    expect(points).toContain('map = offlineMap().setView');
    expect(points).toContain('textContent: point.popup');
    expect(points).toContain('東京');
    expect(unchanged).toBe('unchanged');
    expect(shading).toContain('const map = offlineMap();');
    expect(points + shading).not.toContain('tile.openstreetmap.org');
    expect((await prepareArtifactHtml(output)) === output).toBe(true);
    for (const other of [
      original.replace('autovis-panel-1', 'autovis-panel-2'),
      original.replace(Buffer.from('unchanged').toString('base64'), 'invalid!'),
      original.replace(read('leaflet.min.js'), 'unknown library'),
      report([marker.replace('tile.openstreetmap.org', 'example.invalid')]),
      report(Array(25).fill(marker)),
      report(['<script>' + marker + '</script>']),
    ]) {
      expect((await prepareArtifactHtml(other)) === other).toBe(true);
    }
  });

  it('shares the offline preparer across Electron IPC, web preview and standalone web opens', () => {
    for (const file of ['main.ts', 'renderer.tsx']) {
      const host = readFileSync(resolve(here, '..', file), 'utf8');
      expect(host).toContain("import { prepareArtifactHtml } from './utils/offlineArtifact'");
      expect(host.match(/await prepareArtifactHtml\(/g)).toHaveLength(2);
      expect(host).not.toContain('createCachingCdnFetcher');
      expect(host).toContain('wrapArtifactForBrowser(');
    }
  });
});
