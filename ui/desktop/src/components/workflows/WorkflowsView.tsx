import { useState, useEffect, useRef } from 'react';
import {
  listSavedWorkflows,
  saveWorkflow,
  parseWorkflowFromFile,
} from '../../workflow/workflow_management';
import { AlertCircle } from '../icons/app-icons';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { LibraryPage, type LibraryItem } from '../library';
import { isBrowserSurface } from '../../utils/surface';
import { matchesWorkflowListing, workflowListing, workflowYaml } from './workflowListing';
import { MainPanelLayout } from '../Layout/MainPanelLayout';
import { ModalShell } from '../ModalShell';
import { toastSuccess, toastError } from '../../toasts';
import { errorMessage } from '../../utils/conversionUtils';
import {
  deleteWorkflow,
  WorkflowManifest,
  startAgent,
  setWorkflowSlashCommand,
  workflowToYaml,
} from '../../api';
// Through `schedule.ts`, never the generated `scheduleWorkflow`: that module is
// where every schedule write carries the person's proof and reads a refusal.
import { scheduleWorkflowById } from '../../schedule';
import ImportWorkflowForm from './ImportWorkflowForm';
import CreateEditWorkflowModal from './CreateEditWorkflowModal';
import { generateDeepLink, Workflow } from '../../workflow';
import { useNavigation } from '../../hooks/useNavigation';
import { CronPicker } from '../schedule/CronPicker';
import { focusDialogOnOpen } from '../schedule/dialogFocus';
import { getInitialWorkingDir } from '../../utils/workingDir';
import { startChatFailureNotice } from '../../utils/startChatFailure';
import { BUILTIN_RECREATED_TITLE, isBuiltinWorkflow } from '../../utils/builtins';
import { ConfirmationModal } from '../ui/ConfirmationModal';
import { EmptyState } from '../ui/empty-state';
import { useConfig } from '../ConfigContext';
import { userActionHeaders } from '../../utils/userAction';
import { rowTimeTitle } from './shared/rowTime';
import { cronSentence, shortCron } from './shortCron';
import { workflowFormCopy, workflowsCopy as copy } from './copy';

function WorkflowDetails({ workflow, installed }: { workflow: Workflow; installed: boolean }) {
  const [expanded, setExpanded] = useState(false);
  const starters = workflow.activities?.filter((text) => !/^message:/i.test(text)) ?? [];
  return (
    <>
      {installed && <p>{workflowListing.details}</p>}
      {starters.length > 0 && (
        <section>
          <h3>{workflowFormCopy.activities.buttons}</h3>
          <ul>
            {starters.slice(0, expanded ? starters.length : 8).map((text, i) => (
              <li key={i}>{text}</li>
            ))}
          </ul>
          {starters.length > 8 && (
            <Button variant="link" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
              {expanded ? copy.fewer : copy.showAll(starters.length)}
            </Button>
          )}
        </section>
      )}
    </>
  );
}

