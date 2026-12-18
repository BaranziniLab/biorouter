import { useEffect, useRef, useState, type ReactNode } from 'react';
import { useInRouterContext, useLocation, useNavigate } from 'react-router-dom';
import { PageHeader, PageHeaderMenu } from '../Layout/PageHeader';
import { ChevronDown, ChevronRight, Plus } from '../icons/app-icons';
import { Button } from '../ui/button';
import { DropdownMenu, DropdownMenuContent, DropdownMenuTrigger } from '../ui/dropdown-menu';
import { FilterInput } from '../ui/filter-input';
import { InfoTip } from '../ui/info-tip';
import { RowActionMenuItems, type RowActionItem } from '../ui/row-actions';
import { ShowAll, foldedCount } from '../ui/show-all';
import { Tooltip, TooltipContent, TooltipTrigger } from '../ui/Tooltip';
import { CategoryIcon } from './Artwork';
import { CrossMatches, type CrossProps } from './CrossMatches';
import { BrowserLink, LibraryCard } from './LibraryCard';
import { LibraryRow } from './LibraryRow';
import { getExtensionDetails, skillTopic, startHere, topicOrder } from './catalog';
import { LIBRARY_COPY as copy } from './copy';
import { categories } from './glyphs';
import { publicKey, searchLibrary, titles } from './search';
import type { LibraryItem, LibraryPageProps } from './types';
import { grouped, useFolds, useItemActions, useRowOrder } from './useLibraryState';
import './library.css';

const createLabel = {
  skill: 'Write a skill…',
  extension: 'Custom extension…',
  workflow: 'Create a workflow',
};
/** Rows a group of one's own shows, and a marketplace group, before "Show all". */
const OWN_ROWS = 10;
const MARKET_ROWS = 6;
/** Above this many listings the rest of the marketplace is one line per topic, not one fold. */
const BROWSE_BY_TOPIC = 36;
const EVERY_LISTING = 'marketplace';
const OPEN_BY_DEFAULT = ['installed'];

interface Group {
  name: string;
  rows: LibraryItem[];
  /** The fold that shows every row, and how many rows show while it is closed. */
  fold: string;
  shown: number;
}

function ownGroup(name: string, rows: LibraryItem[]): Group {
  return { name, rows, fold: 'group:' + name, shown: foldedCount(rows.length, OWN_ROWS) };
}

interface Route {
  query?: string;
  key: string | null;
  change: (key: string | null) => void;
  navigate: CrossProps['navigate'];
}

export function LibraryPage(props: LibraryPageProps) {
  return useInRouterContext() ? <Routed {...props} /> : <Page {...props} />;
}

function Routed(props: LibraryPageProps) {
  const location = useLocation();
  const navigate = useNavigate();
  const params = new URLSearchParams(location.search);
  const key = params.get('item');
  const route: Route = {
    key,
    query:
      typeof location.state?.libraryQuery === 'string' ? location.state.libraryQuery : undefined,
    change(next) {
      if (key === next) return;
      if (next) params.set('item', next);
      else params.delete('item');
      navigate(
        { pathname: location.pathname, search: params.toString(), hash: location.hash },
        { state: location.state, replace: true }
      );
    },
    navigate(kind, query) {
      navigate('/' + titles[kind].toLowerCase(), { state: { libraryQuery: query } });
    },
  };
  return <Page {...props} route={route} />;
}

/** How old the catalog in hand is. Being offline is said on the page; this is the rest of it. */
function freshness(load: LibraryPageProps['registry']) {
  if (!load) return '';
  const date = load.fetchedAt && new Date(load.fetchedAt);
  const stamp =
    date && Number.isFinite(date.getTime())
      ? date.toLocaleDateString(undefined, { day: 'numeric', month: 'short', year: 'numeric' })
      : undefined;
  return load.live ? copy.checked(stamp) : copy.saved(stamp);
}

