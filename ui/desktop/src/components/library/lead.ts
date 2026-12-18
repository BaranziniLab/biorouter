/** The longest line the card opens on: about three lines of it. */
const LEAD = 200;
/** A first sentence up to this length is kept whole when it has nowhere better to part. */
const WHOLE = 360;

/** A name such as `wanjun-email-style` is left as it is written. */
function capital(text: string) {
  if (/^[a-z0-9]+[-_/]/.test(text)) return text;
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** Where the first sentence ends, reading past "e.g." and its kind. */
function sentenceEnd(text: string) {
  for (const match of text.matchAll(/[.!?](?=\s+["'“(]?[A-Z0-9])/g)) {
    const end = match.index + 1;
    if (end >= 25 && !/\b(?:e\.g|i\.e|etc|vs|cf|al|no|fig|dr)\.$/i.test(text.slice(0, end)))
      return end;
  }
  return text.length;
}

/**
 * A description as the card says it: the line under the name, then what is left for the body. The
 * two together are the whole text, and no part of it is in both.
 */
export function leadOf(description: string): [lead: string, rest: string] {
  const text = description.trim();
  if (text.length <= LEAD) return [text, ''];
  const end = sentenceEnd(text);
  if (end <= LEAD) return [text.slice(0, end), text.slice(end).trim()];
  // One long sentence that says what it is, a colon, then what it covers.
  const colon = text.slice(0, LEAD).search(/:\s/);
  if (colon >= 25) return [text.slice(0, colon), capital(text.slice(colon + 1).trim())];
  if (end <= WHOLE) return [text.slice(0, end), text.slice(end).trim()];
  const space = text.lastIndexOf(' ', LEAD);
  const cut = space > 0 ? space : LEAD;
  return [text.slice(0, cut) + '…', '…' + text.slice(cut).trim()];
}
