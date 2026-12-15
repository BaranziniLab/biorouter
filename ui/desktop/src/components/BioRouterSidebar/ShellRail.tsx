import {
  useLayoutEffect,
  useRef,
  useState,
  type ComponentType,
  type CSSProperties,
  type KeyboardEvent,
} from 'react';
import { createPortal } from 'react-dom';
import { keyAria, keyHint } from '../../shortcuts/hint';
import type { CommandId } from '../../shortcuts/registry';
import { isBrowserSurface } from '../../utils/surface';
import { attentionBadgeText } from '../crew/attention/crewAttention';
import { LayoutGrid, PanelLeftIcon } from '../icons/app-icons';
import { BioRouterMark } from '../icons/BioRouterMark';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '../ui/dropdown-menu';
import { useSidebar } from '../ui/sidebar';
import EnvironmentBadge from './EnvironmentBadge';
import './rail.css';

export type RailItem = {
  path: string;
  label: string;
  icon: ComponentType<{ className?: string }>;
  active: boolean;
  unread: number;
  accessibleLabel: string;
  testId: string;
  /** The command that opens it, for its key. */
  command?: CommandId;
  onSelect: () => void;
  onPreload?: () => void;
};

function heightMode() {
  if (window.innerHeight >= 770) return 'normal';
  return window.innerHeight < 706 ? 'folded' : 'compact';
}

function position(index: number): CSSProperties {
  return { '--rail-index': index } as CSSProperties;
}

function moveFocus(event: KeyboardEvent<HTMLElement>) {
  if (event.key !== 'ArrowUp' && event.key !== 'ArrowDown') return;
  const controls = Array.from(
    event.currentTarget.querySelectorAll<HTMLButtonElement>('.shell-btn')
  );
  const index = controls.findIndex((button) => button === document.activeElement);
  if (index < 0) return;
  event.preventDefault();
  controls[index + (event.key === 'ArrowDown' ? 1 : -1)]?.focus();
}

function Count({ value }: { value: number }) {
  return value > 0 ? (
    <span className="shell-badge" aria-hidden>
      {attentionBadgeText(value)}
    </span>
  ) : null;
}

// A single label and highlight can follow the pointer over the gap between buttons.
function useRailHint() {
  const fill = useRef<HTMLDivElement>(null);
  const tip = useRef<HTMLDivElement>(null);
  const dwell = useRef<number>(0);
  const grace = useRef<number>(0);
  const hiddenAt = useRef(-Infinity);
  const target = useRef<HTMLButtonElement | null>(null);

  function hide() {
    window.clearTimeout(dwell.current);
    window.clearTimeout(grace.current);
    if (tip.current?.hasAttribute('data-open')) hiddenAt.current = performance.now();
    tip.current?.removeAttribute('data-open');
    fill.current?.removeAttribute('data-open');
    target.current = null;
  }

  function release(button: HTMLButtonElement) {
    if (button !== target.current) return;
    window.clearTimeout(dwell.current);
    window.clearTimeout(grace.current);
    grace.current = window.setTimeout(hide, 100);
  }

  function show(button: HTMLButtonElement, keyboard: boolean) {
    const label = tip.current;
    const highlight = fill.current;
    if (!label || !highlight) return;
    window.clearTimeout(grace.current);
    window.clearTimeout(dwell.current);
    target.current = button;
    const box = button.getBoundingClientRect();
    const glide = label.hasAttribute('data-open');
    const instant = keyboard || glide || performance.now() - hiddenAt.current < 300;
    highlight.toggleAttribute('data-glide', highlight.hasAttribute('data-open'));
    highlight.style.transform =
      'translate3d(' + button.offsetLeft + 'px,' + button.offsetTop + 'px,0)';
    highlight.toggleAttribute('data-open', true);
    const reveal = () => {
      if (target.current !== button || !button.isConnected) return;
      const faces = label.querySelectorAll<HTMLElement>('.shell-tip-face');
      const next = faces[0].hasAttribute('data-on') ? 1 : 0;
      const face = faces[next];
      face.firstElementChild!.textContent = button.dataset.label ?? '';
      face.lastElementChild!.textContent = button.dataset.shortcut ?? '';
      label.style.width = Math.ceil(face.getBoundingClientRect().width + 20) + 'px';
      label.style.transform = 'translate3d(82px,' + (box.top + box.height / 2 - 14) + 'px,0)';
      label.toggleAttribute('data-glide', glide);
      label.toggleAttribute('data-enter', !instant);
      faces[1 - next].removeAttribute('data-on');
      face.toggleAttribute('data-on', true);
      label.toggleAttribute('data-open', true);
    };
    if (instant) reveal();
    else dwell.current = window.setTimeout(reveal, 250);
  }

  useLayoutEffect(() => hide, []);
  return { fill, tip, hide, release, show };
}

