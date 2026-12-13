import { useId, useLayoutEffect, useRef, useState } from 'react';
import { Plus } from '../icons/app-icons';
import { Button } from '../ui/button';
import { IconAction, RowActions, RowContextMenu, type RowActionItem } from '../ui/row-actions';
import { Tooltip, TooltipContent, TooltipTrigger } from '../ui/Tooltip';
import { Tile } from './Artwork';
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
  return {
    label: item.enabled ? 'Turn off' : 'Turn on',
    disabled: !!item.busy,
    onSelect: () => item.onToggle?.(!item.enabled),
  };
}

export function fitLine(text: string, width: number, measure: (value: string) => number) {
  if (!width || measure(text) <= width) return text;
  const words = text.trim().split(/\s+/);
  let low = 0,
    high = words.length;
  const candidate = (n: number) =>
    words
      .slice(0, n)
      .join(' ')
      .replace(/[,;:]$/, '') + '…';
  while (low < high) {
    const mid = Math.ceil((low + high) / 2);
    if (measure(candidate(mid)) <= width) low = mid;
    else high = mid - 1;
  }
  if (!low) return text;
  const fit = candidate(low);
  const limit = measure(fit) * 0.9;
  for (let i = low; i > 0; i--) {
    if (!/[.!?,;:]$/.test(words[i - 1])) continue;
    const cut = /[.!?]$/.test(words[i - 1]) ? words.slice(0, i).join(' ') : candidate(i);
    if (measure(cut) < limit) break;
    return cut;
  }
  return fit;
}

function useLabels(name: string, description: string) {
  const ref = useRef<HTMLSpanElement>(null);
  const [labels, setLabels] = useState([name, description]);
  useLayoutEffect(() => {
    const node = ref.current;
    if (!node) return;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout>;
    function measure() {
      if (!node?.clientWidth || cancelled) return;
      const context = document.createElement('canvas').getContext('2d');
      if (!context) return;
      const next = [name, description].map((text, index) => {
        const line = node.children[index] as HTMLElement;
        const styles = getComputedStyle(line);
        context.font = styles.fontWeight + ' ' + styles.fontSize + ' ' + styles.fontFamily;
        return fitLine(text, line.clientWidth, (value) => context.measureText(value).width);
      });
      setLabels(next);
    }
    setLabels([name, description]);
    measure();
    const resize = () => {
      clearTimeout(timer);
      timer = setTimeout(measure, 80);
    };
    const observer = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(resize) : null;
    observer?.observe(node);
    void document.fonts?.ready.then(measure);
    return () => {
      cancelled = true;
      clearTimeout(timer);
      observer?.disconnect();
    };
  }, [name, description]);
  return { ref, labels };
}

interface RowProps extends ItemControl {
  query: string;
  open: () => void;
  selected: boolean;
  progress?: string;
}

export function LibraryRow({ kind, item, query, open, selected, progress, run }: RowProps) {
  const { primary, name } = item;
  const descriptionId = useId();
  const market = item.source === 'market';
  const description = [
    item.enabled === false && 'Off',
    item.private && 'Private',
    item.prefix,
    item.description,
  ]
    .filter(Boolean)
    .join(' · ');
  const { ref, labels } = useLabels(name, description);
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
  menu.push({ label: 'Show details', onSelect: open });
  const label = 'More actions for ' + name;
  const directInstall = kind === 'skill' && !item.secondary && !item.notice;
  const opener = (
    <button
      type="button"
      className="br-library-open"
      data-library-open=""
      aria-label={name}
      aria-describedby={descriptionId}
      aria-haspopup="dialog"
      onClick={open}
    >
      <Tile kind={kind} item={item} />
      <span className="br-library-copy" ref={ref}>
        <span>
          {highlightedParts(labels[0], query).map((part, i) =>
            i % 2 ? <mark key={i}>{part}</mark> : part
          )}
        </span>
        <span id={labels[1] === description ? descriptionId : undefined}>{labels[1]}</span>
      </span>
      {labels[1] !== description && (
        <span hidden id={descriptionId}>
          {description}
        </span>
      )}
    </button>
  );
  const row = (
    <li
      id={item.rowId}
      {...item.rowAttributes}
      data-library-id={item.id}
      data-selected={selected}
      className="br-library-row"
    >
      <div className="br-library-line">
        <Tooltip>
          <TooltipTrigger asChild>{opener}</TooltipTrigger>
          {(labels[0] !== name || labels[1] !== description) && (
            <TooltipContent>
              <strong className="font-semibold">{name}</strong>
              <br />
              {description}
            </TooltipContent>
          )}
        </Tooltip>
        {item.badges && <div className="br-library-badges">{item.badges}</div>}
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
      {item.notice && <div className="br-library-notice">{item.notice}</div>}
      {item.error && (
        <p className="br-library-error" role="alert">
          {item.error}
        </p>
      )}
    </li>
  );
  return market ? (
    row
  ) : (
    <RowContextMenu items={menu} disabled={!!item.busy}>
      {row}
    </RowContextMenu>
  );
}
