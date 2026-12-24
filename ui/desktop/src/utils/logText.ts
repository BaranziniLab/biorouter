/**
 * What the desktop app's own log may say of an error or a link, in place of its words. The rule is
 * in docs/security/log-files.md, and `mainLog.sourceGuard.test.ts` holds the log calls to it.
 *
 * Never hand a caught error itself to a log call. electron-log and `console` print its text, its
 * cause and every property on it: a JSON error quotes the file it could not read, an address that
 * does not parse is on its error as `input`, and a page that does not load is on its error as `url`.
 */

const CLASS_NAME = /^[A-Za-z_$][\w$]{0,63}$/;
const CODE = /^[A-Za-z0-9_.-]{1,64}$/;

/** Codes that some errors state only in their text. Only the code itself is ever written. */
const CODES_IN_TEXT: ReadonlyArray<[RegExp, (code: string) => string]> = [
  [/\bnet::(ERR_[A-Z0-9_]{1,60})\b/, (code) => `net::${code}`],
  [/\bHTTP (\d{3})\b/, (code) => `HTTP ${code}`],
  [/\bHttpError: (\d{3})\b/, (code) => `HTTP ${code}`],
  [/\bMinified React error #(\d{1,5})\b/, (code) => `React error ${code}`],
];

function isErrorLike(value: unknown): value is Error & Record<string, unknown> {
  if (value instanceof Error) return true;
  const tag = Object.prototype.toString.call(value);
  return tag === '[object Error]' || tag === '[object DOMException]';
}

function codesInText(text: unknown): string[] {
  if (typeof text !== 'string') return [];
  return CODES_IN_TEXT.flatMap(([pattern, write]) => {
    const found = pattern.exec(text);
    return found ? [write(found[1])] : [];
  });
}

function kindOf(error: unknown, causes: number): string {
  if (!isErrorLike(error)) {
    const codes = codesInText(error);
    return codes.length > 0 ? `unknown (${codes.join(', ')})` : 'unknown';
  }
  const status = error.status ?? error.statusCode;
  const facts = [
    ...[error.code, error.syscall, error.domain].flatMap((fact) =>
      (typeof fact === 'string' && CODE.test(fact)) || Number.isInteger(fact) ? [String(fact)] : []
    ),
    ...(Number.isInteger(status) ? [`HTTP ${status}`] : []),
    ...codesInText(error.message),
  ];
  const name = CLASS_NAME.test(String(error.name)) ? error.name : 'Error';
  const kind = facts.length > 0 ? `${name} (${[...new Set(facts)].join(', ')})` : name;
  return causes > 0 && isErrorLike(error.cause)
    ? `${kind}, caused by ${kindOf(error.cause, causes - 1)}`
    : kind;
}

/**
 * An error's class and the codes it states, never its text: `Error (ENOENT, open)`,
 * `HttpError (HTTP 404)`, `TypeError (ERR_INVALID_URL)`. `unknown` for anything that is not an
 * error, because an object or a text can hold any words.
 */
export function errorKind(error: unknown): string {
  try {
    return kindOf(error, 2);
  } catch {
    return 'unknown';
  }
}

const MAX_FRAMES = 20;
const FRAME = /^\s+at .{1,400}(?::\d+:\d+\)?|\(native\)|<anonymous>\)?|\(index \d+\))$/;

/**
 * Source places without the query and the route of a page's address, which name the chat a window
 * shows. A script written inside the page has the page's own address as its file.
 */
export function withoutQuery(places: string): string {
  return places.replace(/(?:\?|#\/)[^\s:)]*/g, '');
}

/**
 * {@link errorKind} and where the error came from: the functions and files of its stack. For a
 * crash, where the place is what a reader needs and the text could be anybody's words.
 */
export function errorTrace(error: unknown): string {
  const kind = errorKind(error);
  try {
    if (!isErrorLike(error) || typeof error.stack !== 'string') return kind;
    // V8 puts the text in front of the frames, and a text can itself hold a pasted stack. Where the
    // text is not in the stack any more, nobody can tell where it ends, so no frame is written.
    const at = error.stack.indexOf(error.message);
    if (at < 0) return kind;
    const frames = error.stack
      .slice(at + error.message.length)
      .split('\n')
      .filter((line) => FRAME.test(line))
      .slice(0, MAX_FRAMES);
    return [kind, ...frames.map(withoutQuery)].join('\n');
  } catch {
    return kind;
  }
}

/** The pages a `biorouter://` link opens. Any other word there came from whoever wrote the link. */
const BIOROUTER_PAGES = new Set(['bot', 'diverge', 'extension', 'sessions', 'workflow']);
const WITH_HOST = new Set(['http:', 'https:', 'ws:', 'wss:']);

/**
 * A link's kind and host: `https://example.org`, `biorouter://sessions`, `data:`. Its path, its
 * query and its sign-in part can hold a shared chat's address, a workflow, an extension's settings
 * or a key.
 */
export function linkForLog(link: unknown): string {
  if (typeof link !== 'string' || link === '') return 'no link';
  let url: URL;
  try {
    url = new URL(link);
  } catch {
    return `a link that does not parse (${link.length} characters)`;
  }
  if (url.protocol === 'biorouter:') {
    return BIOROUTER_PAGES.has(url.hostname) ? `biorouter://${url.hostname}` : 'biorouter:';
  }
  return WITH_HOST.has(url.protocol) ? `${url.protocol}//${url.host}` : url.protocol;
}

const MAX_LIBRARY_LINE = 500;

/**
 * A line that a library writes through the app's log: its first line, with each link cut to its
 * host. electron-updater puts the whole address, the headers and the reply of a request that failed
 * under the first line of its error.
 *
 * That first line is the error's own text. It stays because it says why macOS refused an update,
 * which a support request needs, and because it is about the release and the app.
 */
export function libraryLine(message: unknown): string {
  if (typeof message !== 'string') return errorKind(message);
  return message
    .split('\n', 1)[0]
    .replace(/\b(?:https?|wss?):\/\/[^\s"')]+/g, (link) => linkForLog(link))
    .slice(0, MAX_LIBRARY_LINE);
}
