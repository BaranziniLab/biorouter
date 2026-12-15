import {
  createContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ComponentProps,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from 'react';
import { namesFigure, quickStarts, useAskedFigure } from '../../a2ui/composerDraft';
import { toggleQuickLook, useQuickLooks } from '../../a2ui/figureLooks';
import { toastError } from '../../toasts';
import { Check, Copy, MessageSquarePlus, MoreHorizontal, PanelRight } from '../icons/app-icons';
import { Button } from '../ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '../ui/dropdown-menu';
import { lastInputWasKey } from '../ui/inputTrail';
import { useSurfaceTriggerHint } from '../ui/surfaceTriggerHint';
import { Tooltip, TooltipContent, TooltipTrigger } from '../ui/Tooltip';
import type { PictureKind } from './figureFile';
import type { QuickLook } from './quickLooks';
import type { FigureAction, FigureState } from './frameMessages';
import './inline-artifact.css';

/** What the figure in a block can do. The frame of a page and a chart the app draws publish one. */
export interface FigureControls {
  /** None until the figure says what it can do. */
  state?: FigureState;
  do?: (what: FigureAction) => void;
  /** Its data as tab separated rows, or its source. */
  data?: () => Promise<string | null>;
  save?: (kind: PictureKind) => Promise<boolean>;
  open?: () => void;
  /** The quick looks that change something in it. */
  looks?: readonly QuickLook[];
}

/** What the block around a page gives it, and where the page says what it can do. */
export interface FigureSlot {
  publish: (controls: FigureControls | null) => void;
  /** The figure in words, for a screen reader. */
  description?: string;
  quick: readonly QuickLook[];
  /** The looks the chat keeps for it are being read, and it is drawn once they are known. */
  waiting?: boolean;
}
export const FigureSlotContext = createContext<FigureSlot | null>(null);

export interface ArtifactActionsProps {
  title: string;
  /** A live chat only. */
  onAsk?: () => void;
  copy: () => Promise<boolean>;
  copyKind: 'picture' | 'text';
  onOpen?: () => void;
  state?: FigureState;
  do?: (what: FigureAction) => void;
  copyData?: () => Promise<boolean>;
  save?: (kind: PictureKind) => Promise<boolean>;
}

/** Narrower than this, or under a finger, the row is the menu alone. */
const COMPACT_BELOW = 480;
const DONE_MS = 1200;

/** The width of an element, 0 until it is laid out. Read before the first paint. */
export function useWidth(ref: RefObject<HTMLElement | null>): number {
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const element = ref.current;
    if (!element) return;
    const read = () => setWidth(element.clientWidth);
    read();
    if (typeof ResizeObserver !== 'function') return;
    const watch = new ResizeObserver(read);
    watch.observe(element);
    return () => watch.disconnect();
  }, [ref]);
  return width;
}

function useTouch(): boolean {
  const query = () =>
    typeof window.matchMedia === 'function' ? window.matchMedia('(hover: none)') : null;
  const [touch, setTouch] = useState(() => query()?.matches === true);
  useEffect(() => {
    const media = query();
    const tell = () => setTouch(media?.matches === true);
    media?.addEventListener?.('change', tell);
    return () => media?.removeEventListener?.('change', tell);
  }, []);
  return touch;
}

/** Focus that went into the figure's page by keyboard shows the row; a press in it does not. */
function useKeyFocus(row: RefObject<HTMLElement | null>) {
  useEffect(() => {
    const block = row.current?.closest<HTMLElement>('[data-figure-block]');
    if (!block) return;
    const enter = () => {
      const held = document.activeElement;
      if (held instanceof HTMLIFrameElement && block.contains(held) && lastInputWasKey())
        block.dataset.keyFocus = '';
    };
    const leave = () => delete block.dataset.keyFocus;
    window.addEventListener('blur', enter);
    window.addEventListener('focus', leave);
    block.addEventListener('pointerleave', leave);
    return () => {
      window.removeEventListener('blur', enter);
      window.removeEventListener('focus', leave);
      block.removeEventListener('pointerleave', leave);
    };
  }, [row]);
}

function RowButton({ label, children, ...props }: ComponentProps<'button'> & { label: string }) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button type="button" aria-label={label} {...props}>
          {children}
        </button>
      </TooltipTrigger>
      <TooltipContent side="top">{label}</TooltipContent>
    </Tooltip>
  );
}

const glyph = { width: 16, height: 16, 'aria-hidden': true } as const;

/**
 * What a person can do with a figure in an answer (hover.md 3): four quiet buttons on the title's
 * own line, there while the pointer or the keyboard is in the figure, with the rest in one menu.
 * Nothing stands at rest, and what a figure cannot do is not listed.
 */
