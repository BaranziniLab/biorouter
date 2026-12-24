// @vitest-environment node
import { describe, expect, it } from 'vitest';
import { errorKind, errorTrace, libraryLine, linkForLog, withoutQuery } from './logText';

const SECRET = 'patient 4711';

function failure(run: () => unknown): unknown {
  try {
    run();
  } catch (error) {
    return error;
  }
  throw new Error('it did not fail');
}

describe('errorKind', () => {
  it('names the class and the codes', () => {
    expect(errorKind(new Error(SECRET))).toBe('Error');
    expect(errorKind(Object.assign(new Error(SECRET), { code: 'ENOENT', syscall: 'open' }))).toBe(
      'Error (ENOENT, open)'
    );
    expect(errorKind(Object.assign(new Error(SECRET), { name: 'HttpError', status: 404 }))).toBe(
      'HttpError (HTTP 404)'
    );
    expect(errorKind(new Error(`HTTP 503: https://example.org/${SECRET}`))).toBe(
      'Error (HTTP 503)'
    );
    expect(errorKind(new Error(`net::ERR_CONNECTION_RESET at ${SECRET}`))).toBe(
      'Error (net::ERR_CONNECTION_RESET)'
    );
    expect(errorKind(new Error('Minified React error #185; visit https://react.dev'))).toBe(
      'Error (React error 185)'
    );
  });

  it('names what caused it', () => {
    const cause = Object.assign(new Error(SECRET), { code: 'ECONNREFUSED' });
    expect(errorKind(Object.assign(new TypeError('fetch failed'), { cause }))).toBe(
      'TypeError, caused by Error (ECONNREFUSED)'
    );
    const loop: Error & { cause?: unknown } = new Error(SECRET);
    loop.cause = loop;
    expect(errorKind(loop)).toBe('Error, caused by Error, caused by Error');
  });

  it('never repeats what an error quotes', () => {
    const quotes = [
      failure(() => JSON.parse(`{"note": ${SECRET}}`)),
      failure(() => new URL(`biorouter:// ${SECRET}`)),
      Object.assign(new Error('failed to load'), { url: `data:text/html,${SECRET}` }),
      Object.assign(new Error('x'), { name: SECRET, code: SECRET, syscall: SECRET }),
    ];
    for (const error of quotes) {
      expect(errorKind(error)).not.toContain('4711');
      expect(errorTrace(error)).not.toContain('4711');
    }
    expect(errorKind(quotes[0])).toBe('SyntaxError');
    expect(errorKind(quotes[1])).toBe('TypeError (ERR_INVALID_URL)');
    expect(errorKind(quotes[3])).toBe('Error');
  });

  it('says unknown for anything that is not an error', () => {
    for (const value of [SECRET, { message: SECRET }, 4711, null, undefined]) {
      expect(errorKind(value)).toBe('unknown');
      expect(errorTrace(value)).toBe('unknown');
    }
  });

  it('survives an error that cannot be read', () => {
    const error = new Error(SECRET);
    Object.defineProperty(error, 'code', {
      get() {
        throw new Error(SECRET);
      },
    });
    expect(errorKind(error)).toBe('unknown');
  });
});

describe('errorTrace', () => {
  it('keeps the frames and drops the text, however many lines it has', () => {
    const trace = errorTrace(new RangeError(`first ${SECRET}\n    at ${SECRET} (note.txt:1:2)`));
    expect(trace).toMatch(/^RangeError\n {4}at /);
    expect(trace).toContain('logText.test.ts');
    expect(trace).not.toContain('4711');
  });

  it('writes no frame when the text is not in the stack any more', () => {
    const error = new Error(SECRET);
    void error.stack;
    error.message = 'changed';
    expect(errorTrace(error)).toBe('Error');
  });
});

describe('withoutQuery', () => {
  it('keeps the file and the place', () => {
    expect(
      withoutQuery(
        'at go (file:///app/index.html?resumeSessionTitle=Patient+4711#/pair:3:9)\nat A.#b (a.js:1:2)'
      )
    ).toBe('at go (file:///app/index.html:3:9)\nat A.#b (a.js:1:2)');
  });
});

describe('linkForLog', () => {
  it.each([
    ['biorouter://sessions/https%3A%2F%2Fexample.org%2Fshare%2Fabc', 'biorouter://sessions'],
    ['biorouter://extension?cmd=npx&env=KEY%3Dabc', 'biorouter://extension'],
    ['biorouter://workflow?config=eyJ0', 'biorouter://workflow'],
    ['biorouter://patient-4711/x', 'biorouter:'],
    ['https://ana:pw@example.org:8443/a/b?token=abc#c', 'https://example.org:8443'],
    ['data:text/html,patient', 'data:'],
    ['mailto:ana@example.org', 'mailto:'],
    ['file:///Users/ana/note.txt', 'file:'],
    ['not a link', 'a link that does not parse (10 characters)'],
    ['', 'no link'],
    [undefined, 'no link'],
  ])('%s is %s', (link, written) => {
    expect(linkForLog(link)).toBe(written);
  });
});

describe('libraryLine', () => {
  it('keeps the first line, with its links cut to their hosts', () => {
    const line = 'Error: HttpError: 404 "method: GET url: https://example.org/a/b?token=abc"';
    expect(libraryLine(`${line}\nHeaders: {"set-cookie": "abc"}`)).toBe(
      'Error: HttpError: 404 "method: GET url: https://example.org"'
    );
    expect(libraryLine(new Error(SECRET))).toBe('Error');
  });

  it('keeps the reason that macOS gives for refusing an update', () => {
    const reason = 'Error: Error: Could not get code signature for running application';
    expect(libraryLine(`${reason}\n    at AutoUpdater.emit (node:events:519:28)`)).toBe(reason);
  });
});
