import { useState, useEffect, useRef } from 'react';
import { useForm } from '@tanstack/react-form';
import { Workflow, WorkflowKnowledgeBases } from '../../workflow';
import { Button } from '../ui/button';
import { WorkflowFormFields } from './shared/WorkflowFormFields';
import { WorkflowFormData } from './shared/workflowFormSchema';
import { createWorkflow, getSessionExtensions, listBases } from '../../api/sdk.gen';
import { userActionHeaders } from '../../utils/userAction';
import { readKnowledgeSelection } from '../knowledge/knowledgeSelection';
import { WorkflowParameter } from './shared/workflowFormSchema';
import { toastError } from '../../toasts';
import { saveWorkflow } from '../../workflow/workflow_management';
import type { ExtensionConfig, Manifest } from '../../api';
import { fetchSkillCatalog } from '../skills/useSkillCatalog';
import { skillResourceItems } from './shared/skillResourceItems';
import type { WorkflowResourceItem } from './shared/WorkflowResourcePicker';
import { ModalShell } from '../ModalShell';
import { Spinner } from '../ui/spinner';
import { workflowFormCopy as copy } from './copy';
import './workflows.css';
import { storeSubscriptionCleanup } from '../../utils/storeSubscription';
import { WorkflowSupervisionSummary, type WorkflowSupervision } from '../ui/WorkflowWarningModal';
import { SUPERVISION_KEPT } from './CreateEditWorkflowModal';

interface CreateWorkflowFromSessionModalProps {
  isOpen: boolean;
  onClose: () => void;
  sessionId: string;
  onWorkflowCreated?: (workflow: Workflow) => void;
}

const KNOWLEDGE_SELECTION_UNREAD =
  "Could not load this chat's knowledge bases, so none were selected automatically.";

/**
 * The daemon's refusal sentence, when that is what the create request threw.
 *
 * `POST /workflows/create` refuses with a plain-text body written for a person
 * (why, and what to do instead), and the generated client throws that parsed
 * body, a string, under `throwOnError`. Any other failure throws something
 * else, and is not a refusal.
 */
function refusalSentence(error: unknown): string | null {
  return typeof error === 'string' && error.trim() ? error.trim() : null;
}

/**
 * The primary a captured selection keeps: the one it names, if that base is
 * among the ones the workflow will see, and otherwise none.
 *
 * ⚠ **Never the first visible base.** A saved `default` becomes the primary of
 * every chat the workflow starts (`apply_knowledge_selection`), and the primary
 * is where KB-less writes go. The daemon never infers it from `visible`
 * (`plan_knowledge_selection` in `crates/biorouter/src/workflow/runtime.rs`),
 * so a chat with no primary gives a workflow with no primary. Falling back to
 * `visible[0]` gave each of those chats a write target the chat it was captured
 * from never had.
 *
 * A primary outside `visible` is dropped, where the daemon would union it in.
 * The daemon unions a `default` because somebody wrote that workflow and meant
 * it; a captured primary outside its own set is an inconsistent read instead.
 * The generated block is one locked snapshot and never is one, but this
 * modal's own read is two requests, and a base created or deleted between their
 * answers leaves the selection naming a base the list lacks. Unioning it could
 * save a deleted base as the default, which `set_visible_kbs` refuses, so every
 * chat the workflow starts would fail; after a failed list, it would save the
 * primary as the only visible base and hide every other one.
 */
function primaryAmong(
  primary: string | null | undefined,
  visible: readonly string[]
): string | null {
  return primary && visible.includes(primary) ? primary : null;
}

