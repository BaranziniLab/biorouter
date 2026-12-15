import * as React from 'react';
import { ModalShell } from '../../ModalShell';
import { Avatar } from '../../ui/avatar';
import { Badge } from '../../ui/badge';
import { Button } from '../../ui/button';
import { CopyField } from '../../ui/copy-field';
import CustomRadio from '../../ui/CustomRadio';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '../../ui/dropdown-menu';
import { InfoTip } from '../../ui/info-tip';
import { Note } from '../../ui/note';
import { PrivacyBadge } from '../../ui/PrivacyBadge';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '../../ui/tabs';
import { Textarea } from '../../ui/textarea';
import { Tooltip, TooltipContent, TooltipTrigger } from '../../ui/Tooltip';
import { AlertTriangle, MoreHorizontal } from '../../icons/app-icons';
import { CrewHttpError, type CrewWorkspaceContext, type PendingJoin } from '../crewApi';
import {
  InstitutionName,
  institutionLabel,
  joinerPerson,
  OnlineMark,
  onlineSet,
  PersonName,
  personLabel,
  type CrewPerson,
} from '../identity';
import { sidebarCopy } from '../sidebar/copy';
import { keepNamesWhole, useKnownInstitutions, verifiedPrivacy } from '../sidebar/sidebarView';
import { fullnessNeedsAttention, workspaceFullness } from '../sidebar/workspaceFullness';
import { useFocusReturn } from '../state/focusReturn';
import { useMenuCopy } from '../timeline/TimelineCopy';
import { connectionUpdateBody } from '../state/useCrewConnections';
import type { ConfirmIntent, ErrorSource, WorkspaceSettingsTab } from '../state/types';
import { copyText } from './clipboard';
import { CrewConfirmation } from './confirmations';
import { contextCopy, workspaceSettingsCopy as copy } from './copy';
import { DialogErrorNote, useDismissOwnError } from './fields';
import {
  brokerSupports,
  CONTEXT_MAX_BYTES,
  DELETE_CAPABILITY,
  isOpenWorkspace,
  mayEditContext,
  OPEN_GOVERNANCE_CAPABILITY,
  WORKSPACE_CONTEXT_CAPABILITY,
} from './governance';
import { MakePrivateDialog } from './MakePrivateDialog';
import { peopleInOrder } from './people';
import { uniqueNamesSupported, useDialogView, type DialogView } from './workspace';
import './dialogs.css';

const SOURCE: ErrorSource = 'dialog:workspace-settings';

export interface WorkspaceSettingsDialogProps {
  /** The tab to open on; General when absent (or when Agent access has no content). */
  tab?: WorkspaceSettingsTab;
  /**
   * The Agent access tab's content: the workspace-wide list of chats and tasks that can post,
   * owned by the access area. Without it the tab is not offered.
   */
  agentAccess?: React.ReactNode;
  onClose(): void;
}

/**
 * Workspace settings (ui-redesign-spec, "Dialog inventory"): General · People · Privacy · Context ·
 * Agent access, the one home for what the workspace menu's People…, Privacy… and Chats with
 * access… open. Context is offered where the broker keeps one (`workspace_context_v1`, OW-8).
 *
 * Every control here sends a request the broker or daemon decides; host-only controls are shown
 * only to the host because they are the only person the broker would accept them from, not because
 * this dialog grants anything. Changes that expose data or cannot be undone go through the
 * confirmations of the copy deck, opened over this dialog so Cancel returns here — and focus to
 * the control that opened them.
 *
 * The dialog is as tall as its tallest own tab whichever is showing (QA T-30): General, People and
 * Privacy stay mounted, stacked in one grid cell, and only the selected one is visible and in the
 * accessibility tree, so switching tabs never moves the footer. The outgoing panel hides at once
 * and the incoming one fades in, so two never paint over each other (QA Q3-40; `dialogs.css`).
 * The tab list is named, and Shift+Tab from it leaves the list (to the dialog's last control, as a
 * focus trap wraps) instead of Radix's roving group handing focus straight back to the selected
 * tab (QA T-39). A panel that takes a Tab stop draws a ring inside its own padding.
 *
 * No tab repeats its own name as a caps label (QA Q3-40): the tab says it. The only section labels
 * are the ones that divide a tab — People's MEMBERS and WAITING TO JOIN.
 *
 * It stays open through a refresh, including the reconnect its own privacy change causes (SF2-N7,
 * `survivesRefresh`). A manual refresh keeps the last verified copy to draw from; the end that
 * reconnect brings says `clear: true`, which drops that copy too, so until the view verifies again
 * there is no snapshot at all ({@link isChecking}). Every tab then says Checking… in place of what
 * the snapshot decides (who hosts, who is in, the workspace's own privacy), because without it the
 * people directory names nobody as the host and the host would read a member's wording.
 */
