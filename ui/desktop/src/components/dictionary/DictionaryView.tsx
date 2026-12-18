import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useLocation, useNavigate } from 'react-router-dom';
import type { DictionaryEntryView } from '../../api';
import { toastError, toastSuccess } from '../../toasts';
import { savedFileParts } from '../../utils/exportConversation';
import { isBrowserSurface } from '../../utils/surface';
import { ModalShell } from '../ModalShell';
import { MainPanelLayout } from '../Layout/MainPanelLayout';
import { PageHeader, PageHeaderAction, PageHeaderMenu } from '../Layout/PageHeader';
import { ReadableContent } from '../Layout/ReadableContent';
import { dictationMessage } from '../dictation/copy';
import { noteDictationInterest, useDictationStatus } from '../dictation/dictationStore';
import { Plus, Settings } from '../icons/app-icons';
import { ENTITY_ICONS } from '../icons/entity-icons';
import { Button } from '../ui/button';
import { ConfirmationModal } from '../ui/ConfirmationModal';
import { DangerousConfirmDialog } from '../ui/DangerousConfirmDialog';
import { DropdownMenu, DropdownMenuContent, DropdownMenuTrigger } from '../ui/dropdown-menu';
import { EmptyState } from '../ui/empty-state';
import { PrivacyTiersOffNote } from '../privacy/PrivacyTiersOffNote';
import { FilterInput } from '../ui/filter-input';
import { InfoTip } from '../ui/info-tip';
import { Note } from '../ui/note';
import { RowActionMenuItems, type RowActionItem } from '../ui/row-actions';
import { ScrollArea } from '../ui/scroll-area';
import { Skeleton } from '../ui/skeleton';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '../ui/tabs';
import AddTermsDialog, { type AddTermsSource } from './AddTermsDialog';
import { DICTIONARY_EXPORT_FILE, DICTIONARY_LABELS, dictionaryMessage } from './copy';
import DictionaryList from './DictionaryList';
import type { DictionaryRowActions } from './DictionaryRow';
import ReviewSuggestionsDialog from './ReviewSuggestionsDialog';
import HistoryTab from './history/HistoryTab';
import { historyPolicyOf } from './history/historyRows';
import { useHoverHold } from './hoverHold';
import {
  DICTIONARY_BANDS,
  dictionaryTabFromSearch,
  initialDictionaryTab,
  rememberDictionaryTab,
  type DictionaryTab,
} from './navigation';
import { fileOverImportBytes } from './parseTermList';
import { groupEntries, publicizeWarning, reviewRows, type SettledKind } from './rows';
import TermDialog, { type TermDialogMode } from './TermDialog';
import {
  acceptTerms,
  deleteTerm,
  dismissTerms,
  keepTerms,
  useDictionary,
  type Outcome,
} from './useDictionary';
import { useDictationHistory } from './useDictationHistory';
import './dictionary.css';

type Confirm =
  | { kind: 'delete'; entry: DictionaryEntryView }
  | { kind: 'publicize'; entry: DictionaryEntryView }
  | { kind: 'privatize'; entry: DictionaryEntryView };

/** Run a row's write; say what it did in place, or why it failed. */
async function actOnRow(
  entry: DictionaryEntryView,
  kind: SettledKind,
  run: () => Promise<Outcome<unknown>>,
  settle: (id: string, kind: SettledKind) => void
): Promise<void> {
  const outcome = await run();
  if (outcome.ok) settle(entry.id, kind);
  else toastError({ title: entry.written, msg: outcome.error.message });
}

async function copyTerm(entry: DictionaryEntryView): Promise<void> {
  try {
    await navigator.clipboard.writeText(entry.written);
    toastSuccess({ title: DICTIONARY_LABELS.copied, msg: entry.written });
  } catch {
    toastError({ title: entry.written, msg: dictationMessage('MSG-SETTINGS-UNREACHABLE') });
  }
}

