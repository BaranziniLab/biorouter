import type { ThemeFamily } from '../../contexts/ThemeContext';
import fieldSans from '../../../public/fonts/files/schibsted-grotesk-latin-wght-normal.woff2?url&inline';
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
const monoFace = `@font-face{font-family:"JetBrains Mono";font-weight:400 600;src:url("${fieldMono}") format("woff2")}`;

export function sandboxFontStyles(family: ThemeFamily, html: string) {
  const sans = family === 'alma-mater' ? '' : sansFace;
  const mono = /<(?:pre|code|kbd|samp)\b/i.test(html)
    ? `${monoFace}pre,code,kbd,samp{font-family:${MONO}}`
    : '';
  return `${sans}${mono}`;
}
