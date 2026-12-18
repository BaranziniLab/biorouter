import { describe, expect, it } from 'vitest';
import { EMPTY_ARTIFACT_INDEX, type ArtifactEntry, type ArtifactIndex } from '../artifactIndex';
import type { ArtifactSource } from '../artifactTypes';
import { CHAT_PLACES_MAX, chatPlaces, filterPlaces } from './chatPlaces';

const entry = (source: ArtifactSource, patch: Partial<ArtifactEntry> = {}): ArtifactEntry => ({
  key: 'k',
  kind: 'file',
  title: source.title,
  turn: 1,
  messageIndex: 1,
  version: 1,
  text: () => source.title,
  source: () => source,
  ...patch,
});

const indexOf = (...entries: ArtifactEntry[]): ArtifactIndex => ({
  ...EMPTY_ARTIFACT_INDEX,
  entries,
});

const file = (path: string): ArtifactSource => ({
  kind: 'file',
  title: path.split('/').pop() ?? path,
  path,
});
const page = (url: string, title: string): ArtifactSource => ({ kind: 'externalUrl', title, url });

describe('chatPlaces', () => {
  it('writes each thing with where it is or what it is, in the index’s order', () => {
    const places = chatPlaces(
      indexOf(
        entry(file('/proj/figures/umap.png')),
        entry({ kind: 'html', key: 'fig:a', title: 'Expression', html: '<p>' }, { kind: 'figure' }),
        entry(page('https://pubmed.ncbi.nlm.nih.gov/1/', 'pubmed.ncbi.nlm.nih.gov'), {
          kind: 'page',
        }),
        entry(page('https://ucsf.edu/a', 'The study'), { kind: 'page' }),
        entry(file('/Users/ana/b.csv')),
        entry(file('/proj/README.md'))
      ),
      { workingDir: '/proj', home: '/Users/ana' }
    );
    expect(places.map(({ title, detail }) => [title, detail])).toEqual([
      ['umap.png', 'figures'],
      ['Expression', 'Figure'],
      ['pubmed.ncbi.nlm.nih.gov/1', ''],
      ['The study', 'ucsf.edu/a'],
      ['b.csv', '~'],
      ['README.md', ''],
    ]);
    expect(places[1].place).toEqual({ kind: 'artifact', key: 'fig:a' });
  });

  it('a page row is the person’s own click', () => {
    const [link] = chatPlaces(
      indexOf(entry(page('https://ucsf.edu/', 'ucsf.edu'), { kind: 'page', mentionedOnly: true }))
    );
    expect(link.place).toMatchObject({ kind: 'web', origin: 'person' });
  });

  it('lists one thing once, and no file that was only named and is not there', () => {
    const places = chatPlaces(
      indexOf(
        entry(file('/p/a.R')),
        entry(file('/p/a.R')),
        entry(file('/p/gone.R'), { mentionedOnly: true }),
        entry(file('/p/there.R'), { mentionedOnly: true })
      ),
      { isMissing: (path) => path === '/p/gone.R' }
    );
    expect(places.map((place) => place.title)).toEqual(['a.R', 'there.R']);
  });

  it('stops at its limit', () => {
    const many = Array.from({ length: CHAT_PLACES_MAX + 20 }, (_, n) => entry(file(`/p/${n}.R`)));
    expect(chatPlaces(indexOf(...many))).toHaveLength(CHAT_PLACES_MAX);
  });
});

describe('filterPlaces', () => {
  const places = [
    { title: 'umap.png', detail: 'figures' },
    { title: 'counts.csv', detail: 'data/raw' },
  ];

  it('keeps what has every word, in the title or the detail', () => {
    expect(filterPlaces(places, 'PNG fig')).toEqual([places[0]]);
    expect(filterPlaces(places, 'raw')).toEqual([places[1]]);
    expect(filterPlaces(places, 'raw png')).toEqual([]);
    expect(filterPlaces(places, '  ')).toEqual(places);
  });
});
