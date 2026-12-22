import { useId, useRef, useState, type ReactElement, type ReactNode } from 'react';
import { cn } from '../../utils';
import { Plus } from '../icons/app-icons';
import { Button } from '../ui/button';
import { PrivacyBadge } from '../ui/PrivacyBadge';
import { IconAction, RowActions, RowContextMenu, type RowActionItem } from '../ui/row-actions';
import { Tooltip, TooltipContent, TooltipTrigger } from '../ui/Tooltip';
import { Switch } from '../ui/switch';
import { Tile } from './Artwork';
import { BundleSwitch, MembersButton } from './BundleControls';
import { CARD_COPY } from './copy';
import { highlightedParts } from './search';
import type { LibraryAction, LibraryItem, LibraryKind } from './types';

export type ItemControl = {
  kind: LibraryKind;
  item: LibraryItem;
  run: (item: LibraryItem, action: LibraryAction) => void;
};

export function installedWord(kind: LibraryKind) {
  return kind === 'workflow' ? 'Added' : 'Installed';
}

export function toggleAction(item: LibraryItem): LibraryAction {
  // A bundle with some on is not all on yet, so the next press turns on the rest.
  const on = item.switchState ? item.switchState === 'on' : !!item.enabled;
  return {
    label: on ? 'Turn off' : 'Turn on',
    action: 'toggle',
    disabled: !!item.busy,
    onSelect: () => item.onToggle?.(!on),
  };
}

/** Whether a name or its line is cut, so the row's tooltip says only what the row could not. */
function isCut(copy: HTMLElement | null) {
  return [...(copy?.children ?? [])].some(
    (line) => line.scrollWidth > line.clientWidth || line.scrollHeight > line.clientHeight + 1
  );
}

/** The chip's help: where the tier comes from, then whose it is. Who made it is in the card. */
function tierHelp({ tierHelp, affiliation }: LibraryItem) {
  if (!affiliation) return tierHelp;
  return [tierHelp?.replace(/\.$/, ''), CARD_COPY.affiliation(affiliation) + '.']
    .filter(Boolean)
    .join('. ');
}

interface RowProps extends ItemControl {
  query: string;
  open: () => void;
  selected: boolean;
  progress?: string;
  /** A row inside an open bundle, under the bundle's name. */
  member?: boolean;
  /** For a bundle, the rows of the members it shows. Closed, it has none in the page. */
  members?: { rows: ReactNode[] | null; eased?: boolean; toggle: () => void };
}

