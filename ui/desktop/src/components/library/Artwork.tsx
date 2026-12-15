import { useEffect } from 'react';
import { refreshPackageIcons, type PackageIconKind } from '../../utils/packageIcons';
import { PackageIcon } from '../icons/PackageIcon';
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

/** Where `GET /icons` files an item. */
function iconOf(
  kind: LibraryKind,
  item: LibraryItem
): { kind: PackageIconKind; id: string; market?: boolean } {
  if (item.source === 'market') return { kind, id: item.registryId ?? '', market: true };
  if (kind === 'workflow') return { kind, id: item.id };
  if (kind === 'extension') return { kind, id: item.rowAttributes?.['data-extension-name'] ?? '' };
  // One of Biorouter's own skills is listed under a label, so its id names it.
  if (item.id.startsWith('context:')) return { kind, id: item.id.slice('context:'.length) };
  // A bundle's fold is its choice, which is its name with a slash where a skill has that name too.
  const bundle = item.fold?.match(/^bundle:(.+?)\/?$/);
  return bundle ? { kind: 'bundle', id: bundle[1] } : { kind, id: item.name };
}

/** How many tiles are drawn. The first is a page opening, which is when its icons are asked again. */
let drawn = 0;

/** An item's own icon, or the plain mark of its kind, in a row (36px) or on its card (56px). */
export function Tile({
  kind,
  item,
  large = false,
}: {
  kind: LibraryKind;
  item: LibraryItem;
  large?: boolean;
}) {
  useEffect(() => {
    if (drawn++ === 0) refreshPackageIcons();
    return () => {
      drawn--;
    };
  }, []);
  return (
    <PackageIcon
      {...iconOf(kind, item)}
      size={large ? 56 : 36}
      className="br-library-tile"
      before={<AssignedTile kind={kind} item={item} large={large} />}
    />
  );
}

/**
 * The drawing the app chose for an item before items carried their own, kept until a daemon that
 * answers `GET /icons` is the only one there is. It goes with `assignments`, `keywordGlyphs` and
 * `categoryHues` in `glyphs.tsx` and the `data-hue` rules in `library.css`.
 */
function AssignedTile({
  kind,
  item,
  large,
}: {
  kind: LibraryKind;
  item: LibraryItem;
  large: boolean;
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
    </span>
  );
}