export function WorkspaceSettingsDialog({
  tab,
  agentAccess,
  onClose,
}: WorkspaceSettingsDialogProps) {
  const view = useDialogView();
  const { crew, workspace } = view;
  const contextOffered = brokerSupports(crew.capabilities, WORKSPACE_CONTEXT_CAPABILITY);
  const offered: WorkspaceSettingsTab[] = ['general', 'people', 'privacy'];
  if (contextOffered) offered.push('context');
  if (agentAccess !== undefined) offered.push('agent-access');
  const [current, setCurrent] = React.useState<WorkspaceSettingsTab>(
    tab && offered.includes(tab) ? tab : 'general'
  );
  const [confirm, setConfirm] = React.useState<ConfirmIntent | null>(null);
  const [makingPrivate, setMakingPrivate] = React.useState(false);
  const dismissOwnError = useDismissOwnError(SOURCE, 'dialog:confirm');
  const nestedFocus = useFocusReturn();

  const ask = (intent: ConfirmIntent) => {
    dismissOwnError();
    nestedFocus.remember();
    setConfirm(intent);
  };
  const panel = (value: WorkspaceSettingsTab) => ({
    value,
    forceMount: true as const,
    className: 'crew-settings-panel',
    // Mounted but not selected: out of sight (CSS), of the tab order and of the a11y tree.
    ...(current === value ? {} : { 'aria-hidden': true, inert: true }),
  });

  return (
    <ModalShell
      open
      onOpenChange={(open) => !open && onClose()}
      size="lg"
      purpose="info"
      scrollBody
      // The member menus' collision boundary: a menu opens inside the body, never over Done.
      bodyClassName="crew-settings-body"
      title={copy.title(workspace)}
      footer={<Button onClick={onClose}>{copy.done}</Button>}
    >
      <Tabs
        value={current}
        onValueChange={(value) => setCurrent(value as WorkspaceSettingsTab)}
        className="py-3"
      >
        <TabsList
          className="crew-tabs"
          aria-label={copy.tabsLabel}
          onKeyDown={leaveTabListBackward}
        >
          <TabsTrigger className="crew-tab" value="general">
            {copy.tabs.general}
          </TabsTrigger>
          <TabsTrigger className="crew-tab" value="people">
            {copy.tabs.people}
          </TabsTrigger>
          <TabsTrigger className="crew-tab" value="privacy">
            {copy.tabs.privacy}
          </TabsTrigger>
          {contextOffered ? (
            <TabsTrigger className="crew-tab" value="context">
              {contextCopy.tab}
            </TabsTrigger>
          ) : null}
          {agentAccess !== undefined ? (
            <TabsTrigger className="crew-tab" value="agent-access">
              {copy.tabs.agentAccess}
            </TabsTrigger>
          ) : null}
        </TabsList>
        <div className="crew-settings-panels" aria-busy={isChecking(view) || undefined}>
          <TabsContent {...panel('general')}>
            <GeneralTab view={view} onConfirm={ask} />
          </TabsContent>
          <TabsContent {...panel('people')}>
            <PeopleTab view={view} onConfirm={ask} />
          </TabsContent>
          <TabsContent {...panel('privacy')}>
            <PrivacyTab
              view={view}
              onConfirm={ask}
              onMakePrivate={() => {
                nestedFocus.remember();
                setMakingPrivate(true);
              }}
            />
          </TabsContent>
          {contextOffered ? (
            <TabsContent {...panel('context')}>
              <ContextTab view={view} />
            </TabsContent>
          ) : null}
          {/* The access area's content mounts only while it is selected: it is not ours to run
              hidden. It shares the cell, so the dialog is at least as tall as the tallest of ours.
              Like every tab it opens with no label repeating its name: the access area's own
              heading does, so `dialogs.css` hides it here (QA Q2-66, Q3-40). */}
          {agentAccess !== undefined ? (
            <TabsContent
              value="agent-access"
              className="crew-settings-panel"
              data-crew-tab="agent-access"
            >
              {agentAccess}
            </TabsContent>
          ) : null}
        </div>
      </Tabs>
      <DialogErrorNote source={SOURCE} className="mb-2" />

      {confirm ? (
        <CrewConfirmation
          confirm={confirm}
          onClose={() => {
            setConfirm(null);
            nestedFocus.restore();
          }}
        />
      ) : null}
      {makingPrivate && crew.connection ? (
        <MakePrivateDialog
          connection={savedConnection(view) ?? crew.connection}
          onClose={() => {
            setMakingPrivate(false);
            nestedFocus.restore();
          }}
        />
      ) : null}
    </ModalShell>
  );
}

/**
 * Shift+Tab inside the tab list. Radix's roving group answers it by making the list untabbable for
 * a moment so the browser can move focus backward — but nothing in this dialog comes before the
 * list, so the dialog's focus trap caught the escaping focus and put it straight back on the
 * selected tab, and Shift+Tab looped there forever. Move it where a focus trap wraps to instead:
 * the dialog's last control (its ×).
 */
function leaveTabListBackward(event: React.KeyboardEvent<HTMLElement>) {
  if (event.key !== 'Tab' || !event.shiftKey || event.defaultPrevented) return;
  const dialog = event.currentTarget.closest('[role="dialog"], [role="alertdialog"]');
  if (!dialog) return;
  const list = event.currentTarget;
  const before = tabbables(dialog).filter(
    (element) =>
      !list.contains(element) &&
      element.compareDocumentPosition(list) & Node.DOCUMENT_POSITION_FOLLOWING
  );
  // Something before the list takes focus the ordinary way; only a list that is first wraps.
  if (before.length > 0) return;
  const last = tabbables(dialog)
    .filter((element) => !list.contains(element))
    .pop();
  if (!last) return;
  event.preventDefault();
  last.focus();
}

const TABBABLE =
  'a[href], button, input, select, textarea, [tabindex]:not([tabindex="-1"]), [contenteditable="true"]';

/** The dialog's keyboard stops, in document order: enabled, not hidden, not inert. */
function tabbables(root: Element): HTMLElement[] {
  return Array.from(root.querySelectorAll<HTMLElement>(TABBABLE)).filter(
    (element) =>
      !element.hasAttribute('disabled') &&
      element.getAttribute('tabindex') !== '-1' &&
      element.closest('[inert], [aria-hidden="true"], [hidden]') === null
  );
}

function savedConnection({ crew }: DialogView) {
  return crew.connections.find((item) => item.id === crew.connectionId) ?? null;
}

/**
 * No verified copy to draw from while the view is observed again (SF2-N7): a `clear: true` end
 * drops the last verified copy with the live one. The directory built from no snapshot names
 * nobody, not even the host, so nothing it decides may be drawn until the view verifies again.
 */
function isChecking(view: DialogView): boolean {
  return view.snapshot === null;
}

/** A row's value while {@link isChecking}: neither the host's words nor a member's. */
function Checking() {
  return <span data-crew-settings-checking="">{copy.checking}</span>;
}

