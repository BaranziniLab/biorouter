import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  markRenderedHtmlLoaded,
  registerRenderedHtmlFrame,
  requestRenderedHtml,
} from './renderedHtmlReview';

const path = '/workspace/report.html';
const revision = 'revision-1';

function reviewFrame() {
  const panel = document.createElement('div');
  panel.innerHTML = `
    <div data-preview-open="true">
      <div data-preview-layer="current"><iframe name="biorouter-artifact-preview"></iframe></div>
      <div data-preview-layer="outgoing"><iframe name="biorouter-artifact-preview"></iframe></div>
    </div>
  `;
  document.body.append(panel);
  const [frame, outgoing] = Array.from(panel.querySelectorAll('iframe'));
  registerRenderedHtmlFrame(frame, path, revision, 'current-document');
  markRenderedHtmlLoaded(frame);
  const source = frame.contentWindow!;
  const post = vi.spyOn(source, 'postMessage').mockImplementation(() => {});
  return { panel, frame, outgoing, source, post };
}

afterEach(() => {
  vi.restoreAllMocks();
  document.body.replaceChildren();
});

describe('rendered HTML frame review', () => {
  it('accepts only a bounded scalar reply from the matching opaque frame and request', async () => {
    const { panel, source, outgoing, post } = reviewFrame();
    const request = requestRenderedHtml(panel, path, revision, 5)!;
    const [{ requestId }] = post.mock.calls[0];
    const prefix = `biorouter-preview-rendered-text:${requestId}:current-document:`;
    const line = '1,200,100,1000000,300';
    const reply = `${prefix}${line}\nvisib`;
    const send = (event: ConstructorParameters<typeof MessageEvent>[1] = {}) =>
      window.dispatchEvent(
        new MessageEvent('message', { source, origin: 'null', data: reply, ...event })
      );

    send({ source: outgoing.contentWindow, data: `${prefix}${line}\nframe` });
    send({ origin: 'https://example.test', data: `${prefix}${line}\norig` });
    send({ data: reply.replace('current-document', 'old-document') });
    send({ data: reply.replace(requestId, 'old-request') });
    send({ data: { reply, extra: { text: 'unexpected object' } } });
    send({ data: `${prefix}${line}\n${'x'.repeat(80_000)}` });
    send({ data: `${prefix}${line}\nextra!` });
    send({ data: `${prefix}${line},9\nextra` });
    send({ data: `${prefix}${line.replace('1000000', '1000001')}\nrange` });
    send({ data: `${prefix}${line}\r\nextra` });
    send();

    await expect(request.result).resolves.toEqual({
      text: 'visib',
      truncated: true,
      layout: {
        viewportWidth: 200,
        viewportHeight: 100,
        scrollWidth: 1_000_000,
        scrollHeight: 300,
      },
    });
  });

  it('requires the exact revision and discards a reply across a frame reload', async () => {
    const { panel, frame, source, post } = reviewFrame();
    expect(requestRenderedHtml(panel, path, 'different-revision', 500)).toBeNull();
    expect(requestRenderedHtml(panel, '/workspace/other.html', revision, 500)).toBeNull();
    const request = requestRenderedHtml(panel, path, revision, 500)!;
    const [{ requestId }] = post.mock.calls[0];
    markRenderedHtmlLoaded(frame);
    expect(request.isCurrent()).toBe(false);

    window.dispatchEvent(
      new MessageEvent('message', {
        origin: 'null',
        source,
        data: `biorouter-preview-rendered-text:${requestId}:current-document:0,200,100,200,100\nold render`,
      })
    );
    await expect(request.result).resolves.toBeNull();
  });
});