export function ArtifactActions({
  title,
  onAsk,
  copy,
  copyKind,
  onOpen,
  state,
  do: act,
  copyData,
  save,
}: ArtifactActionsProps) {
  const row = useRef<HTMLDivElement>(null);
  const [compact, setCompact] = useState(false);
  const touch = useTouch();
  const [menuOpen, setMenuOpen] = useState(false);
  const [done, setDone] = useState<'' | 'Copied' | 'Saved'>('');
  const [from, setFrom] = useState<'copy' | 'more'>('copy');
  const [busy, setBusy] = useState(false);
  const [stop, setStop] = useState('');
  const timer = useRef(0);
  // Ask and Open go somewhere: the menu must not take the focus back from there.
  const left = useRef(false);
  const mounted = useRef(true);
  const hint = useSurfaceTriggerHint(menuOpen);
  useKeyFocus(row);

  useLayoutEffect(() => {
    const block = row.current?.parentElement;
    if (!block) return;
    const read = () => setCompact(block.clientWidth > 0 && block.clientWidth < COMPACT_BELOW);
    read();
    if (typeof ResizeObserver !== 'function') return;
    const watch = new ResizeObserver(read);
    watch.observe(block);
    return () => watch.disconnect();
  }, []);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      window.clearTimeout(timer.current);
    };
  }, []);
  // A press in the figure's own page is not seen here; the window only loses focus.
  useEffect(() => {
    if (!menuOpen) return;
    const close = () => setMenuOpen(false);
    window.addEventListener('blur', close);
    return () => window.removeEventListener('blur', close);
  }, [menuOpen]);

  async function run(
    at: 'copy' | 'more',
    what: 'Copied' | 'Saved',
    work: () => Promise<boolean>
  ): Promise<void> {
    if (busy) return;
    setBusy(true);
    const ok = await work().catch(() => false);
    if (!mounted.current) return;
    setBusy(false);
    if (!ok) {
      toastError(
        what === 'Copied'
          ? { title: 'Could not copy', msg: title }
          : { title: 'Could not save the picture', msg: title }
      );
      return;
    }
    window.clearTimeout(timer.current);
    setFrom(at);
    setDone(what);
    timer.current = window.setTimeout(() => setDone(''), DONE_MS);
  }

  const go = (where: () => void) => {
    left.current = true;
    where();
  };

  const small = compact || touch;
  const can = state?.can ?? [];
  const table = state?.shows === 'table';
  const changed = act ? (table ? 'Show plot' : state?.zoomed ? 'Reset zoom' : '') : '';
  const word = can.includes('source') ? 'source' : 'data';
  const shows = act && (can.includes('table') || can.includes('source'));
  const copies = copyData && can.includes('copy');
  const svg = save && can.includes('svg');
  const png = save && can.includes('png');
  const own = shows || copies || svg || png;
  const copyLabel = copyKind === 'picture' ? 'Copy picture' : 'Copy';
  const more = small || own;

  // One Tab stop for the row; the arrows move in it.
  const keys = [
    changed && 'changed',
    !small && onAsk && 'ask',
    !small && 'copy',
    !small && onOpen && 'open',
    more && 'more',
  ].filter((key): key is string => !!key);
  const current = keys.includes(stop) ? stop : keys[0];
  const roving = (key: string) => ({
    'data-key': key,
    tabIndex: key === current ? 0 : -1,
    onFocus: () => setStop(key),
  });
  function move(event: KeyboardEvent<HTMLDivElement>) {
    const at = keys.indexOf((event.target as HTMLElement).dataset.key ?? '');
    const last = keys.length - 1;
    const next =
      event.key === 'ArrowRight'
        ? Math.min(last, at + 1)
        : event.key === 'ArrowLeft'
          ? Math.max(0, at - 1)
          : event.key === 'Home'
            ? 0
            : event.key === 'End'
              ? last
              : -1;
    if (at < 0 || next < 0) return;
    event.preventDefault();
    row.current?.querySelector<HTMLElement>(`[data-key="${keys[next]}"]`)?.focus();
  }

  const check = (at: 'copy' | 'more', icon: ReactNode) =>
    done && from === at ? <Check {...glyph} /> : icon;
  return (
    <div
      ref={row}
      className="br-figure-row"
      role="toolbar"
      aria-label="Figure actions"
      data-open={menuOpen || undefined}
      data-changed={changed ? '' : undefined}
      data-compact={small || undefined}
      data-touch={touch || undefined}
      data-busy={busy || undefined}
      onKeyDown={move}
    >
      {changed && (
        <button
          type="button"
          className="br-figure-back"
          onClick={() => act?.(table ? 'plot' : 'reset')}
          {...roving('changed')}
        >
          {changed}
        </button>
      )}
      {!small && onAsk && (
        <RowButton label="Ask about it" onClick={onAsk} {...roving('ask')}>
          <MessageSquarePlus {...glyph} />
        </RowButton>
      )}
      {!small && (
        <RowButton
          label={copyLabel}
          onClick={() => void run('copy', 'Copied', copy)}
          {...roving('copy')}
        >
          {check('copy', <Copy {...glyph} />)}
        </RowButton>
      )}
      {!small && onOpen && (
        <RowButton label="Open in the side panel" onClick={onOpen} {...roving('open')}>
          <PanelRight {...glyph} />
        </RowButton>
      )}
      {more && (
        <DropdownMenu open={menuOpen} onOpenChange={setMenuOpen}>
          <Tooltip {...hint.tooltip}>
            <TooltipTrigger asChild {...hint.trigger}>
              <DropdownMenuTrigger asChild>
                <button type="button" aria-label="More" {...roving('more')}>
                  {check('more', <MoreHorizontal {...glyph} />)}
                </button>
              </DropdownMenuTrigger>
            </TooltipTrigger>
            <TooltipContent side="top">More</TooltipContent>
          </Tooltip>
          <DropdownMenuContent
            align="end"
            sideOffset={6}
            className="min-w-[160px] max-w-[280px]"
            onCloseAutoFocus={(event) => {
              if (left.current) event.preventDefault();
              left.current = false;
            }}
          >
            {small && (
              <>
                {onAsk && (
                  <DropdownMenuItem action="ask" onSelect={() => go(onAsk)}>
                    Ask about it
                  </DropdownMenuItem>
                )}
                <DropdownMenuItem action="copy" onSelect={() => void run('more', 'Copied', copy)}>
                  {copyLabel}
                </DropdownMenuItem>
                {onOpen && (
                  <DropdownMenuItem action="open" onSelect={() => go(onOpen)}>
                    Open in the side panel
                  </DropdownMenuItem>
                )}
                {own && <DropdownMenuSeparator />}
              </>
            )}
            {shows && (
              <DropdownMenuItem action="details" onSelect={() => act?.(table ? 'plot' : 'table')}>
                {table ? 'Show plot' : `Show ${word}`}
              </DropdownMenuItem>
            )}
            {copies && (
              <DropdownMenuItem action={null} onSelect={() => void run('more', 'Copied', copyData)}>
                Copy {word}
              </DropdownMenuItem>
            )}
            {(shows || copies) && (svg || png) && <DropdownMenuSeparator />}
            {svg && (
              <DropdownMenuItem
                action={null}
                onSelect={() => void run('more', 'Saved', () => save('svg'))}
              >
                Save as SVG
              </DropdownMenuItem>
            )}
            {png && (
              <DropdownMenuItem
                action="save"
                onSelect={() => void run('more', 'Saved', () => save('png'))}
              >
                Save as PNG
              </DropdownMenuItem>
            )}
          </DropdownMenuContent>
        </DropdownMenu>
      )}
      <span role="status" className="sr-only">
        {done}
      </span>
    </div>
  );
}

