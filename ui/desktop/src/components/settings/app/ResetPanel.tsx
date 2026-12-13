import { useCallback, useId, useRef, useState } from 'react';
import { previewReset, resetAppData } from '../../../api';
import type { ResetCategory, ResetCounts } from '../../../api';
import { toastService } from '../../../toasts';
import { clearAllSessionCache } from '../../../utils/sessionCache';
import { clearSessionListCache } from '../../../utils/sessionListCache';
import { LocalMessageStorage } from '../../../utils/localMessageStorage';
import { userActionHeaders } from '../../../utils/userAction';
import { Button } from '../../ui/button';
import { Checkbox } from '../../ui/Checkbox';
import { InfoTip } from '../../ui/info-tip';
import { Note } from '../../ui/note';
import { SettingRow, SettingSection } from '../../ui/setting-row';
import { ModalShell } from '../../ModalShell';
import { SETTINGS_SECTION_IDS } from '../settingsSections';
import { RESET_NEEDS_HOST_LABEL, RESET_NEEDS_HOST_WHY, resetBrowserReason } from './resetOnBrowser';
import ResetProviderSection, { ResetQuestion } from '../reset_provider/ResetProviderSection';
import { resetCopy } from './copy';

type ResetPanelProps = {
  onReset?: (categories: ResetCategory[]) => void;
};

type CategoryDefinition = {
  id: ResetCategory;
  title: string;
  description: string;
  countKey: keyof ResetCounts;
  countLabel: string;
  singularCountLabel?: string;
};

export const RESET_CATEGORIES: CategoryDefinition[] = [
  {
    id: 'applications',
    title: 'Applications',
    description: 'Delete every application created with Application Drafter.',
    countKey: 'applications',
    countLabel: 'built',
  },
  {
    id: 'knowledge',
    title: 'Knowledge & memory',
    description: 'Recreate the empty Soul knowledge base and clear saved memory.',
    countKey: 'knowledgeBases',
    countLabel: 'bases',
    singularCountLabel: 'base',
  },
  {
    id: 'skills',
    title: 'Installed skills',
    description: 'Remove user-installed skills and restore built-in skill files.',
    countKey: 'skills',
    countLabel: 'custom',
  },
  {
    id: 'extensions',
    title: 'Custom extensions',
    description: 'Remove added extensions while keeping bundled capabilities.',
    countKey: 'extensions',
    countLabel: 'custom',
  },
  {
    id: 'schedules',
    title: 'Schedules',
    description: 'Remove custom schedules and restore Daily Meditation.',
    countKey: 'schedules',
    countLabel: 'custom',
  },
  {
    id: 'workflows',
    title: 'Workflows',
    description: 'Remove managed workflows and restore the Meditation workflow.',
    countKey: 'workflows',
    countLabel: 'custom',
  },
  {
    id: 'history',
    title: 'Chat & usage history',
    description: 'Clear every chat, token meter, cost total and checkpoint.',
    countKey: 'conversations',
    countLabel: 'chats',
    singularCountLabel: 'chat',
  },
];

const ALL_CATEGORIES = RESET_CATEGORIES.map((category) => category.id);

// Dashboard mode is gone, but installs that ran an older build still carry its
// localStorage payload. Reset stays responsible for clearing it so the keys do
// not linger forever; drop this once those versions are out of circulation.
const DISCONTINUED_DASHBOARD_KEYS = [
  'biorouter.dashboard.v2',
  'biorouter.dashboard.v1',
  'biorouter.labmeeting.v1',
];

function clearRendererHistory() {
  LocalMessageStorage.clearHistory();
  clearAllSessionCache();
  clearSessionListCache();
  for (const key of DISCONTINUED_DASHBOARD_KEYS) {
    localStorage.removeItem(key);
  }
}

function clearKnowledgeSelections() {
  for (let index = localStorage.length - 1; index >= 0; index -= 1) {
    const key = localStorage.key(index);
    if (key?.startsWith('knowledge_active_kb') || key?.startsWith('knowledge_hidden_kbs')) {
      localStorage.removeItem(key);
    }
  }
}

/**
 * The sentence a failed reset call carries.
 *
 * Under `throwOnError` the generated client throws the PARSED BODY, not an
 * `Error` (`api/client/client.gen.ts`). This route's failures are
 * `ResetErrorResponse` objects, so reading `Error.message` alone replaced every
 * one of them (the 403 saying why a reset was refused, the 409 saying a chat is
 * still running) with the generic fallback.
 */
function resetErrorMessage(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message) return error.message;
  if (typeof error === 'string' && error.trim()) return error;
  if (error && typeof error === 'object' && 'message' in error) {
    const { message } = error as { message: unknown };
    if (typeof message === 'string' && message.trim()) return message;
  }
  return fallback;
}

