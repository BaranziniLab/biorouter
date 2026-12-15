import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { llamacppDelete, llamacppEnsure, llamacppWarmup, type LlamaCppModel } from '../../../api';
import { toastService } from '../../../toasts';
import { errorMessage } from '../../../utils/conversionUtils';
import {
  checkOllamaStatus,
  deleteOllamaModel,
  getOllamaSetup,
  ollamaTagsForModelFile,
  pullOllamaModel,
  type PullProgress,
} from '../../../utils/ollamaDetection';
import {
  compactStatusMessage,
  llamaServerStore,
  useLlamaServer,
  type LlamaServerOperation,
} from './llamaServerStore';
import { Button } from '../../ui/button';
import { ConfirmationModal } from '../../ui/ConfirmationModal';
import { InfoTip } from '../../ui/info-tip';
import { ModalShell } from '../../ModalShell';
import { Note } from '../../ui/note';
import { RowActions, RowContextMenu, type RowActionItem } from '../../ui/row-actions';
import { SettingSection } from '../../ui/setting-row';
import { Skeleton } from '../../ui/skeleton';
import { Spinner } from '../../ui/spinner';
import { StatusDot } from '../../ui/status-dot';
import { Tooltip, TooltipContent, TooltipTrigger } from '../../ui/Tooltip';
import { AlertTriangle, ExternalLink, RefreshCw } from '../../icons/app-icons';
import { SETTINGS_SECTION_IDS } from '../settingsSections';
import { localModelsCopy } from './copy';
import { factsLine, isInstalled, speedDetail, stateWord } from './localModelFacts';
import {
  acceleratorMemoryExplanation,
  detectedMemoryText,
  fitVerdict,
  fitWarning,
  llamaMemoryWarning,
} from './localModelMemory';
import { homeFolder, tildePath } from '../../../utils/folderPath';
import './models.css';

const formatContext = (value: number | null | undefined) =>
  typeof value === 'number' ? value.toLocaleString() : 'unknown';

const progressLabel = (progress: PullProgress) => {
  if (progress.total && progress.completed) {
    const pct = Math.round((progress.completed / progress.total) * 100);
    return `${progress.status} ${pct}%`;
  }
  return progress.status;
};

/**
 * The daemon's own Ollama server, in the form the renderer fetches, or null
 * when this window cannot manage it (a daemon on another computer, or an
 * `OLLAMA_HOST` the window may not fetch). The status check, the pull's
 * result check and the delete must all go to that server: the default
 * `127.0.0.1:11434` is a different server whenever `OLLAMA_HOST` names another
 * port, so a pull there "succeeded" and was then not found in the list.
 */
async function reachableOllamaHost(): Promise<string | null> {
  try {
    const setup = await getOllamaSetup();
    return setup.reachable ? setup.host : null;
  } catch {
    return null;
  }
}

// Named by the catalog's display name, as the row above it is (T1 F2).
const operationFallbackLabel = (operation: LlamaServerOperation, name: string) =>
  operation.kind === 'warmup' ? `Warming up ${name}…` : `Preparing ${name}…`;

const terminalErrorTitle = (kind: 'install' | 'start' | 'warmup') =>
  kind === 'warmup'
    ? 'Local model warm-up failed'
    : kind === 'install'
      ? 'Local model install failed'
      : 'Could not start Llama Server';

/**
 * The catalog's description split at its first clause break outside parentheses: the lead names
 * the model ("Default local model: Alibaba's Qwen3.8 27B (August 2026, Apache 2.0)") and is the
 * dialog's subtitle; the rest describes it and sits in the InfoTip beside the title (owner,
 * 2026-11-13: one line up front, the detail on hover). The Family, Context and Download rows
 * below already restate the size and the window. A description with no break is all lead.
 */
