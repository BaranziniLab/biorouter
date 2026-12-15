import { afterEach, describe, expect, it } from 'vitest';
import type { ArtifactSource } from '../artifactTypes';
import { artifactKey } from '../artifactIdentity';
import { rememberArtifact, resetRememberedArtifacts, resolveArtifact } from './artifactBodies';
import { artifactFromPlace, placeFromArtifact, placeKey } from './placeFromArtifact';

afterEach(() => resetRememberedArtifacts());

describe('placeFromArtifact (2.1)', () => {
  it('opens a file at its line', () => {
    expect(placeFromArtifact({ kind: 'file', title: 'a.R', path: '/w/a.R', line: 7 })).toEqual({
      kind: 'file',
      path: '/w/a.R',
      line: 7,
    });
  });

  it('makes a clicked link a page the person opened, any other address a link that waits', () => {
    expect(
      placeFromArtifact({
        kind: 'externalUrl',
        title: 'A',
        url: 'https://a.test/',
        openedBy: 'click',
      })
    ).toEqual({ kind: 'web', url: 'https://a.test/', origin: 'person' });
    expect(placeFromArtifact({ kind: 'externalUrl', title: 'A', url: 'https://a.test/' })).toEqual({
      kind: 'web',
      url: 'https://a.test/',
      origin: 'link',
    });
  });

  it('ignores a viewId and openedBy agent from a transcript: no existing page is named', () => {
    const place = placeFromArtifact({
      kind: 'externalUrl',
      title: 'A',
      url: 'https://a.test/',
      viewId: 'agent-tab-1',
      openedBy: 'agent',
    });
    expect(place).toEqual({ kind: 'web', url: 'https://a.test/', origin: 'link' });
  });

  it('names an artifact by its key, and finds the remembered body again', () => {
    const html: ArtifactSource = {
      kind: 'html',
      key: 'fig:abc',
      title: 'Fig',
      titleKnown: true,
      html: '<p>x</p>',
    };
    const place = placeFromArtifact(html);
    expect(place).toEqual({ kind: 'artifact', key: 'fig:abc' });
    expect(artifactFromPlace(place)).toBeNull();
    rememberArtifact(html);
    expect(artifactFromPlace(place)).toBe(html);
  });

  it('uses the old key for a source with no key', () => {
    const html: ArtifactSource = { kind: 'html', title: 'Fig', html: '<p>x</p>' };
    expect(placeFromArtifact(html)).toEqual({ kind: 'artifact', key: artifactKey(html) });
  });

  it('keeps the decisions filter', () => {
    expect(
      placeFromArtifact({
        kind: 'decisions',
        title: 'Decisions',
        sessionId: 's',
        filter: { errorsOnly: true },
        openedAt: 1,
      })
    ).toEqual({ kind: 'decisions', sessionId: 's', filter: { errorsOnly: true } });
  });
});

describe('artifactFromPlace', () => {
  it('gives an agent page its page and the agent mark', () => {
    expect(
      artifactFromPlace({ kind: 'web', url: 'https://a.test/', origin: 'agent', viewId: 'v1' }, 'A')
    ).toEqual({
      kind: 'externalUrl',
      title: 'A',
      url: 'https://a.test/',
      viewId: 'v1',
      openedBy: 'agent',
    });
  });

  it('gives no source for a start page', () => {
    expect(artifactFromPlace({ kind: 'start' })).toBeNull();
  });
});

describe('placeKey', () => {
  it('ignores a file’s line and names a page by its page, else its address', () => {
    expect(placeKey({ kind: 'file', path: '/a', line: 3 })).toBe(
      placeKey({ kind: 'file', path: '/a' })
    );
    expect(placeKey({ kind: 'web', url: 'https://a.test/', origin: 'link' })).toBe(
      'web:https://a.test/'
    );
    expect(placeKey({ kind: 'web', url: 'https://a.test/', origin: 'agent', viewId: 'v' })).toBe(
      'web:v'
    );
    expect(placeKey({ kind: 'decisions', sessionId: 's', filter: {} })).toBe('decisions:s');
    // A folder named with its last slash is the folder.
    expect(placeKey({ kind: 'file', path: '/w/results/' })).toBe(
      placeKey({ kind: 'file', path: '/w/results' })
    );
    expect(placeKey({ kind: 'file', path: '/' })).toBe('file:/');
    expect(placeKey({ kind: 'start' })).toBe('start');
  });
});

describe('artifactBodies', () => {
  it('keeps the newest 50 and prefers the chat’s index', () => {
    for (let n = 0; n < 55; n += 1) {
      rememberArtifact({
        kind: 'html',
        key: `fig:${n}`,
        title: String(n),
        titleKnown: true,
        html: '',
      });
    }
    expect(resolveArtifact(null, 'fig:0')).toBeNull();
    expect(resolveArtifact(null, 'fig:54')).not.toBeNull();
    const fresh: ArtifactSource = {
      kind: 'html',
      key: 'fig:54',
      title: 'new',
      titleKnown: true,
      html: '',
    };
    const index = {
      current: (key: string) => (key === 'fig:54' ? { source: () => fresh } : undefined),
    };
    expect(resolveArtifact(index, 'fig:54')).toBe(fresh);
  });
});
