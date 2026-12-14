import { useLayoutEffect, useState } from 'react';
import { RuntimePrompt, useRuntimeButton } from '../a2ui/RuntimePrompt';
import { ActionRequired } from '../api';
import JsonSchemaForm from './ui/JsonSchemaForm';
import type { JsonSchema } from './ui/JsonSchemaForm';
import { Check, X } from './icons/app-icons';
import { describeRequestFailure } from '../utils/conversionUtils';
import { isBrowserSurface } from '../utils/surface';
import { TranscriptRow } from './TranscriptRow';
import { APPROVAL_COPY, ELICITATION_COPY } from './toolCallCopy';
import { Disclosure } from './ui/disclosure';
import { InfoTip } from './ui/info-tip';
import { foldForHelp } from '../utils/proseFold';

interface ElicitationRequestProps {
  isCancelledMessage: boolean;
  isClicked: boolean;
  actionRequiredContent: ActionRequired & { type: 'actionRequired' };
  /** `null` answers Cancel: the extension is told the person declined. */
  onSubmit: (elicitationId: string, userData: Record<string, unknown> | null) => Promise<void>;
}

export default function ElicitationRequest({
  isCancelledMessage,
  isClicked,
  actionRequiredContent,
  onSubmit,
}: ElicitationRequestProps) {
  const externalOutcome = isClicked ? 'sent' : isCancelledMessage ? 'canceled' : null;
  const [outcome, setOutcome] = useState<'sent' | 'canceled' | null>(externalOutcome);
  const settledOutcome = outcome ?? externalOutcome;
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const browserUnavailable = isBrowserSurface();

  // Latch Stop at commit, before an in-flight delivery can finish; a delivered
  // answer may precede its transcript event and must keep its earlier outcome.
  useLayoutEffect(() => {
    if (externalOutcome !== null) {
      setOutcome((current) => current ?? externalOutcome);
    }
  }, [externalOutcome]);

  if (actionRequiredContent.data.actionType !== 'elicitation') {
    return null;
  }

  const { id: elicitationId, message, requested_schema } = actionRequiredContent.data;

  const handleSubmit = async (formData: Record<string, unknown> | null) => {
    if (browserUnavailable || submitting || settledOutcome !== null) return;
    setSubmitting(true);
    setError(null);
    try {
      await onSubmit(elicitationId, formData);
      setOutcome((current) => current ?? (formData === null ? 'canceled' : 'sent'));
    } catch (failure) {
      setError(describeRequestFailure(failure));
    } finally {
      setSubmitting(false);
    }
  };

  // Resolved states are transcript rows: the card has done its job.
  if (settledOutcome === 'canceled') {
    return (
      <div className="biorouter-message-content text-body">
        <TranscriptRow icon={X} label={ELICITATION_COPY.canceled} />
      </div>
    );
  }

  if (settledOutcome === 'sent') {
    return (
      <div className="biorouter-message-content text-body">
        <TranscriptRow icon={Check} label={ELICITATION_COPY.sent} />
      </div>
    );
  }

  // Asking: the one card recipe. The question is the card's title; the form
  // and its action follow. One box, not a bubble glued to a form.
  //
  // A server often writes a paragraph of instructions here. The title is its
  // first sentence; the rest is the info icon beside it, or a Details
  // disclosure under it when longer, so the form stays in reach (owner,
  // 2026-11-13: no solid chunk of text, every word one hover or click away).
  const { lead, tip, details } = foldForHelp(message || ELICITATION_COPY.fallbackQuestion);
  return (
    <RuntimePrompt key={elicitationId} title="Information request">
      <div className="biorouter-message-content br-action-card br-fill-surface br-enter text-body">
        <div className="text-label text-text-default">
          {lead}
          {tip ? (
            <>
              {' '}
              <InfoTip label={ELICITATION_COPY.moreName} help={tip} />
            </>
          ) : null}
        </div>
        {details ? (
          <Disclosure label={ELICITATION_COPY.more}>
            <p className="whitespace-pre-wrap text-body text-text-default">{details}</p>
          </Disclosure>
        ) : null}
        {browserUnavailable ? (
          <p role="status" className="text-body text-text-muted">
            {APPROVAL_COPY.browserCannotApprove}{' '}
            <InfoTip
              label={APPROVAL_COPY.browserCannotApproveName}
              help={APPROVAL_COPY.browserCannotApproveWhy}
            />
          </p>
        ) : (
          <>
            {error && (
              <p role="alert" className="text-supporting text-text-danger">
                {error}
              </p>
            )}
            <RuntimeForm
              schema={requested_schema as JsonSchema}
              submitting={submitting}
              onAnswer={handleSubmit}
            />
          </>
        )}
      </div>
    </RuntimePrompt>
  );
}

// The native form handles validation and keyboard submission. Only its committed answer
// reaches onAnswer, directly, without copying any entered data into the renderer event.
function RuntimeForm({
  schema,
  submitting,
  onAnswer,
}: {
  schema: JsonSchema;
  submitting: boolean;
  onAnswer: (answer: Record<string, unknown> | null) => Promise<void>;
}) {
  const submit = useRuntimeButton(
    'submit',
    submitting ? ELICITATION_COPY.submitting : ELICITATION_COPY.submit
  );
  const cancel = useRuntimeButton('cancel', ELICITATION_COPY.cancel);
  return (
    <fieldset disabled={submitting} className="min-w-0">
      <JsonSchemaForm
        schema={schema}
        onSubmit={(answer) => submit.press(() => void onAnswer(answer))}
        onCancel={() => cancel.press(() => void onAnswer(null))}
        cancelLabel={cancel.label}
        submitLabel={submit.label}
      />
    </fieldset>
  );
}
