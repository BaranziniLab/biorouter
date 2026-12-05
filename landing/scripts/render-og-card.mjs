// Renders landing/assets/og/og-card.html to landing/assets/og/biorouter-card.png,
// the 1200 x 630 link preview image every page names in og:image.
//
//   node landing/scripts/render-og-card.mjs
//
// It runs Google Chrome headless at the macOS install path. Elsewhere, point
// OG_CARD_CHROME at a Chrome or Chromium binary, for example
//   OG_CARD_CHROME=/usr/bin/chromium node landing/scripts/render-og-card.mjs
//   OG_CARD_CHROME="C:\Program Files\Google\Chrome\Application\chrome.exe" node landing/scripts/render-og-card.mjs
//
// CI never runs this: the PNG is committed, and check-seo.mjs checks that it
// exists, is 1200 x 630 and stays under the byte budget in seo-pages.mjs. Re-render after editing og-card.html, look at the
// result, and commit both files.
import { mkdtempSync, readFileSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { spawnSync } from 'node:child_process';
import { OG_IMAGE } from './seo-pages.mjs';

const LANDING = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CARD = join(LANDING, 'assets', 'og', 'og-card.html');
const OUT = join(LANDING, 'assets', 'og', 'biorouter-card.png');
const CHROME = process.env.OG_CARD_CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const { width: WIDTH, height: HEIGHT, maxBytes: MAX_BYTES } = OG_IMAGE;

/** Width and height from a PNG's IHDR chunk. */
export function pngSize(buffer) {
  const signature = '89504e470d0a1a0a';
  if (buffer.length < 24 || buffer.subarray(0, 8).toString('hex') !== signature) return null;
  return { width: buffer.readUInt32BE(16), height: buffer.readUInt32BE(20) };
}

function main() {
  // A throwaway profile, so the render never touches (or waits on) a running Chrome.
  const profile = mkdtempSync(join(tmpdir(), 'og-card-chrome-'));
  try {
    const run = spawnSync(
      CHROME,
      [
        '--headless=new',
        '--hide-scrollbars',
        `--window-size=${WIDTH},${HEIGHT}`,
        '--force-device-scale-factor=1',
        // Lets the web font in og-card.html arrive before the shot; offline, the
        // wordmark falls back to the system sans.
        '--virtual-time-budget=5000',
        '--no-first-run',
        '--no-default-browser-check',
        `--user-data-dir=${profile}`,
        `--screenshot=${OUT}`,
        pathToFileURL(CARD).href,
      ],
      { encoding: 'utf8', timeout: 60_000 }
    );
    if (run.error) throw new Error(`Could not run ${CHROME}: ${run.error.message}. Set OG_CARD_CHROME to a Chrome or Chromium binary.`);
    if (run.status !== 0) throw new Error(`Chrome exited with ${run.status}:\n${run.stderr}`);
  } finally {
    rmSync(profile, { recursive: true, force: true });
  }
  const size = pngSize(readFileSync(OUT));
  if (!size || size.width !== WIDTH || size.height !== HEIGHT) {
    throw new Error(`${OUT} is ${size ? `${size.width} x ${size.height}` : 'not a PNG'}, not ${WIDTH} x ${HEIGHT}.`);
  }
  const bytes = statSync(OUT).size;
  if (bytes > MAX_BYTES) throw new Error(`${OUT} is ${bytes} bytes, over the ${MAX_BYTES} byte budget.`);
  console.log(`Rendered ${OUT}: ${WIDTH} x ${HEIGHT}, ${Math.round(bytes / 1024)} KB.`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main();
  } catch (e) {
    console.error(e.message);
    process.exitCode = 1;
  }
}
