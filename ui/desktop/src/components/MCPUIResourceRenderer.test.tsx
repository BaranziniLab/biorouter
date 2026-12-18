import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import MCPUIResourceRenderer, { artifactCardKind } from './MCPUIResourceRenderer';
import { ThemeProvider } from '../contexts/ThemeContext';
import type { EmbeddedResource } from '../api';
import type { ArtifactSource } from './artifacts/artifactTypes';
import { toastError } from '../toasts';
import { OPEN_IN_BROWSER_COPY } from '../utils/openInBrowser';

vi.mock('../toasts', () => ({ toastError: vi.fn() }));

function installElectron() {
  const openExternal = vi.fn().mockResolvedValue(undefined);
  const getSecretKey = vi.fn().mockResolvedValue('secret');

  Object.defineProperty(window, 'electron', {
    configurable: true,
    value: {
      getBiorouterdHostPort: vi.fn().mockResolvedValue('http://localhost:8765'),
      getSecretKey,
      openExternal,
      on: vi.fn().mockReturnValue(() => undefined),
    },
  });

  if (!window.matchMedia) {
    Object.defineProperty(window, 'matchMedia', {
      configurable: true,
      value: vi.fn().mockReturnValue({
        matches: false,
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
      }),
    });
  }

  return { openExternal, getSecretKey };
}

function renderResource(
  resource: Record<string, unknown>,
  onOpenArtifact: (artifact: ArtifactSource) => void = vi.fn()
) {
  const electron = installElectron();
  const content = { type: 'resource', resource } as EmbeddedResource & { type: 'resource' };

  const result = render(
    <ThemeProvider>
      <MCPUIResourceRenderer content={content} onOpenArtifact={onOpenArtifact} />
    </ThemeProvider>
  );

  return { ...result, ...electron, onOpenArtifact };
}

function renderSubject(uri = 'ui://agent-drafter/desk-planner', onOpenArtifact = vi.fn()) {
  const html = '<!doctype html><html><body><h1>Chart</h1></body></html>';
  const blob = window.btoa(html);
  return {
    ...renderResource({ uri, mimeType: 'text/html', blob }, onOpenArtifact),
    html,
  };
}

