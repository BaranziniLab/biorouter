import { useEffect, useState } from 'react';
import {
  llamacppDelete,
  type LlamaCppDecisionModel,
  type ModelRow,
  type TargetProgress,
} from '../../api';
import { Button } from '../ui/button';
import { ConfirmationModal } from '../ui/ConfirmationModal';
import { InfoTip } from '../ui/info-tip';
import { RowActions, type RowActionItem } from '../ui/row-actions';
import { SettingSection } from '../ui/setting-row';
import { DecisionModelInstall } from '../decisions/DecisionModelInstall';
import { MODELS_PAGE_SECTIONS } from '../settings/settingsSections';
import { llamaServerStore, useLlamaServer } from '../settings/models/llamaServerStore';
import { toastService } from '../../toasts';
import { errorMessage } from '../../utils/conversionUtils';
import { startDecisionInstall } from '../../utils/sessionDecisions';
import { CheckConfirm, ModelRowSlot, RowLine } from './ModelRowControls';
import { decisionModelsCopy, LLAMACPP_DECISION_PROVIDER } from './copy';
import './models.css';

/** A Clef row: a decision model on the bundled Llama Server, which this page can delete. */
function isLlamaServerRow(row: ModelRow): boolean {
  return row.target.provider === LLAMACPP_DECISION_PROVIDER && !!row.target.model;
}

/** A fit worth a visible line: under the minimum, or no GPU. The rest sits in an InfoTip. */
function fitWarning(entry: LlamaCppDecisionModel | null): string | null {
  if (!entry) return null;
  return entry.suitabilityStatus === 'below_minimum' || entry.suitabilityStatus === 'cpu_only'
    ? entry.suitabilityMessage
    : null;
}

/**
 * The lines a Clef model adds under its name: one muted line (`lead`, such as "Not downloaded",
 * then whether it reads images), its fit when it hardly fits, and a file that differs.
 */
function ClefLines({
  entry,
  rowId,
  lead = null,
}: {
  entry: LlamaCppDecisionModel | null;
  rowId: string;
  lead?: string | null;
}) {
  if (!entry) return null;
  const fit = fitWarning(entry);
  const note = [lead, entry.readsImages ? decisionModelsCopy.readsImages : null]
    .filter(Boolean)
    .join(' · ');
  return (
    <>
      {note ? (
        <span className="br-models-row__note" data-testid={`model-row-note-${rowId}`}>
          {note}
        </span>
      ) : null}
      {fit ? (
        <span className="br-models-row__warning" data-testid={`model-row-fit-${rowId}`}>
          {fit}
        </span>
      ) : null}
      {entry.fileWarning ? (
        <span className="br-models-row__warning" data-testid={`model-row-file-warning-${rowId}`}>
          {decisionModelsCopy.fileMismatch}
          <InfoTip label={entry.displayName} help={entry.fileWarning} />
        </span>
      ) : null}
    </>
  );
}

export interface DecisionModelsSectionProps {
  /** The status rows whose target is a decision model, in the daemon's order. */
  rows: readonly ModelRow[];
  progressFor: (row: ModelRow) => TargetProgress | undefined;
  onCheck: (row: ModelRow) => void;
  /** The row whose Check is waiting on its inline confirm, if any. */
  confirming: string | null;
  onConfirm: (row: ModelRow) => void;
  onCancelConfirm: () => void;
  /** An install ended: the page reads its rows again. */
  onInstalled: () => void;
}

/**
 * The Models page's **Decision models** section: one row per installed decision model (its name,
 * the address its key goes to, its status chip and Check) and **Install…**, which opens the
 * install panel the model picker and the Monitors dialog use (`DecisionModelInstall`).
 *
 * The Clef models on the bundled Llama Server have rows whether or not they are downloaded
 * (models page design, PR 6). One that is not has **Download** naming its size, its fit for this
 * computer (a visible line only when it hardly fits, else an InfoTip) and "Reads images". One
 * that is has its status row, "Reads images", and a `⋯` menu holding Delete (after a
 * confirmation) and, when a file was found not to match its published digest, Download again.
 * A download opens the install panel on its progress.
 *
 * Which decision models a chat counts is chosen in that chat's Monitors dialog, because they
 * count toward the chat's tier (DR-33); the section says so and offers no switch.
 */