/**
 * **Dictionary** (DD-67, R4; "The left sidebar Dictionary page" in
 * `docs/dictation/dictionary.md`): the words dictation should spell the
 * person's way, with the add dialogs, import and export, the review dialog and
 * the row actions. The Skills page is the template: the band holds the title,
 * the count, the help, **Filter terms** (⌘F), a ghost **Export…**, the one
 * primary **Add** menu and a `⋯` with **Delete all terms…**; the rows are flat
 * list rows in groups, drawn only near the viewport (`DictionaryList`), so the
 * page keeps up at the store's 5,000 row cap. The count in the band is the rows
 * the page shows, which the hover hold keeps as they were while the pointer
 * rests on the list.
 *
 * In a served browser, the daemon's authority fields decide which writes and
 * private term actions are available. Managed `dictionary: false` shows MSG-POLICY and the list read
 * only, with **Export…** and deleting still allowed. The page holds the words alone (owner,
 * 2026-11-19): how they are found (**Agent's terms**, **Suggest dictionary words from my
 * chats**, **Suggest words from my messages** and **Find words in my recent chats**) is in
 * **Models > Speech models** (`DictionarySettingsRows`), which the band's quiet
 * **Dictionary settings** icon opens. When the person's own Keep and Dismiss counts show most
 * suggestions were dismissed, one note at the top of the list offers to turn suggestions off.
 *
 * Two underline tabs sit in the band (DD-96, `history-design.md` 10.1), with one `Tabs` root
 * around the band and the content, as Knowledge's: **Terms** (all of the above) and **History**,
 * the dictations kept on this computer (`history/HistoryTab.tsx`). Each tab has its own band
 * (`DICTIONARY_BANDS`): History's holds **Search dictations** (⌘F, searched on the daemon),
 * the quiet link to its settings and a `⋯` with **Clear history…**, and no primary. The tab a
 * person chose is remembered, and `#/dictionary?tab=history` opens History directly.
 */