function splitDescription(description: string | null | undefined): {
  lead: string;
  rest: string | null;
} {
  const text = (description ?? '').trim();
  let depth = 0;
  for (let index = 0; index < text.length; index += 1) {
    const char = text[index];
    if (char === '(') depth += 1;
    else if (char === ')') depth = Math.max(0, depth - 1);
    else if (depth === 0 && (char === ',' || char === ';')) {
      const lead = text.slice(0, index).trim();
      const tail = text.slice(index + 1).trim();
      if (!lead || !tail) break;
      const rest = `${tail.charAt(0).toUpperCase()}${tail.slice(1)}`;
      return { lead, rest: /[.!?]$/.test(rest) ? rest : `${rest}.` };
    }
  }
  return { lead: text, rest: null };
}

/**
 * The resource confirmation's words: the consequence stays the dialog's message, and the sentence
 * that says what the memory figure means on this kind of machine (`acceleratorMemoryExplanation`,
 * which `llamaMemoryWarning` folds into its warning) moves behind a "Why" disclosure. The numbers
 * are the info dialog's memory rows. A warning that does not carry the sentence stays whole.
 */
function splitMemoryWarning(
  message: string,
  kind: string | undefined
): { consequence: string; meaning: string | null } {
  const meaning = acceleratorMemoryExplanation(kind);
  if (!meaning || !message.includes(meaning)) return { consequence: message, meaning: null };
  const consequence = message
    .replace(meaning, '')
    .replace(/\s{2,}/g, ' ')
    .trim();
  return consequence ? { consequence, meaning } : { consequence: message, meaning: null };
}

/**
 * One row of the info dialog's fact list, in one of three kinds (design.md D-42):
 * - `id`: a value read character by character (the Ollama tag, the Hugging Face spec), in mono at
 *   the code role, 12/20, which every code surface in the app uses;
 * - `path`: a folder or file shown as where the model lives (the model store, the model file), in
 *   the body face, written with `~` for the home folder like every other folder in the app;
 * - prose (the default): a size, a speed, a sentence, in the body face.
 * The grid aligns on the first baseline, because the value's 12px mono and the label's 13px sans
 * differ in size. It was one mono face for ids and paths alike (V4-R2-8) until D-42 put a folder
 * that says where something lives back in sans.
 */
function DetailRow({
  label,
  children,
  kind = 'prose',
}: {
  label: string;
  children: React.ReactNode;
  kind?: 'prose' | 'id' | 'path';
}) {
  return (
    <div className="grid grid-cols-[minmax(8rem,auto)_minmax(0,1fr)] items-baseline gap-3 text-secondary">
      <span className="text-text-muted">{label}</span>
      <span
        className={[
          'min-w-0 text-right text-text-default',
          kind === 'id'
            ? 'break-all font-mono text-code'
            : kind === 'path'
              ? 'break-all'
              : 'break-words',
        ]
          .filter(Boolean)
          .join(' ')}
      >
        {children}
      </span>
    </div>
  );
}

/**
 * The info dialog's body: a container, not a control. The dialog places focus on it when it opens
 * (`onOpenAutoFocus` below, V4-04) instead of on its first control, the Official URL, which wore
 * the keyboard ring after a pointer pick of View info from the right-click menu: Chromium gives
 * `:focus-visible` to every script focus on that path (the dialog box, the Close button and a bare
 * div all match), so the only way to show no ring is to focus something that draws none.
 * `.br-local-info-body` has no outline, and the first Tab reaches the URL.
 */
function InfoDialogBody({
  children,
  bodyRef,
}: {
  children: React.ReactNode;
  bodyRef: React.RefObject<HTMLDivElement | null>;
}) {
  return (
    <div ref={bodyRef} tabIndex={-1} className="br-local-info-body space-y-2 py-3">
      {children}
    </div>
  );
}