function Page({
  kind,
  route,
  registry,
  marketLoading,
  loading,
  openRequest,
  revealId,
  onOpenIdChange,
  updateAll,
  onRefresh,
  ...props
}: LibraryPageProps & { route?: Route }) {
  const title = titles[kind];
  const panel = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const scroll = useRef<HTMLDivElement>(null);
  const marketplace = useRef<HTMLElement>(null);
  const [query, setQuery] = useState(route?.query ?? '');
  const [more, setMore] = useState(false);
  const [openId, setOpenId] = useState<string | null>(null);
  // Bundles the person opened or closed in this search, over what the search opened by itself.
  const [turned, setTurned] = useState(new Map<string, boolean>());
  const [announcement, announce] = useState('');
  const [stay, setStay] = useState(new Set<string>());
  const { isOpen, setOpen } = useFolds(kind, OPEN_BY_DEFAULT);
  // The fold the person just worked: only that one eases in, never a page as it opens.
  const [toggled, setToggled] = useState('');
  const searching = !!query.trim();
  const items = props.items.map((item) => {
    if (kind === 'skill') return { ...item, category: skillTopic(item.registryId, item.category) };
    if (kind !== 'extension' || !item.registryId || item.category) return item;
    return { ...item, category: getExtensionDetails(item.registryId, item.version)?.domain };
  });
  const owned = items.filter((item) => item.source !== 'market');
  const market = items.filter((item) => item.source === 'market');
  const order = useRowOrder(owned, !loading);
  owned.sort(order.inOrder);
  const personal = ownGroup(
    'Personal',
    owned.filter((item) => item.source === 'personal')
  );
  const builtin = owned.filter((item) => item.source === 'builtin');
  const installed = owned.filter((item) => item.source === 'installed');
  const available = installed.filter((item) => item.updateVersion);
  const local = [
    ...grouped(installed, copy.fromMarket, [
      copy.fromMarket,
      ...installed.map((item) => item.group ?? copy.fromMarket).sort(),
    ]),
    [copy.builtIn, builtin] as const,
  ]
    .filter(([, rows]) => rows.length)
    .map(([name, rows]) => ownGroup(name, rows));
  const byTopic = market.length > BROWSE_BY_TOPIC;
  const place = (item: LibraryItem) => topicOrder.get(item.registryId ?? '') ?? topicOrder.size;
  const listings = grouped(
    kind === 'skill' ? [...market].sort((a, b) => place(a) - place(b)) : market,
    'Other',
    Object.keys(categories[kind])
  ).map(
    ([name, rows]): Group => ({
      name,
      rows,
      fold: 'category:' + name,
      shown: byTopic ? 0 : foldedCount(rows.length, MARKET_ROWS),
    })
  );
  // Chosen once the page knows what is installed, then kept: installing one leaves it in place.
  const [kept, setKept] = useState<string[]>();
  const picks =
    kept ??
    (startHere[kind] ?? [])
      // One with a note, or that belongs to an institution, has something to sort out first.
      .filter((id) =>
        market.some(
          (item) => item.registryId === id && !item.installed && !item.notice && !item.affiliation
        )
      )
      .slice(0, MARKET_ROWS);
  if (!kept && market.length && !loading && !marketLoading) setKept(picks);
  // A marketplace with picks opens on them, and folds the rest when that hides enough to matter.
  const folds =
    !byTopic && !!picks.length && foldedCount(market.length, picks.length) < market.length;
  const pickRows = picks.flatMap((id) => market.filter((item) => item.registryId === id));
  // Every item with a card of its own: the rows, and the members their bundles hold.
  const everything = items.flatMap((item) => [item, ...(item.members ?? [])]);
  const selected = everything.find((item) => item.id === openId);
  const pendingRequest = useRef<typeof openRequest>(undefined);
  const revealed = useRef<string | undefined>(undefined);
  const restored = useRef<string | null>(null);
  const opened = useRef<string | null>(null);
  const results = searching
    ? searchLibrary(items, query, stay)
    : { yours: [], market: [], found: new Map<LibraryItem, LibraryItem[]>() };
  const count = results.yours.length + results.market.length;

  function select(item?: LibraryItem) {
    const id = item?.id ?? null;
    setOpenId(id);
    onOpenIdChange?.(id);
    if (id && searching) opened.current = id;
    const linked = publicKey(kind, item);
    const key = linked && market.some((entry) => publicKey(kind, entry) === linked) ? linked : null;
    restored.current = key ?? route?.key ?? null;
    route?.change(key);
  }
  function close() {
    select();
  }
  const { run, error, progress, busy } = useItemActions(everything, close);
  function track(item: LibraryItem) {
    const id = item.registryId;
    if (searching && item.source === 'market' && id) setStay((prev) => new Set(prev).add(id));
  }
  function change(text: string) {
    setQuery(text);
    setMore(false);
    setTurned(new Map());
    setStay(new Set());
    if (scroll.current) scroll.current.scrollTop = 0;
    if (text.trim()) return;
    // Leaving a search returns to what was opened from it, when the page shows its row.
    if (opened.current) land(opened.current);
    opened.current = null;
  }
  /** Open the folds that hold an item, then bring its row into view. A search has no folds. */
  function reveal(item: LibraryItem) {
    const bundle = items.find((entry) => entry.members?.includes(item));
    const row = bundle ?? item;
    const group = [personal, ...local, ...listings].find(({ rows }) => rows.includes(row));
    if (!group) return;
    if (!searching) {
      const holds = local.includes(group) ? ['installed'] : [];
      if (folds && listings.includes(group)) holds.push(EVERY_LISTING);
      if (group.rows.indexOf(row) >= group.shown) holds.push(group.fold);
      if (bundle?.fold) holds.push(bundle.fold);
      setOpen(holds);
    }
    land(item.id);
  }
  function land(id: string) {
    requestAnimationFrame(() => {
      // A listing can also be under Start here; its place in its topic comes later on the page.
      const rows = scroll.current?.querySelectorAll<HTMLElement>('[data-library-id]') ?? [];
      const row = [...rows].filter((node) => node.dataset.libraryId === id).pop();
      row?.scrollIntoView?.({ block: 'center' });
    });
  }

  useEffect(() => {
    if (route?.query) search.current?.focus();
  }, [route?.query]);
  useEffect(() => {
    const timer = setTimeout(
      () => announce(searching ? count + ' matching ' + kind + (count === 1 ? '' : 's') : ''),
      500
    );
    return () => clearTimeout(timer);
  }, [searching, count, query, kind]);

  // Wait for the requested catalog entry. A URL can only point at a real public
  // listing. Activation, review and installs always require a separate action.
  useEffect(() => {
    const request = openRequest && pendingRequest.current !== openRequest ? openRequest : undefined;
    const wanted = revealId && revealed.current !== revealId ? revealId : undefined;
    const target = everything.find((item) => item.id === (request?.id ?? wanted));
    if (target) {
      reveal(target);
      if (request) {
        pendingRequest.current = request;
        select(target);
      } else {
        revealed.current = wanted;
      }
      return;
    }
    if (!route?.key && !selected) restored.current = null;
    if (route?.key && restored.current !== route.key && !marketLoading) {
      const found = market.find((entry) => publicKey(kind, entry) === route.key);
      if (found || !loading) {
        if (found) reveal(found);
        select(found);
      }
      return;
    }
    if (openId && !selected && !loading && !marketLoading) close();
  });

  function browse() {
    opened.current = null;
    change('');
    requestAnimationFrame(() => {
      marketplace.current?.scrollIntoView?.({
        block: 'start',
        behavior: window.matchMedia?.('(prefers-reduced-motion: reduce)').matches
          ? 'auto'
          : 'smooth',
      });
      marketplace.current
        ?.querySelector<HTMLElement>('[data-library-open], [data-library-fold]')
        ?.focus({ preventScroll: true });
    });
  }
  const browseAction: RowActionItem = {
    label: 'Browse the marketplace',
    action: 'browse',
    onSelect: browse,
  };
  const addActions = props.reviewOnly
    ? props.addActions
    : kind === 'workflow'
      ? [...props.addActions, browseAction]
      : [browseAction, ...props.addActions];
  const pageActions = [...(props.pageActions ?? [])];
  if (onRefresh)
    pageActions.push({
      // Workflows ships its listing with the app, so there it reads the person's own files again.
      label: kind === 'workflow' ? 'Refresh' : 'Refresh the marketplace',
      action: kind === 'workflow' ? 'refresh' : 'refresh-marketplace',
      disabled: !!marketLoading,
      onSelect: () => {
        order.reset();
        setKept(undefined);
        onRefresh();
      },
    });
  const addLabel = props.addLabel ?? 'Add ' + kind;

  /** The rows a bundle shows under its own: all of its members, or the ones a search found. */
  function membersOf(item: LibraryItem) {
    const { members, fold } = item;
    if (!members?.length) return undefined;
    const found = results.found.get(item);
    const open = searching ? (turned.get(item.id) ?? !!found) : !!fold && isOpen(fold);
    return {
      rows: open ? (found ?? members).map((member) => row(member, true)) : null,
      eased: !searching && toggled === fold,
      toggle: () => {
        if (searching) setTurned((prev) => new Map(prev).set(item.id, !open));
        else if (fold) toggle(fold);
      },
    };
  }
  function row(item: LibraryItem, member = false) {
    return (
      <LibraryRow
        key={item.id}
        kind={kind}
        item={busy.has(item.id) ? { ...item, busy: busy.get(item.id) } : item}
        query={query}
        open={() => {
          track(item);
          select(item);
        }}
        selected={item.id === openId}
        progress={progress.get(item.id)}
        run={(target, action) => {
          track(target);
          void run(target, action);
        }}
        member={member}
        members={membersOf(item)}
      />
    );
  }
  function grid(rows: LibraryItem[]) {
    return (
      <ul role="list" className="br-library-grid">
        {rows.map((item) => row(item))}
      </ul>
    );
  }
  function head(label: string, count?: number, icon?: ReactNode) {
    return (
      <div className="br-library-head">
        {icon}
        <h3>{label}</h3>
        {count !== undefined && <span className="br-library-count">{count}</span>}
      </div>
    );
  }
  function toggle(fold: string) {
    setToggled(fold);
    setOpen([fold], !isOpen(fold));
  }
  /** The attributes of what a fold opens, and the id its control names. */
  function folded(fold: string) {
    return {
      id: kind + '-' + fold.replace(/\W+/g, '-').toLowerCase(),
      'data-eased': toggled === fold || undefined,
    };
  }
  function showAll(fold: string, total: number, noun?: string) {
    const { id } = folded(fold);
    return (
      <ShowAll
        total={total}
        noun={noun}
        expanded={isOpen(fold)}
        controls={id}
        onExpandedChange={(next) => {
          toggle(fold);
          // Folding from the foot of a long group would leave the person past it.
          const group = !next && document.getElementById(id)?.closest('section');
          if (group) requestAnimationFrame(() => group.scrollIntoView?.({ block: 'nearest' }));
        }}
      />
    );
  }
  function groupRows({ rows, fold, shown }: Group) {
    return (
      <div id={folded(fold).id}>
        {grid(isOpen(fold) ? rows : rows.slice(0, shown))}
        {shown < rows.length && showAll(fold, rows.length)}
      </div>
    );
  }
  function category(group: Group) {
    const icon = <CategoryIcon kind={kind} category={group.name} />;
    return (
      <section key={group.name}>
        {head(group.name, group.rows.length, icon)}
        {groupRows(group)}
      </section>
    );
  }
  /** One line per topic, opening its listings in place under it. */
  function topic({ name, rows, fold }: Group) {
    const expanded = isOpen(fold);
    const { id, ...eased } = folded(fold);
    return (
      <section key={name}>
        <h4>
          <button
            type="button"
            className="br-library-topic"
            data-library-fold={fold}
            aria-label={name + ', ' + rows.length + ' ' + kind + (rows.length === 1 ? '' : 's')}
            aria-describedby={expanded ? undefined : id + '-preview'}
            aria-expanded={expanded}
            aria-controls={id}
            onClick={() => toggle(fold)}
          >
            <CategoryIcon kind={kind} category={name} />
            <span className="br-library-topic-name">
              {name} <span className="br-library-count">{rows.length}</span>
            </span>
            <span className="br-library-preview" id={id + '-preview'}>
              {!expanded &&
                rows
                  .slice(0, 3)
                  .map((item) => item.name)
                  .join(', ')}
            </span>
            <ChevronRight aria-hidden />
          </button>
        </h4>
        <div className="br-library-topic-rows" id={id} {...eased} hidden={!expanded}>
          {expanded && grid(rows)}
        </div>
      </section>
    );
  }
  const create =
    props.reviewOnly || props.hideEmptyPrompt ? null : (
      <Button variant="secondary" size="sm" onClick={props.onCreate}>
        {createLabel[kind]}
      </Button>
    );
  const yours = (
    <section className="br-library-part">
      <h2>Yours</h2>
      {props.notices}
      {loading ? (
        (props.loadingContent ?? <p role="status">Loading {kind}s…</p>)
      ) : (
        <>
          {personal.rows.length > 0 && (
            <section>
              {head('Personal', personal.rows.length)}
              {groupRows(personal)}
            </section>
          )}
          {local.length > 0 && (
            <section>
              <div className="br-library-head">
                <h3>
                  <Button
                    variant="ghost"
                    size="sm"
                    className="br-library-disclosure"
                    data-library-fold="installed"
                    aria-expanded={isOpen('installed')}
                    aria-controls={folded('installed').id}
                    onClick={() => toggle('installed')}
                  >
                    Local
                    <span className="br-library-count">{installed.length + builtin.length}</span>
                    <ChevronRight aria-hidden />
                  </Button>
                </h3>
                <InfoTip
                  label="Local"
                  help={local.length === 1 ? local[0].name + '.' : copy.localHelp[kind]}
                />
                {updateAll && (
                  <Tooltip>
                    <TooltipTrigger asChild>
                      <Button
                        variant="ghost"
                        size="sm"
                        disabled={updateAll.disabled}
                        onClick={() => void updateAll.onSelect()}
                      >
                        {updateAll.label}
                      </Button>
                    </TooltipTrigger>
                    <TooltipContent>
                      Update {available.map((item) => item.name).join(', ')}
                    </TooltipContent>
                  </Tooltip>
                )}
              </div>
              <div
                className="br-library-local"
                {...folded('installed')}
                hidden={!isOpen('installed')}
              >
                {isOpen('installed') &&
                  local.map((group) => (
                    <section key={group.name}>
                      {local.length > 1 && (
                        <h4>
                          {group.name} <span className="br-library-count">{group.rows.length}</span>
                        </h4>
                      )}
                      {groupRows(group)}
                    </section>
                  ))}
              </div>
            </section>
          )}
          {!props.reviewOnly && !props.hideEmptyPrompt && !owned.length && (
            <div className="br-library-note br-library-none">
              Nothing here yet.{' '}
              <Button variant="link" className="br-library-link" onClick={props.onCreate}>
                {createLabel[kind]}
              </Button>
            </div>
          )}
        </>
      )}
      {props.afterYours}
    </section>
  );
  const listingsPart = (
    <section className="br-library-part" ref={marketplace}>
      <div className="br-library-title">
        <h2>Marketplace</h2>
        <InfoTip
          label="the marketplace"
          help={[copy.market, freshness(registry)].filter(Boolean).join(' ')}
        />
        {registry && !registry.live && <span className="br-library-count">{copy.offline}</span>}
        <BrowserLink url="https://biorouter.ucsf.edu/baam.html">{copy.openInBrowser}</BrowserLink>
      </div>
      {marketLoading && <p role="status">Loading marketplace…</p>}
      {!marketLoading && !market.length && (
        <div className="br-library-empty">
          No listings available.{' '}
          {onRefresh && (
            <Button variant="secondary" size="sm" onClick={onRefresh}>
              Retry
            </Button>
          )}
        </div>
      )}
      {(byTopic || folds) && pickRows.length > 0 && (
        <section>
          {head('Start here')}
          {grid(pickRows)}
        </section>
      )}
      {byTopic ? (
        <section className="br-library-topics">
          {head('Browse by topic', market.length)}
          {listings.map(topic)}
        </section>
      ) : folds ? (
        <div className="br-library-every">
          <div {...folded(EVERY_LISTING)} hidden={!isOpen(EVERY_LISTING)}>
            {isOpen(EVERY_LISTING) && listings.map(category)}
          </div>
          {showAll(EVERY_LISTING, market.length, kind + 's')}
        </div>
      ) : (
        listings.map(category)
      )}
    </section>
  );
  const resultsPart = (
    <section className="br-library-part" aria-label="Search results">
      {props.notices}
      {results.yours.length > 0 && (
        <section>
          {head('Yours', results.yours.length)}
          {grid(results.yours)}
        </section>
      )}
      {results.market.length > 0 && (
        <section>
          {head('Marketplace', results.market.length)}
          {grid(more ? results.market : results.market.slice(0, 8))}
          {!more && results.market.length > 8 && (
            <Button variant="ghost" size="sm" className="br-show-all" onClick={() => setMore(true)}>
              Show {results.market.length - 8} more
              <ChevronDown aria-hidden />
            </Button>
          )}
        </section>
      )}
      {!count && (
        <div className="br-library-empty">
          {loading || marketLoading ? (
            'Searching…'
          ) : (
            <>
              Nothing matches “{query.trim()}” here or in the marketplace. {create}
            </>
          )}
        </div>
      )}
      {route && (
        <CrossMatches load={registry} kind={kind} navigate={route.navigate} query={query} />
      )}
    </section>
  );
  return (
    <div ref={panel} className="br-library" data-preview-area="body">
      <div data-preview-area="header" className="br-library-band">
        <PageHeader
          title={title}
          info={props.info}
          actions={
            <>
              {props.headerActions}
              <FilterInput
                ref={search}
                value={query}
                onValueChange={change}
                label={props.filterLabel ?? 'Search ' + kind + 's and the marketplace'}
                placeholder={'Search ' + kind + 's'}
                findShortcut={!selected}
                className="br-library-search"
              />
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button variant="secondary" className="br-library-add" aria-label={addLabel}>
                    <Plus aria-hidden />
                    <span>{addLabel}</span>
                    <ChevronDown aria-hidden />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                  <RowActionMenuItems items={addActions} />
                </DropdownMenuContent>
              </DropdownMenu>
              {pageActions.length > 0 && (
                <PageHeaderMenu items={pageActions} label={props.moreLabel} />
              )}
            </>
          }
        />
      </div>
      <div
        data-preview-area="transcript"
        data-library-scroll=""
        className="br-library-scroll"
        ref={scroll}
        tabIndex={-1}
      >
        <div className="br-library-measure">
          <div className="sr-only" role="status" aria-live="polite">
            {announcement}
          </div>
          {error && !selected && (
            <p role="alert" className="br-library-error">
              {error.message}
            </p>
          )}
          {searching ? (
            resultsPart
          ) : (
            <>
              {yours}
              {!props.reviewOnly && listingsPart}
            </>
          )}
        </div>
      </div>
      {selected && (
        <LibraryCard
          key={selected.id}
          item={busy.has(selected.id) ? { ...selected, busy: busy.get(selected.id) } : selected}
          kind={kind}
          panel={panel}
          progress={progress.get(selected.id)}
          actionError={error?.id === selected.id ? error.message : undefined}
          close={close}
          open={select}
          run={run}
          onTag={(tag) => {
            close();
            change(tag);
            requestAnimationFrame(() => search.current?.focus());
          }}
        />
      )}
    </div>
  );
}