describe('MCPUIResourceRenderer', () => {
  it('is a card that opens the application in the side panel, and draws nothing itself', () => {
    // A figure never comes here: it is drawn in the answer (artifacts/InlineFigure.tsx).
    const { container, html, onOpenArtifact } = renderSubject();

    const card = screen.getByRole('button', { name: 'Open Desk Planner in the side panel' });
    expect(container.querySelector('iframe')).toBeNull();
    fireEvent.click(card);

    expect(onOpenArtifact).toHaveBeenCalledWith(
      expect.objectContaining({ kind: 'html', title: 'Desk Planner', html })
    );
  });

  it('shows a no-preview note, and no card, when the resource yields no artifact source', () => {
    // `artifactSourceFromResource` returns null for an over-long uri, an HTML
    // payload that will not decode, and a uri-list with no usable URL. This is
    // the undecodable-HTML case; all three land in the same branch.
    const { onOpenArtifact } = renderResource({
      uri: 'ui://chart/untrusted',
      mimeType: 'text/html',
      blob: '!!!!not-base64!!!!',
    });

    expect(screen.getByRole('status')).toHaveTextContent('No browser-safe preview');
    expect(screen.queryByRole('button')).not.toBeInTheDocument();
    expect(document.querySelector('iframe')).toBeNull();
    expect(onOpenArtifact).not.toHaveBeenCalled();
  });

  it('hands a non-HTML resource to the panel like every other artifact', async () => {
    // A text/plain blob is still an artifact source (kind 'mcpResource'), so it
    // gets a card. There is nowhere else for it to go: the standalone artifact
    // window that used to be the inline card's expand target is gone, and
    // `window.electron` no longer exposes a method to open one.
    const onOpenArtifact = vi.fn();
    renderResource(
      {
        uri: 'ui://chart/untrusted',
        mimeType: 'text/plain',
        blob: btoa('<script>window.bad = true</script>'),
      },
      onOpenArtifact
    );

    expect(document.querySelector('iframe')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: /open untrusted chart/i }));

    await waitFor(() =>
      expect(onOpenArtifact).toHaveBeenCalledWith(expect.objectContaining({ kind: 'mcpResource' }))
    );
  });

  it('shows URI-list resources as click-only links instead of loading them in a frame', async () => {
    const onOpenArtifact = vi.fn();
    const { openExternal } = renderResource(
      {
        uri: 'ui://report/published',
        mimeType: 'text/uri-list',
        text: 'https://example.test/report.html',
      },
      onOpenArtifact
    );

    expect(document.querySelector('iframe')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: /open report published/i }));
    await waitFor(() =>
      expect(openExternal).toHaveBeenCalledWith('https://example.test/report.html')
    );
    // An external page is not a document we hold, so it goes to the browser and
    // never to the panel.
    expect(onOpenArtifact).not.toHaveBeenCalled();
  });

  it('does not offer a delete control for applications in chat', () => {
    // Deleting an application is destructive and belongs in Applications, not on
    // an in-chat artifact card where a stray click removes files from disk.
    renderSubject('ui://agent-drafter/researcher-impact-dashboard');

    expect(
      screen.queryByRole('button', { name: /delete researcher-impact-dashboard/i })
    ).not.toBeInTheDocument();
    expect(screen.queryByTitle('Delete application')).not.toBeInTheDocument();
    // The open affordance is still there — and it is the only control on the card.
    expect(
      screen.getByRole('button', { name: /^Open Researcher Impact Dashboard /i })
    ).toBeInTheDocument();
  });

  it('shows a failed managed app browser launch instead of losing the failure', async () => {
    const { openExternal, onOpenArtifact } = renderResource({
      uri: 'ui://agent-drafter/app',
      mimeType: 'text/uri-list',
      text: 'http://127.0.0.1:64005/apps/chart/',
    });
    openExternal.mockResolvedValueOnce({
      ok: false,
      message: 'This application no longer exists.',
    });
    fireEvent.click(screen.getByRole('button', { name: 'Open App in the default browser' }));

    await waitFor(() =>
      expect(toastError).toHaveBeenCalledWith({
        title: OPEN_IN_BROWSER_COPY.failedTitle,
        msg: 'This application no longer exists.',
      })
    );
    expect(onOpenArtifact).not.toHaveBeenCalled();
  });

  it('opens MCP HTML artifacts in the side viewer, carrying the preferred frame size', () => {
    const html = '<!doctype html><html><body><h1>Chart</h1></body></html>';
    const onOpenArtifact = vi.fn();
    renderResource(
      {
        uri: 'ui://chart/visualization',
        mimeType: 'text/html',
        blob: btoa(html),
        _meta: { 'mcpui.dev/ui-preferred-frame-size': ['900px', '640px'] },
      },
      onOpenArtifact
    );

    fireEvent.click(screen.getByRole('button', { name: /open chart visualization/i }));

    // The card path takes its sizing from the artifact source, which is where
    // the panel reads it too — there is no second copy of that arithmetic here.
    expect(onOpenArtifact).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: 'html',
        title: 'Chart Visualization',
        html,
        preferredWidth: 900,
        preferredHeight: 640,
      })
    );
  });

  it('names an application by its kind, never by a MIME type', () => {
    renderSubject();
    const card = screen.getByRole('button', { name: /^Open / });
    expect(card).toHaveAttribute('data-artifact-kind', 'app');
    expect(card).toHaveTextContent('Application');
    expect(card).not.toHaveTextContent('text/html');
  });

  it('tells a page’s kind from its address, for the list of a chat’s artifacts', () => {
    const page = { kind: 'html', title: 'Page', html: '<p>page</p>' } as ArtifactSource;
    expect(artifactCardKind(page, 'ui://chart/visualization')).toBe('figure');
    expect(artifactCardKind(page, 'ui://dashboard/report')).toBe('report');
    expect(artifactCardKind(page, 'ui://agent-drafter/desk-planner')).toBe('app');
    expect(
      artifactCardKind({
        kind: 'externalUrl',
        title: 'Page',
        url: 'https://example.test',
      } as ArtifactSource)
    ).toBe('page');
  });

  it('draws the card on the page: a quiet fill, no shadow, the full column', () => {
    renderSubject();
    const card = screen.getByRole('button', { name: /^Open / });
    expect(card).toHaveClass('br-artifact-card');
    expect(card.className).not.toMatch(/shadow|max-w-xl/);
  });
});
