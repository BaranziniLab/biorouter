import {
  createContext,
  forwardRef,
  useContext,
  useLayoutEffect,
  useRef,
  useState,
  type ComponentProps,
  type ReactElement,
  type ReactNode,
  type SyntheticEvent,
} from 'react';
import { cn } from '../../../utils';
import { MoreHorizontal } from '../../icons/app-icons';
import { Button, buttonVariants } from '../../ui/button';
import { DropdownMenu, DropdownMenuContent, DropdownMenuTrigger } from '../../ui/dropdown-menu';
import { closeShowingTooltips } from '../../ui/surfaceTriggerHint';
import { Tooltip, TooltipContent, TooltipTrigger, isFocusFromTabKey } from '../../ui/Tooltip';

/** THE PANEL'S CONTROLS (panel.md 8.1): the parts every one of its bars is made of. */

/**
 * Whether the panel is open. `ArtifactViewer` provides its `isOpen`, which turns false the moment
 * Close is pressed and stays false for the exit before the panel unmounts. Every control's
 * tooltip (`PreviewTip`) reads it. True by default, so a control mounted outside a panel (a test)
 * is always present.
 */
const PreviewPanelPresenceContext = createContext(true);
export const PreviewPanelPresence = PreviewPanelPresenceContext.Provider;

/**
 * THE PANEL'S TOOLTIP (V2-R8-4). A label tooltip names a control BEFORE it is used, so it opens
 * for neither of the two moments after:
 *
 *   - The control was pressed. Radix keeps a per-control flag, "a move opened my tooltip", and
 *     the flag is what stops the tooltip coming back after a press until the pointer has left and
 *     returned. It is left unset when the control's earlier moves were ignored (Radix ignores a
 *     move while the pointer is "in transit" to a neighbour's tooltip, which is where a pointer
 *     crossing a header's tooltips arrives), and the shared provider then opens the next move's
 *     tooltip at once for 300ms after a neighbour's tooltip closed. Measured in the panel
 *     harness: Close's tooltip `instant-open` 15ms after the click, while the panel was
 *     leaving, alone at the top right over the space the panel had just left. Here a press
 *     holds the tooltip shut until the pointer leaves the control or the keyboard reaches it.
 *   - The panel is leaving (`PreviewPanelPresence` false). Nothing in it is worth naming now:
 *     a tooltip open when the exit starts closes, and none opens until the panel is open again.
 *
 * An open is refused at the trigger (`preventDefault` on the move or the focus, which Radix
 * honours), so the shared provider is never told a tooltip opened that did not: its skip-delay
 * flag would otherwise stay set and open the next tooltip anywhere with no delay.
 *
 * A trigger that opens a surface (the header's `⋯`, `PreviewMoreMenu`) passes `surfaceOpen`, and
 * the tip then follows the rule `useSurfaceTriggerHint` holds for every other menu trigger (H2):
 * no hint while the surface is open (a pointer that left the open `⋯` and came back used to put
 * "More actions" over the menu's first item 500ms later, measured in the app), a hint already
 * showing when the surface opens closes through Radix, and a focus a script handed back (Escape
 * closing the menu) is refused at the trigger, so the provider keeps the next tooltip's delay.
 *
 * Takes one trigger element; the tooltip says `content`. The bar's open upward, in one line: a
 * website under the bar is painted over everything the app draws, so nothing may hang below it,
 * and two lines have no room above.
 */