/** A label and its value, one settings row. */
function Row({
  label,
  children,
  note,
}: {
  label: string;
  children: React.ReactNode;
  /** A line under the row, inside it, about its control (AG-F17). */
  note?: React.ReactNode;
}) {
  const line = (
    <>
      <span className="text-label text-text-default">{label}</span>
      <div className="flex min-w-0 items-center gap-2 text-body text-text-muted">{children}</div>
    </>
  );
  if (!note)
    return (
      <div className="biorouter-settings-row crew-settings-row flex min-w-0 items-center justify-between gap-4 px-3 py-2.5">
        {line}
      </div>
    );
  return (
    <div className="biorouter-settings-row crew-settings-row flex min-w-0 flex-col gap-1 px-3 py-2.5">
      <div className="flex min-w-0 items-center justify-between gap-4">{line}</div>
      {note}
    </div>
  );
}

/**
 * A group of people rows under its own caps label — the only labels the dialog draws (QA Q3-40): a
 * real list, so it is announced as one. `action` sits at the label's end (People's Invite).
 */
function Section({
  title,
  action,
  children,
}: {
  title: string;
  action?: React.ReactNode;
  children: React.ReactNode;
}) {
  const headingId = React.useId();
  return (
    <section className="biorouter-settings-section" aria-labelledby={headingId}>
      <div className="biorouter-settings-section-header flex min-w-0 items-center justify-between gap-3">
        <h3 id={headingId} className="text-caps text-text-muted">
          {title}
        </h3>
        {action}
      </div>
      <ul role="list" className="biorouter-settings-list">
        {children}
      </ul>
    </section>
  );
}

function GeneralTab({
  view,
  onConfirm,
}: {
  view: DialogView;
  onConfirm(intent: ConfirmIntent): void;
}) {
  const { crew, dir, snapshot, server, address, workspace } = view;
  const canRename = dir.viewerIsHost && uniqueNamesSupported(snapshot, crew.capabilities);
  const governed = brokerSupports(crew.capabilities, OPEN_GOVERNANCE_CAPABILITY);
  const deletable = brokerSupports(crew.capabilities, DELETE_CAPABILITY);
  const saved = savedConnection(view);
  // How full the workspace is (M1, W2-UIW-20): the host's snapshot alone carries usage, and a
  // broker too old to send it shows no row. The consequence is said from 80%, in the row.
  const fullness = dir.viewerIsHost ? workspaceFullness(snapshot?.usage) : null;
  // The server as the person names it (D-ALIAS), with its address beside it to copy: "lab-server ·
  // 52.33.141.141 [Copy]" (QA Q3-39). The name alone where it IS the address. This is the one
  // place outside Connection settings that shows the address (QA Q4-34).
  return (
    <div className="flex flex-col">
      <div className="biorouter-settings-list">
        <Row label={copy.hostedBy}>
          {isChecking(view) ? (
            <Checking />
          ) : (
            <PersonName person={dir.host} context="inline" dir={dir} />
          )}
        </Row>
        <Row label={copy.server}>
          {server && server !== address ? (
            <>
              <span className="shrink-0 whitespace-nowrap" translate="no">
                {server}
              </span>
              <span aria-hidden="true">·</span>
            </>
          ) : null}
          {address ? (
            <CopyField
              value={address}
              label={copy.serverAddress}
              truncate="end"
              className="min-w-0"
            />
          ) : null}
        </Row>
        {fullness ? (
          <Row
            label={copy.storage}
            note={
              fullnessNeedsAttention(fullness) ? (
                <p
                  className={`text-supporting ${
                    fullness.level === 'warn' ? 'text-text-warning' : 'text-text-danger'
                  }`}
                  data-crew-settings-storage-note=""
                >
                  {/* The state in view; what works once full is its info tip (owner,
                      2026-11-13). */}
                  <span>
                    {fullness.level === 'full'
                      ? sidebarCopy.storage.full(workspace)
                      : sidebarCopy.storage.filling(workspace, fullness.percent)}
                  </span>{' '}
                  <InfoTip
                    label={copy.storageHelpLabel}
                    help={
                      fullness.level === 'full'
                        ? sidebarCopy.storage.nowFull
                        : sidebarCopy.storage.whenFull
                    }
                    data-testid="crew-settings-storage-help"
                  />
                </p>
              ) : undefined
            }
          >
            <span data-crew-settings-storage={fullness.level}>
              {fullness.level === 'full' ? copy.storageFull : copy.storageUsed(fullness.percent)}
            </span>
          </Row>
        ) : null}
      </div>
      {canRename && snapshot ? (
        <div className="biorouter-settings-control-strip mt-3">
          <Button
            variant="secondary"
            size="sm"
            onClick={() =>
              crew.openDialog({
                kind: 'rename',
                target: 'workspace',
                targetId: snapshot.workspace.id,
              })
            }
          >
            {copy.rename}
          </Button>
        </div>
      ) : null}
      {governed && snapshot ? <Governance view={view} /> : null}
      {saved ? (
        <DangerZone
          view={view}
          // The host deletes the workspace for everyone where the controller can send it; Crew on
          // the server says whether it can (`delete_v1`), and a disabled item says what to update.
          canDelete={dir.viewerIsHost && Boolean(snapshot) && Boolean(crew.deleteWorkspace)}
          deleteSupported={deletable}
          onRemove={() => onConfirm({ action: 'remove-connection', connectionId: saved.id })}
          onDelete={() => onConfirm({ action: 'delete-workspace', connectionId: saved.id })}
        />
      ) : null}
    </div>
  );
}

/**
 * Who manages teams and channels (OW-1, OW-2). The host chooses, and the choice applies at once
 * through `workspace.set_governance`; the host can switch back. A member reads it in a word. The
 * request goes through `request`, not `mutate`, so the dialog it is made in stays open.
 */
