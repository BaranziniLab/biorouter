import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { useInRouterContext, useLocation, useNavigate } from 'react-router-dom';
import { PageHeader, PageHeaderMenu } from '../Layout/PageHeader';
import { ChevronDown, ChevronRight, Plus } from '../icons/app-icons';
import { Button } from '../ui/button';
import { DropdownMenu, DropdownMenuContent, DropdownMenuTrigger } from '../ui/dropdown-menu';
import { FilterInput } from '../ui/filter-input';
import { RowActionMenuItems } from '../ui/row-actions';
import { Tooltip, TooltipContent, TooltipTrigger } from '../ui/Tooltip';
import { CategoryIcon } from './Artwork';
import { CrossMatches, type CrossProps } from './CrossMatches';
import { BrowserLink, LibraryCard } from './LibraryCard';
import { LibraryRow } from './LibraryRow';
import { getExtensionDetails } from './catalog';
import { categories } from './glyphs';
import { publicKey, searchLibrary, titles } from './search';
import type { LibraryItem, LibraryPageProps } from './types';
import { grouped, useFolds, useItemActions } from './useLibraryState';
import './library.css';

const createLabel = {
  skill: 'Write a skill…',
  extension: 'Custom extension…',
  workflow: 'Create a workflow',
};
const personalHelp = {
  skill: 'Written or imported by you',
  extension: 'Made or added by you',
  workflow: 'Made by you',
};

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

