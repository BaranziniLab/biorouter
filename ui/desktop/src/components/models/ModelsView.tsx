import { CapabilityDefault } from '../settings/capabilities/CapabilitiesSection';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useSearchParams } from 'react-router-dom';
import type { ModelRow, ProviderDetails } from '../../api';
import { MainPanelLayout } from '../Layout/MainPanelLayout';
import { PageHeader, PageHeaderMenu } from '../Layout/PageHeader';
import { ReadableContent } from '../Layout/ReadableContent';
import { ScrollArea } from '../ui/scroll-area';
import { Button } from '../ui/button';
import { Note } from '../ui/note';
import type { RowActionItem } from '../ui/row-actions';
import { useNavigation } from '../../hooks/useNavigation';
import { prefersReducedMotion } from '../../styles/motion';
import { openInBrowser } from '../../utils/openInBrowser';
import { isCodingAgentProviderId } from '../onboarding/codingAgentControls';
import SpeechModelSection from '../settings/models/SpeechModelSection';
import { resolveModelsPageSection } from '../settings/settingsSections';
import type { ProviderRowDecoration } from '../settings/providers/ProviderCatalog';
import InUseSection from './InUseSection';
import ChatModelsSection from './ChatModelsSection';
import DecisionModelsSection from './DecisionModelsSection';
import { CheckAllPopover } from './CheckAllPopover';
import {
  CheckConfirm,
  ModelRowSlot,
  PendingRowSlot,
  RowLine,
  needsConfirm,
} from './ModelRowControls';
import { modelsPageCopy } from './copy';
import { shownState, useModelChecks } from './useModelChecks';
import './models.css';

/** How long a deep-linked section's highlight lasts (`.br-highlight`, as in Settings). */
const HIGHLIGHT_MS = 1600;
/** How long a deep-linked section is looked for, since the sections load on their own. */
const FIND_SECTION_MS = 2000;

/** Whether a status row is a chat provider's or a coding agent's (the Chat models section's). */
function isChatRow(row: ModelRow): boolean {
  return row.target.kind === 'chat' || row.target.kind === 'coding_agent';
}

/** The check target a provider's save starts: its chat target, or its agent target. */
export function savedProviderTarget(providerName: string, rows: readonly ModelRow[]): string {
  const row = rows.find(
    (candidate) => isChatRow(candidate) && candidate.target.provider === providerName
  );
  if (row) return row.id;
  return isCodingAgentProviderId(providerName) ? `agent/${providerName}` : `chat/${providerName}`;
}

/**
 * The Models page (`/models`, models page design PR 2): every model Biorouter uses, set up and
 * checked in one place, under the sidebar's Components list after Applications.
 *
 * - The band: **Check all** (always through its popover) becomes **Stop** while the page's check
 *   runs; the `⋯` menu holds Add custom provider… and Open provider documentation.
 * - **In use**: New chats, Default worker model and Crew task model, moved from Settings' Models tab.
 * - **Chat models**: the provider catalog in page mode, each row with its chip, Check and the
 *   address its key goes to; the downloaded local files behind a disclosure in the Local tab.
 * - **Decision models**: installed decision models and Install….
 * - **Speech models**: `SpeechModelSection`, each installed model with its chip and Check.
 *
 * A link by a key of Settings' old Models tab arrives as `?section=<key>` and scrolls to and washes
 * that section, as Settings does.
 */