export function PreviewTip({
  content,
  children,
  surfaceOpen,
  side = 'bottom',
}: {
  content: ReactNode;
  children: ReactElement;
  side?: 'top' | 'bottom';
  /** Set on a trigger that opens a menu or popover: whether that surface is open now. */
  surfaceOpen?: boolean;
}) {
  const present = useContext(PreviewPanelPresenceContext);
  const presentRef = useRef(present);
  presentRef.current = present;
  const opensSurface = surfaceOpen !== undefined;
  const surfaceOpenRef = useRef(Boolean(surfaceOpen));
  surfaceOpenRef.current = Boolean(surfaceOpen);
  const pressed = useRef(false);
  const [open, setOpen] = useState(false);
  // The exit closes what is open for good, so a panel opened again in the same mount does
  // not bring the label back with it.
  if (!present && open) setOpen(false);
  // The surface opened while the hint showed (Enter on a trigger Tab reached): the hint goes,
  // through Radix so the provider hears it, before paint.
  useLayoutEffect(() => {
    if (surfaceOpen && open) closeShowingTooltips();
  }, [surfaceOpen, open]);

  const refuse = (event: SyntheticEvent) => {
    if (pressed.current || !presentRef.current || surfaceOpenRef.current) event.preventDefault();
  };

  return (
    <Tooltip
      open={open}
      onOpenChange={(next) => setOpen(next && presentRef.current && !surfaceOpenRef.current)}
    >
      <TooltipTrigger
        asChild
        onPointerDown={() => {
          pressed.current = true;
        }}
        onPointerMove={refuse}
        onPointerLeave={() => {
          pressed.current = false;
        }}
        onFocus={(event) => {
          // Tab is the person's keyboard reaching the control: a press still held no
          // longer speaks for it.
          const fromTab = isFocusFromTabKey();
          if (fromTab) pressed.current = false;
          if (!presentRef.current || surfaceOpenRef.current || (opensSurface && !fromTab)) {
            event.preventDefault();
          }
        }}
      >
        {children}
      </TooltipTrigger>
      <TooltipContent side={side} data-one-line={side === 'top' ? '' : undefined}>
        {content}
      </TooltipContent>
    </Tooltip>
  );
}

/**
 * The bar's `⋯` and its menu. The menu's open state lives here so its label tooltip can stay
 * shut over the open menu (`PreviewTip`'s `surfaceOpen`), and so a header that stops offering the
 * menu unmounts it closed. The open look is `preview-panel.css`'s `aria-expanded` rule.
 */
export function PreviewMoreMenu({
  label,
  children,
  side,
  icon,
  compact = false,
  'data-testid': testId,
}: {
  label: string;
  /** The menu's items. */
  children: ReactNode;
  /** Where its tooltip opens. */
  side?: 'top' | 'bottom';
  /** In place of the dots, for a moment after an item has run. */
  icon?: ReactNode;
  compact?: boolean;
  'data-testid'?: string;
}) {
  const [menuOpen, setMenuOpen] = useState(false);
  return (
    <DropdownMenu open={menuOpen} onOpenChange={setMenuOpen}>
      <PreviewTip content={label} surfaceOpen={menuOpen} side={side}>
        <DropdownMenuTrigger asChild>
          <button
            type="button"
            aria-label={label}
            data-testid={testId}
            className={cn(
              buttonVariants({
                variant: 'ghost',
                shape: 'round',
                size: compact ? 'xs' : 'default',
              }),
              'br-preview-icon-button no-drag'
            )}
          >
            {icon ?? <MoreHorizontal className="h-4 w-4" aria-hidden="true" />}
          </button>
        </DropdownMenuTrigger>
      </PreviewTip>
      <DropdownMenuContent align="end" className="min-w-[180px] max-w-[320px]">
        {children}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/**
 * One icon control for the panel: a ghost square `Button` with an app tooltip
 * carrying its name. 32px in the 44px strip (the size of every band's
 * actions), 28px (`compact`) in the 36px bar.
 */
export const PreviewIconButton = forwardRef<
  HTMLButtonElement,
  Omit<ComponentProps<typeof Button>, 'variant' | 'shape' | 'size'> & {
    label: string;
    /** The tooltip, when it should say more than the name. */
    hint?: string;
    /** Where its tooltip opens. */
    side?: 'top' | 'bottom';
    compact?: boolean;
  }
>(function PreviewIconButton({ label, hint, side, compact = false, className, ...props }, ref) {
  const button = (
    <Button
      ref={ref}
      type="button"
      variant="ghost"
      shape="round"
      size={compact ? 'xs' : 'default'}
      aria-label={label}
      className={cn('br-preview-icon-button no-drag', className)}
      {...props}
    />
  );
  // A disabled button takes no pointer events, so a tooltip on it never opens;
  // the name is still read aloud.
  if (props.disabled) return button;
  return (
    <PreviewTip content={hint ?? label} side={side}>
      {button}
    </PreviewTip>
  );
});

/**
 * The panel's one loading look (spec 3.8): nothing for 200ms — most reads land
 * sooner — then three quiet lines on the paper, in the reading column. No word:
 * the bar above already names what is coming. `data-preview-loading` tells the
 * stacked sheet to keep waiting for a real height.
 */
export function PreviewSkeleton() {
  return (
    <div data-preview-loading="" aria-busy="true" className="br-preview-skeleton">
      <span />
      <span />
      <span />
    </div>
  );
}