export default function WorkflowsView() {
  const setView = useNavigation();
  const { refreshConfig } = useConfig();
  const [savedWorkflows, setSavedWorkflows] = useState<WorkflowManifest[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [selectedWorkflow, setSelectedWorkflow] = useState<WorkflowManifest | null>(null);
  const [showEditor, setShowEditor] = useState(false);
  const [workflowToDelete, setWorkflowToDelete] = useState<WorkflowManifest | null>(null);
  const [isDeletingWorkflow, setIsDeletingWorkflow] = useState(false);

  const [showCreateDialog, setShowCreateDialog] = useState(false);
  const [showImportDialog, setShowImportDialog] = useState(false);

  const [showScheduleDialog, setShowScheduleDialog] = useState(false);
  const [scheduleWorkflowManifest, setScheduleWorkflowManifest] = useState<WorkflowManifest | null>(
    null
  );
  const [scheduleCron, setScheduleCron] = useState<string>('');
  const [isSavingSchedule, setIsSavingSchedule] = useState(false);

  const [showSlashCommandDialog, setShowSlashCommandDialog] = useState(false);
  const [slashCommandWorkflowManifest, setSlashCommandWorkflowManifest] =
    useState<WorkflowManifest | null>(null);
  const [slashCommand, setSlashCommand] = useState<string>('');
  const [slashCommandError, setSlashCommandError] = useState('');
  const [isSavingSlashCommand, setIsSavingSlashCommand] = useState(false);
  const [scheduleValid, setScheduleIsValid] = useState(true);

  const [adding, setAdding] = useState(false);
  const [addError, setAddError] = useState<{ message: string; needsRefresh: boolean }>();
  const loadGeneration = useRef(0);

  const loadSavedWorkflows = async () => {
    const generation = ++loadGeneration.current;
    setLoading(true);
    try {
      const manifests = await listSavedWorkflows();
      if (generation !== loadGeneration.current) return undefined;
      setSavedWorkflows(manifests);
      setAddError(undefined);
      setError(null);
      return manifests;
    } catch (err) {
      if (generation === loadGeneration.current) {
        setError(errorMessage(err, copy.loadFailedTitle));
        setSavedWorkflows([]);
      }
      return undefined;
    } finally {
      if (generation === loadGeneration.current) setLoading(false);
    }
  };

  useEffect(() => {
    void loadSavedWorkflows();
    return () => {
      loadGeneration.current += 1;
    };
  }, []);

  const addFromMarketplace = async () => {
    if (loading || adding || error || addError?.needsRefresh) return;
    setAdding(true);
    setAddError(undefined);
    try {
      const workflow = await parseWorkflowFromFile(workflowYaml);
      if (!matchesWorkflowListing(workflow)) throw new Error(copy.invalidTemplate);
      const id = await saveWorkflow(workflow, null);
      const manifests = await loadSavedWorkflows();
      if (!manifests?.some((m) => m.id === id && matchesWorkflowListing(m.workflow))) {
        setAddError({ message: copy.unconfirmed, needsRefresh: true });
        return;
      }
      toastSuccess({ title: copy.importDialog.imported(workflow.title) });
    } catch (err) {
      setAddError({ message: errorMessage(err, copy.addFailed), needsRefresh: false });
    } finally {
      setAdding(false);
    }
  };

  const handleStartWorkflowChat = async (workflow: Workflow) => {
    try {
      const newAgent = await startAgent({
        body: {
          working_dir: getInitialWorkingDir(),
          workflow,
        },
        headers: await userActionHeaders(),
        throwOnError: true,
      });
      const session = newAgent.data;
      setView('pair', {
        disableAnimation: true,
        resumeSessionId: session.id,
      });
    } catch (error) {
      // A toast, not `setError`: that state is the LIST's load error, and
      // setting it replaced a list that had loaded fine with "Couldn't load
      // workflows", whose Try again reloads the list rather than the chat.
      console.error('Failed to start workflow chat:', error);
      toastError(startChatFailureNotice(error, { kept: false }));
    }
  };

  const handleStartWorkflowChatInNewWindow = (workflowId: string) => {
    try {
      window.electron.createChatWindow(
        undefined,
        getInitialWorkingDir(),
        undefined,
        undefined,
        'pair',
        workflowId
      );
    } catch (error) {
      toastError({ title: copy.openFailed, msg: errorMessage(error) });
    }
  };

  const handleDeleteWorkflow = async () => {
    if (!workflowToDelete || isDeletingWorkflow) return;
    const workflowManifest = workflowToDelete;
    setIsDeletingWorkflow(true);
    try {
      await deleteWorkflow({
        body: { id: workflowManifest.id },
        headers: await userActionHeaders(),
        throwOnError: true,
      });
      await loadSavedWorkflows();
      setWorkflowToDelete(null);
      toastSuccess({ title: copy.deleted(workflowManifest.workflow.title) });
    } catch (err) {
      // A toast with the reason, not `setError`: that state is the LIST's load
      // error, and it replaced a list that had loaded fine with "Couldn't load
      // workflows" over a delete that had merely been refused.
      console.error('Failed to delete workflow:', err);
      toastError({
        title: copy.couldNotDelete(workflowManifest.workflow.title),
        msg: errorMessage(err),
      });
      setWorkflowToDelete(null);
    } finally {
      setIsDeletingWorkflow(false);
    }
  };

  const handleEditWorkflow = (workflowManifest: WorkflowManifest) => {
    setSelectedWorkflow(workflowManifest);
    setShowEditor(true);
  };

  const handleEditorClose = (wasSaved?: boolean) => {
    setShowEditor(false);
    setSelectedWorkflow(null);
    if (wasSaved) {
      loadSavedWorkflows();
    }
  };

  const handleCopyDeeplink = async (workflowManifest: WorkflowManifest) => {
    try {
      const deeplink = await generateDeepLink(workflowManifest.workflow);
      await navigator.clipboard.writeText(deeplink);
      toastSuccess({ title: copy.linkCopied });
    } catch (error) {
      console.error('Failed to copy deeplink:', error);
      toastError({ title: copy.couldNotCopyLink, msg: errorMessage(error) });
    }
  };

  const handleCopyYaml = async (workflowManifest: WorkflowManifest) => {
    try {
      const response = await workflowToYaml({
        body: { workflow: workflowManifest.workflow },
        throwOnError: true,
      });

      if (!response.data?.yaml) {
        throw new Error('No YAML data returned from API');
      }

      await navigator.clipboard.writeText(response.data.yaml);
      toastSuccess({ title: copy.yamlCopied });
    } catch (error) {
      console.error('Failed to copy YAML:', error);
      toastError({ title: copy.couldNotCopyYaml, msg: errorMessage(error) });
    }
  };

  const handleExportFile = async (workflowManifest: WorkflowManifest) => {
    try {
      const response = await workflowToYaml({
        body: { workflow: workflowManifest.workflow },
        throwOnError: true,
      });

      if (!response.data?.yaml) {
        throw new Error('No YAML data returned from API');
      }

      const sanitizedTitle = (workflowManifest.workflow.title || 'workflow')
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, '-')
        .replace(/^-|-$/g, '');

      const filename = `${sanitizedTitle}.yaml`;

      const result = await window.electron.showSaveDialog({
        title: copy.exportDialogTitle,
        defaultPath: filename,
        filters: [
          { name: copy.yamlFiles, extensions: ['yaml', 'yml'] },
          { name: copy.allFiles, extensions: ['*'] },
        ],
      });

      if (!result.canceled && result.filePath) {
        // `writeFile` answers false when the main process refused the path or the write failed.
        const written = await window.electron.writeFile(result.filePath, response.data.yaml);
        if (!written) throw new Error(copy.couldNotWriteFile);
        toastSuccess({ title: copy.savedTo(result.filePath) });
      }
    } catch (error) {
      console.error('Failed to export workflow:', error);
      toastError({ title: copy.couldNotExport, msg: errorMessage(error) });
    }
  };

  const handleOpenScheduleDialog = (workflowManifest: WorkflowManifest) => {
    setScheduleWorkflowManifest(workflowManifest);
    setScheduleCron(workflowManifest.schedule_cron || '0 0 14 * * *');
    setShowScheduleDialog(true);
  };

  const closeScheduleDialog = () => {
    setShowScheduleDialog(false);
    setScheduleWorkflowManifest(null);
  };

  const handleSaveSchedule = async () => {
    if (!scheduleWorkflowManifest || !scheduleValid || isSavingSchedule) return;

    setIsSavingSchedule(true);
    try {
      // ⚠ Awaited AND read. This call used to send no proof and ignore the
      // answer, so a refused save — the daemon refuses a schedule whose work is
      // private to a caller it cannot believe (issue #56) — still toasted
      // "Schedule saved" over a workflow that was never scheduled.
      await scheduleWorkflowById(scheduleWorkflowManifest.id, scheduleCron);

      // Named here too. The confirmation is the last chance to notice that the
      // wrong row's button was pressed.
      toastSuccess({ title: copy.schedule.saved(scheduleWorkflowManifest.workflow.title) });

      closeScheduleDialog();
      await loadSavedWorkflows();
    } catch (error) {
      console.error('Failed to save schedule:', error);
      // A toast with the daemon's own words, and the dialog left open on the
      // schedule as it still is. Not `setError`: that state is the LIST's load
      // error, and it replaced a list that had loaded fine with "Couldn't load
      // workflows" (see `handleStartWorkflowChat`).
      toastError({
        title: copy.schedule.notSaved,
        msg: error instanceof Error ? error.message : 'Failed to save schedule',
      });
    } finally {
      setIsSavingSchedule(false);
    }
  };

  const handleRemoveSchedule = async () => {
    if (!scheduleWorkflowManifest || isSavingSchedule) return;

    setIsSavingSchedule(true);
    try {
      // ⚠ The worse half of the same defect: a refused removal toasted
      // "will no longer run automatically" while the schedule kept running.
      await scheduleWorkflowById(scheduleWorkflowManifest.id, null);

      toastSuccess({ title: copy.schedule.removed(scheduleWorkflowManifest.workflow.title) });

      closeScheduleDialog();
      await loadSavedWorkflows();
    } catch (error) {
      console.error('Failed to remove schedule:', error);
      toastError({
        title: copy.schedule.notRemoved,
        msg: error instanceof Error ? error.message : 'Failed to remove schedule',
      });
    } finally {
      setIsSavingSchedule(false);
    }
  };

  const handleOpenSlashCommandDialog = (workflowManifest: WorkflowManifest) => {
    setSlashCommandError('');
    setSlashCommandWorkflowManifest(workflowManifest);
    setSlashCommand(workflowManifest.slash_command || '');
    setShowSlashCommandDialog(true);
  };

  const closeSlashCommandDialog = () => {
    setShowSlashCommandDialog(false);
    setSlashCommandWorkflowManifest(null);
  };

  const refreshConfigAfterSlashCommandWrite = async () => {
    try {
      await refreshConfig();
    } catch (error) {
      console.error('Failed to refresh config after updating a workflow slash command:', error);
    }
  };

  const handleSaveSlashCommand = async () => {
    if (!slashCommandWorkflowManifest || isSavingSlashCommand) return;

    setIsSavingSlashCommand(true);
    setSlashCommandError('');
    try {
      await setWorkflowSlashCommand({
        throwOnError: true,
        body: {
          id: slashCommandWorkflowManifest.id,
          slash_command: slashCommand || null,
        },
      });
      await refreshConfigAfterSlashCommandWrite();

      toastSuccess({
        title: slashCommand ? copy.slash.saved(slashCommand) : copy.slash.removed,
      });

      closeSlashCommandDialog();
      await loadSavedWorkflows();
    } catch (error) {
      console.error('Failed to save slash command:', error);
      setSlashCommandError(
        typeof error === 'string' ? error : errorMessage(error, copy.slash.couldNotSave)
      );
    } finally {
      setIsSavingSlashCommand(false);
    }
  };

  const handleRemoveSlashCommand = async () => {
    if (!slashCommandWorkflowManifest || isSavingSlashCommand) return;

    setIsSavingSlashCommand(true);
    setSlashCommandError('');
    try {
      await setWorkflowSlashCommand({
        throwOnError: true,
        body: {
          id: slashCommandWorkflowManifest.id,
          slash_command: null,
        },
      });
      await refreshConfigAfterSlashCommandWrite();

      toastSuccess({ title: copy.slash.removed });

      closeSlashCommandDialog();
      await loadSavedWorkflows();
    } catch (error) {
      console.error('Failed to remove slash command:', error);
      setSlashCommandError(
        typeof error === 'string' ? error : errorMessage(error, copy.slash.couldNotRemove)
      );
    } finally {
      setIsSavingSlashCommand(false);
    }
  };

  const titleCounts = new Map<string, number>();
  for (const {
    workflow: { title },
  } of savedWorkflows) {
    titleCounts.set(title, (titleCounts.get(title) ?? 0) + 1);
  }
  const displayName = ({ workflow, file_path }: WorkflowManifest) =>
    (titleCounts.get(workflow.title) ?? 0) > 1
      ? workflow.title + ' · ' + file_path.split(/[\\/]/).pop()
      : workflow.title;
  const owned = savedWorkflows.map((manifest): LibraryItem => {
    const { id, workflow, slash_command: command, schedule_cron: cron } = manifest;
    const builtIn = isBuiltinWorkflow(manifest.file_path);
    const installed = !builtIn && matchesWorkflowListing(workflow);
    const facts: LibraryItem['facts'] = [];
    if (cron) facts.push([copy.scheduleBadgeLabel, cronSentence(cron)]);
    if (command) facts.push([copy.slash.title, '/' + command]);
    if (workflow.version) facts.push([copy.version, workflow.version]);
    if (workflow.parameters?.length)
      facts.push([copy.parameters, workflow.parameters.map((p) => p.key).join(', ')]);
    const modified = builtIn ? null : rowTimeTitle(new Date(manifest.last_modified));
    if (modified)
      facts.push([
        copy.modifiedLabel,
        <time key="modified" dateTime={manifest.last_modified} className="tabular-nums">
          {modified}
        </time>,
      ]);
    facts.push([copy.file, manifest.file_path]);

    return {
      id,
      source: builtIn ? 'builtin' : installed ? 'installed' : 'personal',
      registryId: installed ? workflowListing.registryId : undefined,
      category: installed ? workflowListing.category : undefined,
      tags: installed ? workflowListing.tags : undefined,
      name: displayName(manifest),
      description: workflow.description,
      prefix: [shortCron(cron), command && '/' + command].filter(Boolean).join(' · '),
      keywords: [
        ...(command ? [command, '/' + command] : []),
        ...(installed ? (workflowListing.keywords ?? []) : []),
      ],
      notice: builtIn ? BUILTIN_RECREATED_TITLE : undefined,
      summary: installed
        ? copy.reviewData
        : workflow.activities
            ?.find((text) => /^message:/i.test(text))
            ?.replace(/^message:/i, '')
            .trim(),
      download: installed ? workflowListing.download : undefined,
      credit: installed ? workflowListing.credit : undefined,
      facts,
      details: <WorkflowDetails workflow={workflow} installed={installed} />,
      primary: {
        label: copy.run,
        onSelect: () => handleStartWorkflowChat(workflow),
        closeCard: true,
      },
      menu: [
        ...(!isBrowserSurface()
          ? [{ label: copy.runInNewWindow, onSelect: () => handleStartWorkflowChatInNewWindow(id) }]
          : []),
        { label: copy.edit, onSelect: () => handleEditWorkflow(manifest) },
        { label: copy.slashCommandItem, onSelect: () => handleOpenSlashCommandDialog(manifest) },
        { label: copy.scheduleItem, onSelect: () => handleOpenScheduleDialog(manifest) },
        { kind: 'separator' },
        { label: copy.copyLink, onSelect: () => void handleCopyDeeplink(manifest) },
        { label: copy.copyYaml, onSelect: () => void handleCopyYaml(manifest) },
        { label: copy.exportToFile, onSelect: () => void handleExportFile(manifest) },
        { kind: 'separator' },
        {
          label: installed ? copy.remove : copy.delete,
          onSelect: () => setWorkflowToDelete(manifest),
          destructive: true,
        },
      ],
    };
  });
  const installed = owned.some((item) => item.source === 'installed');
  const market: LibraryItem = {
    ...workflowListing,
    installed,
    primary: installed
      ? undefined
      : {
          label: copy.addToMine,
          onSelect: addFromMarketplace,
          disabled: adding || loading || !!error || addError?.needsRefresh,
        },
    busy: adding ? copy.adding : undefined,
    error: addError?.message ?? (error ? copy.unavailable : undefined),
  };

  return (
    <>
      <MainPanelLayout removeTopPadding>
        <LibraryPage
          kind="workflow"
          items={[...owned, market]}
          info={copy.info}
          filterLabel={copy.filterLabel}
          loading={loading && !adding && !savedWorkflows.length}
          addActions={[
            { label: copy.newWorkflow + '…', onSelect: () => setShowCreateDialog(true) },
            { label: copy.importWorkflow + '…', onSelect: () => setShowImportDialog(true) },
          ]}
          onCreate={() => setShowCreateDialog(true)}
          onRefresh={() => {
            if (!adding) void loadSavedWorkflows();
          }}
          marketNote={copy.marketNote}
          notices={
            error && (
              <EmptyState
                compact
                icon={AlertCircle}
                title={copy.loadFailedTitle}
                description={error}
                actions={
                  <Button variant="link" onClick={loadSavedWorkflows}>
                    {copy.tryAgain}
                  </Button>
                }
              />
            )
          }
        />
      </MainPanelLayout>

      {showEditor && selectedWorkflow && (
        <CreateEditWorkflowModal
          isOpen={showEditor}
          onClose={handleEditorClose}
          workflow={selectedWorkflow.workflow}
          workflowId={selectedWorkflow.id}
        />
      )}

      <ImportWorkflowForm
        isOpen={showImportDialog}
        onClose={() => setShowImportDialog(false)}
        onSuccess={loadSavedWorkflows}
      />

      {showCreateDialog && (
        <CreateEditWorkflowModal
          isOpen={showCreateDialog}
          onClose={() => {
            setShowCreateDialog(false);
            loadSavedWorkflows();
          }}
          isCreateMode={true}
        />
      )}

      {/* ⚠ The subtitle is not decoration. Every row offers the same
          "Schedule…" item, and QA scheduled the WRONG workflow on the first try
          with two rows on screen while the dialog named nothing. A dialog that
          acts on one of several similar things names the one it will act on,
          and the subtitle is also its accessible description. */}
      {showScheduleDialog && scheduleWorkflowManifest && (
        <ModalShell
          open={showScheduleDialog}
          onOpenChange={(open) => {
            if (!open && !isSavingSchedule) closeScheduleDialog();
          }}
          size="md"
          purpose="form"
          // Selects only, no text field: the dialog takes focus, not a closed trigger (V3-20).
          onOpenAutoFocus={focusDialogOnOpen}
          title={copy.schedule.title}
          subtitle={displayName(scheduleWorkflowManifest)}
          footer={
            <>
              {scheduleWorkflowManifest.schedule_cron && (
                <Button
                  variant="ghost"
                  className="mr-auto text-text-danger"
                  onClick={handleRemoveSchedule}
                  disabled={isSavingSchedule}
                >
                  {isSavingSchedule ? copy.schedule.working : copy.schedule.remove}
                </Button>
              )}
              <Button variant="secondary" onClick={closeScheduleDialog} disabled={isSavingSchedule}>
                {copy.cancel}
              </Button>
              <Button onClick={handleSaveSchedule} disabled={!scheduleValid || isSavingSchedule}>
                {isSavingSchedule ? copy.schedule.saving : copy.schedule.save}
              </Button>
            </>
          }
        >
          <div className="pb-1">
            <CronPicker
              schedule={
                scheduleWorkflowManifest.schedule_cron
                  ? {
                      id: scheduleWorkflowManifest.id,
                      source: '',
                      cron: scheduleWorkflowManifest.schedule_cron,
                      last_run: null,
                      currently_running: false,
                      paused: false,
                    }
                  : null
              }
              onChange={setScheduleCron}
              isValid={setScheduleIsValid}
            />
          </div>
        </ModalShell>
      )}

      {showSlashCommandDialog && slashCommandWorkflowManifest && (
        <ModalShell
          open={showSlashCommandDialog}
          onOpenChange={(open) => {
            if (!open && !isSavingSlashCommand) closeSlashCommandDialog();
          }}
          size="md"
          purpose="form"
          title={copy.slash.title}
          subtitle={displayName(slashCommandWorkflowManifest)}
          footer={
            <>
              {slashCommandWorkflowManifest.slash_command && (
                <Button
                  variant="ghost"
                  className="mr-auto text-text-danger"
                  onClick={handleRemoveSlashCommand}
                  disabled={isSavingSlashCommand}
                >
                  {isSavingSlashCommand ? copy.slash.working : copy.slash.remove}
                </Button>
              )}
              <Button
                variant="secondary"
                onClick={closeSlashCommandDialog}
                disabled={isSavingSlashCommand}
              >
                {copy.cancel}
              </Button>
              <Button onClick={handleSaveSlashCommand} disabled={isSavingSlashCommand}>
                {isSavingSlashCommand ? copy.slash.saving : copy.slash.save}
              </Button>
            </>
          }
        >
          {/* The Field recipe (label, 6px, control, one live line), written out
              because the control carries a leading "/" the Field cannot clone
              onto. The "/" is drawn INSIDE the field (V3-19). The one helper line is
              always there and follows what is typed; an error replaces it, in danger
              ink. */}
          <div className="br-form-field flex min-w-0 flex-col gap-1.5 pb-1" data-slot="field">
            <label htmlFor="workflow-slash-command" className="text-label text-text-default">
              {copy.slash.inputLabel}
            </label>
            <div className="br-workflow-slash-field">
              <span className="br-workflow-slash-glyph text-label" aria-hidden>
                /
              </span>
              <Input
                machine
                id="workflow-slash-command"
                type="text"
                value={slashCommand}
                onChange={(e) => setSlashCommand(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') {
                    e.preventDefault();
                    void handleSaveSlashCommand();
                  }
                }}
                placeholder={copy.slash.placeholder}
                aria-invalid={slashCommandError ? true : undefined}
                aria-describedby="workflow-slash-command-help"
                className="br-workflow-slash-input"
              />
            </div>
            {slashCommandError ? (
              <p
                id="workflow-slash-command-help"
                role="alert"
                className="text-supporting text-text-danger"
              >
                {slashCommandError}
              </p>
            ) : (
              <p id="workflow-slash-command-help" className="text-supporting text-text-muted">
                {slashCommand.trim()
                  ? copy.slash.helper(slashCommand.trim())
                  : copy.slash.helperEmpty}
              </p>
            )}
          </div>
        </ModalShell>
      )}

      <ConfirmationModal
        isOpen={workflowToDelete !== null}
        title={copy.deleteTitle(workflowToDelete ? displayName(workflowToDelete) : '')}
        message={
          workflowToDelete && isBuiltinWorkflow(workflowToDelete.file_path)
            ? copy.deleteMessage + ' ' + BUILTIN_RECREATED_TITLE
            : copy.deleteMessage
        }
        confirmLabel={copy.deleteConfirm}
        cancelLabel={copy.cancel}
        confirmVariant="destructive"
        isSubmitting={isDeletingWorkflow}
        onConfirm={() => void handleDeleteWorkflow()}
        onCancel={() => setWorkflowToDelete(null)}
      />
    </>
  );
}
