/**
 * Historical figures can contain pinned library URLs instead of source.
 * Both the served web app and Electron supply vendored library text through
 * offlineArtifact.ts. The guest keeps its normal network-denying CSP.
 *
 * Keep the URL list and tag expressions in sync with the legacy templates.
 * crates/biorouter-mcp/tests/autovis_cdn_desktop_contract.rs reads both.
 *
 * ## Why the match is version-tolerant
 *
 * A figure's HTML is *persisted* in the session, so the tag a user has on disk
 * was written by whatever pin was current the day the figure was made. Matching
 * the pinned URL as an exact string meant every version bump silently broke
 * every figure already in someone's history: the stored tag no longer matched,
 * nothing was inlined, and the CSP stopped the remote script too, so the figure
 * came up blank. Moving Mermaid from `@11` to `@11.17.2` did exactly that.
 *
 * So a stored tag is recognised by its jsdelivr package and path, with the
 * version segment left free, and the bytes spliced in are today's pinned ones.
 * A figure therefore renders with the library BioRouter ships now rather than
 * with the one it shipped then, which is the same trade the offline path has
 * always made (the vendored copy is whatever is in the tree).
 */
export const ARTIFACT_CDN_ASSETS = [
  'https://cdn.jsdelivr.net/npm/d3@7.9.0/dist/d3.min.js',
  'https://cdn.jsdelivr.net/npm/d3-sankey@0.12.3/dist/d3-sankey.min.js',
  'https://cdn.jsdelivr.net/npm/chart.js@4.5.0/dist/chart.umd.min.js',
  'https://cdn.jsdelivr.net/npm/leaflet@1.9.4/dist/leaflet.js',
  'https://cdn.jsdelivr.net/npm/leaflet@1.9.4/dist/leaflet.css',
  'https://cdn.jsdelivr.net/npm/leaflet.markercluster@1.5.3/dist/leaflet.markercluster.js',
  'https://cdn.jsdelivr.net/npm/mermaid@11.17.2/dist/mermaid.min.js',
];

const escapeRegExp = (value: string): string => value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

const JSDELIVR_NPM = 'https://cdn.jsdelivr.net/npm/';

/**
 * `https://cdn.jsdelivr.net/npm/<package>@<version>/<path>`, split into the
 * package (scope included), the version spec and the path after it.
 */
const JSDELIVR_NPM_URL =
  /^https:\/\/cdn\.jsdelivr\.net\/npm\/((?:@[^/@]+\/)?[^/@]+)@([^/]+)\/(.+)$/;

/**
 * A regex source matching `url`, with the version segment of a jsdelivr npm URL
 * left free so a tag stored under an older pin is still recognised.
 *
 * Everything but the version stays literal: the origin, the `npm/` prefix, the
 * package name and the whole path. Accept the same bounded release segment
 * as Rust's historical_tags() and only the emitted classic script and CSS
 * shapes. Metadata, JSON and arbitrary modules must stay inert.
 */
const urlPattern = (url: string): string => {
  const parsed = JSDELIVR_NPM_URL.exec(url);
  if (!parsed) return escapeRegExp(url);
  const [, packageName, , path] = parsed;
  return `${escapeRegExp(JSDELIVR_NPM + packageName)}@[a-zA-Z0-9_.-]{1,48}/${escapeRegExp(path)}`;
};

export { urlPattern as artifactCdnUrlPattern };

/** The `<script src="…"></script>` shape the rewriter can replace. */
export const artifactCdnScriptPattern = (url: string): RegExp =>
  new RegExp(`<script src="${urlPattern(url)}"(?: crossorigin="anonymous")?>\\s*</script>`, 'g');

/** The `<link href="…">` shape the rewriter can replace. */
export const artifactCdnStylePattern = (url: string): RegExp =>
  new RegExp(`<link rel="stylesheet" href="${urlPattern(url)}"\\s*/?>`, 'g');

export type ArtifactLibraryLoader = (url: string) => Promise<string>;

/**
 * The global a figure reads to learn which of its libraries never arrived.
 * `templates/_common.js` in the Auto Visualiser reads the same name, and
 * `the_common_script_names_a_missing_library_plainly` in that crate's tests
 * holds the two together.
 */
export const UNAVAILABLE_LIBRARIES_GLOBAL = '__biorouterUnavailableLibraries';

/** The npm package a CDN URL names (`d3`, `leaflet.markercluster`), else the URL. */
const libraryName = (url: string): string => JSDELIVR_NPM_URL.exec(url)?.[1] ?? url;

/**
 * The inline script that takes the place of a library tag the host
 * could not fill. It records the library for the figure's error card, which then
 * says the library was unavailable instead of "d3 is not defined", and
 * tags its render error so the panel does not ask the agent to repair a figure
 * that is not broken. The name comes from `ARTIFACT_CDN_ASSETS`, never from the
 * document, and `<` is escaped so it can never close the script.
 */
const unavailableLibraryMarker = (url: string): string => {
  const name = JSON.stringify(libraryName(url)).replace(/</g, '\\u003c');
  const list = `window.${UNAVAILABLE_LIBRARIES_GLOBAL}`;
  return `<script>(${list}=${list}||[]).push(${name});</script>`;
};

/**
 * Replace every known CDN reference in `rawHtml` with the library's source,
 * inlined. Unknown references are left untouched. A known one that cannot be
 * loaded is replaced with a marker naming the library (the artifact CSP would
 * block the remote tag anyway), so the figure fails visibly and says why rather
 * than silently rendering half a chart.
 */
export const inlineArtifactCdnAssets = async (
  rawHtml: string,
  loadAsset: ArtifactLibraryLoader,
  onError: (url: string, error: unknown) => void = () => {}
): Promise<string> => {
  if (!rawHtml.includes(JSDELIVR_NPM)) return rawHtml;
  let html = rawHtml;
  for (const url of ARTIFACT_CDN_ASSETS) {
    const isStylesheet = url.endsWith('.css');
    const pattern = isStylesheet ? artifactCdnStylePattern(url) : artifactCdnScriptPattern(url);
    // A fresh, non-global copy for the test: `lastIndex` makes `RegExp.test`
    // stateful on a `/g/` pattern, so reusing this one would skip every other
    // document.
    if (!new RegExp(pattern.source).test(html)) continue;
    try {
      const asset = await loadAsset(url);
      // Replacement must be a function: minified bundles contain `$&`, `$'`,
      // `$1`, `$$` sequences, which String.replace would expand as match
      // references and corrupt the inlined script.
      const replacement = isStylesheet
        ? '<style>' + asset + '</style>'
        : '<script>' + asset + '</script>';
      // A repeated tag must not multiply a multi-megabyte bundle without bound.
      let inserted = false;
      html = html.replace(pattern, () => {
        if (inserted) return '';
        inserted = true;
        return replacement;
      });
    } catch (error) {
      html = html.replace(pattern, () => unavailableLibraryMarker(url));
      onError(url, error);
    }
  }
  return html;
};