export default function DictionaryView() {
  const dictionary = useDictionary();
  const navigate = useNavigate();
  const location = useLocation();
  const { status } = useDictationStatus();
  const [tab, setTab] = useState<DictionaryTab>(() => initialDictionaryTab(location.search));
  // A link to `#/dictionary?tab=history` while the page is open moves it to that tab.
  const routeTab = dictionaryTabFromSearch(location.search);
  useEffect(() => {
    if (routeTab) setTab(routeTab);
  }, [routeTab]);
  const chooseTab = (next: string) => {
    if (next !== 'terms' && next !== 'history') return;
    setTab(next);
    rememberDictionaryTab(next);
  };
  const [historyQuery, setHistoryQuery] = useState('');
  const [clearOpen, setClearOpen] = useState(false);
  const history = useDictationHistory({ enabled: tab === 'history', query: historyQuery });
  const [query, setQuery] = useState('');
  const [termMode, setTermMode] = useState<TermDialogMode | null>(null);
  const [termKey, setTermKey] = useState(0);
  const [addTerms, setAddTerms] = useState<AddTermsSource | null>(null);
  const [reviewing, setReviewing] = useState(false);
  const [exportOpen, setExportOpen] = useState(false);
  const [deleteAllOpen, setDeleteAllOpen] = useState(false);
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const [busy, setBusy] = useState(false);
  const fileRef = useRef<HTMLInputElement>(null);
  const [answeringOffer, setAnsweringOffer] = useState(false);

  // The page mounting is a sign dictation may be used: the status store loads and the
  // device list warms ("The status store" in `docs/dictation/surfaces.md`).
  useEffect(() => noteDictationInterest(), []);

  const hold = useHoverHold(dictionary.entries);
  const { settle } = hold;
  const groups = useMemo(() => groupEntries(hold.shown, query), [hold.shown, query]);
  const waitingRows = useMemo(() => reviewRows(dictionary.entries), [dictionary.entries]);

  const authority = dictionary.settings?.authority ?? null;
  const policyOff = status?.policy.dictionary.allowed === false;
  const writeAllowed = authority?.write.allowed ?? !isBrowserSurface();
  const canWrite = !dictionary.absent && writeAllowed && !policyOff;
  const deleteAllowed =
    authority?.delete?.allowed ?? (!isBrowserSurface() && (authority?.write.allowed ?? true));
  const canDelete = !dictionary.absent && deleteAllowed;
  const tierChangeAllowed = canWrite && (authority?.tier_change.allowed ?? !isBrowserSurface());
  const tierChangeReason = authority?.tier_change.reason ?? null;
  const offerTurningOff =
    !dictionary.absent &&
    !policyOff &&
    !!authority &&
    dictionary.settings?.learn_from_chats === true &&
    dictionary.settings.suggestions?.offer_turning_off === true;
  // What can be acted on is what the daemon holds now; what the page counts is what it shows,
  // which the hover hold keeps as it was while the pointer rests on the list.
  const total = dictionary.entries.length;
  const shownTotal = hold.shown.length;
  const firstLoad = dictionary.load !== 'loaded' && total === 0 && !dictionary.error;

  const openAdd = () => {
    setTermMode({ kind: 'add' });
    setTermKey((key) => key + 1);
  };

  const navigateRef = useRef(navigate);
  useEffect(() => {
    navigateRef.current = navigate;
  }, [navigate]);

  // One object for every row, whose callbacks keep their identity: a drawn row renders again
  // only when its own entry or state changes, never because a dialog opened.
  const rowActions = useMemo<DictionaryRowActions>(() => {
    const act = (
      entry: DictionaryEntryView,
      kind: SettledKind,
      run: () => Promise<Outcome<unknown>>
    ) => void actOnRow(entry, kind, run, settle);
    return {
      onEdit: (entry) => {
        setTermMode({ kind: 'edit', entry });
        setTermKey((key) => key + 1);
      },
      onCopy: (entry) => void copyTerm(entry),
      onOpenChat: (entry) =>
        navigateRef.current(
          `/pair?resumeSessionId=${encodeURIComponent(entry.suggested_in ?? '')}`
        ),
      onMakePublic: (entry) => setConfirm({ kind: 'publicize', entry }),
      onMakePrivate: (entry) => setConfirm({ kind: 'privatize', entry }),
      onDelete: (entry) => setConfirm({ kind: 'delete', entry }),
      onAccept: (entry) => act(entry, 'accepted', () => acceptTerms([entry.id])),
      onDismiss: (entry) => act(entry, 'dismissed', () => dismissTerms([entry.id])),
      onKeep: (entry) => act(entry, 'kept', () => keepTerms([entry.id])),
      onRemove: (entry) => act(entry, 'removed', () => deleteTerm(entry.id)),
    };
  }, [settle]);
  const openReview = useCallback(() => setReviewing(true), []);

  const importFile = async (file: File | undefined | null) => {
    if (!file) return;
    // Its size is in bytes already, so a file over the daemon's limit is never read.
    if (fileOverImportBytes(file)) {
      toastError({
        title: DICTIONARY_LABELS.importFile,
        msg: dictionaryMessage('MSG-DICTIONARY-TOO-LARGE'),
      });
      return;
    }
    try {
      setAddTerms({ content: await file.text(), fileName: file.name });
    } catch {
      toastError({
        title: DICTIONARY_LABELS.importFile,
        msg: dictionaryMessage('MSG-IMPORT-ROW-UNREADABLE'),
      });
    }
  };

  const runExport = async (includePrivate: boolean) => {
    setExportOpen(false);
    const outcome = await dictionary.exportFile(includePrivate);
    if (!outcome.ok) {
      toastError({ title: DICTIONARY_LABELS.exportDialog.failed, msg: outcome.error.message });
      return;
    }
    await saveExportFile(outcome.data);
  };

  const startExport = () => {
    // Private rows are listed only to a caller with private standing, so their
    // presence is the standing the confirmation is for.
    if (dictionary.entries.some((entry) => entry.tier === 'private')) setExportOpen(true);
    else void runExport(false);
  };

  const confirmAction = async () => {
    if (!confirm) return;
    const { entry } = confirm;
    setBusy(true);
    try {
      if (confirm.kind === 'delete') {
        await actOnRow(entry, 'deleted', () => deleteTerm(entry.id), settle);
      } else {
        const tier = confirm.kind === 'publicize' ? 'public' : 'private';
        const outcome = await dictionary.setTier(entry.id, tier);
        if (!outcome.ok) toastError({ title: entry.written, msg: outcome.error.message });
      }
    } finally {
      setBusy(false);
      setConfirm(null);
    }
  };

  /** The offer's two answers, through the settings write; a refusal says why. */
  const answerOffer = async (turnOff: boolean) => {
    setAnsweringOffer(true);
    try {
      const outcome = await (turnOff
        ? dictionary.setLearnFromChats(false)
        : dictionary.keepSuggesting());
      if (!outcome.ok) toastError({ title: DICTIONARY_LABELS.title, msg: outcome.error.message });
    } finally {
      setAnsweringOffer(false);
    }
  };

  const deleteAll = async () => {
    setBusy(true);
    try {
      const outcome = await dictionary.removeMany(dictionary.entries.map((entry) => entry.id));
      if (!outcome.ok) {
        toastError({ title: DICTIONARY_LABELS.deleteAll, msg: outcome.error.message });
      }
    } finally {
      setBusy(false);
      setDeleteAllOpen(false);
    }
  };

  const addItems: RowActionItem[] = [
    {
      label: DICTIONARY_LABELS.addTerm,
      action: 'new',
      onSelect: openAdd,
      testId: 'dictionary-add-term',
    },
    {
      label: DICTIONARY_LABELS.pasteList,
      action: 'paste',
      onSelect: () => setAddTerms({ content: '', fileName: null }),
      testId: 'dictionary-paste-list',
    },
    {
      label: DICTIONARY_LABELS.importFile,
      action: 'import',
      onSelect: () => fileRef.current?.click(),
      testId: 'dictionary-import-file',
    },
  ];

  // The band's Add is the page's one accent; the empty state repeats the menu in the
  // secondary skin, so two accents never show at once.
  const addMenu = (variant: 'default' | 'secondary') =>
    canWrite ? (
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button variant={variant} data-testid="dictionary-add">
            <Plus aria-hidden />
            {DICTIONARY_BANDS.terms.primary}
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align={variant === 'default' ? 'end' : 'center'}>
          <RowActionMenuItems items={addItems} />
        </DropdownMenuContent>
      </DropdownMenu>
    ) : null;

  const notice = dictionary.absent
    ? dictionary.error
    : policyOff
      ? (status?.policy.dictionary.reason ?? dictationMessage('MSG-POLICY'))
      : dictionary.error;

  const band = DICTIONARY_BANDS[tab];
  const historyPolicy = historyPolicyOf(status);
  const historyPolicyOff = historyPolicy?.allowed === false;
  const historyAuthority = history.settings?.authority ?? null;
  const historyWriteAllowed =
    !history.absent && (historyAuthority?.write.allowed ?? !isBrowserSurface());
  const historyTotal = history.total;
  const everything = history.everything.total;

  const clearAll = async () => {
    setBusy(true);
    try {
      const outcome = await history.clear();
      if (!outcome.ok) {
        toastError({
          title: DICTIONARY_LABELS.history.clearDialog.title,
          msg: outcome.error.message,
        });
      }
    } finally {
      setBusy(false);
      setClearOpen(false);
    }
  };

  const termsActions = (
    <>
      <FilterInput value={query} onValueChange={setQuery} label={DICTIONARY_BANDS.terms.filter} />
      <Button
        variant="ghost"
        onClick={startExport}
        disabled={dictionary.absent || total === 0}
        data-testid="dictionary-export"
      >
        {DICTIONARY_BANDS.terms.ghost}
      </Button>
      {/* The one way from here to the dictionary's options in Settings, a quiet icon
                  in the band, shown where Settings shows them: not under managed policy, not
                  on a backend without the dictionary. */}
      {dictionary.absent || policyOff ? null : (
        <PageHeaderAction
          icon={Settings}
          label={DICTIONARY_BANDS.terms.settingsLabel}
          onClick={() =>
            navigate('/settings', {
              state: { section: DICTIONARY_BANDS.terms.settingsSection },
            })
          }
          data-testid="dictionary-settings-link"
        />
      )}
      {addMenu('default')}
      <PageHeaderMenu
        label={DICTIONARY_LABELS.pageMenu}
        items={[
          {
            label: DICTIONARY_LABELS.deleteAll,
            action: 'delete',
            onSelect: () => setDeleteAllOpen(true),
            destructive: true,
            disabled: !canDelete || total === 0,
            testId: 'dictionary-delete-all',
          },
        ]}
      />
    </>
  );

  const historyActions = (
    <>
      <FilterInput
        value={historyQuery}
        onValueChange={setHistoryQuery}
        label={band.filter}
        data-testid="history-search"
      />
      {/* The quiet way to the history's switches in Settings, shown where Settings shows them:
          not under managed policy, not on a backend without the history. */}
      {history.absent || historyPolicyOff ? null : (
        <PageHeaderAction
          icon={Settings}
          label={band.settingsLabel}
          onClick={() => navigate('/settings', { state: { section: band.settingsSection } })}
          data-testid="history-settings-link"
        />
      )}
      <PageHeaderMenu
        label={DICTIONARY_LABELS.history.pageMenu}
        items={[
          {
            label: DICTIONARY_LABELS.history.clear,
            action: 'delete',
            onSelect: () => setClearOpen(true),
            destructive: true,
            disabled: !historyWriteAllowed || everything === 0,
            testId: 'history-clear',
          },
        ]}
      />
    </>
  );

  return (
    <MainPanelLayout removeTopPadding>
      <div className="flex min-h-0 flex-1 flex-col" data-testid="dictionary-view">
        {/* ONE `Tabs` root spanning the band and the content, because the triggers live in the
            band and the panels below it, and Radix links them by id (Knowledge's pattern).
            `text-text-default` undoes the root's muted ink for everything inside it. */}
        <Tabs
          value={tab}
          onValueChange={chooseTab}
          className="flex min-h-0 flex-1 flex-col text-text-default"
        >
          {/* The band sits outside the scroller, as Skills' does: it is the window's drag
              region on this route, and the filter and Add go with it otherwise. */}
          <PageHeader
            title={DICTIONARY_LABELS.title}
            info={
              tab === 'history'
                ? dictionaryMessage('MSG-HISTORY-HELP')
                : dictionaryMessage('MSG-DICTIONARY-HELP')
            }
            adornment={
              tab === 'history'
                ? historyTotal > 0
                  ? historyTotal
                  : undefined
                : shownTotal > 0
                  ? shownTotal
                  : undefined
            }
            tabs={
              // `border-b-0`: the band's hairline is the one rule, and the underline lands on it.
              <TabsList className="border-b-0">
                <TabsTrigger value="terms" data-testid="dictionary-tab-terms">
                  {DICTIONARY_LABELS.tabs.terms}
                </TabsTrigger>
                <TabsTrigger value="history" data-testid="dictionary-tab-history">
                  {DICTIONARY_LABELS.tabs.history}
                </TabsTrigger>
              </TabsList>
            }
            actions={tab === 'history' ? historyActions : termsActions}
          />
          <input
            ref={fileRef}
            type="file"
            accept=".txt,.csv,.tsv,.json,text/plain,text/csv,text/tab-separated-values,application/json"
            hidden
            onChange={(event) => {
              void importFile(event.target.files?.[0]);
              event.target.value = '';
            }}
            data-testid="dictionary-import-input"
          />

          <TabsContent
            value="terms"
            className="mt-0 flex min-h-0 flex-1 flex-col"
            data-testid="dictionary-terms-panel"
          >
            <ReadableContent size="chat" className="relative min-h-0 flex-1 px-6">
              <ScrollArea className="h-full">
                <div className="relative py-4">
                  {/* The note every composer shows while the privacy tiers are off: here a private
                      term shapes dictation into any chat, public ones included. */}
                  <PrivacyTiersOffNote className="mb-4" />
                  {notice ? (
                    <Note
                      tone={dictionary.absent || policyOff ? 'warning' : 'danger'}
                      role="alert"
                      className="mb-4"
                      testId="dictionary-notice"
                    >
                      {notice}
                    </Note>
                  ) : null}

                  {offerTurningOff ? (
                    <Note
                      tone="neutral"
                      role="status"
                      className="mb-4"
                      testId="dictionary-back-off"
                    >
                      {/* One line and its actions (owner rule, 2026-11-13: no walls of text); how
                          many chats a word now needs is the InfoTip's. */}
                      <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
                        <p className="flex min-w-0 flex-1 items-center gap-1">
                          <span data-testid="dictionary-back-off-line">
                            {dictionaryMessage('MSG-SUGGESTIONS-BACK-OFF')}
                          </span>
                          <InfoTip
                            label={DICTIONARY_LABELS.backOff.why}
                            help={dictionaryMessage('MSG-SUGGESTIONS-BACK-OFF-HELP', {
                              n: String(dictionary.settings?.suggestions.required_chats ?? 2),
                            })}
                            data-testid="dictionary-back-off-help"
                          />
                        </p>
                        <div className="flex flex-wrap gap-2">
                          <Button
                            type="button"
                            size="sm"
                            variant="secondary"
                            disabled={answeringOffer}
                            onClick={() => void answerOffer(true)}
                            data-testid="dictionary-back-off-turn-off"
                          >
                            {DICTIONARY_LABELS.backOff.turnOff}
                          </Button>
                          <Button
                            type="button"
                            size="sm"
                            variant="ghost"
                            disabled={answeringOffer}
                            onClick={() => void answerOffer(false)}
                            data-testid="dictionary-back-off-keep"
                          >
                            {DICTIONARY_LABELS.backOff.keepSuggesting}
                          </Button>
                        </div>
                      </div>
                    </Note>
                  ) : null}

                  {firstLoad ? (
                    <div className="biorouter-list-shell br-rows-flat" aria-hidden>
                      <TermRowSkeleton />
                      <TermRowSkeleton />
                      <TermRowSkeleton />
                    </div>
                  ) : null}

                  <DictionaryList
                    groups={groups}
                    settled={hold.settled}
                    readOnly={!canWrite}
                    deleteAllowed={canDelete}
                    tierChangeAllowed={tierChangeAllowed}
                    tierChangeReason={tierChangeReason}
                    actions={rowActions}
                    onReviewAll={canWrite && waitingRows.length > 0 ? openReview : undefined}
                    holding={hold.holding}
                    handlers={hold.handlers}
                  />

                  {dictionary.load === 'loaded' && shownTotal === 0 && !dictionary.absent ? (
                    <EmptyState
                      icon={ENTITY_ICONS.dictionary}
                      title={DICTIONARY_LABELS.title}
                      description={dictionaryMessage('MSG-EMPTY')}
                      actions={addMenu('secondary')}
                    />
                  ) : null}
                  {shownTotal > 0 && query.trim() && groups[0]?.entries.length === 0 ? (
                    <EmptyState
                      icon={ENTITY_ICONS.dictionary}
                      title={DICTIONARY_LABELS.noMatches}
                      description={dictionaryMessage('MSG-DICTIONARY-NO-MATCH')}
                      compact
                    />
                  ) : null}
                </div>
              </ScrollArea>
            </ReadableContent>
          </TabsContent>
          <TabsContent
            value="history"
            className="mt-0 flex min-h-0 flex-1 flex-col"
            data-testid="dictionary-history-panel"
          >
            <HistoryTab
              history={history}
              policy={historyPolicy}
              host={status?.host ?? null}
              canAddToDictionary={canWrite}
              onAddToDictionary={(mode) => {
                setTermMode(mode);
                setTermKey((key) => key + 1);
              }}
            />
          </TabsContent>
        </Tabs>
      </div>

      {termMode ? (
        <TermDialog
          key={termKey}
          mode={termMode}
          authority={authority}
          onClose={() => setTermMode(null)}
        />
      ) : null}
      {addTerms ? (
        <AddTermsDialog
          initial={addTerms}
          authority={authority}
          onClose={() => setAddTerms(null)}
        />
      ) : null}
      {reviewing ? (
        <ReviewSuggestionsDialog rows={waitingRows} onClose={() => setReviewing(false)} />
      ) : null}

      <ModalShell
        open={exportOpen}
        onOpenChange={(open) => !open && setExportOpen(false)}
        size="sm"
        title={DICTIONARY_LABELS.exportDialog.title}
        testId="dictionary-export-dialog"
        footer={
          <>
            <Button variant="secondary" onClick={() => setExportOpen(false)}>
              {DICTIONARY_LABELS.cancel}
            </Button>
            <Button
              variant="secondary"
              onClick={() => void runExport(false)}
              data-testid="dictionary-export-public"
            >
              {DICTIONARY_LABELS.exportDialog.publicOnly}
            </Button>
            <Button onClick={() => void runExport(true)} data-testid="dictionary-export-private">
              {DICTIONARY_LABELS.exportDialog.withPrivate}
            </Button>
          </>
        }
      >
        <p className="text-body text-text-default">{dictionaryMessage('MSG-EXPORT-PRIVATE')}</p>
      </ModalShell>

      <ConfirmationModal
        isOpen={confirm !== null}
        title={
          confirm?.kind === 'delete'
            ? DICTIONARY_LABELS.deleteTerm.title(confirm.entry.written)
            : confirm?.kind === 'publicize'
              ? DICTIONARY_LABELS.publicize.title
              : DICTIONARY_LABELS.privatize.title
        }
        message={
          confirm?.kind === 'delete'
            ? dictionaryMessage('MSG-DELETE-TERM', { term: confirm.entry.written })
            : confirm?.kind === 'publicize'
              ? dictionaryMessage(publicizeWarning(confirm.entry))
              : dictionaryMessage('MSG-PRIVATIZE-CONFIRM')
        }
        confirmLabel={
          confirm?.kind === 'delete'
            ? DICTIONARY_LABELS.deleteTerm.confirm
            : confirm?.kind === 'publicize'
              ? DICTIONARY_LABELS.publicize.confirm
              : DICTIONARY_LABELS.privatize.confirm
        }
        cancelLabel={DICTIONARY_LABELS.cancel}
        confirmVariant={confirm?.kind === 'delete' ? 'destructive' : 'default'}
        isSubmitting={busy}
        onConfirm={() => void confirmAction()}
        onCancel={() => setConfirm(null)}
      />

      <DangerousConfirmDialog
        open={deleteAllOpen}
        title={DICTIONARY_LABELS.deleteAllDialog.title}
        description={dictionaryMessage('MSG-DELETE-ALL', { n: total.toLocaleString('en-US') })}
        phrase="delete"
        fieldLabel={DICTIONARY_LABELS.deleteAllDialog.field}
        confirmLabel={DICTIONARY_LABELS.deleteAllDialog.confirm}
        cancelLabel={DICTIONARY_LABELS.cancel}
        busy={busy}
        onConfirm={() => void deleteAll()}
        onCancel={() => setDeleteAllOpen(false)}
      />

      <DangerousConfirmDialog
        open={clearOpen}
        title={DICTIONARY_LABELS.history.clearDialog.title}
        description={dictionaryMessage('MSG-HISTORY-CLEAR', {
          n: everything.toLocaleString('en-US'),
        })}
        phrase="delete"
        fieldLabel={DICTIONARY_LABELS.history.clearDialog.field}
        confirmLabel={DICTIONARY_LABELS.history.clearDialog.confirm}
        cancelLabel={DICTIONARY_LABELS.cancel}
        busy={busy}
        onConfirm={() => void clearAll()}
        onCancel={() => setClearOpen(false)}
      />
    </MainPanelLayout>
  );
}

