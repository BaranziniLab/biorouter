/**
 * Markup a document brought with it (a sheet's, a notebook output's) as a page that does nothing:
 * everything that runs, loads, links or submits is taken out. What is drawn stays.
 *
 * This is the second of two things that keep it still. The first is the frame it goes in
 * (`ArtifactFrame` with `inert`): its policy runs Biorouter's own script by a nonce and no other,
 * and it has no origin, no network and no popup. That holds for whatever this would miss.
 */
const REMOVED = [
  'script',
  // Read as text once script may run, so what is in it would be markup nobody looked at.
  'noscript',
  'template',
  'base',
  'link',
  'iframe',
  'frame',
  'frameset',
  'embed',
  'form',
  'input',
  'button',
  'textarea',
  'select',
  'video',
  'audio',
  'meta[http-equiv]',
].join(', ');
const REMOVED_ATTRIBUTES = new Set(['href', 'action', 'formaction', 'srcdoc', 'target']);

/** How often a page is read again before only its words are kept. Ordinary markup takes one reading. */
const READINGS = 6;

const read = (markup: string) => new DOMParser().parseFromString(markup, 'text/html');

/** Takes out what acts. True when there was something to take out. */
function takeOut(page: Document): boolean {
  let found = false;
  page.querySelectorAll(REMOVED).forEach((element) => {
    element.remove();
    found = true;
  });
  page.querySelectorAll('*').forEach((element) => {
    for (const attribute of [...element.attributes]) {
      const name = attribute.name.toLowerCase();
      const ownPicture =
        element instanceof HTMLImageElement && /^(data:image\/|blob:)/i.test(attribute.value);
      if (
        name.startsWith('on') ||
        // `xlink:href` in a drawing is a link too.
        REMOVED_ATTRIBUTES.has(name.replace(/^.*:/, '')) ||
        (name === 'src' && !ownPicture)
      ) {
        element.removeAttribute(attribute.name);
        found = true;
      }
    }
  });
  return found;
}

export function inertHtml(source: string): Document {
  const page = read(source);
  takeOut(page);
  return page;
}

/**
 * The page as the text its frame will read. Markup read, written and read again can come to life in
 * between (a style in a table in math is words the first time and a picture with a handler the
 * second), so what is returned has itself been read and had nothing to take out. A page that never
 * settles keeps its words and nothing else.
 */
export function inertMarkup(page: Document): string {
  let current = page;
  for (let reading = 0; reading < READINGS; reading += 1) {
    const written = `<!doctype html>${current.documentElement.outerHTML}`;
    current = read(written);
    if (!takeOut(current)) return written;
  }
  const words = read('');
  const text = words.createElement('pre');
  text.textContent = current.body.textContent;
  words.body.append(text);
  return `<!doctype html>${words.documentElement.outerHTML}`;
}