function Governance({ view }: { view: DialogView }) {
  const { crew, dir, snapshot, workspace } = view;
  const key = 'mutate:workspace.set_governance';
  const [chosen, setChosen] = React.useState<'open' | 'managed' | null>(null);
  const groupId = React.useId();
  const current = snapshot?.workspace.governance === 'open' ? 'open' : 'managed';
  const verified = crew.snapshot !== null && crew.observedPrivacy !== null;
  if (!dir.viewerIsHost)
    return (
      <div className="biorouter-settings-list mt-3" data-crew-settings-governance="">
        <Row label={copy.governance.row}>
          <span>{current === 'open' ? copy.governance.everyone : copy.governance.owners}</span>
        </Row>
      </div>
    );
  const choose = (governance: 'open' | 'managed') => {
    if (governance === current) return;
    setChosen(governance);
    void crew
      .act(SOURCE, key, async () => {
        await crew.request('workspace.set_governance', { governance }, { mutation: true });
        await crew.refresh();
      })
      .finally(() => setChosen(null));
  };
  const value = chosen ?? current;
  const disabled = !verified || crew.isPending(key);
  const options = [
    { value: 'open' as const, label: copy.governance.open },
    { value: 'managed' as const, label: copy.governance.managed },
  ];
  // What each choice lets people do is the question's info tip (owner, 2026-11-13), and the
  // group's description; the host's own reach stays a line under it.
  return (
    <div className="mt-4 flex flex-col gap-1 px-3" data-crew-settings-governance="">
      <div
        role="radiogroup"
        aria-labelledby={`${groupId}-label`}
        aria-describedby={`${groupId}-help`}
        className="flex flex-col"
      >
        <span className="inline-flex items-center gap-1">
          <span id={`${groupId}-label`} className="text-label text-text-default">
            {copy.governance.label}
          </span>
          <InfoTip
            label={copy.governance.label}
            help={copy.governance.help}
            id={`${groupId}-help`}
          />
        </span>
        {options.map((option) => (
          <CustomRadio
            key={option.value}
            id={`${groupId}-${option.value}`}
            name="crew-workspace-governance"
            value={option.value}
            checked={value === option.value}
            disabled={disabled}
            onChange={() => choose(option.value)}
            label={option.label}
          />
        ))}
      </div>
      <p className="text-supporting text-text-muted">{copy.governance.hostOnly(workspace)}</p>
    </div>
  );
}

/**
 * General's last section (OW-5): Remove from this computer… for everyone — the existing local
 * removal, which leaves the server alone — and, for the host, Delete workspace…, typed with the
 * workspace's name. Both open their confirmation over this dialog, so Cancel returns here.
 */
function DangerZone({
  view,
  canDelete,
  deleteSupported,
  onRemove,
  onDelete,
}: {
  view: DialogView;
  canDelete: boolean;
  deleteSupported: boolean;
  onRemove(): void;
  onDelete(): void;
}) {
  const headingId = React.useId();
  const reasonId = React.useId();
  return (
    <section aria-labelledby={headingId} className="mt-6 flex flex-col gap-2 px-3">
      <h3 id={headingId} className="text-caps text-text-muted">
        {copy.dangerZone}
      </h3>
      <div className="flex flex-wrap items-center gap-2">
        <Button variant="secondary" size="sm" onClick={onRemove}>
          {copy.removeFromComputer}
        </Button>
        {canDelete ? (
          <Button
            variant="destructive"
            size="sm"
            disabled={!deleteSupported}
            aria-describedby={deleteSupported ? undefined : reasonId}
            onClick={onDelete}
          >
            {copy.deleteWorkspace}
          </Button>
        ) : null}
      </div>
      {canDelete && !deleteSupported ? (
        <p id={reasonId} className="text-supporting text-text-muted">
          {copy.deleteUnsupported(view.server)}
        </p>
      ) : null}
    </section>
  );
}

/** A context document as `workspace.context.get` answers it, or null for none or a bad shape. */
function contextFrom(value: unknown): CrewWorkspaceContext | null {
  if (typeof value !== 'object' || value === null) return null;
  const context = (value as { context?: unknown }).context;
  if (typeof context !== 'object' || context === null) return null;
  const record = context as Record<string, unknown>;
  const revision = record.revision;
  if (typeof record.text !== 'string' || typeof revision !== 'number') return null;
  if (!Number.isSafeInteger(revision) || revision < 0) return null;
  return {
    text: record.text,
    revision,
    updated_by: typeof record.updated_by === 'string' ? record.updated_by : null,
    updated_at: typeof record.updated_at === 'number' ? record.updated_at : null,
  };
}

/** How many bytes `text` takes as UTF-8, which is what the broker's 64 KiB limit counts. */
function utf8Bytes(text: string): number {
  return new TextEncoder().encode(text).length;
}

/** When a revision was saved, in the person's own locale. */
function savedWhen(unixSeconds: number | null | undefined): string | null {
  if (typeof unixSeconds !== 'number' || !Number.isFinite(unixSeconds) || unixSeconds <= 0)
    return null;
  return new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' }).format(
    new Date(unixSeconds * 1000)
  );
}

/**
 * The Context tab (OW-8): the workspace's one Markdown document about itself and its server, which
 * every member's agent reads as reference information that authorizes nothing.
 *
 * - Anyone edits it in an open workspace, only the host in a managed one (`mayEditContext`); for
 *   everyone else it is read-only, and says who may change it.
 * - Each save names the revision it was written over (`expected_revision`). When someone saved in
 *   between, the broker answers `revision_conflict`: the person's own words stay in the editor,
 *   the newer version is read (`workspace.context.get`), and they choose — save again to replace
 *   it on purpose, or use theirs. Nothing is merged or lost by itself.
 * - Draft from server asks the daemon for a draft from the server's fixed probe over this
 *   connection (`POST …/context/draft`) and puts it in the editor, unsaved. It is offered while the
 *   editor holds nothing unsaved, so a draft never replaces words the person typed.
 * - A newer revision arriving while nothing is unsaved is taken as it is.
 *
 * Saving goes through `request`, not `mutate`, so the dialog stays open.
 */
