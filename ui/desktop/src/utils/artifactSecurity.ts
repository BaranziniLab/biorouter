import { atDocumentStart } from './documentStart';

/**
 * The policy an Auto Visualiser figure (or any generated artifact) runs under.
 *
 * `default-src 'none'` with a handful of explicit grants: inline scripts and
 * `blob:` workers so the chart runtime executes, `data:`/`blob:` images, fonts
 * and media so a figure can embed its own assets — and nothing that reaches the
 * network, navigates, submits, or nests a frame.
 */
const ARTIFACT_POLICY = [
  "default-src 'none'",
  "script-src 'unsafe-inline' 'unsafe-eval' blob:",
  "style-src 'unsafe-inline'",
  'img-src data: blob:',
  "connect-src 'none'",
  'font-src data:',
  "frame-src 'none'",
  'worker-src blob:',
  'media-src data: blob:',
  "navigate-to 'none'",
  "form-action 'none'",
  "base-uri 'none'",
  "object-src 'none'",
];

export const ARTIFACT_BROWSER_CSP = ARTIFACT_POLICY.join('; ');

/**
 * The policy for the standalone wrapper page — the artifact window, the
 * open-in-browser file, and the headless renderer's blob: tab — which holds the
 * figure in a `srcdoc` iframe.
 *
 * ⚠ **It must grant everything `ARTIFACT_BROWSER_CSP` grants, and it is derived
 * rather than written for exactly that reason.** A `srcdoc` document inherits
 * its parent's policy list and enforces *both*, so the guest's effective policy
 * is the intersection. A hand-written wrapper policy of
 * `default-src 'none'; style-src 'unsafe-inline'; frame-src 'self'` — which is
 * what this used to be — therefore did not "tighten the wrapper": it silently
 * governed the figure, and **no script in any artifact ran** on those three
 * surfaces. Not the chart runtime, and not the figure's own error handler, so
 * the failure was an empty card with no message.
 *
 * Tightening this does not constrain the guest, it breaks it. The guest is
 * contained by its own identical policy plus the sandbox attribute in
 * {@link wrapArtifactForBrowser} (no `allow-same-origin`, so it cannot script
 * this page; no `allow-top-navigation`), and this page contributes no script of
 * its own — its only variable content is the escaped `srcdoc`.
 *
 * The single deliberate difference is `frame-src`: the wrapper exists to embed
 * one frame, while a figure may embed none.
 */
export const ARTIFACT_WRAPPER_CSP = ARTIFACT_POLICY.map((directive) =>
  directive === "frame-src 'none'" ? "frame-src 'self'" : directive
).join('; ');

/**
 * The policy of a document whose own script never runs (a sheet's, a notebook output's markup): only
 * a script Biorouter wrote into it does, by a nonce the document cannot know. That refuses a
 * `<script>`, an `on...` handler and a `javascript:` address alike, whatever the markup turned into
 * when the frame read it, so it does not rest on finding each one (`inertHtml.ts`).
 */
function inertPolicy(nonce: string): string {
  return [
    ...ARTIFACT_POLICY.filter((directive) => !/^(script|worker)-src /.test(directive)),
    `script-src 'nonce-${nonce}'`,
  ].join('; ');
}

/** What a script of Biorouter's own carries in a document whose policy names it. */
export const nonceAttribute = (nonce: string | undefined) => (nonce ? ` nonce="${nonce}"` : '');

/** Puts the one policy ahead of everything the document says, so nothing in it runs before it. */
export function injectArtifactBrowserCsp(html: string, nonce?: string): string {
  const policy = nonce ? inertPolicy(nonce) : ARTIFACT_BROWSER_CSP;
  return atDocumentStart(html, `<meta http-equiv="Content-Security-Policy" content="${policy}">`);
}

export function wrapArtifactForBrowser(html: string): string {
  const secured = injectArtifactBrowserCsp(html);
  const srcdoc = secured.replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/\0/g, '\uFFFD');
  return (
    '<!doctype html><html><head><meta charset="utf-8">' +
    `<meta http-equiv="Content-Security-Policy" content="${ARTIFACT_WRAPPER_CSP}">` +
    '<style>html,body,iframe{width:100%;height:100%;margin:0;border:0;overflow:hidden}body{background:#fff}</style>' +
    '</head><body><iframe name="biorouter-artifact-preview" title="Biorouter artifact preview" ' +
    'credentialless referrerpolicy="no-referrer" ' +
    'sandbox="allow-scripts allow-downloads" ' +
    `srcdoc="${srcdoc}"></iframe></body></html>`
  );
}

export function injectArtifactHostTheme(html: string, theme: 'light' | 'dark'): string {
  return atDocumentStart(
    html,
    `<script>window.__BR_VIZ_HOST_THEME__=${JSON.stringify(theme)};</script>`
  );
}