export default function CreateWorkflowFromSessionModal({
  isOpen,
  onClose,
  sessionId,
  onWorkflowCreated,
}: CreateWorkflowFromSessionModalProps) {
  const [isCreating, setIsCreating] = useState(false);
  const [isAnalyzing, setIsAnalyzing] = useState(false);
  // The daemon's sentence when it refused to make a workflow from this chat
  // (a Crew chat's context stays in its channel). Shown in place of the form.
  const [refusal, setRefusal] = useState<string | null>(null);
  const [hasAnalyzed, setHasAnalyzed] = useState(false);
  const [workflowExtensions, setWorkflowExtensions] = useState<ExtensionConfig[]>([]);
  const [knowledgeBaseItems, setKnowledgeBaseItems] = useState<WorkflowResourceItem[]>([]);
  const [workflowKnowledgeBaseIds, setWorkflowKnowledgeBaseIds] = useState<string[]>([]);
  const [defaultKnowledgeBaseId, setDefaultKnowledgeBaseId] = useState<string | null>(null);
  // The chat's selection could not be read, and the generation has not brought
  // the daemon's own copy of it: nothing was captured, and the picker says so.
  const [knowledgeSelectionUnread, setKnowledgeSelectionUnread] = useState(false);
  const [skillItems, setSkillItems] = useState<WorkflowResourceItem[]>([]);
  const [workflowSkillIds, setWorkflowSkillIds] = useState<string[]>([]);
  const generatedResourcesRef = useRef<{
    extensions?: ExtensionConfig[];
    knowledgeBases?: WorkflowKnowledgeBases;
    skills?: string[];
    author?: Workflow['author'];
    version?: string;
    /*
     * The chat's monitors and its phase plan, as `/workflows/create` captured
     * them (H-4). There are no form fields for either: they are shown read-only
     * under the form, as `CreateEditWorkflowModal` shows a saved workflow's, and
     * written back on save. Dropping them made a workflow made here lose the
     * supervision the CLI's `biorouter workflow create` keeps.
     */
    decisionSettings?: Workflow['decision_settings'];
    orchestrationPlan?: Workflow['orchestration_plan'];
    // The icon the generator drew, already checked by the daemon. No field shows it; it is
    // written back on save as it came.
    icon?: string;
  }>({});
  // What the generated draft declares, for the read-only summary under the form.
  const [supervision, setSupervision] = useState<WorkflowSupervision | null>(null);
  const resourceEditsRef = useRef({
    extensions: false,
    knowledgeBases: false,
    skills: false,
  });

  // Initialize form with empty values for new workflow
  const form = useForm({
    defaultValues: {
      title: '',
      description: '',
      instructions: '',
      prompt: '',
      activities: [] as string[],
      parameters: [] as WorkflowParameter[],
      jsonSchema: '',
      workflowName: '',
      global: true,
    } as WorkflowFormData,
    onSubmit: async ({ value }) => {
      await handleCreateWorkflow(value);
    },
  });

  // Track form validity with state to make it reactive
  const [isFormValid, setIsFormValid] = useState(false);

  // Analyze messages and prefill form when modal opens
  useEffect(() => {
    if (isOpen && sessionId && !hasAnalyzed) {
      let cancelled = false;
      let completionTimeout: ReturnType<typeof setTimeout> | undefined;
      setIsAnalyzing(true);

      // The user's proof, on every request below that names this chat or its
      // knowledge bases: since issue #56's QA sweep (2026-09-10) a request
      // without it is answered as a public model, and a private chat — the
      // chat this modal is opened from — would refuse all four.
      const proof = userActionHeaders();

      // Pre-select session extensions immediately — independent of workflow analysis
      void proof
        .then((headers) =>
          getSessionExtensions({ path: { session_id: sessionId }, headers, throwOnError: false })
        )
        .then((res) => {
          if (cancelled) return;
          if (res.data?.extensions) {
            setWorkflowExtensions(res.data.extensions);
          }
        });

      Promise.all([
        // With the user's proof: since issue #56's QA sweep (2026-09-10) the
        // daemon omits a private base from a caller without it, and a base
        // missing from this list would be missing from the workflow saved here.
        proof.then((headers) => listBases({ headers, throwOnError: false })),
        // Issue #56 Task 58: this modal opens from the chat it names, and the
        // read carries the user's proof, which a GET naming a PRIVATE chat
        // needs. `null` when the read failed anyway.
        readKnowledgeSelection(sessionId),
      ]).then(([basesRes, selection]) => {
        if (cancelled) return;
        const bases: Manifest[] = basesRes.data ?? [];
        setKnowledgeBaseItems(
          bases.map((base) => ({
            id: base.id,
            label: base.name,
            description: base.id,
          }))
        );

        if (!selection) {
          // A failed read is not "nothing is hidden, nothing is primary", and
          // capturing it as that saved every base, with whichever came first as
          // the default, into a workflow that outlives this chat. Capture
          // nothing instead. The generation carries the daemon's own block
          // whenever a base exists, and the save path falls back to it; with
          // none, the picker says why nothing is selected. A block that already
          // arrived needs no such note, and must not be overwritten.
          if (!generatedResourcesRef.current.knowledgeBases) setKnowledgeSelectionUnread(true);
          return;
        }
        const visible = bases
          .filter((base) => !selection.hiddenKbIds.has(base.id))
          .map((base) => base.id);
        setWorkflowKnowledgeBaseIds(visible);
        setDefaultKnowledgeBaseId(primaryAmong(selection.primaryKbId, visible));
      });

      // The daemon's catalog, so a skill bundled inside an installed extension
      // can be attached to a workflow like any other (#113).
      fetchSkillCatalog()
        .then((view) => {
          if (cancelled) return;
          setSkillItems(skillResourceItems(view));
        })
        .catch((error) => {
          if (cancelled) return;
          console.warn('Failed to load workflow skills:', error);
          setSkillItems([]);
        });

      // Analyze the conversation to generate a suggested workflow
      proof
        .then((headers) =>
          createWorkflow({
            body: { session_id: sessionId },
            headers,
            throwOnError: true,
          })
        )
        .then((response) => {
          if (cancelled) return;

          if (response.data?.workflow) {
            const workflow = response.data.workflow;

            // Prefill the form with the analyzed workflow information
            form.setFieldValue('title', workflow.title || '');
            form.setFieldValue('description', workflow.description || '');
            form.setFieldValue('instructions', workflow.instructions || '');
            form.setFieldValue('activities', workflow.activities || []);
            form.setFieldValue('parameters', workflow.parameters || []);
            form.setFieldValue('prompt', workflow.prompt || '');

            // The generator DOES produce a settings block — it pins the
            // provider, model and temperature the workflow was captured under.
            // Not prefilling it here silently dropped that pin, so the same
            // conversation yielded a pinned workflow through the CLI and an
            // unpinned one through this modal. CreateEditWorkflowModal has
            // always prefilled settings; the two disagreed.
            if (workflow.settings) {
              form.setFieldValue('settings', {
                biorouter_provider: workflow.settings.biorouter_provider ?? undefined,
                biorouter_model: workflow.settings.biorouter_model ?? undefined,
                temperature: workflow.settings.temperature ?? undefined,
              });
            }

            // `author` and `version` have no form fields — they are facts about
            // the capture, not things the user edits — so they are held here and
            // written back on save. Without this the modal dropped both, and the
            // author is the one field the HTTP route goes out of its way to
            // attach.
            generatedResourcesRef.current.author = workflow.author ?? undefined;
            generatedResourcesRef.current.version = workflow.version ?? undefined;
            generatedResourcesRef.current.decisionSettings =
              workflow.decision_settings ?? undefined;
            generatedResourcesRef.current.orchestrationPlan =
              workflow.orchestration_plan ?? undefined;
            // `in`, so this reads the same before and after the generated type gains `icon`.
            generatedResourcesRef.current.icon =
              'icon' in workflow && typeof workflow.icon === 'string' ? workflow.icon : undefined;
            setSupervision(
              workflow.decision_settings || workflow.orchestration_plan
                ? {
                    decisionSettings: workflow.decision_settings,
                    orchestrationPlan: workflow.orchestration_plan,
                  }
                : null
            );

            if (workflow.response?.json_schema) {
              form.setFieldValue(
                'jsonSchema',
                JSON.stringify(workflow.response.json_schema, null, 2)
              );
            }

            if (workflow.extensions && workflow.extensions.length > 0) {
              generatedResourcesRef.current.extensions = workflow.extensions;
              setWorkflowExtensions(workflow.extensions);
            }

            if (workflow.knowledge_bases) {
              // The daemon read the chat's selection itself, so whatever this
              // modal's own read said, the selection is known now.
              setKnowledgeSelectionUnread(false);
              const visible = workflow.knowledge_bases.visible ?? [];
              // The daemon sends no `default` at all for a chat with no primary.
              const defaultId = primaryAmong(workflow.knowledge_bases.default, visible);
              generatedResourcesRef.current.knowledgeBases = { default: defaultId, visible };
              setWorkflowKnowledgeBaseIds(visible);
              setDefaultKnowledgeBaseId(defaultId);
            }

            if (workflow.skills && workflow.skills.length > 0) {
              generatedResourcesRef.current.skills = workflow.skills;
              setWorkflowSkillIds(workflow.skills);
            }
          } else {
            console.error('No workflow in response:', response);
          }
        })
        .catch((error) => {
          if (cancelled) return;
          console.error('Failed to analyze messages:', error);
          // A refusal is the daemon's plain sentence, thrown as the parsed
          // body under `throwOnError`; an empty body (a 500, a missing agent)
          // is thrown as `{}` and leaves the form for the person to fill in.
          const sentence = refusalSentence(error);
          if (sentence) setRefusal(sentence);
        })
        .finally(() => {
          if (cancelled) return;
          completionTimeout = setTimeout(() => {
            if (cancelled) return;
            setHasAnalyzed(true);
            setIsAnalyzing(false);
          }, 500);
        });

      return () => {
        cancelled = true;
        if (completionTimeout) clearTimeout(completionTimeout);
      };
    }
    return undefined;
  }, [isOpen, sessionId, hasAnalyzed, form]);

  // Reset state when modal closes
  useEffect(() => {
    if (!isOpen) {
      setHasAnalyzed(false);
      setIsAnalyzing(false);
      setRefusal(null);
      setWorkflowExtensions([]);
      setKnowledgeBaseItems([]);
      setWorkflowKnowledgeBaseIds([]);
      setDefaultKnowledgeBaseId(null);
      setKnowledgeSelectionUnread(false);
      setSkillItems([]);
      setWorkflowSkillIds([]);
      setSupervision(null);
      generatedResourcesRef.current = {};
      resourceEditsRef.current = {
        extensions: false,
        knowledgeBases: false,
        skills: false,
      };
    }
  }, [isOpen]);

  // Subscribe to form changes using the form's subscribe method
  useEffect(() => {
    const subscription = form.store.subscribe(() => {
      const hasTitle = form.state.values.title?.trim();
      const hasDescription = form.state.values.description?.trim();
      const hasInstructions = form.state.values.instructions?.trim();
      const valid = !!(hasTitle && hasDescription && hasInstructions);

      setIsFormValid(valid);
    });

    // Initial validation check
    const hasTitle = form.state.values.title?.trim();
    const hasDescription = form.state.values.description?.trim();
    const hasInstructions = form.state.values.instructions?.trim();
    const valid = !!(hasTitle && hasDescription && hasInstructions);
    setIsFormValid(valid);

    return storeSubscriptionCleanup(subscription);
  }, [form]);

  const handleCreateWorkflow = async (formData: WorkflowFormData, runAfterSave = false) => {
    if (isCreating || !isFormValid) {
      return;
    }

    setIsCreating(true);
    try {
      // Build settings if any model override was specified
      const settingsConfig =
        formData.settings?.biorouter_provider ||
        formData.settings?.biorouter_model ||
        formData.settings?.temperature !== undefined
          ? {
              biorouter_provider: formData.settings?.biorouter_provider || undefined,
              biorouter_model: formData.settings?.biorouter_model || undefined,
              temperature: formData.settings?.temperature,
            }
          : undefined;

      // Create the workflow object from form data
      const generatedResources = generatedResourcesRef.current;
      const selectedExtensions =
        workflowExtensions.length > 0 || resourceEditsRef.current.extensions
          ? workflowExtensions
          : (generatedResources.extensions ?? []);
      const selectedKnowledgeBaseIds =
        workflowKnowledgeBaseIds.length > 0 || resourceEditsRef.current.knowledgeBases
          ? workflowKnowledgeBaseIds
          : (generatedResources.knowledgeBases?.visible ?? []);
      const selectedDefaultKnowledgeBaseId =
        defaultKnowledgeBaseId ??
        (resourceEditsRef.current.knowledgeBases
          ? null
          : (generatedResources.knowledgeBases?.default ?? null));
      const selectedSkillIds =
        workflowSkillIds.length > 0 || resourceEditsRef.current.skills
          ? workflowSkillIds
          : (generatedResources.skills ?? []);
      /**
       * Whether this modal KNOWS what the chat's knowledge selection is — which
       * is a different question from whether that selection is empty, and
       * collapsing the two is what this replaces.
       *
       * The two states serialize differently on purpose, and `runtime.rs` reads
       * them differently: an absent `knowledge_bases` means "this workflow has
       * nothing to say", so each chat it starts re-derives a selection from the
       * replaying machine and sees every base; a present-but-empty block means
       * "select none", and hides them. Switching every base off used to produce
       * the FIRST of those, so the one gesture that says "no knowledge bases"
       * was stored as the one that says "whatever you have".
       *
       * Three independent ways to know, any one of which is enough:
       *
       *  * the user edited the selection — an edit is a statement, even when
       *    what it states is an empty set;
       *  * the generation carried the daemon's own block, which it reads past
       *    no gate;
       *  * this modal's own read landed and did not fail. `knowledgeBaseItems`
       *    is set unconditionally at the top of that read's `.then`, *before*
       *    the `if (!selection)` bail, so a non-empty list is proof the read ran
       *    — which `!knowledgeSelectionUnread` alone is not, since a read that
       *    never answers at all (the effect torn down first) sets no flag.
       *
       * A machine with no bases therefore captures nothing, matching
       * `knowledge_bases_for_session`'s own `None` for that case: there was no
       * selection to make, so there is no selection to state.
       */
      const knowledgeSelectionKnown =
        resourceEditsRef.current.knowledgeBases ||
        Boolean(generatedResources.knowledgeBases) ||
        (knowledgeBaseItems.length > 0 && !knowledgeSelectionUnread);
      const knowledgeBases: WorkflowKnowledgeBases | undefined = knowledgeSelectionKnown
        ? {
            default: selectedDefaultKnowledgeBaseId,
            visible: selectedKnowledgeBaseIds,
          }
        : undefined;

      const workflow: Workflow = {
        title: formData.title,
        description: formData.description,
        instructions: formData.instructions,
        prompt: formData.prompt || undefined,
        activities: formData.activities.filter((activity) => activity.trim() !== ''),
        parameters: formData.parameters.map((param) => ({
          key: param.key,
          input_type: param.input_type || 'string',
          requirement: param.requirement,
          description: param.description,
          ...(param.requirement === 'optional' && param.default ? { default: param.default } : {}),
          ...(param.input_type === 'select' && param.options
            ? {
                options: param.options.filter((opt: string) => opt.trim() !== ''),
              }
            : {}),
        })),
        response:
          formData.jsonSchema && formData.jsonSchema.trim()
            ? {
                json_schema: JSON.parse(formData.jsonSchema),
              }
            : undefined,
        settings: settingsConfig,
        extensions:
          selectedExtensions.length > 0
            ? (selectedExtensions.map((ext) =>
                'envs' in ext ? { ...ext, envs: undefined } : ext
              ) as ExtensionConfig[])
            : undefined,
        knowledge_bases: knowledgeBases,
        skills: selectedSkillIds.length > 0 ? selectedSkillIds : undefined,
        // Captured at generation time; see generatedResourcesRef above.
        author: generatedResources.author,
        ...(generatedResources.version ? { version: generatedResources.version } : {}),
        // The chat's monitors and phase plan, kept as captured (H-4).
        ...(generatedResources.decisionSettings
          ? { decision_settings: generatedResources.decisionSettings }
          : {}),
        ...(generatedResources.orchestrationPlan
          ? { orchestration_plan: generatedResources.orchestrationPlan }
          : {}),
        ...(generatedResources.icon ? { icon: generatedResources.icon } : {}),
      };

      let workflowId = await saveWorkflow(workflow, null);

      onWorkflowCreated?.(workflow);
      onClose();

      if (runAfterSave) {
        window.electron.createChatWindow(
          undefined,
          undefined,
          undefined,
          undefined,
          undefined,
          workflowId
        );
      }
    } catch (error) {
      console.error('Failed to create workflow:', error);
      toastError({
        title: copy.couldNotCreate,
        msg: error instanceof Error ? error.message : String(error),
      });
    } finally {
      setIsCreating(false);
    }
  };

  if (!isOpen) return null;

  // The same editor shape as `CreateEditWorkflowModal` (spec 3.10): `ModalShell size="lg"
  // scrollBody`, a title and nothing under it. While the chat is read, one honest line,
  // not a rotation of invented stages.
  return (
    <ModalShell
      open={isOpen}
      onOpenChange={(open) => {
        if (!open && !isCreating) onClose();
      }}
      size="lg"
      purpose="form"
      scrollBody
      title={copy.fromChatTitle}
      footer={
        <>
          <Button
            onClick={onClose}
            variant="secondary"
            disabled={isCreating}
            data-testid="cancel-button"
          >
            {copy.cancel}
          </Button>
          {!isAnalyzing && !refusal && (
            <>
              <Button
                onClick={() => form.handleSubmit()}
                disabled={!isFormValid || isCreating}
                variant="secondary"
                data-testid="create-workflow-button"
              >
                {isCreating ? copy.creating : copy.create}
              </Button>
              <Button
                onClick={() => handleCreateWorkflow(form.state.values, true)}
                disabled={!isFormValid || isCreating}
                data-testid="create-and-run-workflow-button"
              >
                {isCreating ? copy.creating : copy.createAndRun}
              </Button>
            </>
          )}
        </>
      }
    >
      <div className="py-4" data-testid="create-workflow-modal">
        {isAnalyzing ? (
          <div
            className="br-workflow-pending flex items-center justify-center gap-2"
            data-testid="analyzing-state"
          >
            <Spinner size={16} data-testid="analysis-spinner" />
            <p role="status" className="text-body text-text-muted" data-testid="analysis-stage">
              {copy.readingChat}
            </p>
          </div>
        ) : refusal ? (
          <div
            role="alert"
            className="br-workflow-pending flex flex-col items-center justify-center gap-1 text-center"
            data-testid="create-workflow-refused"
          >
            <p className="text-label text-text-default">{copy.refusedTitle}</p>
            <p className="text-supporting text-text-muted">{refusal}</p>
          </div>
        ) : (
          <div data-testid="form-state">
            <WorkflowFormFields
              form={form}
              extensions={workflowExtensions}
              onExtensionsChange={(extensions) => {
                resourceEditsRef.current.extensions = true;
                setWorkflowExtensions(extensions);
              }}
              knowledgeBaseItems={knowledgeBaseItems}
              selectedKnowledgeBaseIds={workflowKnowledgeBaseIds}
              onKnowledgeBaseIdsChange={(ids) => {
                resourceEditsRef.current.knowledgeBases = true;
                setWorkflowKnowledgeBaseIds(ids);
                // Checking bases on or off never names a primary: only the
                // picker's Default control does. A primary already named stays
                // while its base is selected, and goes when it is not, rather
                // than passing to whichever base is left.
                setDefaultKnowledgeBaseId((current) => primaryAmong(current, ids));
              }}
              defaultKnowledgeBaseId={defaultKnowledgeBaseId}
              onDefaultKnowledgeBaseIdChange={(id) => {
                resourceEditsRef.current.knowledgeBases = true;
                setDefaultKnowledgeBaseId(id);
              }}
              knowledgeBaseNotice={
                knowledgeSelectionUnread ? KNOWLEDGE_SELECTION_UNREAD : undefined
              }
              skillItems={skillItems}
              selectedSkillIds={workflowSkillIds}
              onSkillIdsChange={(ids) => {
                resourceEditsRef.current.skills = true;
                setWorkflowSkillIds(ids);
              }}
            />
            {/* Read-only, as in the workflow editor: the form has no fields for
                monitors or gates, and saving keeps both blocks (H-4). */}
            {supervision ? (
              <div className="pt-4">
                <WorkflowSupervisionSummary supervision={supervision}>
                  <p
                    className="text-supporting text-text-muted"
                    data-testid="workflow-supervision-kept"
                  >
                    {SUPERVISION_KEPT}
                  </p>
                </WorkflowSupervisionSummary>
              </div>
            ) : null}
          </div>
        )}
      </div>
    </ModalShell>
  );
}