function ContextTab({ view }: { view: DialogView }) {
  const { crew, dir, snapshot, server, workspace } = view;
  const fieldId = React.useId();
  const editable = mayEditContext(snapshot, {
    capabilities: crew.capabilities,
    viewerIsHost: dir.viewerIsHost,
  });
  const latest = snapshot?.context ?? null;
  const [base, setBase] = React.useState<CrewWorkspaceContext | null>(latest);
  const [text, setText] = React.useState(latest?.text ?? '');
  const [conflict, setConflict] = React.useState<CrewWorkspaceContext | null>(null);
  const [notice, setNotice] = React.useState<'drafted' | 'saved' | null>(null);
  const saveKey = 'mutate:workspace.context.set';
  const draftKey = 'context.draft';
  const dirty = text !== (base?.text ?? '');
  const tooLarge = utf8Bytes(text) > CONTEXT_MAX_BYTES;
  const saving = crew.isPending(saveKey);
  const drafting = crew.isPending(draftKey);
  const verified = crew.snapshot !== null && crew.observedPrivacy !== null;

  // Someone else's save, seen in the next view: taken as it is while nothing here is unsaved.
  const editing = React.useRef({ dirty, conflict, base });
  editing.current = { dirty, conflict, base };
  React.useEffect(() => {
    const now = editing.current;
    if (!latest || latest.revision === now.base?.revision || now.dirty || now.conflict) return;
    setBase(latest);
    setText(latest.text);
  }, [latest]);

  const save = () => {
    if (tooLarge || !dirty) return;
    const written = text;
    void crew.act(SOURCE, saveKey, async () => {
      let answer: unknown;
      try {
        answer = await crew.request(
          'workspace.context.set',
          { text: written, expected_revision: base?.revision ?? 0 },
          { mutation: true }
        );
      } catch (failure) {
        if (!(failure instanceof CrewHttpError) || failure.brokerCode !== 'revision_conflict')
          throw failure;
        const newer = contextFrom(await crew.request('workspace.context.get', {}));
        if (!newer) throw failure;
        setBase(newer);
        setConflict(newer);
        setNotice(null);
        return;
      }
      const result = (answer ?? {}) as { revision?: unknown; updated_at?: unknown };
      setBase({
        text: written,
        revision: typeof result.revision === 'number' ? result.revision : (base?.revision ?? 0) + 1,
        updated_by: dir.me?.id ?? null,
        updated_at: typeof result.updated_at === 'number' ? result.updated_at : null,
      });
      setConflict(null);
      setNotice('saved');
      await crew.refresh();
    });
  };

  const draft = () => {
    const request = crew.draftWorkspaceContext;
    if (!request || !crew.connectionId) return;
    void crew.act(SOURCE, draftKey, async () => {
      const answer = await request(crew.connectionId);
      if (typeof answer?.draft !== 'string') return;
      setText(answer.draft);
      setNotice('drafted');
    });
  };

  const shown = conflict ?? base;
  const who = shown?.updated_by ? personLabel(shown.updated_by, 'inline', dir) : null;
  const meta = shown ? contextCopy.saved(shown.revision, who, savedWhen(shown.updated_at)) : null;
  const helpId = `${fieldId}-help`;
  const infoId = `${fieldId}-info`;

  if (isChecking(view))
    return (
      <p className="px-3 py-2.5 text-supporting text-text-muted" data-crew-settings-checking="">
        {copy.checking}
      </p>
    );

  return (
    <div className="flex flex-col gap-2 px-3 py-1" data-crew-settings-context="">
      {/* What the context is for is the label's info tip, and the editor's description too
          (owner, 2026-11-13). */}
      <span className="inline-flex items-center gap-1">
        <label htmlFor={fieldId} className="text-label text-text-default">
          {contextCopy.label}
        </label>
        <InfoTip label={contextCopy.label} help={contextCopy.help(workspace)} id={infoId} />
      </span>
      <Textarea
        id={fieldId}
        rows={10}
        className="font-mono"
        readOnly={!editable}
        spellCheck={false}
        placeholder={editable ? contextCopy.placeholder : contextCopy.empty}
        aria-describedby={`${infoId} ${helpId}`}
        aria-invalid={tooLarge || undefined}
        value={text}
        onChange={(event) => {
          setText(event.target.value);
          setNotice(null);
        }}
      />
      <div id={helpId} className="flex flex-col gap-1 text-supporting text-text-muted">
        {tooLarge ? <span className="text-text-danger">{contextCopy.tooLarge}</span> : null}
        {meta ? <span data-crew-context-revision="">{meta}</span> : null}
        {!editable ? (
          <span>
            {contextCopy.hostOnly(dir.host ? personLabel(dir.host, 'authority', dir) : null)}
          </span>
        ) : null}
      </div>
      {conflict ? (
        <Note
          tone="warning"
          role="alert"
          icon={AlertTriangle}
          action={
            <Button
              variant="secondary"
              size="sm"
              onClick={() => {
                setText(conflict.text);
                setConflict(null);
              }}
            >
              {contextCopy.useTheirs}
            </Button>
          }
        >
          {/* What happened in view; what to do about it beside the actions that do it. */}
          <p>
            <span>{contextCopy.conflict(who)}</span>{' '}
            <InfoTip label={contextCopy.conflictLabel} help={contextCopy.conflictHelp} />
          </p>
        </Note>
      ) : null}
      {notice ? (
        <p role="status" className="text-supporting text-text-muted">
          {notice === 'saved' ? contextCopy.savedNotice : contextCopy.drafted(server)}
        </p>
      ) : null}
      {editable ? (
        <div className="biorouter-settings-control-strip flex flex-wrap gap-2">
          <Button size="sm" disabled={!verified || !dirty || tooLarge || saving} onClick={save}>
            {saving ? contextCopy.saving : contextCopy.save}
          </Button>
          {dirty ? (
            <Button
              variant="ghost"
              size="sm"
              disabled={saving}
              onClick={() => {
                setText(base?.text ?? '');
                setConflict(null);
                setNotice(null);
              }}
            >
              {contextCopy.discard}
            </Button>
          ) : crew.draftWorkspaceContext ? (
            <Button variant="secondary" size="sm" disabled={drafting} onClick={draft}>
              {drafting ? contextCopy.drafting : contextCopy.draft}
            </Button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

function PeopleTab({
  view,
  onConfirm,
}: {
  view: DialogView;
  onConfirm(intent: ConfirmIntent): void;
}) {
  const { crew, dir, snapshot, workspace } = view;
  const isHost = dir.viewerIsHost;
  // The host invites and lets people in; in an open workspace every member does (OW-2). Only the
  // host removes anyone from the workspace, either way.
  const mayInvite = isHost || isOpenWorkspace(snapshot);
  const waiting = mayInvite ? (snapshot?.pending_joins ?? []) : [];
  const people = React.useMemo(() => peopleInOrder(dir.people), [dir.people]);
  const others = people.filter((person) => !person.isYou);
  // Who is online, from the verified view only: a kept view is not now (M18).
  const online =
    crew.snapshot && crew.observedPrivacy?.connectionId === crew.connectionId
      ? onlineSet(crew.snapshot)
      : null;

  // Who is in, who is waiting and who may invite all come from the view: with none, say so rather
  // than "No one else has joined" and "Only the host can invite" to the host (SF2-N7).
  if (isChecking(view))
    return (
      <div className="flex flex-col">
        <p className="px-3 py-2.5 text-supporting text-text-muted" data-crew-settings-checking="">
          {copy.checkingPeople(workspace)}
        </p>
      </div>
    );

  const invite = mayInvite ? (
    <Button
      variant="secondary"
      size="sm"
      onClick={() => crew.openDialog({ kind: 'invite-people' })}
    >
      {copy.invite}
    </Button>
  ) : undefined;

  return (
    <div className="flex flex-col">
      {waiting.length > 0 ? (
        <Section title={copy.waiting} action={invite}>
          {waiting.map((join) => (
            <WaitingRow key={join.username} join={join} view={view} />
          ))}
        </Section>
      ) : null}
      <Section title={copy.members} action={waiting.length > 0 ? undefined : invite}>
        {people.map((person) => (
          <MemberRow
            key={person.id ?? person.username}
            person={person}
            view={view}
            online={Boolean(person.id && online?.has(person.id))}
            canRemove={isHost && !person.isYou && !person.isHost}
            onRemove={() =>
              person.id && onConfirm({ action: 'remove-person', principalId: person.id })
            }
          />
        ))}
      </Section>
      {others.length === 0 ? (
        <Note tone="neutral" className="mt-2">
          {copy.noMembers(workspace)}
        </Note>
      ) : null}
      {mayInvite ? null : (
        <p className="text-supporting text-text-muted mt-2">
          {copy.onlyHostInvites(dir.host ? personLabel(dir.host, 'authority', dir) : null)}
        </p>
      )}
    </div>
  );
}

function MemberRow({
  person,
  view,
  online = false,
  canRemove,
  onRemove,
}: {
  person: CrewPerson;
  view: DialogView;
  /** The broker says this person is online now (M18). */
  online?: boolean;
  canRemove: boolean;
  onRemove(): void;
}) {
  const { dir, workspace } = view;
  const [open, setOpen] = React.useState(false);
  // "Copied" in the item, then the menu closes — the message menu's timing (QA Q3-26).
  const menuCopy = useMenuCopy<'username' | 'person-id'>(copyText, setOpen);
  const triggerRef = React.useRef<HTMLButtonElement>(null);
  const [boundary, setBoundary] = React.useState<Element | null>(null);
  const onOpenChange = (next: boolean) => {
    // The dialog's body, read as the menu opens: the menu stays inside it, never over Done.
    if (next) setBoundary(triggerRef.current?.closest('.crew-settings-body') ?? null);
    menuCopy.onOpenChange(next);
  };
  return (
    <li className="crew-settings-member biorouter-settings-row crew-settings-row flex min-w-0 items-center gap-3 px-3 py-2">
      <Avatar
        size={24}
        fallback={person.avatar}
        name={person.displayName}
        username={person.username}
      />
      <div className="min-w-0 flex-1 truncate text-label">
        <PersonName person={person} context="header" dir={dir} you={person.isYou} />
        <OnlineMark online={online} />
      </div>
      {person.isHost ? (
        // What "Host" means, on hover and on focus (QA Q2-69): the badge takes a tab stop only
        // for the one row that has it. Its focus ring is an outline outside the chip, which the
        // chip's own fill cannot paint over as it did the inset ring (QA Q4-40; `dialogs.css`).
        <Tooltip>
          <TooltipTrigger asChild>
            <span tabIndex={0} className="crew-settings-host-badge inline-flex rounded-element">
              <Badge tone="neutral" variant="badge">
                {copy.host}
              </Badge>
            </span>
          </TooltipTrigger>
          <TooltipContent>{copy.hostTooltip(workspace)}</TooltipContent>
        </Tooltip>
      ) : null}
      {/* Hidden at rest, shown on the row's hover and focus and while its menu is open
          (`dialogs.css`, design.md §4.14; QA Q3-33). On a wrapper, so the button keeps its own
          transitions. */}
      <span data-row-action="" className="inline-flex shrink-0">
        <DropdownMenu open={open} onOpenChange={onOpenChange}>
          <DropdownMenuTrigger asChild>
            <Button
              ref={triggerRef}
              variant="ghost"
              size="sm"
              shape="round"
              aria-label={copy.memberOptions(personLabel(person, 'inline', dir))}
            >
              <MoreHorizontal aria-hidden />
            </Button>
          </DropdownMenuTrigger>
          {/* Beside the ⋯, inside the dialog's body: a menu below the last rows covered Done
            (QA Q3-40). */}
          <DropdownMenuContent
            side="left"
            align="start"
            collisionBoundary={boundary}
            collisionPadding={8}
          >
            <DropdownMenuItem
              action="copy"
              onSelect={menuCopy.select('username', person.username)}
              data-crew-copy-state={menuCopy.state('username')}
            >
              {menuCopy.label('username', copy.copyUsername)}
            </DropdownMenuItem>
            {canRemove ? (
              <>
                <DropdownMenuSeparator />
                <DropdownMenuItem action="delete" variant="destructive" onSelect={onRemove}>
                  {copy.removeFrom(workspace)}
                </DropdownMenuItem>
              </>
            ) : null}
            {person.id ? (
              // Machine IDs, and only they, in one submenu, last (QA Q3-26).
              <>
                <DropdownMenuSeparator />
                <DropdownMenuSub>
                  <DropdownMenuSubTrigger action="support">
                    {copy.copyForSupport}
                  </DropdownMenuSubTrigger>
                  <DropdownMenuSubContent>
                    <DropdownMenuItem
                      action="copy-id"
                      onSelect={menuCopy.select('person-id', person.id)}
                      data-crew-copy-state={menuCopy.state('person-id')}
                    >
                      {menuCopy.label('person-id', copy.copyPersonId)}
                    </DropdownMenuItem>
                  </DropdownMenuSubContent>
                </DropdownMenuSub>
              </>
            ) : null}
          </DropdownMenuContent>
        </DropdownMenu>
      </span>
    </li>
  );
}

function WaitingRow({ join, view }: { join: PendingJoin; view: DialogView }) {
  const { crew } = view;
  const [confirming, setConfirming] = React.useState(false);
  const person = joinerPerson(join.username, join.full_name);
  const key = `mutate:enrollment.cancel:${join.username}`;
  const pending = crew.isPending(key);
  const mismatched = (join.mismatched_attempts ?? 0) > 0;
  // The broker's word, not the local clock: an expired join can only be invited again.
  const expired = join.expired === true;
  const dismissOwnError = useDismissOwnError(SOURCE);

  const cancel = () =>
    void crew
      .act(SOURCE, key, async () => {
        await crew.request('enrollment.cancel', { username: join.username }, { mutation: true });
        return true as const;
      })
      .then((done) => {
        if (done === true) setConfirming(false);
      });

  return (
    <li className="biorouter-settings-row crew-settings-row flex min-w-0 flex-col gap-1.5 px-3 py-2">
      <div className="flex min-w-0 items-center gap-3">
        <div className="min-w-0 flex-1 truncate text-label">
          <PersonName person={person} context="joiner" />
        </div>
        {expired ? (
          <div className="flex items-center gap-2 text-supporting text-text-muted">
            <span>{sidebarCopy.waiting.expired}</span>
            <span aria-hidden="true">{` ${sidebarCopy.waiting.separator} `}</span>
            <Button
              variant="secondary"
              size="sm"
              aria-label={sidebarCopy.waiting.inviteAgainLabel(join.username)}
              onClick={() => crew.openDialog({ kind: 'invite-people' })}
            >
              {sidebarCopy.waiting.inviteAgain}
            </Button>
          </div>
        ) : confirming ? (
          <div className="flex items-center gap-2">
            <span className="text-supporting text-text-muted">
              {copy.cancelInvitationConfirm(join.username)}
            </span>
            <Button variant="destructive" size="sm" disabled={pending} onClick={cancel}>
              {copy.cancelInvitation}
            </Button>
            <Button
              // A destructive confirmation holds focus on the safe answer.
              autoFocus
              variant="ghost"
              size="sm"
              disabled={pending}
              onClick={() => setConfirming(false)}
            >
              {copy.keepInvitation}
            </Button>
          </div>
        ) : (
          <div className="flex items-center gap-2">
            <Button
              variant="ghost"
              size="sm"
              aria-label={copy.cancelInvitationLabel(join.username)}
              onClick={() => {
                dismissOwnError();
                setConfirming(true);
              }}
            >
              {copy.cancelInvitation}
            </Button>
            <Button
              variant="secondary"
              size="sm"
              aria-label={copy.letInLabel(join.username)}
              onClick={() => crew.openDialog({ kind: 'let-in', username: join.username })}
            >
              {copy.letIn}
            </Button>
          </div>
        )}
      </div>
      {mismatched ? (
        <p className="flex items-center gap-1.5 text-supporting text-text-warning">
          <AlertTriangle aria-hidden className="h-icon-row w-icon-row shrink-0" />
          {copy.otherDevice(join.username)}
        </p>
      ) : null}
    </li>
  );
}

function PrivacyTab({
  view,
  onConfirm,
  onMakePrivate,
}: {
  view: DialogView;
  onConfirm(intent: ConfirmIntent): void;
  onMakePrivate(): void;
}) {
  const { crew, dir, snapshot, workspace } = view;
  const connection = crew.connection;
  const saved = savedConnection(view);
  const effectId = React.useId();
  const isHost = dir.viewerIsHost;
  // Your connection is the saved record and is drawn as it is; the workspace's own mode and
  // institution, and whether this person may change them, come from the view (SF2-N7).
  const checking = isChecking(view);
  const workspaceMode = snapshot?.workspace.mode ?? null;
  const workspaceInstitution = snapshot?.workspace.institution_id ?? null;
  const connectionInstitution = saved?.institution_id ?? connection?.institution_id ?? null;
  const inForce = workspaceInstitution ?? connectionInstitution;
  const verified = crew.snapshot !== null && crew.observedPrivacy !== null;
  const makePrivateKey = 'connection.update';
  // Read-only institutions in their display form — `UCSF` where a configured provider publishes
  // that name — as the sidebar chip shows them (QA Q3-40). The button that WRITES an institution
  // keeps the raw ID, as its confirmation does.
  const known = useKnownInstitutions();

  const makePrivate = () => {
    if (!saved) return;
    // Without an institution a Private connection cannot be saved: ask for it first.
    if (!saved.institution_id) {
      onMakePrivate();
      return;
    }
    void crew.act(SOURCE, makePrivateKey, async () => {
      await crew.updateConnection(saved.id, {
        ...connectionUpdateBody(saved),
        mode: 'private',
      });
      await crew.refresh();
    });
  };

  // The popover's rule (Q3-54, Q4-39): "Make my connection public…" only where it changes
  // something — a workspace that allows Public. Private for everyone, the models that may read it
  // stay the same whatever this connection is set to, so a downgrade there is offered nowhere.
  const offerPublic = connection?.mode === 'private' && workspaceMode === 'public';
  // The popover's one line saying what it changes, under the same words.
  const publicEffect = offerPublic
    ? sidebarCopy.privacy.makePublicEffect(workspace, 'public')
    : null;
  // The popover's first sentence, which models may read the workspace, from the same verified
  // privacy (UXN-13): the tab said what each setting is and never what they add up to. Nothing is
  // said while the view is not verified, as the popover does not open then.
  const privacy = verifiedPrivacy(crew, known);
  const readers = privacy
    ? privacy.effective === 'private'
      ? sidebarCopy.privacy.private(workspace, privacy.institution)
      : sidebarCopy.privacy.public(workspace)
    : null;

  return (
    <div className="flex flex-col">
      {readers ? (
        <p className="px-3 pb-2 text-secondary text-text-default" data-crew-privacy-readers="">
          {keepNamesWhole(readers, [workspace])}
        </p>
      ) : null}
      <div className="biorouter-settings-list">
        {/* The line saying what "Make my connection public…" changes sits under that row, not
            after the whole list, under Institution (AG-F17). */}
        <Row
          label={copy.yourConnection}
          note={
            publicEffect ? (
              <p id={effectId} className="text-supporting text-text-muted">
                {publicEffect}
              </p>
            ) : undefined
          }
        >
          {connection ? (
            <>
              {/* ONE badge, `🔒 Private · UCSF`, as the sidebar chip draws it (QA Q2-45, Q3-40):
                  the institution inside the badge's fill, never a second chip beside it. */}
              <span
                className="crew-settings-privacy-badge"
                data-crew-privacy-badge={connection.mode}
              >
                <PrivacyBadge tier={connection.mode} enforcementOff={false} />
                {connection.mode === 'private' && connectionInstitution ? (
                  <span
                    className="crew-settings-privacy-institution"
                    title={institutionLabel(connectionInstitution, known) ?? undefined}
                  >
                    {' · '}
                    <InstitutionName id={connectionInstitution} known={known} />
                  </span>
                ) : null}
              </span>
              {connection.mode === 'private' ? (
                offerPublic ? (
                  <Button
                    variant="secondary"
                    size="sm"
                    disabled={!saved}
                    aria-describedby={publicEffect ? effectId : undefined}
                    onClick={() =>
                      saved &&
                      onConfirm({ action: 'make-connection-public', connectionId: saved.id })
                    }
                  >
                    {copy.makePublic}
                  </Button>
                ) : null
              ) : (
                <Button
                  variant="secondary"
                  size="sm"
                  disabled={!saved || crew.isPending(makePrivateKey)}
                  onClick={makePrivate}
                >
                  {copy.makePrivate}
                </Button>
              )}
            </>
          ) : null}
        </Row>
        <Row label={copy.workspace}>
          {checking ? (
            <Checking />
          ) : workspaceMode ? (
            <span>{workspaceMode === 'private' ? copy.privateForEveryone : copy.allowsPublic}</span>
          ) : null}
          {isHost && workspaceMode ? (
            <Button
              variant="secondary"
              size="sm"
              disabled={!verified}
              onClick={() =>
                onConfirm(
                  workspaceMode === 'private'
                    ? { action: 'allow-workspace-public' }
                    : { action: 'make-workspace-private' }
                )
              }
            >
              {workspaceMode === 'private' ? copy.allowPublic : copy.makePrivateForEveryone}
            </Button>
          ) : null}
        </Row>
        <Row label={copy.institution}>
          {/* The institution in force, as the status-row popover names it (SF-F10): the
              workspace's own, else this connection's alone, saying which. */}
          {checking ? (
            // Not this connection's alone: the workspace's own, if it has one, would win.
            <Checking />
          ) : inForce ? (
            <span className="min-w-0">
              <InstitutionName id={inForce} known={known} />
              <span data-crew-institution-source="">
                {' '}
                (
                {
                  sidebarCopy.privacy.values.institutionFrom[
                    workspaceInstitution ? 'workspace' : 'connection'
                  ]
                }
                )
              </span>
            </span>
          ) : (
            <span>{copy.notSet}</span>
          )}
          {!workspaceInstitution && isHost && connectionInstitution ? (
            <Button
              variant="secondary"
              size="sm"
              disabled={!verified}
              onClick={() =>
                onConfirm({ action: 'set-institution', institutionId: connectionInstitution })
              }
            >
              {copy.setInstitution(connectionInstitution)}
            </Button>
          ) : null}
        </Row>
      </div>
      {!workspaceInstitution && isHost && !connectionInstitution ? (
        <p className="mt-2 px-3 text-supporting text-text-muted">
          {copy.institutionNeedsConnection}
        </p>
      ) : null}
      {!isHost && !checking ? (
        <p className="mt-2 px-3 text-supporting text-text-muted">{copy.hostOnly(workspace)}</p>
      ) : null}
    </div>
  );
}
