import { useCallback, useEffect, useRef, useState } from 'react';
import type { MemoryReviewAction, MemoryReviewDraft } from '../../../memoryReviewTypes';
import { ConfirmationModal } from '../../ui/ConfirmationModal';
import { Button } from '../../ui/button';
import { Disclosure } from '../../ui/disclosure';
import { Note } from '../../ui/note';

const pendingActions = ['approve', 'dismiss'] as const;
const approvedActions = ['revoke'] as const;
const actionLabels = { approve: 'Approve', dismiss: 'Dismiss', revoke: 'Revoke' };
const consequences = {
  approve: 'Save this suggestion to Knowledge for future chats within the scope shown.',
  dismiss: 'Discard this suggestion.',
  revoke: 'Remove this approved memory from Knowledge and future recall.',
};

export default function MemoryReview() {
  const [open, setOpen] = useState(false);
  if (!window.electron?.listMemoryReview || !window.electron.actOnMemoryReview) return null;

  return (
    <Disclosure label="Review suggested memories" open={open} onOpenChange={setOpen}>
      {open && <ReviewList />}
    </Disclosure>
  );
}

function ReviewList() {
  const [drafts, setDrafts] = useState<MemoryReviewDraft[]>([]);
  const [cursor, setCursor] = useState<string>();
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState(false);
  const [actionError, setActionError] = useState<string>();
  const [pending, setPending] = useState<{
    action: MemoryReviewAction;
    draft: MemoryReviewDraft;
  }>();
  const [submitting, setSubmitting] = useState(false);
  const inFlight = useRef(false);
  const generation = useRef(0);

  const load = useCallback(async (after?: string) => {
    const request = ++generation.current;
    setLoading(true);
    setLoadError(false);
    if (!after) {
      setDrafts([]);
      setCursor(undefined);
    }
    try {
      const page = await window.electron.listMemoryReview?.(after);
      if (request !== generation.current) return;
      if (!page) throw new Error('Memory review is unavailable.');
      setDrafts((current) => (after ? [...current, ...page.drafts] : page.drafts));
      setCursor(page.nextCursor ?? undefined);
    } catch {
      if (request === generation.current) setLoadError(true);
    } finally {
      if (request === generation.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
    return () => {
      generation.current += 1;
    };
  }, [load]);

  const confirm = async () => {
    if (!pending || inFlight.current) return;
    inFlight.current = true;
    setSubmitting(true);
    setActionError(undefined);
    const { action, draft } = pending;
    const status = await window.electron
      .actOnMemoryReview?.(action, draft.id, draft.scope)
      ?.catch(() => undefined);
    setPending(undefined);
    if (status !== 204) {
      setActionError(
        status === 409
          ? 'This memory changed. Review the current list before trying again.'
          : 'Could not update this memory. Review the current list before trying again.'
      );
    }
    await load();
    setSubmitting(false);
    inFlight.current = false;
  };

  return (
    <div className="flex flex-col gap-2 px-3">
      <div>
        <Button
          variant="secondary"
          size="sm"
          disabled={loading || submitting}
          onClick={() => {
            setActionError(undefined);
            void load();
          }}
        >
          Refresh suggestions
        </Button>
      </div>
      {actionError && (
        <Note tone="danger" role="status">
          {actionError}
        </Note>
      )}
      {loadError && (
        <Note tone="danger" role="status">
          Could not load memories.
        </Note>
      )}
      {loading && (
        <p role="status" className="text-secondary text-text-muted">
          Loading memories…
        </p>
      )}
      {!loading && !loadError && drafts.length === 0 && !cursor && (
        <p className="text-secondary text-text-muted">No suggested or approved memories.</p>
      )}
      <ul className="br-rows-flat">
        {drafts.map((draft) => (
          <li key={draft.id} className="biorouter-settings-row br-setting-row flex-wrap gap-2">
            <div className="min-w-0 flex-[1_1_20rem]">
              <ReviewDetails draft={draft} />
            </div>
            <div className="flex flex-wrap gap-2">
              {(draft.state === 'pending' ? pendingActions : approvedActions).map((action) => (
                <Button
                  key={action}
                  size="sm"
                  variant="secondary"
                  disabled={loading || submitting}
                  onClick={() => setPending({ action, draft })}
                >
                  {actionLabels[action]}
                </Button>
              ))}
            </div>
          </li>
        ))}
      </ul>
      {cursor && (
        <div>
          <Button
            variant="secondary"
            size="sm"
            disabled={loading || submitting}
            onClick={() => void load(cursor)}
          >
            Load more memories
          </Button>
        </div>
      )}
      {pending && (
        <ConfirmationModal
          isOpen
          title={`${actionLabels[pending.action]} this memory?`}
          message={consequences[pending.action]}
          confirmLabel={actionLabels[pending.action]}
          cancelLabel="Cancel"
          isSubmitting={submitting}
          onConfirm={() => void confirm()}
          onCancel={() => setPending(undefined)}
        >
          <ReviewDetails draft={pending.draft} />
        </ConfirmationModal>
      )}
    </div>
  );
}

function ReviewDetails({ draft }: { draft: MemoryReviewDraft }) {
  return (
    <div className="min-w-0 [overflow-wrap:anywhere]">
      <p className="whitespace-pre-wrap text-secondary text-text-default">
        {draft.fact ?? 'Source details are unavailable.'}
      </p>
      <dl className="mt-1 grid grid-cols-[auto_minmax(0,1fr)] gap-x-2 text-supporting text-text-muted">
        <dt>Status</dt>
        <dd>{draft.state === 'pending' ? 'Suggested' : 'Approved'}</dd>
        {draft.sourceId && (
          <>
            <dt>Source chat</dt>
            <dd>{draft.sourceId}</dd>
          </>
        )}
        <dt>Destination</dt>
        <dd>{draft.destination}</dd>
        <dt>Scope</dt>
        <dd>{draft.scope === 'project' ? 'This project' : 'Across projects'}</dd>
        {draft.projectDirectory && (
          <>
            <dt>Project folder</dt>
            <dd>{draft.projectDirectory}</dd>
          </>
        )}
        {draft.classification && (
          <>
            <dt>Privacy classification</dt>
            <dd>{draft.classification}</dd>
          </>
        )}
        {draft.institution && (
          <>
            <dt>Institution</dt>
            <dd>{draft.institution}</dd>
          </>
        )}
      </dl>
    </div>
  );
}