export default function DecisionModelsSection({
  rows,
  progressFor,
  onCheck,
  confirming,
  onConfirm,
  onCancelConfirm,
  onInstalled,
}: DecisionModelsSectionProps) {
  const [installing, setInstalling] = useState(false);
  const [pendingDelete, setPendingDelete] = useState<ModelRow | null>(null);
  // The row or catalog entry an action is running for, which holds every Clef action still.
  const [busy, setBusy] = useState<string | null>(null);
  // Remounts the install panel, so an install started from a row is read from its start.
  const [panelKey, setPanelKey] = useState(0);
  const { status: llamaStatus } = useLlamaServer();
  // The Clef rows read what Llama Server says of each model (download, size, fit, images).
  useEffect(() => {
    Promise.resolve()
      .then(() => llamaServerStore.refresh())
      .catch(() => {
        // The status rows still show; only the Clef lines wait for the next read.
      });
  }, []);
  const decision = llamaStatus?.decision ?? null;
  const catalog = decision?.catalog ?? [];
  const entryFor = (name: string | null | undefined) =>
    catalog.find((entry) => entry.name === name) ?? null;
  const localEntry = (row: ModelRow) => entryFor(row.target.model);
  // A Clef model with no status row is not downloaded yet: it gets a Download row, unless this
  // daemon has no Llama Server to run it (the install would only refuse).
  const listed = new Set(rows.filter(isLlamaServerRow).map((row) => row.target.model));
  const downloadable =
    decision?.sidecar.state === 'no_binary'
      ? []
      : catalog.filter((entry) => !listed.has(entry.name) && entry.files !== 'downloaded');

  const refreshLlama = () => {
    void llamaServerStore.refresh().catch(() => {
      // The next read shows it.
    });
  };
  const installed = () => {
    onInstalled();
    refreshLlama();
  };

  // Start an install and open the panel on its progress.
  const startInstall = async (model: string) => {
    await startDecisionInstall(model);
    setPanelKey((key) => key + 1);
    setInstalling(true);
  };

  const download = async (entry: LlamaCppDecisionModel) => {
    setBusy(entry.name);
    try {
      await startInstall(entry.name);
    } catch (error) {
      toastService.error({ title: decisionModelsCopy.downloadFailed, msg: errorMessage(error) });
    } finally {
      setBusy(null);
    }
  };

  const deleteModel = async (row: ModelRow) => {
    const model = row.target.model;
    if (!model) return;
    setBusy(row.id);
    try {
      const result = await llamacppDelete({ body: { model }, throwOnError: true });
      llamaServerStore.applyStatus(result.data.status);
      onInstalled();
    } catch (error) {
      toastService.error({ title: decisionModelsCopy.deleteFailed, msg: errorMessage(error) });
    } finally {
      setBusy(null);
    }
  };

  // Download again: the files that do not match go, the install fetches them afresh, and the
  // install panel opens on its progress.
  const downloadAgain = async (row: ModelRow) => {
    const model = row.target.model;
    if (!model) return;
    setBusy(row.id);
    try {
      const result = await llamacppDelete({ body: { model }, throwOnError: true });
      llamaServerStore.applyStatus(result.data.status);
      onInstalled();
      await startInstall(model);
    } catch (error) {
      toastService.error({
        title: decisionModelsCopy.downloadAgainFailed,
        msg: errorMessage(error),
      });
    } finally {
      setBusy(null);
    }
  };

  const menuFor = (row: ModelRow): RowActionItem[] => {
    const items: RowActionItem[] = [];
    if (localEntry(row)?.fileWarning) {
      items.push({
        label: decisionModelsCopy.downloadAgain,
        action: 'download-again',
        onSelect: () => void downloadAgain(row),
        disabled: busy !== null,
      });
      items.push({ kind: 'separator' });
    }
    items.push({
      label: decisionModelsCopy.delete,
      action: 'delete',
      onSelect: () => setPendingDelete(row),
      destructive: true,
      disabled: busy !== null,
    });
    return items;
  };

  const empty = rows.length === 0 && downloadable.length === 0;

  return (
    <SettingSection
      id={MODELS_PAGE_SECTIONS.decisionModels}
      title={decisionModelsCopy.section}
      help={decisionModelsCopy.help}
      data-testid="models-decision-models"
      data-setting-id="elsewhere.decision_model"
      action={
        <Button
          type="button"
          size="sm"
          variant="ghost"
          className="br-models-section-action"
          aria-expanded={installing}
          aria-label={decisionModelsCopy.installName}
          onClick={() => setInstalling((open) => !open)}
          data-testid="models-decision-install"
        >
          {decisionModelsCopy.install}
        </Button>
      }
    >
      {installing ? (
        <div className="br-models-decision-install" data-testid="models-decision-install-panel">
          <DecisionModelInstall key={panelKey} onInstalled={installed} />
        </div>
      ) : null}
      {empty ? (
        <p className="br-models-empty">{decisionModelsCopy.empty}</p>
      ) : (
        <ul className="br-models-rows" aria-label={decisionModelsCopy.section}>
          {rows.map((row) => (
            <li
              key={row.id}
              className="biorouter-list-row br-models-row"
              data-testid={`model-row-${row.id}`}
            >
              <div className="br-models-row__main">
                <div className="br-models-row__identity">
                  <span className="br-models-row__name">{row.display_name}</span>
                  <RowLine row={row} showTier />
                  {isLlamaServerRow(row) ? (
                    <ClefLines entry={localEntry(row)} rowId={row.id} />
                  ) : null}
                </div>
                {isLlamaServerRow(row) ? (
                  <RowActions
                    menu={menuFor(row)}
                    size="sm"
                    menuLabel={decisionModelsCopy.more(row.display_name)}
                    data-testid={`model-row-actions-${row.id}`}
                  />
                ) : null}
                <ModelRowSlot
                  row={row}
                  progress={progressFor(row)}
                  onCheck={onCheck}
                  confirming={confirming === row.id}
                />
              </div>
              {confirming === row.id ? (
                <CheckConfirm
                  row={row}
                  onConfirm={() => onConfirm(row)}
                  onCancel={onCancelConfirm}
                />
              ) : null}
            </li>
          ))}
          {downloadable.map((entry) => {
            const rowId = `clef/${entry.name}`;
            const fit = fitWarning(entry);
            return (
              <li
                key={rowId}
                className="biorouter-list-row br-models-row"
                data-testid={`model-row-${rowId}`}
              >
                <div className="br-models-row__main">
                  <div className="br-models-row__identity">
                    <span className="br-models-row__name">{entry.displayName}</span>
                    <ClefLines
                      entry={entry}
                      rowId={rowId}
                      lead={
                        entry.files === 'partial'
                          ? decisionModelsCopy.partlyDownloaded
                          : decisionModelsCopy.notDownloaded
                      }
                    />
                  </div>
                  <Button
                    type="button"
                    size="sm"
                    variant="secondary"
                    aria-label={decisionModelsCopy.downloadName(
                      entry.displayName,
                      entry.downloadSize
                    )}
                    disabled={busy !== null}
                    aria-busy={busy === entry.name || undefined}
                    onClick={() => void download(entry)}
                    data-testid={`model-row-download-${entry.name}`}
                  >
                    {decisionModelsCopy.download(entry.downloadSize)}
                  </Button>
                  {/* The fit, when it needs no visible line, sits after the button. */}
                  {fit ? null : (
                    <InfoTip label={entry.displayName} help={entry.suitabilityMessage} />
                  )}
                </div>
              </li>
            );
          })}
        </ul>
      )}
      <p className="br-models-footnote">{decisionModelsCopy.monitorsLine}</p>
      <ConfirmationModal
        isOpen={pendingDelete !== null}
        title={decisionModelsCopy.confirmDelete.title}
        message={
          pendingDelete
            ? decisionModelsCopy.confirmDelete.message(
                pendingDelete.display_name,
                localEntry(pendingDelete)?.downloadSize ?? ''
              )
            : ''
        }
        confirmLabel={decisionModelsCopy.confirmDelete.confirm}
        cancelLabel={decisionModelsCopy.confirmDelete.cancel}
        onConfirm={() => {
          const row = pendingDelete;
          setPendingDelete(null);
          if (row) void deleteModel(row);
        }}
        onCancel={() => setPendingDelete(null)}
      />
    </SettingSection>
  );
}
