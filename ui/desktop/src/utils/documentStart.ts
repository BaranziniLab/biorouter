/**
 * Puts what Biorouter writes into an HTML document ahead of everything the document says: right
 * after its doctype, in the head that opens there.
 *
 * No tag of the document is looked for. Reading `<html ...>` with a pattern finds the wrong end when
 * an attribute holds a `>`, and takes `<html-view>` or a tag in a comment for the real one; a policy
 * written there is text, or sits in the body, where the browser ignores it. Here the document cannot
 * say where it goes. The browser joins the two: a later `<html>` tag adds its attributes to the one
 * that is open, and a later `<head>` is the same head, so the document's own head follows.
 *
 * Only HTML's own whitespace may come before the doctype. Anything else there (a no-break space) is
 * text, which opens the body.
 */
export function atDocumentStart(html: string, markup: string): string {
  // A file saved with a byte order mark: not part of the document.
  const text = html.startsWith('\uFEFF') ? html.slice(1) : html;
  const start = /^[\t\n\f\r ]*<!doctype[^>]*>/i.exec(text)?.[0].length ?? 0;
  return `${text.slice(0, start)}<head>${markup}${text.slice(start)}`;
}
