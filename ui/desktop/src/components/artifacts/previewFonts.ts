import type { ThemeFamily } from '../../contexts/ThemeContext';
import fieldSans from '../../../public/fonts/files/schibsted-grotesk-latin-wght-normal.woff2?url&inline';
import fieldItalic from '../../../public/fonts/files/schibsted-grotesk-latin-wght-italic.woff2?url&inline';
import fieldMono from '../../../public/fonts/files/jetbrains-mono-latin-wght-normal.woff2?url&inline';

const FIELD_BODY = '"Schibsted Grotesk", "Helvetica Neue", Arial, sans-serif';
const ALMA_BODY = '"Helvetica Neue", Helvetica, Arial, Arimo, "Liberation Sans", sans-serif';
const MONO = '"JetBrains Mono", ui-monospace, Menlo, Consolas, monospace';

export function sandboxFontBody(family: ThemeFamily) {
  return family === 'alma-mater' ? ALMA_BODY : FIELD_BODY;
}

// The iframe permits only data fonts. Keep the Latin subset local and let the system
// cover other scripts. A notebook can have hundreds of independent output documents.
const sansFace = `@font-face{font-family:"Schibsted Grotesk";font-weight:400 700;src:url("${fieldSans}") format("woff2")}`;
// Without a face of its own the browser slants the upright one, which is a different letter shape
// and width. It is only sent to a document that uses it: emphasis in prose, gene names in a figure.
const italicFace = `@font-face{font-family:"Schibsted Grotesk";font-style:italic;font-weight:400 700;src:url("${fieldItalic}") format("woff2")}`;
const ITALIC = /<(?:em|i|cite|dfn|var|address)\b|\b(?:italic|oblique)\b/i;
const monoFace = `@font-face{font-family:"JetBrains Mono";font-weight:400 600;src:url("${fieldMono}") format("woff2")}`;

export function sandboxFontStyles(family: ThemeFamily, html: string) {
  const sans =
    family === 'alma-mater' ? '' : ITALIC.test(html) ? `${sansFace}${italicFace}` : sansFace;
  const mono = /<(?:pre|code|kbd|samp)\b/i.test(html)
    ? `${monoFace}pre,code,kbd,samp{font-family:${MONO}}`
    : '';
  return `${sans}${mono}`;
}
