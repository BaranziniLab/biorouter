import { useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from 'react';
import { openInBrowser } from '../../utils/openInBrowser';
import { ModalShell } from '../ModalShell';
import { ChevronRight, ExternalLink } from '../icons/app-icons';
import { Button } from '../ui/button';
import { RowActions } from '../ui/row-actions';
import { Switch } from '../ui/switch';
import { Tile } from './Artwork';
import { getExtensionDetails } from './catalog';
import { installedWord, toggleAction, type ItemControl } from './LibraryRow';
import { trustedUrl } from './search';
import { downloadListing } from './download';

export function BrowserLink({ url, children }: { url: string; children: ReactNode }) {
  return (
    <Button variant="link" className="br-library-link" onClick={() => void openInBrowser(url)}>
      {children}
      <ExternalLink aria-hidden />
    </Button>
  );
}

function List({ title, items }: { title: string; items?: string[] }) {
  const [all, setAll] = useState(false);
  if (!items?.length) return null;
  return (
    <section>
      <h3>{title}</h3>
      <ul>
        {items.slice(0, all ? items.length : 8).map((text, i) => (
          <li key={i}>{text}</li>
        ))}
      </ul>
      {items.length > 8 && (
        <Button variant="link" aria-expanded={all} onClick={() => setAll(!all)}>
          {all ? 'Show fewer' : 'Show all ' + items.length}
        </Button>
      )}
    </section>
  );
}

interface CardProps extends ItemControl {
  panel: RefObject<HTMLElement | null>;
  close: () => void;
  onTag: (tag: string) => void;
  progress?: string;
  actionError?: string;
}

function shorten(text: string) {
  if (text.length <= 330) return text;
  const prefix = text.slice(0, 330);
  const sentence = prefix.lastIndexOf('. ');
  if (sentence >= 125) return prefix.slice(0, sentence + 1);
  const end = prefix.lastIndexOf(' ');
  return prefix.slice(0, end > 0 ? end : 329) + '…';
}

export function LibraryCard({
  kind,
  item,
  panel,
  close,
  run,
  onTag,
  progress,
  actionError,
}: CardProps) {
  const [expanded, setExpanded] = useState(false);
  const [scrolled, setScrolled] = useState(false);
  const [body, setBody] = useState<HTMLDivElement | null>(null);
  const primary = useRef<HTMLButtonElement>(null);
  const copy =
    kind === 'extension' && item.registryId
      ? getExtensionDetails(item.registryId, item.version)
      : undefined;
  const facts = item.facts?.filter(([, value]) => value != null && value !== '');
  const summary = item.summary ?? copy?.what;
  const text = typeof summary === 'string' ? summary : '';
  const intro = text ? shorten(text) : summary;
  const download = item.download && trustedUrl(item.download.url, true) ? item.download : undefined;
  const source = item.sourceUrl && trustedUrl(item.sourceUrl) ? item.sourceUrl : undefined;
  const menu = item.menu
    ?.filter(
      (entry) =>
        !('onSelect' in entry) ||
        ![item.primary?.label, item.secondary?.label].includes(entry.label)
    )
    .map((entry) =>
      'onSelect' in entry
        ? {
            ...entry,
            disabled: !!item.busy || entry.disabled,
            onSelect: () => {
              close();
              entry.onSelect();
            },
          }
        : entry
    );
  const more = !!(
    item.details ||
    item.tags?.length ||
    facts?.length ||
    item.credit ||
    download ||
    source ||
    copy ||
    (text && text !== intro) ||
    item.description.length > 150
  );

  // Radix portals to the document for trapping and return focus. Keep the visible
  // sheet and its scrim inside this library pane, including a split preview.
  useLayoutEffect(() => {
    const region = panel.current;
    const header = region?.querySelector<HTMLElement>('.br-library-band');
    const transcript = region?.querySelector<HTMLElement>('.br-library-scroll');
    const surface = body?.closest<HTMLElement>('.br-library-card');
    if (!region || !surface) return;
    const overlay = surface.previousElementSibling;
    function place() {
      if (!region || !surface) return;
      let rect = region.getBoundingClientRect();
      if (!rect.width && header && transcript) {
        const band = header.getBoundingClientRect();
        const scroll = transcript.getBoundingClientRect();
        rect = new DOMRect(scroll.left, band.top, scroll.width, scroll.bottom - band.top);
      }
      if (!rect.width || !rect.height) return;
      const frame = {
        left: rect.left + 'px',
        top: rect.top + 'px',
        width: rect.width + 'px',
        height: rect.height + 'px',
      };
      if (overlay instanceof HTMLElement && overlay.matches('[data-slot="dialog-overlay"]'))
        Object.assign(overlay.style, frame);
      Object.assign(surface.style, {
        left: rect.left + rect.width / 2 + 'px',
        top: rect.top + 58 + 'px',
        width: Math.min(560, rect.width - 48) + 'px',
        maxHeight: rect.height - 82 + 'px',
      });
    }
    place();
    const observer = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(place) : null;
    observer?.observe(region);
    if (transcript) observer?.observe(transcript);
    window.addEventListener('resize', place);
    return () => {
      observer?.disconnect();
      window.removeEventListener('resize', place);
    };
  }, [panel, body]);

  return (
    <ModalShell
      open
      onOpenChange={(next) => {
        if (!next) close();
      }}
      anchor="center"
      headerRule={false}
      className="br-library-card"
      bodyClassName="br-library-card-body"
      purpose={item.busy ? 'required' : 'info'}
      onOpenAutoFocus={(event) => {
        const button =
          primary.current ??
          (event.target as HTMLElement | null)?.querySelector<HTMLButtonElement>(
            '[role="switch"],:scope > button:last-child'
          );
        if (button && !button.disabled) {
          event.preventDefault();
          button.focus();
        }
      }}
      title={
        <>
          <Tile kind={kind} item={item} large />
          <span>{item.name}</span>
        </>
      }
      subtitle={item.description}
    >
      <div className="br-library-card-controls" data-scrolled={scrolled}>
        {item.onToggle && (
          <label>
            <Switch
              aria-label={item.toggleLabel ?? 'Enable ' + item.name}
              checked={!!item.enabled}
              disabled={!!item.busy}
              onCheckedChange={() => run(item, toggleAction(item))}
            />
            {item.enabled ? 'On' : 'Off'}
          </label>
        )}
        {item.installed && <span className="br-library-status">{installedWord(kind)}</span>}
        {item.primary && (
          <Button
            ref={primary}
            className="br-library-primary"
            aria-busy={!!item.busy}
            aria-disabled={!!item.busy || undefined}
            disabled={item.primary.disabled && !item.busy}
            onClick={() => item.primary && run(item, item.primary)}
          >
            {progress || item.primary.label}
          </Button>
        )}
        {item.secondary && (
          <Button
            variant="secondary"
            disabled={item.secondary.disabled || !!item.busy}
            onClick={() => item.secondary && run(item, item.secondary)}
          >
            {item.secondary.label}
          </Button>
        )}
        {menu?.length ? (
          <RowActions size="sm" menuLabel={'More actions for ' + item.name} menu={menu} />
        ) : null}
      </div>
      <div
        className="br-library-card-scroll"
        ref={setBody}
        onScroll={(event) => setScrolled(event.currentTarget.scrollTop > 0)}
      >
        {item.badges && <div className="br-library-badges">{item.badges}</div>}
        {(item.error || actionError) && (
          <p role="alert" className="br-library-error">
            {item.error || actionError}
          </p>
        )}
        {item.notice && <div className="br-library-notice">{item.notice}</div>}
        {item.hint}
        {intro && <div>{intro}</div>}
        {more && (
          <div>
            <Button
              variant="ghost"
              size="sm"
              className="br-library-disclosure"
              aria-expanded={expanded}
              onClick={() => setExpanded(!expanded)}
            >
              Details
              <ChevronRight aria-hidden />
            </Button>
            {expanded && (
              <div className="br-library-details">
                {item.description.length > 150 && <p>{item.description}</p>}
                {text && text !== intro && (
                  <p>{text.slice(String(intro).replace(/…$/, '').length).trim()}</p>
                )}
                {item.details}
                <List title="Examples" items={copy?.asks} />
                <List title="Tools" items={copy?.tools} />
                {copy?.needs && (
                  <section>
                    <h3>Requirements</h3>
                    <p>{copy.needs}</p>
                  </section>
                )}
                <List title="Sources" items={copy?.sources} />
                {item.tags?.length ? (
                  <div className="br-library-tags">
                    {item.tags.map((tag, i) => (
                      <Button variant="secondary" size="xs" key={i} onClick={() => onTag(tag)}>
                        {tag}
                      </Button>
                    ))}
                  </div>
                ) : null}
                {facts?.length ? (
                  <dl>
                    {facts.map(([label, value], i) => (
                      <div key={i}>
                        <dt>{label}</dt>
                        <dd>{value}</dd>
                      </div>
                    ))}
                  </dl>
                ) : null}
                {item.credit}
                {download && (
                  <Button
                    variant="link"
                    className="br-library-link"
                    disabled={!!item.busy}
                    onClick={() =>
                      run(item, {
                        label: 'Downloading',
                        onSelect: () => downloadListing(kind, item),
                      })
                    }
                  >
                    Download {download.filename}
                    {kind !== 'workflow' && <ExternalLink aria-hidden />}
                  </Button>
                )}
                {source && <BrowserLink url={source}>View source</BrowserLink>}
              </div>
            )}
          </div>
        )}
      </div>
    </ModalShell>
  );
}
