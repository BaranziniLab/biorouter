import {
  Fragment,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from 'react';
import { openInBrowser } from '../../utils/openInBrowser';
import { ModalShell } from '../ModalShell';
import { ExternalLink } from '../icons/app-icons';
import { CREDITS_COPY } from '../baam/copy';
import { Button } from '../ui/button';
import { PrivacyBadge } from '../ui/PrivacyBadge';
import { RowActions } from '../ui/row-actions';
import { ShowAll } from '../ui/show-all';
import { Switch } from '../ui/switch';
import { Tile } from './Artwork';
import { BundleSwitch } from './BundleControls';
import { getExtensionDetails } from './catalog';
import { CARD_COPY as copy, LIBRARY_COPY } from './copy';
import { leadOf } from './lead';
import { installedWord, toggleAction, type ItemControl } from './LibraryRow';
import { titles, trustedUrl } from './search';
import { downloadListing } from './download';
import type { LibraryItem, LibrarySection } from './types';

export function BrowserLink({ url, children }: { url: string; children: ReactNode }) {
  return (
    <Button variant="link" className="br-library-link" onClick={() => void openInBrowser(url)}>
      {children}
      <ExternalLink aria-hidden />
    </Button>
  );
}

/** Entries a list shows before "Show all". */
const LIST_ROWS = 6;

function Section({ title, text, items = [] }: LibrarySection) {
  const [all, setAll] = useState(false);
  const id = useId();
  const folds = items.length > LIST_ROWS;
  if (!text && !items.length) return null;
  return (
    <section>
      <h3>{title}</h3>
      {text && <p>{text}</p>}
      {items.length > 0 && (
        <ul id={id}>
          {(all ? items : items.slice(0, LIST_ROWS)).map((entry, i) => (
            <li key={i}>{entry}</li>
          ))}
        </ul>
      )}
      {folds && (
        <ShowAll total={items.length} expanded={all} onExpandedChange={setAll} controls={id} />
      )}
    </section>
  );
}

/** The tier's sentence beside its chip, which has said the word already. */
function tierSentence({ tierHelp = '', affiliation }: LibraryItem) {
  const text = tierHelp.replace(/^(?:Private|Public): /, '');
  return [
    text && text.charAt(0).toUpperCase() + text.slice(1).replace(/\.$/, ''),
    affiliation && copy.affiliation(affiliation),
  ]
    .filter(Boolean)
    .map((sentence) => sentence + '.')
    .join(' ');
}

/**
 * A credit under its label: the catalog's words, less the ones the label says. What is left is a
 * value and not a sentence, so it starts with a capital and ends without a full stop.
 */
function under(label: RegExp, line?: string | null) {
  const value = line?.replace(label, '').replace(/\.$/, '');
  return value && value.charAt(0).toUpperCase() + value.slice(1);
}

/** "owner/repository" for GitHub, the host for anywhere else. */
function placeOf(address: string) {
  const { hostname, pathname } = new URL(address);
  const [owner, repository] = pathname.split('/').filter(Boolean);
  return hostname === 'github.com' && repository ? owner + '/' + repository : hostname;
}

interface CardProps extends ItemControl {
  panel: RefObject<HTMLElement | null>;
  close: () => void;
  /** Open a member's card in place of its bundle's. */
  open?: (item: LibraryItem) => void;
  onTag: (tag: string) => void;
  progress?: string;
  actionError?: string;
}

/**
 * Everything there is to know about one item, in one order for every kind: what it is called, what
 * can be done with it, who may use it, what it is, its facts, and its longer lists. Nothing is
 * behind a second step, and a list that folds says how much it holds.
 */
export function LibraryCard({
  kind,
  item,
  panel,
  close,
  open,
  run,
  onTag,
  progress,
  actionError,
}: CardProps) {
  const [scrolled, setScrolled] = useState(false);
  const [body, setBody] = useState<HTMLDivElement | null>(null);
  const primary = useRef<HTMLButtonElement>(null);
  const stateId = useId();
  const details =
    kind === 'extension' && item.registryId
      ? getExtensionDetails(item.registryId, item.version)
      : undefined;
  const { credit, tags, onProvenance, members = [] } = item;
  const [lead, rest] = leadOf(item.description);
  const about = [details?.what, rest, ...(item.about ?? [])].filter(Boolean);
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
  const facts = (
    [
      [copy.madeBy, under(/^Made by /, credit?.line)],
      [copy.curatedBy, under(/^Curated (?:and organized )?by /, credit?.curator)],
      [copy.source, source && <BrowserLink url={source}>{placeOf(source)}</BrowserLink>],
      [
        copy.version,
        item.release?.length && item.release.map((line, i) => <div key={i}>{line}</div>),
      ],
      [copy.license, item.license],
      [copy.requirements, details?.needs],
      [
        copy.tags,
        tags?.length &&
          tags.map((tag, i) => (
            <Fragment key={i}>
              {i > 0 && ', '}
              <Button variant="link" className="br-library-tag" onClick={() => onTag(tag)}>
                {tag}
              </Button>
            </Fragment>
          )),
      ],
      ...(item.facts ?? []),
      [
        copy.download,
        download && (
          <Button
            variant="link"
            className="br-library-link"
            aria-label={copy.download + ' ' + download.filename}
            disabled={!!item.busy}
            onClick={() =>
              run(item, {
                label: 'Downloading',
                action: null,
                onSelect: () => downloadListing(kind, item),
              })
            }
          >
            {download.filename}
            {kind !== 'workflow' && <ExternalLink aria-hidden />}
          </Button>
        ),
      ],
    ] satisfies Array<[string, ReactNode]>
  ).filter(([, value]) => value);

  const switchProps = {
    'aria-label': item.toggleLabel ?? 'Enable ' + item.name,
    disabled: !!item.busy,
    onCheckedChange: () => run(item, toggleAction(item)),
  };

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
            '.br-switch,:scope > button:last-child'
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
      subtitle={lead}
    >
      <div className="br-library-card-controls" data-scrolled={scrolled}>
        {item.onToggle && (
          <label>
            {item.switchState ? (
              <BundleSwitch {...switchProps} aria-describedby={stateId} state={item.switchState} />
            ) : (
              <Switch {...switchProps} checked={!!item.enabled} />
            )}
            <span id={stateId}>
              {item.switchState === 'some' && members.length
                ? LIBRARY_COPY.someOn(members.filter((m) => m.enabled).length, members.length)
                : item.enabled
                  ? 'On'
                  : 'Off'}
            </span>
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
        {(item.error || actionError) && (
          <p role="alert" className="br-library-error">
            {item.error || actionError}
          </p>
        )}
        {item.waiting && <p>{item.waiting}</p>}
        {item.notice && <div className="br-library-notice">{item.notice}</div>}
        {item.hint}
        {item.tier && (
          <p className="br-library-tier">
            <PrivacyBadge tier={item.tier} enforcementUnconfirmed={item.enforcementUnconfirmed} />
            <span>{tierSentence(item)}</span>
          </p>
        )}
        {about.length > 0 && (
          <div className="br-library-about">
            {about.map((text, i) => (
              <p key={i}>{text}</p>
            ))}
          </div>
        )}
        {facts.length > 0 && (
          <dl>
            {facts.map(([label, value]) => (
              <div key={label}>
                <dt>{label}</dt> <dd>{value}</dd>
              </div>
            ))}
          </dl>
        )}
        {onProvenance && (
          <Button
            variant="link"
            className="br-library-link"
            onClick={() => {
              close();
              onProvenance();
            }}
          >
            {CREDITS_COPY.showProvenance}
          </Button>
        )}
        <Section
          title={titles[kind]}
          items={members.map((member) => (
            <Fragment key={member.id}>
              <Button variant="link" className="br-library-link" onClick={() => open?.(member)}>
                {member.name}
              </Button>
              {(member.group || member.enabled === false) && (
                <span className="br-library-aside">
                  {[member.group, member.enabled === false && 'Off']
                    .filter(Boolean)
                    .map((text) => ' · ' + text)}
                </span>
              )}
            </Fragment>
          ))}
        />
        {item.sections?.map((section) => (
          <Section key={section.title} {...section} />
        ))}
        <Section title={copy.tools} items={details?.tools} />
        <Section title={copy.examples} items={details?.asks} />
        <Section title={copy.sources} items={details?.sources} />
      </div>
    </ModalShell>
  );
}