function countText(category: CategoryDefinition, counts: ResetCounts | null): string | null {
  const count = counts?.[category.countKey];
  if (count === undefined) return null;
  const noun =
    count === 1 && category.singularCountLabel ? category.singularCountLabel : category.countLabel;
  return `${count.toLocaleString()} ${noun}`;
}

export default function ResetPanel({ onReset }: ResetPanelProps) {
  const [choosing, setChoosing] = useState(false);
  const opener = useRef<HTMLButtonElement>(null);
  const [providerBusy, setProviderBusy] = useState(false);
  const cancel = useRef<HTMLButtonElement>(null);
  const previewGeneration = useRef(0);
  const [open, setOpen] = useState(false);
  const [selected, setSelected] = useState<Set<ResetCategory>>(new Set());
  const [counts, setCounts] = useState<ResetCounts | null>(null);
  const [resetting, setResetting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [completed, setCompleted] = useState(false);
  const idPrefix = useId().replace(/[^a-zA-Z0-9_-]/g, '');
  /**
   * SD-8: on a browser-served page the daemon refuses every reset, so the row says so in place
   * of a working control instead of letting the person select, confirm and then read a refusal.
   * See `resetOnBrowser.ts`. Read from the DOM marker on every render, as `isBrowserSurface`
   * requires.
   */
  const hostOnly = resetBrowserReason();

  const loadCounts = useCallback(async () => {
    const generation = ++previewGeneration.current;
    setCounts(null);
    // The preview is refused on that surface for the same reason as the reset.
    if (resetBrowserReason()) return;
    try {
      // ⚠ The proof on BOTH calls. The daemon answers the preview and the reset
      // only for a request that proves the person at the keyboard sent it: the
      // counts include every private chat and base, and a reset deletes them.
      const response = await previewReset<true>({
        headers: await userActionHeaders(),
        throwOnError: true,
      });
      if (generation === previewGeneration.current) setCounts(response.data.counts);
    } catch (loadError) {
      if (generation === previewGeneration.current) {
        setError(resetErrorMessage(loadError, 'Could not load reset counts.'));
      }
    }
  }, []);

  const cancelChoosing = () => {
    setChoosing(false);
    opener.current?.focus();
  };

  const openDialog = () => {
    setChoosing(false);
    if (resetBrowserReason() || providerBusy) return;
    setSelected(new Set());
    setError(null);
    setCompleted(false);
    setOpen(true);
    void loadCounts();
  };

  const toggleCategory = (category: ResetCategory) => {
    setError(null);
    setSelected((current) => {
      const next = new Set(current);
      if (next.has(category)) next.delete(category);
      else next.add(category);
      return next;
    });
  };

  const selectedCategories = RESET_CATEGORIES.filter((category) => selected.has(category.id)).map(
    (category) => category.id
  );
  const everything = selectedCategories.length === ALL_CATEGORIES.length;

  const handleReset = async () => {
    if (resetting || selectedCategories.length === 0 || resetBrowserReason()) return;
    const categories = selectedCategories;
    setResetting(true);
    setError(null);
    try {
      await resetAppData<true>({
        body: { categories },
        headers: await userActionHeaders(),
        throwOnError: true,
      });
      if (categories.includes('history')) clearRendererHistory();
      if (categories.includes('knowledge')) clearKnowledgeSelections();
      setSelected(new Set());
      setOpen(false);
      setCompleted(true);
      onReset?.(categories);
      window.dispatchEvent(new CustomEvent('biorouter:data-reset', { detail: { categories } }));
      toastService.success({
        title: resetCopy.completeToastTitle,
        msg: resetCopy.completeToast(categories.length),
      });
    } catch (resetError) {
      console.error('Failed to reset app data:', resetError);
      const message = resetErrorMessage(resetError, resetCopy.failedFallback);
      // The refusal is shown in the dialog that caused it, and as a toast.
      setError(message);
      toastService.error({ title: resetCopy.failedToastTitle, msg: message });
    } finally {
      setResetting(false);
    }
  };

  return (
    <SettingSection title="Reset" data-testid="reset-panel">
      <div id={SETTINGS_SECTION_IDS.modelsDangerZone}>
        <ResetProviderSection
          reviewingData={choosing || open}
          onOpen={() => setChoosing(false)}
          onBusyChange={setProviderBusy}
        />
      </div>
      <div
        id={SETTINGS_SECTION_IDS.appDangerZone}
        data-setting-id="elsewhere.reset_data"
        onKeyDown={(event) => {
          if (
            event.key !== 'Escape' ||
            !choosing ||
            event.defaultPrevented ||
            event.nativeEvent.isComposing
          )
            return;
          event.preventDefault();
          event.stopPropagation();
          cancelChoosing();
        }}
      >
        <SettingRow
          data-setting-id="elsewhere.reset_data"
          label={resetCopy.row}
          help={resetCopy.rowHelp}
          status={completed ? resetCopy.complete : undefined}
        >
          <Button
            type="button"
            variant="critical"
            size="sm"
            disabled={hostOnly !== null || providerBusy}
            ref={opener}
            aria-expanded={choosing}
            aria-controls={choosing ? idPrefix : undefined}
            onClick={() => (choosing ? cancelChoosing() : setChoosing(true))}
          >
            {resetCopy.open}
          </Button>
        </SettingRow>
        {choosing && hostOnly === null && (
          <ResetQuestion
            id={idPrefix}
            question="Reset data?"
            consequence={resetCopy.rowHelp}
            onCancel={cancelChoosing}
          >
            <Button
              type="button"
              variant="secondary"
              size="sm"
              aria-haspopup="dialog"
              onClick={openDialog}
            >
              Choose data…
            </Button>
          </ResetQuestion>
        )}

        {hostOnly !== null && (
          // The refusal, beside the control it disables, so the person reads it
          // before reaching for the control rather than after. Why, and the
          // terminal alternative, are the InfoTip beside it (owner, 2026-11-13).
          <Note tone="neutral" testId="reset-needs-host-note" className="mt-2">
            {hostOnly} <InfoTip label={RESET_NEEDS_HOST_LABEL} help={RESET_NEEDS_HOST_WHY} />
          </Note>
        )}
      </div>
      <ModalShell
        data-setting-id="elsewhere.reset_data"
        open={open}
        onOpenChange={(next) => !next && !resetting && setOpen(false)}
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          opener.current?.focus();
        }}
        onOpenAutoFocus={(event) => {
          event.preventDefault();
          cancel.current?.focus();
        }}
        size="md"
        purpose={resetting ? 'required' : 'form'}
        title={resetCopy.dialogTitle}
        subtitle={resetCopy.rowHelp}
        footer={
          <>
            <Button
              type="button"
              ref={cancel}
              size="sm"
              variant="secondary"
              disabled={resetting}
              onClick={() => setOpen(false)}
            >
              {resetCopy.cancel}
            </Button>
            <Button
              type="button"
              variant="criticalFinal"
              size="sm"
              disabled={resetting || selectedCategories.length === 0}
              onClick={handleReset}
            >
              {resetting
                ? resetCopy.resetting
                : everything
                  ? resetCopy.resetEverything
                  : resetCopy.reset}
            </Button>
          </>
        }
      >
        {/* The dialog body's content edge is the rows' own edge, and the checkbox's box sits 16px
            inside it (10px of row padding, 6px of air in the 28px target), so the two lines of
            text that frame the list take the box's edge as theirs (`pl-4`): the count, the
            checkboxes and the permanence line share one left edge (measured in Chromium: all
            three at 16px from the content edge). The rows carry no hairline (`br-rows-flat`,
            main.css): each has its checkbox as its anchor, and the hover fill says which one the
            pointer is on. */}
        <div className="flex items-center justify-between gap-2 pb-2">
          <span className="pl-4 text-supporting tabular-nums text-text-muted">
            {resetCopy.selectedCount(selectedCategories.length, ALL_CATEGORIES.length)}
          </span>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={resetting}
            onClick={() => setSelected(everything ? new Set() : new Set(ALL_CATEGORIES))}
          >
            {everything ? resetCopy.clear : resetCopy.selectAll}
          </Button>
        </div>

        <ul className="biorouter-settings-list br-rows-flat">
          {RESET_CATEGORIES.map((category) => {
            const checkboxId = `${idPrefix}-reset-${category.id}`;
            const count = countText(category, counts);
            return (
              <li
                key={category.id}
                data-testid={`reset-option-${category.id}`}
                className="biorouter-settings-row br-reset-option flex min-w-0 items-center gap-2"
              >
                <Checkbox
                  id={checkboxId}
                  aria-describedby={`${checkboxId}-description`}
                  checked={selected.has(category.id)}
                  disabled={resetting}
                  onChange={() => toggleCategory(category.id)}
                />
                <label
                  htmlFor={checkboxId}
                  className="min-w-0 truncate text-label text-text-default"
                >
                  {category.title}
                </label>
                <InfoTip
                  id={`${checkboxId}-description`}
                  label={category.title}
                  help={category.description}
                />
                {count && (
                  <span className="ml-auto shrink-0 text-supporting tabular-nums text-text-muted">
                    {count}
                  </span>
                )}
              </li>
            );
          })}
        </ul>

        {/* Essential, so it stays visible at the moment of decision (principle 2). */}
        <p className="pt-3 pl-4 text-supporting text-text-muted">{resetCopy.permanence}</p>

        {error && (
          <Note tone="danger" role="alert" className="mt-3">
            {error}
          </Note>
        )}
      </ModalShell>
    </SettingSection>
  );
}
