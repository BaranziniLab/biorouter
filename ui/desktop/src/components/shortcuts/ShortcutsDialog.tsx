import { useId, useMemo, useRef, useState } from 'react';
import { useCommandSlot } from '../../shortcuts/commandSlots';
import { findShortcuts, shortcutSections, type GlobalKeys } from '../../shortcuts/list';
import { shortcutSurface, shortcutSystem } from '../../shortcuts/platform';
import { ModalShell } from '../ModalShell';
import { FilterInput } from '../ui/filter-input';
import { shortcutsCopy } from './copy';
import './shortcuts.css';

/**
 * Every key that works here, in one list: ⌘/, Help and Settings > Chats open it, and ⌘/ closes it
 * again. It is drawn from the registry that the keys themselves come from.
 */
export function ShortcutsDialog() {
  const [open, setOpen] = useState(false);
  const [globalKeys, setGlobalKeys] = useState<GlobalKeys>({});

  useCommandSlot('shortcuts', () => {
    if (open) {
      setOpen(false);
      return;
    }
    // Only the main process knows which keys the system gave. Asked first, so no row comes late.
    const asked = window.electron?.globalKeys?.() ?? Promise.resolve({});
    void asked
      .catch(() => ({}))
      .then((keys) => {
        setGlobalKeys(keys);
        setOpen(true);
      });
  });

  return (
    <ModalShell
      open={open}
      onOpenChange={setOpen}
      size="xl"
      scrollBody
      title={shortcutsCopy.title}
      // `shortcuts/overlays.ts` finds it by this class.
      className="br-shortcuts-dialog"
      bodyClassName="br-shortcuts"
      testId="shortcuts-dialog"
    >
      <ShortcutList globalKeys={globalKeys} />
    </ModalShell>
  );
}

/** To the fraction of a pixel, and untouched by the scale the dialog opens with. */
const layoutHeight = (element: Element) => parseFloat(getComputedStyle(element).height);

function ShortcutList({ globalKeys }: { globalKeys: GlobalKeys }) {
  const [query, setQuery] = useState('');
  const [held, setHeld] = useState<number>();
  const listRef = useRef<HTMLDivElement>(null);
  const headings = useId();
  const all = useMemo(
    () => shortcutSections(shortcutSystem(), shortcutSurface(), globalKeys),
    [globalKeys]
  );
  const found = findShortcuts(all, query);

  const search = (next: string) => {
    const field = listRef.current?.previousElementSibling;
    const scroller = listRef.current?.parentElement;
    if (!next) setHeld(undefined);
    else if (!query && field && scroller) {
      // The dialog keeps its height while the list gets shorter.
      setHeld(layoutHeight(scroller) - layoutHeight(field) || undefined);
    }
    if (scroller) scroller.scrollTop = 0;
    setQuery(next);
  };

  return (
    <>
      <div className="br-shortcuts__search">
        <FilterInput
          value={query}
          onValueChange={search}
          label={shortcutsCopy.search}
          placeholder={shortcutsCopy.placeholder}
          findShortcut={false}
          className="w-full"
        />
      </div>
      <div ref={listRef} className="br-shortcuts__list" style={{ minBlockSize: held }}>
        <div className="br-shortcuts__groups">
          {found.map(({ id, label, rows }) => (
            <section key={id} aria-labelledby={`${headings}-${id}`} className="br-shortcuts__group">
              <h3 id={`${headings}-${id}`}>{label}</h3>
              <dl>
                {rows.map((row) => (
                  <div key={row.id} className="br-shortcuts__row">
                    <dt>{row.name}</dt>
                    <dd>{row.key}</dd>
                  </div>
                ))}
              </dl>
            </section>
          ))}
        </div>
        <p role="status" className="br-shortcuts__note">
          {found.length === 0 ? shortcutsCopy.noMatch : ''}
        </p>
        {query ? null : <p className="br-shortcuts__note">{shortcutsCopy.menus}</p>}
      </div>
    </>
  );
}