/**
 * Save the export where the person chooses: through the main process's Save
 * window in the app, announcing only a written file, or as a browser download
 * (the shim's Save window would write on the server), which claims nothing.
 */
async function saveExportFile(json: string): Promise<void> {
  const electron = window.electron;
  if (isBrowserSurface() || !electron?.showSaveDialog || !electron?.writeFile) {
    const url = URL.createObjectURL(new Blob([json], { type: 'application/json' }));
    const anchor = document.createElement('a');
    anchor.href = url;
    anchor.download = DICTIONARY_EXPORT_FILE;
    document.body.appendChild(anchor);
    anchor.click();
    document.body.removeChild(anchor);
    URL.revokeObjectURL(url);
    return;
  }
  const choice = await electron.showSaveDialog({
    title: DICTIONARY_LABELS.exportDialog.saveTitle,
    defaultPath: DICTIONARY_EXPORT_FILE,
    filters: [{ name: DICTIONARY_LABELS.exportDialog.fileType, extensions: ['json'] }],
  });
  if (choice.canceled || !choice.filePath) return;
  const { file, folder } = savedFileParts(choice.filePath);
  let written = false;
  try {
    written = await electron.writeFile(choice.filePath, json);
  } catch {
    written = false;
  }
  if (written) {
    toastSuccess({
      title: DICTIONARY_LABELS.exportDialog.saved,
      msg: dictionaryMessage('MSG-EXPORT-SAVED', { file, folder }),
    });
  } else {
    toastError({
      title: DICTIONARY_LABELS.exportDialog.failed,
      msg: dictionaryMessage('MSG-EXPORT-WRITE-FAILED', { folder }),
    });
  }
}

function TermRowSkeleton() {
  return (
    <div className="biorouter-list-row flex items-center gap-3 px-3 py-2.5">
      <div className="min-w-0 flex-1">
        <Skeleton className="h-4 w-32" />
        <Skeleton className="mt-1 h-3 w-56" />
      </div>
    </div>
  );
}