export function LibraryRow({
  kind,
  item,
  query,
  open,
  selected,
  progress,
  run,
  member,
  members,
}: RowProps) {
  const { primary, name } = item;
  const descriptionId = useId();
  const tierId = useId();
  const membersId = useId();
  const isPrivate = item.tier === 'private';
  const market = item.source === 'market';
  // The words that can stand where a control does, which the list keeps room for (`library.css`).
  const says = market ? item.installed && 'installed' : item.updateVersion && 'update';
  const description = [
    item.enabled === false && 'Off',
    item.prefix,
    item.waiting ?? item.description,
  ]
    .filter(Boolean)
    .join(' · ');
  const copy = useRef<HTMLSpanElement>(null);
  const [hint, setHint] = useState(false);
  const menu: RowActionItem[] = [];
  if (item.onToggle) {
    const toggle = toggleAction(item);
    menu.push({ ...toggle, onSelect: () => run(item, toggle) });
  }
  if (!market && primary && (kind === 'workflow' || item.updateVersion)) {
    menu.push({ ...primary, onSelect: () => run(item, primary) });
  }
  for (const entry of item.menu ?? []) {
    if (
      'onSelect' in entry &&
      menu.some((other) => 'onSelect' in other && other.label === entry.label)
    )
      continue;
    menu.push(entry);
  }
  if (menu.length) menu.push({ kind: 'separator' });
  menu.push({ label: 'Show details', action: 'details', onSelect: open });
  const label = 'More actions for ' + name;
  const directInstall = kind === 'skill' && !item.secondary && !item.notice;
  const bundle = members && item.members?.length ? members : undefined;
  const switchProps = {
    'aria-label': name,
    'aria-describedby': descriptionId,
    disabled: !!item.busy,
    // The switch shows the change itself, so it waits for nothing and no progress word follows it.
    onCheckedChange: () => {
      const action = toggleAction(item);
      run(item, { ...action, onSelect: () => void action.onSelect() });
    },
  };
  const opener = (
    <button
      type="button"
      className="br-library-open"
      data-library-open=""
      aria-label={name}
      aria-describedby={isPrivate ? descriptionId + ' ' + tierId : descriptionId}
      aria-haspopup="dialog"
      onClick={open}
    >
      {!member && <Tile kind={kind} item={item} />}
      <span className="br-library-copy" ref={copy}>
        <span>
          {highlightedParts(name, query).map((part, i) =>
            i % 2 ? <mark key={i}>{part}</mark> : part
          )}
        </span>
        <span id={descriptionId}>{description}</span>
      </span>
    </button>
  );
  const withMenu = (row: ReactElement) =>
    market ? (
      row
    ) : (
      <RowContextMenu items={menu} disabled={!!item.busy}>
        {row}
      </RowContextMenu>
    );
  const line = (
    <div className={cn('br-library-line', bundle && 'br-library-ground')}>
      <Tooltip open={hint} onOpenChange={(next) => setHint(next && isCut(copy.current))}>
        <TooltipTrigger asChild>{opener}</TooltipTrigger>
        <TooltipContent>
          <strong className="font-semibold">{name}</strong>
          <br />
          {description}
        </TooltipContent>
      </Tooltip>
      {isPrivate && (
        <div className="br-library-badges" id={tierId}>
          <PrivacyBadge
            tier="private"
            enforcementUnconfirmed={item.enforcementUnconfirmed}
            help={tierHelp(item)}
          />
        </div>
      )}
      <div className="br-library-action" data-says={says || undefined}>
        {/* Before the switch, so every switch of the page stands in one column. */}
        {bundle && (
          <MembersButton
            kind={kind}
            name={name}
            count={item.members?.length ?? 0}
            open={!!bundle.rows}
            controls={membersId}
            onOpenChange={bundle.toggle}
          />
        )}
        {kind === 'skill' &&
          !market &&
          item.onToggle &&
          (item.switchState ? (
            <BundleSwitch {...switchProps} state={item.switchState} />
          ) : (
            <Switch {...switchProps} checked={!!item.enabled} />
          ))}
        {progress ? (
          <span className="br-library-status">{progress}</span>
        ) : market && item.installed ? (
          <span className="br-library-status">{installedWord(kind)}</span>
        ) : market ? (
          primary && (
            <IconAction
              size="sm"
              icon={Plus}
              label={(kind === 'workflow' ? 'Add ' : 'Install ') + name}
              disabled={!!item.busy || (directInstall && primary.disabled)}
              onSelect={() => (directInstall ? run(item, primary) : open())}
            />
          )
        ) : item.updateVersion && primary ? (
          <Button
            variant="ghost"
            size="sm"
            disabled={!!item.busy || primary.disabled}
            onClick={() => run(item, primary)}
          >
            Update
          </Button>
        ) : (
          <RowActions
            size="sm"
            menuLabel={label}
            menu={
              item.busy
                ? menu.map((entry) => ('onSelect' in entry ? { ...entry, disabled: true } : entry))
                : menu
            }
          />
        )}
      </div>
    </div>
  );
  const row = (
    <li
      id={item.rowId}
      {...item.rowAttributes}
      data-library-id={item.id}
      data-selected={selected}
      className={cn(
        'br-library-row',
        member && 'br-library-member',
        // What answers the pointer: the whole row, or only a bundle's own line over its members.
        !bundle && 'br-library-ground'
      )}
    >
      {bundle ? withMenu(line) : line}
      {item.notice && <div className="br-library-notice">{item.notice}</div>}
      {item.error && (
        <p className="br-library-error" role="alert">
          {item.error}
        </p>
      )}
      {bundle && (
        <ul
          role="list"
          id={membersId}
          className="br-library-members"
          aria-label={name}
          data-eased={bundle.eased || undefined}
          hidden={!bundle.rows}
        >
          {bundle.rows}
        </ul>
      )}
    </li>
  );
  // A bundle's menu hangs from its own line, so a member's is never two menus deep.
  return bundle ? row : withMenu(row);
}
