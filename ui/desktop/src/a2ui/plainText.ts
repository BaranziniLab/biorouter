/**
 * The one way words from an agent or an extension are cleaned before they are drawn, compared or
 * sent. `untrusted_text::plain_text` in `biorouter-mcp` is the same function, and both are held to
 * `tests/fixtures/a2ui/plain-text.json` there. What cannot be seen is removed, and a run of spaces
 * of any kind becomes one, so two answers that look the same are the same.
 */

// Zero width, direction marks, tags, variation selectors and Hangul fillers, plus the interlinear
// annotation marks, which Unicode does not call ignorable although no font draws them.
const UNSEEN = /[\p{Default_Ignorable_Code_Point}\ufff9-\ufffb]/gu;
// The blank Braille cell is drawn as an empty space and is no space to Unicode.
const SPACES = /[\p{Zs}\t\u2800]+/gu;

/** `long` keeps line breaks; every other text is one line. */
export function plainText(text: string, long = false): string {
  const breaks = text.replace(/\r\n?|[\u2028\u2029\u0085]/g, '\n').replace(/[\v\f]/g, ' ');
  return (long ? breaks : breaks.replace(/\n/g, ' '))
    .replace(/\p{Cc}/gu, (char) => (char === '\n' || char === '\t' ? char : ''))
    .replace(UNSEEN, '')
    .replace(SPACES, ' ')
    .replace(/ ?\n ?/g, '\n')
    .trim();
}