export default function LocalModelInventory() {
  // Status + any in-flight install/warm-up operation live in the shared
  // store, so progress survives unmounting this panel (issue #34) and an
  // operation started from onboarding is visible here too.
  const { status: snapshot, operation, lastError } = useLlamaServer();
  const [isLoading, setIsLoading] = useState(() => llamaServerStore.getSnapshot().status === null);
  const [error, setError] = useState<string | null>(null);
  const [selectedModel, setSelectedModel] = useState<LlamaCppModel | null>(null);
  // Deletes are quick, local HTTP calls with no polling; they keep
  // component-local busy state.
  const [deleteAction, setDeleteAction] = useState<{ model: string; message: string } | null>(null);
  // Two confirmations that used to be `window.confirm`. The OS dialog is
  // theme-blind, unstyleable and modal to the whole app, and it is the one
  // control in Settings that could not be read in dark mode. `ConfirmationModal`
  // is the app's own primitive; the resource check keeps its RESOLVER here
  // because `runInstall`/`runWarmup` consume it as a boolean guard clause and
  // must now await the user rather than a synchronous return.
  const [pendingResourceConfirm, setPendingResourceConfirm] = useState<{
    message: string;
    /** What the memory figure means on this machine, folded behind "Why" in the dialog. */
    meaning: string | null;
    confirmLabel: string;
    resolve: (proceed: boolean) => void;
  } | null>(null);
  const [pendingDelete, setPendingDelete] = useState<LlamaCppModel | null>(null);
  // The install/warm-up/refresh flows outlive this panel by design (the
  // store owns the operation), but component-local state must never be set
  // after unmount — including refreshes performed after background installs.
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // The info dialog places focus on its own body when it opens (`onOpenAutoFocus` on the dialog).
  // Where focus goes when it closes is the shared dialog's job: a keyboard pick gives focus back
  // to the control that opened the menu, a pointer pick gives nothing back (V4-03).
  const infoBodyRef = useRef<HTMLDivElement>(null);

  const busy = !!operation || !!deleteAction;

  const refresh = useCallback(async () => {
    try {
      if (mountedRef.current) setError(null);
      await llamaServerStore.refresh();
    } catch (err) {
      if (mountedRef.current) setError(errorMessage(err));
    } finally {
      if (mountedRef.current) setIsLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // Surface a polled terminal failure (sidecar error / deadline timeout)
  // immediately; claimErrorToast keeps it exactly-once across surfaces and
  // the driving flow's own catch handler.
  useEffect(() => {
    if (!lastError) return;
    if (!llamaServerStore.claimErrorToast(lastError.opId)) return;
    toastService.error({
      title: terminalErrorTitle(lastError.kind),
      msg: lastError.message,
    });
  }, [lastError]);

  const catalog = useMemo(() => snapshot?.catalog ?? [], [snapshot]);
  const installedCount = useMemo(() => catalog.filter(isInstalled).length, [catalog]);
  // The info dialog's subtitle is the description's lead; the rest is its title's InfoTip.
  const selectedDescription = splitDescription(selectedModel?.description);

  const confirmResources = useCallback(
    (model: LlamaCppModel, confirmLabel: string) =>
      new Promise<boolean>((resolve) => {
        const system = snapshot?.system;
        const message = system ? llamaMemoryWarning(model, system) : null;
        if (!message) {
          resolve(true);
          return;
        }
        const { consequence, meaning } = splitMemoryWarning(
          message,
          system?.accelerator_memory_kind
        );
        setPendingResourceConfirm({ confirmLabel, message: consequence, meaning, resolve });
      }),
    [snapshot?.system]
  );

  const runInstall = useCallback(
    async (model: LlamaCppModel) => {
      if (llamaServerStore.getSnapshot().operation || deleteAction) return;
      if (!(await confirmResources(model, localModelsCopy.confirmResources.installAnyway))) return;
      let opId = llamaServerStore.beginOperation('install', model.name, 'Preparing install…', {
        poll: false,
      });
      try {
        // Not on Apple Silicon: there the bare Ollama tag (`qwen3.8:27b`) is a
        // manifest list that resolves to the MLX build, which llama-server
        // cannot load. The pull "succeeded", the toast said installed, and the
        // row went on reading "Needs download" over ~19 GB the user could not
        // use. The daemon's own download fetches the pinned GGUF instead.
        const ollamaPullIsLoadable =
          llamaServerStore.getSnapshot().status?.system.accelerator_memory_kind !== 'apple_unified';
        if (model.ollama_name && ollamaPullIsLoadable) {
          // Only the daemon's own Ollama, and only when this window can reach
          // it; otherwise the daemon's own download below.
          const host = await reachableOllamaHost();
          const ollama = host ? await checkOllamaStatus(host) : null;
          // The Ollama check may settle after this flow lost the operation
          // (deadline timeout, or a newer retry superseded it). A stale flow
          // must stop here: beginning the fallback operation below would
          // supersede the newer operation and its timers.
          if (llamaServerStore.getSnapshot().operation?.id !== opId) return;
          if (host && ollama?.isRunning) {
            llamaServerStore.setOperationMessage(opId, `Pulling ${model.ollama_name} from Ollama…`);
            const pulled = await pullOllamaModel(
              model.ollama_name,
              (progress) => {
                llamaServerStore.setOperationMessage(opId, progressLabel(progress));
              },
              host
            );
            if (!pulled.ok) {
              throw new Error(localModelsCopy.pullFailed(model.ollama_name, pulled.error));
            }
            // End the operation BEFORE reporting success: a pull that
            // completes after its deadline (or after being superseded) must
            // not toast stale success, and ending first also disarms the
            // deadline so it cannot fire during the post-success refresh.
            if (!llamaServerStore.endOperation(opId)) return;
            toastService.success({
              title: 'Local model installed',
              msg: `${model.display_name} was downloaded with Ollama.`,
            });
            await refresh();
            return;
          }
        }

        // Switch to the polling operation: the store now tracks download
        // progress until ready/error/timeout, even if this panel unmounts.
        opId = llamaServerStore.beginOperation(
          'install',
          model.name,
          'Starting Llama Server fallback download…'
        );
        const res = await llamacppEnsure({ body: { model: model.name }, throwOnError: true });
        llamaServerStore.applyStatus(res.data, opId);
        await llamaServerStore.waitForReady(model.name, opId);
        toastService.success({
          title: 'Local model installed',
          msg: `${model.display_name} is ready in the Llama Server cache.`,
        });
        await refresh();
      } catch (err) {
        const terminal = llamaServerStore.getSnapshot().lastError;
        if (terminal?.opId === opId) {
          // The store already failed this operation terminally (polled
          // sidecar error / timeout); toast the retained error exactly once.
          if (llamaServerStore.claimErrorToast(opId)) {
            toastService.error({ title: terminalErrorTitle(terminal.kind), msg: terminal.message });
          }
        } else if (llamaServerStore.getSnapshot().operation?.id === opId) {
          // Still ours: a plain driving-flow failure.
          toastService.error({
            title: 'Local model install failed',
            msg: errorMessage(err),
            traceback: err instanceof Error ? err.stack || '' : '',
          });
        }
        // Superseded by a newer operation: stay silent, it owns the UX.
      } finally {
        llamaServerStore.endOperation(opId);
      }
    },
    [confirmResources, deleteAction, refresh]
  );

  const runWarmup = useCallback(
    async (model: LlamaCppModel) => {
      if (llamaServerStore.getSnapshot().operation || deleteAction) return;
      if (!(await confirmResources(model, localModelsCopy.confirmResources.warmUpAnyway))) return;
      const opId = llamaServerStore.beginOperation('warmup', model.name, 'Warming up model…');

      try {
        const res = await llamacppWarmup({ body: { model: model.name }, throwOnError: true });
        if (!res.data.output.trim()) {
          throw new Error('Llama Server returned an empty warm-up response');
        }
        // End the operation BEFORE reporting success: a warm-up that settles
        // after a terminal failure (polled sidecar error / deadline timeout)
        // or after being superseded must not toast stale success, and ending
        // first disarms the deadline so it cannot fire during the
        // post-success refresh below.
        if (!llamaServerStore.endOperation(opId)) return;
        toastService.success({
          title: 'Local model warmed up',
          msg: `${model.display_name} produced a test response.`,
        });
        await refresh();
      } catch (err) {
        const terminal = llamaServerStore.getSnapshot().lastError;
        if (terminal?.opId === opId) {
          if (llamaServerStore.claimErrorToast(opId)) {
            toastService.error({ title: terminalErrorTitle(terminal.kind), msg: terminal.message });
          }
        } else if (llamaServerStore.getSnapshot().operation?.id === opId) {
          toastService.error({
            title: 'Local model warm-up failed',
            msg: errorMessage(err),
            traceback: err instanceof Error ? err.stack || '' : '',
          });
        }
      } finally {
        llamaServerStore.endOperation(opId);
      }
    },
    [confirmResources, deleteAction, refresh]
  );

  const runDelete = useCallback(
    async (model: LlamaCppModel) => {
      setDeleteAction({ model: model.name, message: 'Deleting local model…' });
      try {
        let deletedSomething = false;
        let deletedTags: string[] = [];
        if (model.download_source === 'ollama' && model.ollama_name) {
          const host = await reachableOllamaHost();
          const ollama = host ? await checkOllamaStatus(host) : null;
          if (!host || !ollama?.isRunning) {
            throw new Error(localModelsCopy.deleteResult.ollamaNotRunning);
          }
          // The tags that hold the file this row lists — NOT `ollama_name`.
          // On Apple Silicon the bare tag is the MLX build and the file comes
          // from a GGUF tag beside it, so deleting `ollama_name` removed the
          // model the Ollama provider chats with and left this one in place.
          const tags = model.model_path
            ? await ollamaTagsForModelFile(model.model_path, model.ollama_name, host)
            : [];
          if (tags.length === 0) {
            throw new Error(
              localModelsCopy.deleteResult.noTag(model.display_name, model.model_path)
            );
          }
          for (const tag of tags) {
            if (!(await deleteOllamaModel(tag, host))) {
              throw new Error(localModelsCopy.deleteResult.tagRefused(tag));
            }
            deletedTags = [...deletedTags, tag];
          }
          deletedSomething = true;
        }

        if (model.fallback_download_status === 'downloaded') {
          const res = await llamacppDelete({ body: { model: model.name }, throwOnError: true });
          deletedSomething = res.data.deleted_fallback_cache || deletedSomething;
          llamaServerStore.applyStatus(res.data.status);
        }

        if (!deletedSomething) {
          throw new Error('No cached local files were removed for this model.');
        }
        toastService.success({
          title: localModelsCopy.deleteResult.deleted,
          msg:
            deletedTags.length > 0
              ? localModelsCopy.deleteResult.removedTags(model.display_name, deletedTags)
              : localModelsCopy.deleteResult.removed(model.display_name),
        });
        await refresh();
      } catch (err) {
        toastService.error({
          title: localModelsCopy.deleteResult.failed,
          msg: errorMessage(err),
          traceback: err instanceof Error ? err.stack || '' : '',
        });
      } finally {
        if (mountedRef.current) setDeleteAction(null);
      }
    },
    [refresh]
  );

  // A file that does not match the published one keeps working; Download again
  // deletes the copy in Biorouter's cache and downloads the pinned file.
  const runDownloadAgain = useCallback(
    async (model: LlamaCppModel) => {
      if (model.fallback_download_status === 'downloaded') {
        try {
          const res = await llamacppDelete({ body: { model: model.name }, throwOnError: true });
          llamaServerStore.applyStatus(res.data.status);
        } catch (err) {
          toastService.error({
            title: localModelsCopy.deleteResult.failed,
            msg: errorMessage(err),
          });
          return;
        }
      }
      await runInstall({ ...model, downloaded: false, fallback_download_status: 'not_downloaded' });
    },
    [runInstall]
  );

  const rowItems = (model: LlamaCppModel, busyNow: boolean): RowActionItem[] => {
    const items: RowActionItem[] = [
      {
        label: localModelsCopy.viewInfo,
        action: 'details',
        onSelect: () => setSelectedModel(model),
      },
    ];
    if (isInstalled(model)) {
      if (model.file_warning) {
        items.push({
          label: localModelsCopy.downloadAgain,
          action: 'download-again',
          onSelect: () => void runDownloadAgain(model),
          disabled: busyNow,
        });
      }
      items.push(
        {
          label: localModelsCopy.warmUp,
          action: 'warm-up',
          onSelect: () => void runWarmup(model),
          disabled: busyNow,
        },
        { kind: 'separator' },
        {
          label: localModelsCopy.delete,
          action: 'delete',
          onSelect: () => setPendingDelete(model),
          destructive: true,
          disabled: busyNow,
        }
      );
    }
    return items;
  };

  const detail = localModelsCopy.detail;

  return (
    <SettingSection
      id={SETTINGS_SECTION_IDS.localModels}
      title={localModelsCopy.section}
      help={localModelsCopy.sectionHelp}
      action={
        <div className="br-local-models-header-action">
          {!isLoading && catalog.length > 0 ? (
            <span className="text-supporting tabular-nums text-text-muted">
              {localModelsCopy.installedCount(installedCount, catalog.length)}
            </span>
          ) : null}
          {/* A glyph alone: its name is also its tooltip, as every icon action's is. */}
          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                type="button"
                shape="round"
                size="sm"
                variant="ghost"
                className="br-local-models-refresh"
                onClick={() => void refresh()}
                disabled={isLoading || busy}
                aria-label={localModelsCopy.refresh}
              >
                {isLoading ? <Spinner /> : <RefreshCw />}
              </Button>
            </TooltipTrigger>
            <TooltipContent>{localModelsCopy.refresh}</TooltipContent>
          </Tooltip>
        </div>
      }
    >
      {error && (
        <Note
          tone="warning"
          role="alert"
          icon={AlertTriangle}
          className="mb-2"
          action={
            <Button type="button" size="sm" variant="secondary" onClick={() => void refresh()}>
              {localModelsCopy.retry}
            </Button>
          }
        >
          {error}
        </Note>
      )}

      {isLoading ? (
        <div className="biorouter-settings-row br-setting-row">
          <div className="br-setting-row-text gap-1.5">
            <Skeleton className="h-4 w-56" />
            <Skeleton className="h-3 w-40" />
          </div>
        </div>
      ) : (
        catalog.map((model) => {
          const installed = isInstalled(model);
          const mine = operation && operation.model === model.name ? operation : null;
          const busyLabel = mine
            ? compactStatusMessage(mine.message ?? operationFallbackLabel(mine, model.display_name))
            : deleteAction && deleteAction.model === model.name
              ? deleteAction.message
              : null;
          const isInstalling = mine?.kind === 'install' || mine?.kind === 'start';
          const items = rowItems(model, busy);
          const warning = model.file_warning
            ? localModelsCopy.fileMismatch
            : fitWarning(model, snapshot?.system);

          return (
            <RowContextMenu key={model.name} items={items}>
              <div
                className="biorouter-settings-row br-setting-row"
                data-testid={`local-model-${model.name}`}
              >
                <div className="br-setting-row-text">
                  <div className="br-setting-row-head">
                    <span className="br-setting-row-label text-label text-text-default">
                      {model.display_name}
                    </span>
                  </div>
                  {/* One line under the name: the facts, or what is happening to the model
                      right now. The warning word shows only when the daemon rated the model
                      above this computer's recommendation, below its minimum, or CPU only. */}
                  {busyLabel ? (
                    <span
                      role="status"
                      className="br-local-model-busy text-supporting text-text-muted"
                    >
                      <Spinner size={14} />
                      <span className="min-w-0 [overflow-wrap:anywhere]">{busyLabel}</span>
                    </span>
                  ) : (
                    <span className="text-supporting text-text-muted">
                      {factsLine(model)}
                      {warning ? (
                        <>
                          {' · '}
                          <span className="text-text-warning">{warning}</span>
                        </>
                      ) : null}
                    </span>
                  )}
                </div>
                <div className="br-setting-row-control br-local-model-actions">
                  {/* The ⋯ comes first, so an Install button is the row's LAST control and ends
                      on the same right edge as Change…, Manage… and "Installed" (V4-25). The
                      cell it reserves is hidden at rest and opens on hover, to the left of
                      Install, so nothing moves when the pointer arrives. */}
                  <RowActions
                    menu={items}
                    size="sm"
                    menuLabel={localModelsCopy.more(model.display_name)}
                    // What an installed row says at rest, in the cell the ⋯ takes over on hover.
                    meta={
                      installed ? (
                        <span className="br-local-model-installed">
                          <StatusDot tone="success" />
                          {stateWord(model)}
                        </span>
                      ) : undefined
                    }
                  />
                  {!installed ? (
                    <Button
                      type="button"
                      size="sm"
                      variant="secondary"
                      // The name follows the visible word ("Install Gemma 4 12B", then "Installing Gemma 4 12B"),
                      // so what a screen reader says always contains what the button shows.
                      aria-label={`${
                        isInstalling ? localModelsCopy.installing : localModelsCopy.install
                      } ${model.display_name}`}
                      onClick={() => void runInstall(model)}
                      disabled={busy}
                    >
                      {isInstalling ? (
                        <>
                          <Spinner />
                          {localModelsCopy.installing}
                        </>
                      ) : (
                        localModelsCopy.install
                      )}
                    </Button>
                  ) : null}
                </div>
              </div>
            </RowContextMenu>
          );
        })
      )}

      <ModalShell
        data-setting-id="elsewhere.local_models"
        open={!!selectedModel}
        onOpenChange={(open) => !open && setSelectedModel(null)}
        size="lg"
        scrollBody
        onOpenAutoFocus={(event) => {
          event.preventDefault();
          infoBodyRef.current?.focus({ preventScroll: true });
        }}
        title={selectedModel?.display_name ?? ''}
        titleInfo={
          selectedDescription.rest && selectedModel ? (
            <InfoTip label={selectedModel.display_name} help={selectedDescription.rest} />
          ) : undefined
        }
        subtitle={selectedDescription.lead || undefined}
        footer={
          selectedModel ? (
            <>
              <Button type="button" variant="secondary" onClick={() => setSelectedModel(null)}>
                {localModelsCopy.close}
              </Button>
              {isInstalled(selectedModel) ? (
                <Button type="button" onClick={() => void runWarmup(selectedModel)} disabled={busy}>
                  {localModelsCopy.warmUpModel}
                </Button>
              ) : (
                <Button
                  type="button"
                  onClick={() => void runInstall(selectedModel)}
                  disabled={busy}
                >
                  {localModelsCopy.installModel}
                </Button>
              )}
            </>
          ) : null
        }
      >
        {selectedModel && (
          <InfoDialogBody bodyRef={infoBodyRef}>
            <DetailRow label={detail.status}>{stateWord(selectedModel)}</DetailRow>
            <DetailRow label={detail.family}>{selectedModel.family}</DetailRow>
            <DetailRow label={detail.download}>{selectedModel.download_size}</DetailRow>
            {/* The hint without its memory clause: the memory rows below say it, in GB. */}
            <DetailRow label={detail.expectedSpeed}>{speedDetail(selectedModel)}</DetailRow>
            <DetailRow label={detail.context}>
              {formatContext(selectedModel.context_limit)} tokens
            </DetailRow>
            <DetailRow label={detail.minimumMemory}>
              {localModelsCopy.gpuMemory(selectedModel.min_gpu_memory_gib)}
            </DetailRow>
            <DetailRow label={detail.recommendedMemory}>
              {localModelsCopy.gpuMemory(selectedModel.recommended_gpu_memory_gib)}
            </DetailRow>
            <DetailRow label={detail.detectedMemory}>
              {snapshot ? detectedMemoryText(snapshot.system) : null}
            </DetailRow>
            {/* The verdict in words; the numbers are the three memory rows above. The daemon's
                sentence repeated this label and printed `apple_unified` (vision FR-R2-6). */}
            <DetailRow label={detail.recommendation}>
              {fitVerdict(selectedModel, snapshot?.system)}
            </DetailRow>
            {/* Two identifiers in mono at the code role; the two paths below say where the
                model lives, so they are names with a place, in sans (design.md D-42). */}
            <DetailRow label={detail.ollamaModel} kind="id">
              {selectedModel.ollama_name ?? 'none'}
            </DetailRow>
            <DetailRow label={detail.fallbackDownload} kind="id">
              {selectedModel.hf_spec}
            </DetailRow>
            <DetailRow label={detail.officialUrl}>
              <button
                type="button"
                className="inline-flex min-w-0 items-center justify-end gap-1 text-text-accent hover:underline"
                onClick={() =>
                  window.open(selectedModel.official_url, '_blank', 'noopener,noreferrer')
                }
              >
                <span className="truncate">{selectedModel.official_url}</span>
                <ExternalLink className="h-3.5 w-3.5 shrink-0" />
              </button>
            </DetailRow>
            <DetailRow label={detail.modelStore} kind="path">
              {snapshot?.system.model_cache_dir
                ? tildePath(snapshot.system.model_cache_dir, homeFolder())
                : 'unknown'}
            </DetailRow>
            {selectedModel.model_path && (
              <DetailRow label={detail.modelBlob} kind="path">
                {tildePath(selectedModel.model_path, homeFolder())}
              </DetailRow>
            )}
          </InfoDialogBody>
        )}
      </ModalShell>

      {/* Not `destructive`: an over-provisioned install is a slow download, not
          a deletion, and the loud variant would say the wrong thing about it. */}
      <ConfirmationModal
        isOpen={pendingResourceConfirm !== null}
        title={localModelsCopy.confirmResources.title}
        message={pendingResourceConfirm?.message ?? ''}
        confirmLabel={
          pendingResourceConfirm?.confirmLabel ?? localModelsCopy.confirmResources.fallbackConfirm
        }
        cancelLabel={localModelsCopy.confirmResources.cancel}
        confirmVariant="default"
        onConfirm={() => {
          pendingResourceConfirm?.resolve(true);
          setPendingResourceConfirm(null);
        }}
        onCancel={() => {
          pendingResourceConfirm?.resolve(false);
          setPendingResourceConfirm(null);
        }}
        details={pendingResourceConfirm?.meaning ?? undefined}
        detailsLabel={localModelsCopy.confirmResources.why}
      />

      {/* `deleteAction` is the IN-FLIGHT state, not the pending one — hence the
          separate `pendingDelete`. Feeding `deleteAction` in as `isOpen` would
          reopen the dialog for the duration of the delete it just started. */}
      <ConfirmationModal
        isOpen={pendingDelete !== null}
        title={localModelsCopy.confirmDelete.title}
        message={
          pendingDelete
            ? // Not `ollama_name`: that tag may be a different build from the
              // file this row lists (see `runDelete`), and naming it here told
              // the user the wrong model was about to go.
              pendingDelete.download_source === 'ollama'
              ? localModelsCopy.confirmDelete.ollamaMessage(pendingDelete.display_name)
              : localModelsCopy.confirmDelete.message(pendingDelete.display_name)
            : ''
        }
        confirmLabel={localModelsCopy.confirmDelete.confirm}
        cancelLabel={localModelsCopy.confirmDelete.cancel}
        confirmVariant="destructive"
        isSubmitting={deleteAction !== null}
        onConfirm={() => {
          const model = pendingDelete;
          setPendingDelete(null);
          if (model) void runDelete(model);
        }}
        onCancel={() => setPendingDelete(null)}
      />
    </SettingSection>
  );
}
