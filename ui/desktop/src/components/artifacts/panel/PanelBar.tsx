import { Fragment, useId, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { useTransientValue } from '../../../hooks/useTransientFlag';
import {
  AlertTriangle,
  ArrowLeft,
  ArrowRight,
  Check,
  Copy,
  FolderTree,
  RefreshCw,
  SelectArea,
  X,
} from '../../icons/app-icons';
import { Button } from '../../ui/button';
import {
  DropdownMenuCheckboxItem,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
} from '../../ui/dropdown-menu';
import { SegmentedControl } from '../../ui/segmented-control';
import { PREVIEW_COPY } from '../copy';
import { panelBarFit } from './barFit';
import type { BarAction, BarNavigation, BarSpec } from './barSpec';
import { PreviewIconButton, PreviewMoreMenu, PreviewTip } from './panelControls';

const COPY_OUTCOME_MS = 1600;

export interface PanelBarProps {
  /** What the bar is for, as it is named aloud. */
  name: string;
  /** The button that shows the files beside the content. Null where there is none. */
  tree: { shown: boolean; toggle(): void; paneId: string } | null;
  navigation: BarNavigation;
  /** Back and Forward are drawn, disabled when there is nowhere to go. */
  history: boolean;
  /** The place can be read again. */
  reload: boolean;
  /** The place, at rest or as a field. */
  location: ReactNode;
  /** The place is being typed: the field has the room of what stands after it. */
  isEditing: boolean;
  spec: BarSpec | null;
  /** A newer version waits. */
  update: { label: string; hint: string; disabled: boolean; run(): void } | null;
  /** Null where an area cannot be asked about at all. */
  area: { active: boolean; unavailable: string | null; toggle(): void } | null;
  /** Null where no agent sees the panel. */
  agent: { hidden: boolean; toggle(): void } | null;
}

/**
 * The one bar of the side panel (panel.md 8): the same row for a file, a folder, a website, an
 * application and a figure. What a viewer adds it declares as data (`useBarSpec`), because what
 * does not fit has to move into the `⋯` menu.
 */
export function PanelBar({
  name,
  tree,
  navigation,
  history,
  reload,
  location,
  isEditing,
  spec,
  update,
  area,
  agent,
}: PanelBarProps) {
  const barRef = useRef<HTMLDivElement | null>(null);
  const updateRef = useRef<HTMLSpanElement | null>(null);
  const switchRef = useRef<HTMLSpanElement | null>(null);
  const width = useWidth(barRef);
  const view = spec?.view;
  const copy = spec?.copy;
  // A switch that went into the menu is not there to be measured: its last width stands.
  const switchName = view ? view.options.map((option) => option.label).join('|') : '';
  const switchWidth = useKeptWidth(switchRef, switchName);
  const updateWidth = useKeptWidth(updateRef, update ? update.label : '');

  const areaButton = area && area.unavailable === null ? area : null;
  const leftButtons = (tree ? 1 : 0) + (history ? 2 : 0) + (reload ? 1 : 0);
  // Nothing is measured before the first layout, and nothing is in a hidden chat.
  const parts =
    width > 0
      ? panelBarFit({
          width,
          leftButtons,
          switchWidth: view ? switchWidth : 0,
          hasCopy: Boolean(copy),
          hasArea: Boolean(areaButton),
          updateWidth: update ? updateWidth : 0,
        })
      : { area: true, view: true, copy: true };
  // A switch is drawn once to be measured, before the paint: the content it belongs to is read
  // after the bar is on screen, so its width is not known when the rest of the bar's is.
  const fit = view && switchWidth === 0 ? { ...parts, view: true } : parts;

  // `failed` is shown, never swallowed: a Copy that copied nothing must not look like one that did.
  const [outcome, markOutcome] = useTransientValue<'copied' | 'failed'>(COPY_OUTCOME_MS);
  const runCopy = async () => {
    if (copy) markOutcome((await copy.run(barRef.current)) ? 'copied' : 'failed');
  };
  const failed = outcome === 'failed';
  const outcomeGlyph =
    outcome === 'copied' ? (
      <Check className="h-4 w-4" aria-hidden="true" />
    ) : failed ? (
      <AlertTriangle className="h-4 w-4" aria-hidden="true" />
    ) : null;

  const foldedView = view && !fit.view ? view : null;
  const foldedCopy = copy && !fit.copy ? copy : null;
  const foldedArea = area && (area.unavailable !== null || !fit.area) ? area : null;
  const more = spec?.more ?? [];
  const groups = [
    // The switch, apart from what follows: an action right under it would read as one more view.
    foldedView && (
      <>
        <DropdownMenuLabel>{PREVIEW_COPY.viewLabel}</DropdownMenuLabel>
        <DropdownMenuRadioGroup value={foldedView.value} onValueChange={foldedView.onChange}>
          {foldedView.options.map((option) => (
            <DropdownMenuRadioItem key={option.value} value={option.value}>
              {option.label}
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </>
    ),
    (foldedCopy || foldedArea) && (
      <>
        {foldedCopy && (
          <DropdownMenuItem
            action={foldedCopy.action === 'copy-link' ? 'copy-link' : 'copy'}
            onSelect={() => void runCopy()}
          >
            {foldedCopy.label}
          </DropdownMenuItem>
        )}
        {foldedArea && (
          <MoreItem
            item={{
              id: 'area',
              action: 'select-area',
              label: foldedArea.active ? PREVIEW_COPY.cancelArea : PREVIEW_COPY.selectArea,
              run: foldedArea.toggle,
              unavailable: foldedArea.unavailable ?? undefined,
            }}
          />
        )}
      </>
    ),
    ...groupsOf(more).map((items) => items.map((item) => <MoreItem key={item.id} item={item} />)),
    agent && (
      <DropdownMenuItem action="hide-from-agent" onSelect={agent.toggle}>
        {agent.hidden ? PREVIEW_COPY.showToAgent : PREVIEW_COPY.hideFromAgent}
      </DropdownMenuItem>
    ),
  ].filter(Boolean);

  return (
    <div
      ref={barRef}
      role="toolbar"
      aria-label={PREVIEW_COPY.controls(name)}
      data-testid="artifact-status-strip"
      className="br-panel-bar"
    >
      {leftButtons > 0 && (
        <div className="br-panel-bar__group">
          {tree && (
            <PreviewIconButton
              compact
              side="top"
              label={tree.shown ? PREVIEW_COPY.hideFiles : PREVIEW_COPY.showFiles}
              aria-expanded={tree.shown}
              aria-controls={tree.shown ? tree.paneId : undefined}
              data-testid="panel-tree-toggle"
              onClick={tree.toggle}
              className={tree.shown ? 'br-preview-icon-button--pressed' : undefined}
            >
              <FolderTree className="h-4 w-4" aria-hidden="true" />
            </PreviewIconButton>
          )}
          {history && (
            <>
              <PreviewIconButton
                compact
                side="top"
                label={PREVIEW_COPY.back}
                disabled={!navigation.canGoBack}
                onClick={navigation.back}
              >
                <ArrowLeft className="h-4 w-4" aria-hidden="true" />
              </PreviewIconButton>
              <PreviewIconButton
                compact
                side="top"
                label={PREVIEW_COPY.forward}
                disabled={!navigation.canGoForward}
                onClick={navigation.forward}
              >
                <ArrowRight className="h-4 w-4" aria-hidden="true" />
              </PreviewIconButton>
            </>
          )}
          {reload && (
            // One button in one place, so a press on Stop never lands on Reload's new spot.
            <PreviewIconButton
              compact
              side="top"
              label={navigation.isLoading ? PREVIEW_COPY.stopLoading : PREVIEW_COPY.reload}
              onClick={navigation.isLoading ? navigation.stop : navigation.reload}
            >
              {navigation.isLoading ? (
                <X className="h-4 w-4" aria-hidden="true" />
              ) : (
                <RefreshCw className="h-4 w-4" aria-hidden="true" />
              )}
            </PreviewIconButton>
          )}
        </div>
      )}
      {location}
      {!isEditing && (update || view || copy || areaButton || groups.length > 0) && (
        <div className="br-panel-bar__group">
          {update && (
            <span ref={updateRef} className="br-panel-bar__measured">
              <UpdateButton update={update} />
            </span>
          )}
          {view && fit.view && (
            <span ref={switchRef} className="br-panel-bar__measured">
              <SegmentedControl
                aria-label={PREVIEW_COPY.viewLabel}
                data-testid="artifact-view-switch"
                value={view.value}
                onValueChange={view.onChange}
                options={view.options}
                className="br-preview-view-switch"
              />
            </span>
          )}
          {copy && fit.copy && (
            <PreviewIconButton
              compact
              side="top"
              label={copy.label}
              hint={failed ? PREVIEW_COPY.copyFailed : undefined}
              data-testid="artifact-copy"
              data-outcome={outcome ?? undefined}
              onClick={() => void runCopy()}
              className={failed ? 'text-text-warning' : undefined}
            >
              {outcomeGlyph ?? <Copy className="h-4 w-4" aria-hidden="true" />}
            </PreviewIconButton>
          )}
          {areaButton && fit.area && (
            <PreviewIconButton
              compact
              side="top"
              label={areaButton.active ? PREVIEW_COPY.cancelArea : PREVIEW_COPY.selectArea}
              aria-pressed={areaButton.active}
              data-testid="panel-area"
              onClick={areaButton.toggle}
              className={areaButton.active ? 'br-preview-icon-button--pressed' : undefined}
            >
              <SelectArea className="h-4 w-4" aria-hidden="true" />
            </PreviewIconButton>
          )}
          {groups.length > 0 && (
            <PreviewMoreMenu
              compact
              side="top"
              label={PREVIEW_COPY.moreActions}
              data-testid="artifact-more-actions"
              icon={foldedCopy ? outcomeGlyph : undefined}
            >
              {groups.map((group, index) => (
                <Fragment key={index}>
                  {index > 0 && <DropdownMenuSeparator />}
                  {group}
                </Fragment>
              ))}
            </PreviewMoreMenu>
          )}
        </div>
      )}
      <span role="status" data-testid="artifact-copy-status" className="sr-only">
        {outcome === 'copied' ? PREVIEW_COPY.copied : failed ? PREVIEW_COPY.copyFailedShort : ''}
      </span>
    </div>
  );
}

function UpdateButton({ update }: { update: NonNullable<PanelBarProps['update']> }) {
  const hintId = useId();
  return (
    <>
      <PreviewTip content={update.hint} side="top">
        <Button
          type="button"
          variant="secondary"
          size="xs"
          data-testid="artifact-update"
          aria-describedby={hintId}
          disabled={update.disabled}
          onClick={update.run}
        >
          {update.label}
        </Button>
      </PreviewTip>
      <span id={hintId} className="sr-only">
        {update.hint}
      </span>
    </>
  );
}

/** An item that cannot work here stays, with the reason under its name. */
function MoreItem({ item }: { item: BarAction }) {
  const reasonId = useId();
  if (item.unavailable) {
    return (
      <DropdownMenuItem
        action={item.action}
        disabled
        aria-label={item.label}
        aria-describedby={reasonId}
        className="flex-col items-start gap-0.5"
      >
        <span>{item.label}</span>
        <span id={reasonId} className="text-supporting text-text-muted">
          {item.unavailable}
        </span>
      </DropdownMenuItem>
    );
  }
  if (item.checked !== undefined) {
    return (
      <DropdownMenuCheckboxItem
        action={item.action}
        checked={item.checked}
        onCheckedChange={() => item.run()}
      >
        {item.label}
      </DropdownMenuCheckboxItem>
    );
  }
  return (
    <DropdownMenuItem action={item.action} onSelect={item.run}>
      {item.label}
    </DropdownMenuItem>
  );
}

/** The viewer's items by group, each kept in its own order. */
function groupsOf(items: readonly BarAction[]): BarAction[][] {
  const groups = new Map<number, BarAction[]>();
  for (const item of items) {
    const group = groups.get(item.group ?? 0) ?? [];
    group.push(item);
    groups.set(item.group ?? 0, group);
  }
  return [...groups.entries()].sort(([a], [b]) => a - b).map(([, group]) => group);
}

/** An element's width, before the first paint and at every change. A hidden one keeps its last. */
function useWidth(ref: React.RefObject<HTMLElement | null>): number {
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const element = ref.current;
    if (!element) return;
    const measure = () => {
      if (element.clientWidth > 0) setWidth(element.clientWidth);
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const resizes = new ResizeObserver(measure);
    resizes.observe(element);
    return () => resizes.disconnect();
  }, [ref]);
  return width;
}

/** The width of a part that is not always drawn, measured while it is, by what it says. */
function useKeptWidth(ref: React.RefObject<HTMLElement | null>, name: string): number {
  const [widths, setWidths] = useState<Readonly<Record<string, number>>>({});
  // After every draw, because any of them may be the one that draws the part. The same width gives
  // the same state back, so it settles at once.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useLayoutEffect(() => {
    const width = ref.current?.offsetWidth ?? 0;
    if (!name || width === 0) return;
    setWidths((current) => (current[name] === width ? current : { ...current, [name]: width }));
  });
  return widths[name] ?? 0;
}