export default function ModelsView() {
  const setView = useNavigation();
  const checks = useModelChecks();
  const { rows, loadError, start, progressFor } = checks;
  const [confirming, setConfirming] = useState<string | null>(null);
  const [customRequest, setCustomRequest] = useState(0);
  const [searchParams] = useSearchParams();
  const section = searchParams.get('section');

  const allRows = useMemo(() => rows ?? [], [rows]);
  const decisionRows = useMemo(
    () => allRows.filter((row) => row.target.kind === 'decision'),
    [allRows]
  );
  const speechRows = useMemo(
    () => allRows.filter((row) => row.target.kind === 'speech'),
    [allRows]
  );

  const onCheck = useCallback(
    (row: ModelRow) => {
      if (needsConfirm(row)) {
        setConfirming(row.id);
        return;
      }
      setConfirming(null);
      void start([row.id]);
    },
    [start]
  );

  const onConfirm = useCallback(
    (row: ModelRow) => {
      setConfirming(null);
      void start([row.id]);
    },
    [start]
  );

  const onCancelConfirm = useCallback(() => setConfirming(null), []);

  // A save in the provider dialog (after its candidate check) or the custom provider dialog ends
  // in the check job a chat's setup ends in, for that provider. The dialog showed the address
  // and its warning line beside the field the person saved, so this check asks nothing more.
  const allRowsRef = useRef(allRows);
  allRowsRef.current = allRows;
  const onProviderSaved = useCallback(
    (providerName: string) => {
      void start([savedProviderTarget(providerName, allRowsRef.current)]);
    },
    [start]
  );

  const decorateRow = useCallback(
    (provider: ProviderDetails): ProviderRowDecoration | null => {
      const row = allRows.find(
        (candidate) => isChatRow(candidate) && candidate.target.provider === provider.name
      );
      if (!row) {
        // Not answered yet: a set-up row says so in the chips' column, and nothing else does.
        if (rows === null && !loadError)
          return provider.is_configured ? { slot: <PendingRowSlot /> } : {};
        return null;
      }
      const progress = progressFor(row);
      return {
        line: <RowLine row={row} />,
        // A row that is not set up has nothing to check: the catalog draws its **Set up** there.
        slot:
          shownState(row, progress) === 'not_set_up' ? null : (
            <ModelRowSlot
              row={row}
              progress={progress}
              onCheck={onCheck}
              confirming={confirming === row.id}
            />
          ),
        below:
          confirming === row.id ? (
            <CheckConfirm row={row} onConfirm={() => onConfirm(row)} onCancel={onCancelConfirm} />
          ) : null,
      };
    },
    [rows, loadError, allRows, progressFor, onCheck, confirming, onConfirm, onCancelConfirm]
  );

  // An installed speech model's chip and Check, as every other row has: Check all lists the
  // speech targets the daemon reports, so their results need somewhere to show.
  const speechSlot = useCallback(
    (modelId: string) => {
      const row = speechRows.find((candidate) => candidate.target.model === modelId);
      if (!row || row.state === 'not_set_up') return null;
      return (
        <ModelRowSlot
          row={row}
          progress={progressFor(row)}
          onCheck={onCheck}
          confirming={confirming === row.id}
        />
      );
    },
    [speechRows, progressFor, onCheck, confirming]
  );

  // A deep link by an old Settings key: scroll to its section and wash it, as Settings does.
  const [pendingSection, setPendingSection] = useState<string | null>(() =>
    resolveModelsPageSection(section)
  );
  useEffect(() => {
    setPendingSection(resolveModelsPageSection(section));
  }, [section]);
  const highlight = useRef<{ target: HTMLElement; end: () => void } | null>(null);
  useEffect(() => () => highlight.current?.end(), []);
  useEffect(() => {
    if (!pendingSection) return;
    let frame = 0;
    const started = performance.now();
    const wash = (target: HTMLElement) => {
      highlight.current?.end();
      let timer = 0;
      const onAnimationEnd = (event: AnimationEvent) => {
        if (event.target === target) end();
      };
      const end = () => {
        window.clearTimeout(timer);
        target.removeEventListener('animationend', onAnimationEnd);
        target.classList.remove('br-highlight');
        if (highlight.current?.target === target) highlight.current = null;
      };
      target.classList.add('br-highlight');
      target.addEventListener('animationend', onAnimationEnd);
      timer = window.setTimeout(end, HIGHLIGHT_MS);
      highlight.current = { target, end };
    };
    const find = () => {
      const element = document.getElementById(pendingSection);
      if (element) {
        element.scrollIntoView({
          behavior: prefersReducedMotion() ? 'auto' : 'smooth',
          block: 'start',
        });
        wash(element.querySelector<HTMLElement>('.biorouter-settings-row') ?? element);
        setPendingSection(null);
        return;
      }
      if (performance.now() - started < FIND_SECTION_MS) {
        frame = window.requestAnimationFrame(find);
      } else {
        setPendingSection(null);
      }
    };
    frame = window.requestAnimationFrame(find);
    return () => window.cancelAnimationFrame(frame);
  }, [pendingSection]);

  const menu: RowActionItem[] = [
    {
      label: modelsPageCopy.addCustomProvider,
      action: 'add-provider',
      onSelect: () => setCustomRequest((count) => count + 1),
      testId: 'models-add-custom-provider',
    },
    {
      label: modelsPageCopy.openDocs,
      action: 'open',
      onSelect: () => void openInBrowser(modelsPageCopy.docsUrl),
      testId: 'models-open-docs',
    },
  ];

  return (
    <MainPanelLayout removeTopPadding>
      <div className="flex min-h-0 flex-1 flex-col" data-testid="models-view">
        <PageHeader
          title={modelsPageCopy.title}
          info={modelsPageCopy.info}
          actions={
            <>
              <PageHeaderMenu label={modelsPageCopy.more} items={menu} />
              {checks.running ? (
                <Button type="button" onClick={() => void checks.stop()} data-testid="models-stop">
                  {modelsPageCopy.stop}
                </Button>
              ) : (
                <CheckAllPopover
                  rows={allRows}
                  onCheck={(targets) => void start(targets)}
                  disabled={rows === null}
                />
              )}
            </>
          }
        />
        {/* Settings' column: the chat measure, its headroom under the band, and rows that read
            apart by air and the hover wash (`br-rows-flat`). */}
        <ScrollArea className="biorouter-scroll-fade-top flex-1" paddingX={1}>
          <ReadableContent size="chat" className="br-page-headroom br-rows-flat px-6 pb-5">
            <div className="br-models-page pb-8">
              {checks.loadError ? (
                <Note tone="warning" className="mb-3" testId="models-load-error">
                  {modelsPageCopy.loadFailed(checks.loadError)}
                </Note>
              ) : null}
              {checks.actionError ? (
                <Note tone="warning" className="mb-3" role="alert" testId="models-action-error">
                  {checks.actionError}
                </Note>
              ) : null}
              <InUseSection setView={setView} />
              <CapabilityDefault capability="models" />
              <ChatModelsSection
                setView={setView}
                decorateRow={decorateRow}
                onProviderSaved={onProviderSaved}
                addCustomProviderRequest={customRequest}
                openDownloaded={section === 'localModels'}
              />
              <DecisionModelsSection
                rows={decisionRows}
                progressFor={progressFor}
                onCheck={onCheck}
                confirming={confirming}
                onConfirm={onConfirm}
                onCancelConfirm={onCancelConfirm}
                onInstalled={() => void checks.refresh()}
              />
              <CapabilityDefault capability="decisions" />
              {/* Local dictation's speech models, moved from Settings' Models tab, with their link
                  to the Dictionary page; an installed model's row carries its chip and Check. */}
              <SpeechModelSection rowSlot={speechSlot} />
            </div>
          </ReadableContent>
        </ScrollArea>
      </div>
    </MainPanelLayout>
  );
}