export function ShellRail({
  primary,
  components,
  settings,
}: {
  primary: RailItem[];
  components: RailItem[];
  settings: RailItem;
}) {
  const { toggleSidebar, isMobile, open, openMobile } = useSidebar();
  const expanded = isMobile ? openMobile : open;
  const [mode, setMode] = useState(heightMode);
  const [menu, setMenu] = useState(false);
  const rail = useRef<HTMLElement>(null);
  const transferFocus = useRef(false);
  const hint = useRailHint();
  const mac = window.electron?.platform === 'darwin';
  const desktop = !isBrowserSurface();
  const folded = mode === 'folded';

  const updateHeight = useRef<() => void>(null);
  useLayoutEffect(() => {
    updateHeight.current = () => {
      hint.hide();
      const next = heightMode();
      if (next === mode) return;
      const focused = document.activeElement;
      transferFocus.current =
        folded !== (next === 'folded') &&
        (menu ||
          (focused instanceof HTMLElement &&
            !!rail.current?.contains(focused) &&
            focused.dataset.group === 'components'));
      setMenu(false);
      setMode(next);
    };
  });

  // A width watcher can commit a render earlier in this same resize event.
  // Re-registering then removes our pending listener from the dispatch and
  // leaves Models behind Settings until another resize.
  useLayoutEffect(() => {
    const resize = () => updateHeight.current?.();
    window.addEventListener('resize', resize);
    return () => window.removeEventListener('resize', resize);
  }, []);

  useLayoutEffect(() => {
    if (!transferFocus.current) return;
    transferFocus.current = false;
    const buttons = rail.current?.querySelectorAll<HTMLButtonElement>('[data-group="components"]');
    if (buttons?.length)
      (Array.from(buttons).find((b) => b.hasAttribute('aria-current')) ?? buttons[0]).focus();
  }, [mode]);

  const square = (entry: RailItem, group: string, i: number) => (
    <button
      key={entry.path}
      className="shell-btn"
      type="button"
      data-group={group}
      style={position(i)}
      aria-current={entry.active ? 'page' : undefined}
      aria-label={entry.accessibleLabel}
      data-label={entry.label}
      data-shortcut={entry.command && keyHint(entry.command)}
      aria-keyshortcuts={entry.command && keyAria(entry.command)}
      data-testid={entry.testId}
      onMouseEnter={entry.onPreload}
      onFocus={entry.onPreload}
      onClick={entry.onSelect}
    >
      <entry.icon className="shell-ico" />
      <Count value={entry.unread} />
    </button>
  );
  const componentUnread = components.reduce((n, item) => n + item.unread, 0);
  const active = components.find((item) => item.active);
  const buttonFor = (target: EventTarget | null) =>
    target instanceof Element ? target.closest<HTMLButtonElement>('button.shell-btn') : null;
  return (
    <nav
      ref={rail}
      className="shell-rail"
      data-mode={mode}
      data-window-buttons={mac && desktop ? '' : undefined}
      aria-label="Main"
      onPointerOver={(event) => {
        const button = buttonFor(event.target);
        if (button && !menu && event.pointerType !== 'touch') hint.show(button, false);
      }}
      onPointerOut={(event) => {
        const button = buttonFor(event.target);
        if (button) hint.release(button);
      }}
      onFocus={(event) => {
        const button = buttonFor(event.target);
        if (!menu && button?.matches(':focus-visible')) hint.show(button, true);
      }}
      onBlur={(event) => {
        const button = buttonFor(event.target);
        if (button) hint.release(button);
      }}
      onKeyDown={(event) => {
        if (event.key === 'Escape') hint.hide();
        else moveFocus(event);
      }}
      onClickCapture={hint.hide}
    >
      <BioRouterMark className="shell-mark" />
      <EnvironmentBadge />
      <div className="shell-hover" aria-hidden ref={hint.fill} />
      {primary.map((item, i) => square(item, 'primary', i))}
      {folded ? (
        <DropdownMenu
          open={menu}
          onOpenChange={(next) => {
            hint.hide();
            setMenu(next);
          }}
        >
          <DropdownMenuTrigger asChild>
            <button
              type="button"
              className="shell-btn"
              data-label="Components"
              data-group="components"
              style={position(0)}
              aria-label={[
                'Components',
                active?.label,
                componentUnread ? componentUnread + ' waiting' : undefined,
              ]
                .filter(Boolean)
                .join(', ')}
              aria-current={active ? 'page' : undefined}
            >
              <LayoutGrid className="shell-ico" aria-hidden />
              <Count value={componentUnread} />
            </button>
          </DropdownMenuTrigger>
          <DropdownMenuContent side="right" align="start" sideOffset={22} aria-label="Components">
            {components.map((item) => (
              <DropdownMenuItem
                key={item.path}
                onSelect={item.onSelect}
                data-testid={item.testId}
                aria-label={item.accessibleLabel}
                aria-current={item.active ? 'page' : undefined}
              >
                <item.icon className="size-4" />
                {item.label}
                {item.unread > 0 && (
                  <span aria-hidden className="ml-auto">
                    {attentionBadgeText(item.unread)}
                  </span>
                )}
              </DropdownMenuItem>
            ))}
          </DropdownMenuContent>
        </DropdownMenu>
      ) : (
        components.map((item, i) => square(item, 'components', i))
      )}
      {square(settings, 'settings', 0)}
      <button
        type="button"
        className="shell-btn"
        data-group="toggle"
        data-sidebar="trigger"
        data-testid="titlebar-sidebar-toggle"
        aria-label="Conversations"
        aria-controls="conversations-column"
        aria-expanded={expanded}
        aria-pressed={expanded}
        data-label={expanded ? 'Hide conversations' : 'Show conversations'}
        data-shortcut={keyHint('conversations.toggle')}
        aria-keyshortcuts={keyAria('conversations.toggle')}
        onClick={toggleSidebar}
      >
        <PanelLeftIcon className="shell-ico" aria-hidden />
      </button>
      {createPortal(
        <div className="shell-tip" ref={hint.tip} aria-hidden>
          {[0, 1].map((n) => (
            <span className="shell-tip-face" key={n}>
              <span />
              <span className="shell-tip-key" />
            </span>
          ))}
        </div>,
        document.body
      )}
    </nav>
  );
}
