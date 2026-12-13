import { Lock } from '../icons/app-icons';
import { assignments, categories, categoryHues, glyphs, keywordGlyphs } from './glyphs';
import type { LibraryItem, LibraryKind } from './types';

const prefixes = { extension: 'ext', workflow: 'wf', skill: 'skill' };

function glyphFor(kind: LibraryKind, item: LibraryItem) {
  const key =
    item.registryId ?? (item.source === 'builtin' ? item.id.replace(/^builtin:/, 'builtin-') : '');
  const assigned = key && assignments.get(prefixes[kind] + '-' + key);
  if (assigned) return assigned;
  for (const field of [
    item.name,
    item.tags?.join(' '),
    item.keywords?.join(' '),
    item.description,
  ]) {
    const match = field && keywordGlyphs.find(([pattern]) => pattern.test(field));
    if (match) return match[1];
  }
  return 'spark';
}

function Glyph({ name }: { name: string }) {
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.25"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      {glyphs.get(name) ?? glyphs.get('spark')}
    </svg>
  );
}

export function CategoryIcon({ kind, category }: { kind: LibraryKind; category: string }) {
  return (
    <span className="br-library-category">
      <Glyph name={categories[kind][category]} />
    </span>
  );
}

export function Tile({
  kind,
  item,
  large = false,
}: {
  kind: LibraryKind;
  item: LibraryItem;
  large?: boolean;
}) {
  const neutral =
    item.source === 'personal' ||
    item.source === 'builtin' ||
    (item.source === 'installed' && item.enabled === false);
  const hue = categoryHues[kind][item.category ?? ''];
  return (
    <span
      aria-hidden="true"
      className="br-library-tile"
      data-large={large}
      data-hue={neutral ? 'neutral' : typeof hue === 'string' ? hue : 'slate'}
    >
      <Glyph name={glyphFor(kind, item)} />
      {item.private && (
        <span className="br-library-lock">
          <Lock />
        </span>
      )}
    </span>
  );
}