const LOOKS: readonly [QuickLook, string][] = [
  ['larger', 'Larger text'],
  ['fewer', 'Fewer labels'],
  ['other', 'Other colors'],
];

/**
 * Above the composer's field while its draft is about a figure (artifacts.md 3.7): what is most often
 * asked, written for the person, and the ways to draw the figure again in its place. Nothing is sent.
 */
export function FigureChips({
  sessionId,
  draft,
  onDraft,
}: {
  sessionId: string | null;
  draft: string;
  onDraft: (draft: string) => void;
}) {
  const figure = useAskedFigure(sessionId);
  const chosen = useQuickLooks(figure?.id ?? '');
  if (!figure || !namesFigure(draft, figure)) return null;
  const starts = quickStarts(draft, figure);
  // A choice that is on can always be taken off.
  const looks = LOOKS.filter(([look]) => figure.looks.includes(look) || chosen.includes(look));
  if (!looks.length && !starts.length) return null;
  return (
    <div className="br-figure-chips" role="group" aria-label={`About ${figure.title}`}>
      {starts.map(([label, words]) => (
        <Button
          key={label}
          type="button"
          variant="secondary"
          size="sm"
          onClick={() => onDraft(words)}
        >
          {label}
        </Button>
      ))}
      {looks.map(([look, label]) => (
        <Button
          key={look}
          type="button"
          variant="secondary"
          size="sm"
          aria-pressed={chosen.includes(look)}
          onClick={() => toggleQuickLook(figure.id, look)}
        >
          {label}
        </Button>
      ))}
    </div>
  );
}
