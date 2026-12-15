import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ArtifactFilePreview } from '../artifactTypes';
import { FOLDER_LINES, htmlText, previewText, readPdfText, textRevision } from './panelText';

const pdf = vi.hoisted(() => ({
  pages: [] as string[][],
  read: [] as number[],
  destroy: vi.fn(async () => undefined),
}));
vi.mock('pdfjs-dist/legacy/build/pdf.mjs', () => ({
  GlobalWorkerOptions: { workerPort: null },
  getDocument: () => ({
    promise: Promise.resolve({
      numPages: pdf.pages.length,
      getPage: async (number: number) => {
        pdf.read.push(number);
        return {
          getTextContent: async () => ({ items: pdf.pages[number - 1].map((str) => ({ str })) }),
          cleanup: () => undefined,
        };
      },
    }),
    destroy: pdf.destroy,
  }),
}));

const base = { title: 'a', path: '/w/a', size: 1, found: true } as const;
const file = (preview: object) =>
  previewText({ kind: 'file', preview: { ...base, ...preview } as ArtifactFilePreview });

describe('the words a tab holds', () => {
  it('are the file as written, an empty file being an empty text', () => {
    expect(file({ kind: 'text', mimeType: 'text/plain', text: 'a\nb' })).toEqual({ text: 'a\nb' });
    expect(file({ kind: 'text', mimeType: 'text/plain', text: '' })).toEqual({ text: '' });
  });

  it('are the words of an HTML file, and its source when a script writes them', () => {
    const page = (text: string) => file({ kind: 'html', mimeType: 'text/html', text });
    expect(page('<h1>Week 12</h1><p>42 samples<br>passed.</p>')).toEqual({
      text: 'Week 12\n42 samples\npassed.',
    });
    const table =
      '<table><tr><th>gene</th><th>count</th></tr><tr><td>TP53</td><td>12</td></tr></table>';
    expect(page(table)).toEqual({ text: 'gene | count\nTP53 | 12' });
    const built = '<div id="root"></div><script>draw()</script>';
    expect(page(built)).toEqual({ text: built });
  });

  it('are what the app could take out of a Word, Excel or PowerPoint file', () => {
    const word = { kind: 'document', format: 'docx', mimeType: 'x', data: new ArrayBuffer(1) };
    expect(file({ ...word, extractedText: 'Aims' })).toEqual({ text: 'Aims' });
    expect(file({ ...word, extractedText: 'Aims', textTruncated: true })).toEqual({
      text: 'Aims',
      truncated: true,
    });
    expect(file(word)).toBeNull();
  });

  it('are the first level of a folder, folders marked, cut at a number of lines', () => {
    const entry = (name: string, isDirectory = false, parentPath = '') => ({
      name,
      path: `/w/a/${name}`,
      relativePath: name,
      parentPath,
      isDirectory,
    });
    expect(
      file({
        kind: 'gitDirectory',
        entries: [entry('src', true), entry('main.rs', false, 'src'), entry('README.md')],
      })
    ).toEqual({ text: 'src/\nREADME.md' });
    const long = file({
      kind: 'directory',
      entries: Array.from({ length: FOLDER_LINES + 1 }, (_, index) => entry(`f${index}`)),
    });
    expect(long?.text.split('\n')).toHaveLength(FOLDER_LINES);
    expect(long?.truncated).toBe(true);
  });

  it('are none for a picture, a file that is not text, a website and a tab still loading', () => {
    expect(file({ kind: 'image', mimeType: 'image/png' })).toBeNull();
    expect(file({ kind: 'binary', mimeType: 'application/octet-stream' })).toBeNull();
    expect(
      previewText({ kind: 'externalUrl', url: 'https://x.test', managedApp: false })
    ).toBeNull();
    expect(previewText({ kind: 'decisions' })).toBeNull();
    expect(previewText({ kind: 'loading' })).toBeNull();
    expect(previewText({ kind: 'error', message: 'no' })).toBeNull();
  });

  it('of a figure are what it says, without its code, its styles or its indentation', () => {
    const html = `<!doctype html><head><style>.a{}</style><script>var hidden = 1</script></head>
      <body>
        <h1>Dose   response</h1>


        <p>Rose <b>2.1</b> times</p>
        <template>not drawn</template><noscript>turn it on</noscript>
        <script>document.body.textContent = 'changed'</script>
      </body>`;
    expect(htmlText(html)).toBe('Dose response\nRose 2.1 times');
    expect(previewText({ kind: 'html', html })).toEqual({
      text: 'Dose response\nRose 2.1 times',
    });
  });
});

describe('a PDF', () => {
  beforeEach(() => {
    pdf.read = [];
    pdf.destroy.mockClear();
  });

  it('is read a page at a time, each page named, and freed', async () => {
    pdf.pages = [['One', 'two'], ['Three']];
    expect(await readPdfText(new ArrayBuffer(8), 1_000)).toEqual({
      text: '[Page 1]\nOne two\n\n[Page 2]\nThree',
    });
    expect(pdf.destroy).toHaveBeenCalledOnce();
  });

  it('stops at the page where there is enough', async () => {
    pdf.pages = [['a'.repeat(50)], ['b'], ['c']];
    const read = await readPdfText(new ArrayBuffer(8), 40);
    expect(read.text).toHaveLength(40);
    expect(read.truncated).toBe(true);
    expect(pdf.read).toEqual([1]);
  });
});

it('a text that changed anywhere has another revision, and the same text the same one', () => {
  const long = 'x'.repeat(50_000);
  expect(textRevision(long)).toBe(textRevision('x'.repeat(50_000)));
  expect(textRevision(`${long}a`)).not.toBe(textRevision(`${long}b`));
  expect(textRevision(`a${long}`)).not.toBe(textRevision(`b${long}`));
});
