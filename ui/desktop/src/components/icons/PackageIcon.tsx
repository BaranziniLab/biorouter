import type { ComponentType, CSSProperties, ReactNode } from 'react';
import { cn } from '../../utils';
import {
  usePackageIcon,
  type PackageIconDrawing,
  type PackageIconKind,
} from '../../utils/packageIcons';
import { ENTITY_ICONS, type EntityIcon } from './entity-icons';
import './packageIcon.css';

/** What an item with no icon of its own draws: the plain mark of its kind. */
const PLAIN: Record<PackageIconKind, EntityIcon> = {
  skill: ENTITY_ICONS.skill,
  bundle: ENTITY_ICONS.skill,
  extension: ENTITY_ICONS.extension,
  workflow: ENTITY_ICONS.workflow,
  application: ENTITY_ICONS.application,
};

function Drawing({ marks, className }: { marks: PackageIconDrawing['marks']; className?: string }) {
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 16 16"
      width="16"
      height="16"
      className={cn('br-package-mark', className)}
    >
      {marks.map((mark, i) => (
        <path
          key={i}
          d={mark.d}
          fill={mark.fill === undefined ? 'none' : 'currentColor'}
          stroke={mark.stroke === undefined ? 'none' : 'currentColor'}
          vectorEffect="non-scaling-stroke"
          data-accent={mark.fill || undefined}
        />
      ))}
    </svg>
  );
}

interface PackageIconProps {
  kind: PackageIconKind;
  /**
   * A skill's or a bundle's name, an extension's key, a workflow's or an application's id; with
   * `market`, a listing's registry id.
   */
  id: string;
  market?: boolean;
  /** 16 is a row mark in the row's own ink. 36 and 56 are tiles in the icon's colour. */
  size: 16 | 36 | 56;
  className?: string;
  /** Drawn until the daemon has answered for this item. Without it, an empty place of this size. */
  before?: ReactNode;
}

/**
 * The icon an item's maker shipped with it, or the plain mark of its kind.
 *
 * ⚠ Never on an approval card or a permission prompt. A maker chooses this drawing, and a card that
 * asks for a decision names its item in words beside the plain mark, so no drawing can dress a
 * request up as one of Biorouter's own. `PackageIcon.test.tsx` holds those files to it.
 */
export function PackageIcon({
  kind,
  id,
  market = false,
  size,
  className,
  before,
}: PackageIconProps) {
  const icon = usePackageIcon(kind, id, market);
  if (icon === undefined)
    return (
      before ?? (
        <span
          aria-hidden="true"
          className={className}
          style={{
            display: 'inline-block',
            flex: 'none',
            width: size,
            height: size,
            visibility: 'hidden',
          }}
        />
      )
    );

  const row = size === 16;
  const Plain = PLAIN[kind];
  const mark = icon ? (
    <Drawing marks={icon.marks} className={row ? className : undefined} />
  ) : (
    <Plain className={row ? className : undefined} />
  );
  if (row) return mark;

  return (
    <span
      aria-hidden="true"
      className={cn('br-package-icon', className)}
      data-size={size}
      data-own={icon ? '' : undefined}
      style={
        icon
          ? ({
              '--pi': icon.color,
              '--pi-a1': icon.accents[0],
              '--pi-a2': icon.accents[1],
            } as CSSProperties)
          : undefined
      }
    >
      {mark}
    </span>
  );
}

const rowMarks = new Map<string, ComponentType<{ className?: string }>>();

/**
 * An installed extension's row mark as a component, for the tables that hand out glyphs
 * (`utils/toolGlyph.ts`). One component per key, so a row that renders again keeps its mark.
 */
export function extensionRowMark(key: string): ComponentType<{ className?: string }> {
  const known = rowMarks.get(key);
  if (known) return known;
  const Plain = PLAIN.extension;
  const ExtensionRowMark = ({ className }: { className?: string }) => (
    <PackageIcon
      kind="extension"
      id={key}
      size={16}
      className={className}
      before={<Plain className={className} />}
    />
  );
  rowMarks.set(key, ExtensionRowMark);
  return ExtensionRowMark;
}
