import { useEffect } from 'react';
import { refreshPackageIcons, type PackageIconKind } from '../../utils/packageIcons';
import { ENTITY_ICONS } from '../icons/entity-icons';
import { PackageIcon } from '../icons/PackageIcon';
import { categories, glyphs } from './glyphs';
import type { LibraryItem, LibraryKind } from './types';

/**
 * A section heading's mark. A category with no drawing of its own ("Other", or a topic this page
 * does not know yet) wears its kind's plain mark.
 */
export function CategoryIcon({ kind, category }: { kind: LibraryKind; category: string }) {
  const name = Object.prototype.hasOwnProperty.call(categories[kind], category)
    ? categories[kind][category]
    : undefined;
  const drawing = name === undefined ? undefined : glyphs.get(name);
  const Plain = ENTITY_ICONS[kind];
  return (
    <span className="br-library-category">
      {drawing ? (
        <svg
          aria-hidden="true"
          viewBox="0 0 16 16"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.25"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          {drawing}
        </svg>
      ) : (
        <Plain />
      )}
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

/**
 * An item's own icon, or the plain mark of its kind, in a row (36px) or on its card (56px). Until
 * the daemon has answered for the item its place is there and empty, so nothing is drawn twice.
 */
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
  return <PackageIcon {...iconOf(kind, item)} size={large ? 56 : 36} className="br-library-tile" />;
}