function freshness(load: LibraryPageProps['registry']) {
  if (!load) return '';
  const date = load.fetchedAt && new Date(load.fetchedAt);
  const stamp =
    date &&
    Number.isFinite(date.getTime()) &&
    date.toLocaleDateString(undefined, { day: 'numeric', month: 'short', year: 'numeric' });
  if (load.live) return stamp ? 'Checked ' + stamp + '.' : 'Checked just now.';
  return stamp
    ? 'Offline. Showing the catalog saved ' + stamp + '.'
    : 'Offline. Showing the bundled catalog.';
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
  const [announcement, announce] = useState('');
  const [stay, setStay] = useState(new Set<string>());
  const [placeholder, setPlaceholder] = useState('Search ' + kind + 's and the marketplace');
  const { isOpen, setOpen } = useFolds(kind);
  const searching = !!query.trim();
  const items = props.items.map((item) => {
    if (kind !== 'extension' || !item.registryId || item.category) return item;
    return { ...item, category: getExtensionDetails(item.registryId, item.version)?.domain };
  });
  const owned = items.filter((item) => item.source !== 'market');
  const market = items.filter((item) => item.source === 'market');
  const personal = owned.filter((item) => item.source === 'personal');
  const builtin = owned.filter((item) => item.source === 'builtin');
  const installed = owned.filter((item) => item.source === 'installed');
  const available = installed.filter((item) => item.updateVersion);
  const [priority, setPriority] = useState<string[] | null>(null);
  if (!priority && installed.length && !loading) setPriority(available.map((item) => item.id));
  if (priority)
    installed.sort((a, b) => Number(priority.includes(b.id)) - Number(priority.includes(a.id)));
  const groups = grouped(installed, 'From the marketplace', ['From the marketplace']);
  const listings = grouped(
    market,
    'Other',
    kind === 'skill' ? ['Core', 'Biomedical', 'Developer'] : Object.keys(categories[kind])
  );
  const selected = items.find((item) => item.id === openId);
  const pendingRequest = useRef<typeof openRequest>(undefined);
  const revealed = useRef<string | undefined>(undefined);
  const restored = useRef<string | null>(null);
  const results = searching ? searchLibrary(items, query, stay) : { yours: [], market: [] };
  const count = results.yours.length + results.market.length;

  function select(item?: LibraryItem) {
    const id = item?.id ?? null;
    setOpenId(id);
    onOpenIdChange?.(id);
    const linked = publicKey(kind, item);
    const key = linked && market.some((entry) => publicKey(kind, entry) === linked) ? linked : null;
    restored.current = key ?? route?.key ?? null;
    route?.change(key);
  }
  function close() {
    select();
  }
  const { run, error, progress, busy } = useItemActions(items, close);
  function track(item: LibraryItem) {
    const id = item.registryId;
    if (searching && item.source === 'market' && id) setStay((prev) => new Set(prev).add(id));
  }
  function change(text: string) {
    setQuery(text);
    setMore(false);
    setStay(new Set());
    if (scroll.current) scroll.current.scrollTop = 0;
  }

  useLayoutEffect(() => {
    const field = search.current;
    if (!field) return;
    const update = () => {
      const width = field.clientWidth;
      const basic = 'Search ' + kind + 's';
      setPlaceholder(
        width && width < 155
          ? 'Search'
          : width && width < 270
            ? basic
            : basic + ' and the marketplace'
      );
    };
    update();
    const observer = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(update) : null;
    observer?.observe(field);
    return () => observer?.disconnect();
  }, [kind]);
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
    const reveal = revealId && revealed.current !== revealId ? revealId : undefined;
    const target = items.find((item) => item.id === (request?.id ?? reveal));
    if (target) {
      if (target.source === 'builtin') setOpen(['installed', 'builtin']);
      if (target.source === 'installed') setOpen(['installed']);
      if (target.source === 'market') setOpen(['category:' + (target.category || 'Other')]);
      if (request) {
        pendingRequest.current = request;
        select(target);
      } else {
        revealed.current = reveal;
        requestAnimationFrame(() => {
          const row = Array.from(
            scroll.current?.querySelectorAll<HTMLElement>('[data-library-id]') ?? []
          ).find((node) => node.dataset.libraryId === target.id);
          row?.scrollIntoView?.({ block: 'nearest' });
        });
      }
      return;
    }
    if (!route?.key && !selected) restored.current = null;
    if (route?.key && restored.current !== route.key && !marketLoading) {
      const found = market.find((entry) => publicKey(kind, entry) === route.key);
      if (found || !loading) {
        if (found) setOpen(['category:' + (found.category ?? 'Other')]);
        select(found);
      }
      return;
    }
    if (openId && !selected && !loading && !marketLoading) close();
  });

  function browse() {
    change('');
    requestAnimationFrame(() => {
      marketplace.current?.scrollIntoView?.({
        block: 'start',
        behavior: window.matchMedia?.('(prefers-reduced-motion: reduce)').matches
          ? 'auto'
          : 'smooth',
      });
      marketplace.current
        ?.querySelector<HTMLElement>('[data-library-open]')
        ?.focus({ preventScroll: true });
    });
  }
  const browseAction = { label: 'Browse the marketplace', onSelect: browse };
  const addActions = props.reviewOnly
    ? props.addActions
    : kind === 'workflow'
      ? [...props.addActions, browseAction]
      : [browseAction, ...props.addActions];
  const pageActions = [...(props.pageActions ?? [])];
  if (onRefresh)
    pageActions.push({
      label: 'Refresh the marketplace',
      disabled: !!marketLoading,
      onSelect: () => {
        setPriority(null);
        onRefresh();
      },
    });
  const addLabel = props.addLabel ?? 'Add ' + kind;

  function grid(rows: LibraryItem[]) {
    return (
      <ul role="list" className="br-library-grid">
        {rows.map((item) => (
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
          />
        ))}
      </ul>
    );
  }
  function head(label: string, rows: LibraryItem[], help?: string, icon?: ReactNode) {
    return (
      <div className="br-library-head">
        {icon}
        <h3>{label}</h3>
        <span className="br-library-count">{rows.length}</span>
        {help && <span className="br-library-help">{help}</span>}
      </div>
    );
  }
  function fold(key: string, label: string, count: number) {
    return (
      <Button
        variant="ghost"
        size="sm"
        className="br-library-disclosure"
        data-library-fold={key}
        aria-expanded={isOpen(key)}
        aria-controls={kind + '-' + key}
        onClick={() => setOpen([key], !isOpen(key))}
      >
        {label}
        <span className="br-library-count">{count}</span>
        <ChevronRight aria-hidden />
      </Button>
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
      {kind !== 'workflow' && (
        <div className="br-library-note">
          {props.scopeNote ??
            'What you turn on or off here applies to every new chat. To change one chat, use + in its composer.'}
        </div>
      )}
      {props.notices}
      {loading ? (
        (props.loadingContent ?? <p role="status">Loading {kind}s…</p>)
      ) : (
        <>
          {!props.reviewOnly && (!props.hideEmptyPrompt || personal.length > 0) && (
            <section>
              {head('Personal', personal, personalHelp[kind])}
              {personal.length ? (
                grid(personal)
              ) : (
                <div className="br-library-empty">Nothing here yet. {create}</div>
              )}
            </section>
          )}
          <section>
            <div className="br-library-head">
              <h3>{fold('installed', 'Local', installed.length + builtin.length)}</h3>
              <span className="br-library-help">
                {kind === 'workflow'
                  ? 'Added from the marketplace'
                  : 'Installed from the marketplace, or built into Biorouter'}
              </span>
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
              id={kind + '-installed'}
              hidden={!isOpen('installed')}
            >
              {isOpen('installed') && (
                <>
                  {!groups.length && (
                    <p className="br-library-empty">Nothing installed from the marketplace yet.</p>
                  )}
                  {groups.map(([name, rows]) => (
                    <section key={name}>
                      <h4>
                        {name} <span className="br-library-count">{rows.length}</span>
                      </h4>
                      {grid(rows)}
                    </section>
                  ))}
                  {builtin.length > 0 && (
                    <section>
                      <h4>{fold('builtin', 'Built into Biorouter', builtin.length)}</h4>
                      <div hidden={!isOpen('builtin')} id={kind + '-builtin'}>
                        {isOpen('builtin') && grid(builtin)}
                      </div>
                    </section>
                  )}
                </>
              )}
            </div>
          </section>
        </>
      )}
      {props.afterYours}
    </section>
  );
  const listingsPart = (
    <section className="br-library-part" ref={marketplace}>
      <h2>Marketplace</h2>
      <div className="br-library-note">
        From BAAM, the Biorouter AI Agent Marketplace. {props.marketNote ?? freshness(registry)}{' '}
        <BrowserLink url="https://biorouter.ucsf.edu/baam.html">Open in browser</BrowserLink>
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
      {listings.map(([category, rows]) => {
        const key = 'category:' + category;
        const expanded = isOpen(key);
        return (
          <section key={category}>
            {head(category, rows, undefined, <CategoryIcon kind={kind} category={category} />)}
            {grid(expanded ? rows : rows.slice(0, 6))}
            {rows.length > 6 && (
              <Button
                variant="ghost"
                size="sm"
                className="br-library-more"
                aria-expanded={expanded}
                onClick={() => setOpen([key], !expanded)}
              >
                {expanded ? 'Show fewer' : 'Show all ' + rows.length}
                <ChevronDown aria-hidden />
              </Button>
            )}
          </section>
        );
      })}
    </section>
  );
  const resultsPart = (
    <section className="br-library-part" aria-label="Search results">
      {props.notices}
      {results.yours.length > 0 && (
        <section>
          {head('Yours', results.yours)}
          {grid(results.yours)}
        </section>
      )}
      {results.market.length > 0 && (
        <section>
          {head('Marketplace', results.market)}
          {grid(more ? results.market : results.market.slice(0, 8))}
          {!more && results.market.length > 8 && (
            <Button
              variant="ghost"
              size="sm"
              className="br-library-more"
              onClick={() => setMore(true)}
            >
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
                placeholder={placeholder}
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
