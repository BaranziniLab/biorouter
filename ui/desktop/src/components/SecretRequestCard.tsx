import { useMemo, useState } from 'react';
import type { ActionRequired, ProviderCardLine, SecretKeyRequest } from '../api';
import { submitSecrets } from '../api';
import { RuntimeButton, RuntimePrompt } from '../a2ui/RuntimePrompt';
import { Input } from './ui/input';
import { SecretInput } from './ui/secret-input';
import { InfoTip } from './ui/info-tip';
import { Check, Lock, X } from './icons/app-icons';
import { TranscriptRow } from './TranscriptRow';
import { PROVIDER_CARD_COPY, SECRET_COPY } from './toolCallCopy';
import { userActionHeaders } from '../utils/userAction';

/**
 * Issue #117. The one surface a credential is typed into.
 *
 * ⚠ **This card does NOT answer through the conversation.** Every other
 * `ActionRequired` card resolves by appending a message — `ElicitationRequest`
 * builds an `elicitationResponse` whose `user_data` is marked `agentVisible`,
 * and the agent forwards that whole object to the waiting request. Doing the
 * same here with `type="password"` inputs would hide the characters from the
 * person typing them and from nobody else: the value would still be serialised
 * into the transcript, persisted to the session row, and replayed into the next
 * prompt.
 *
 * So the values go straight to `POST /action-required/secrets`, which writes
 * them to the OS credential store and releases the parked install with the key
 * NAMES. No message is created, `append` is never called, and there is no
 * `SecretResponse` content type for one to be created with.
 *
 * The request carries `userActionHeaders()` — DR-16's proof that this came from
 * the person at the keyboard. The model reaches the same daemon over the same
 * HTTP with the same secret key; without the proof it could satisfy its own
 * credential card and drive the install past the step that exists to involve a
 * person.
 */
interface Props {
  isCancelledMessage: boolean;
  actionRequiredContent: ActionRequired & { type: 'actionRequired' };
}

type Status =
  | {
      kind: 'editing';
      missing?: string[];
      error?: string;
      // A provider card's candidate check (Models PR 4): the provider refused the key, or
      // its address did not answer. A quiet note, never red, and the card stays open.
      rejected?: { sentence: string; detail?: string | null };
      unreachable?: { sentence: string; address?: string | null };
    }
  | { kind: 'saving' }
  | { kind: 'configured'; keys: string[] }
  | { kind: 'cancelled' }
  | { kind: 'gone' };

/**
 * Who a provider card's key is for and where it goes (Models PR 4), written by the daemon
 * from the provider's registry entry. The address follows the card's address field while
 * the person edits it, with a warning line whenever it is not the provider's default.
 */
export function ProviderLine({
  line,
  address,
  defaultAddress,
}: {
  line: ProviderCardLine;
  address?: string;
  defaultAddress?: string | null;
}) {
  const host = hostOf(address) ?? line.host ?? null;
  const defaultHost = hostOf(defaultAddress ?? undefined);
  const moved = address !== undefined && defaultHost !== null && host !== defaultHost;
  const who = [
    line.tier === 'private' ? PROVIDER_CARD_COPY.private : PROVIDER_CARD_COPY.public,
    ...(line.institutions ?? []),
  ].join(', ');
  return (
    <div className="flex min-w-0 flex-col gap-0.5 text-supporting text-text-muted">
      <span>
        {line.displayName} ({who})
      </span>
      <span>{host ? PROVIDER_CARD_COPY.sendsTo(host) : PROVIDER_CARD_COPY.noAddress}</span>
      {moved && defaultHost ? (
        <span className="text-text-default">
          {PROVIDER_CARD_COPY.notDefault(host ?? '', defaultHost)}
        </span>
      ) : (
        address === undefined && line.note && <span className="text-text-default">{line.note}</span>
      )}
    </div>
  );
}

/** The host of an address as the card shows it: no scheme, no path. */
export function hostOf(address: string | undefined): string | null {
  const trimmed = (address ?? '').trim();
  if (!trimmed) return null;
  try {
    const withScheme = /^[a-z][a-z0-9+.-]*:\/\//i.test(trimmed) ? trimmed : `https://${trimmed}`;
    return new URL(withScheme).host || null;
  } catch {
    return trimmed;
  }
}

export default function SecretRequestCard({ isCancelledMessage, actionRequiredContent }: Props) {
  const data = actionRequiredContent.data;
  const isSecretRequest = data.actionType === 'secretRequest';

  // A provider card's setting and address fields start with the value the daemon put in
  // their hint (the configured value or the provider's default); a secret never does.
  const [values, setValues] = useState<Record<string, string>>(() =>
    isSecretRequest
      ? Object.fromEntries(
          data.keys
            .filter((k) => k.hint && k.hint.kind !== 'secret' && k.hint.value)
            .map((k) => [k.key, k.hint?.value ?? ''])
        )
      : {}
  );
  const [status, setStatus] = useState<Status>({ kind: 'editing' });

  const keys: SecretKeyRequest[] = useMemo(
    () => (isSecretRequest ? data.keys : []),
    [isSecretRequest, data]
  );
  const required = keys.filter((k) => k.required);
  const optional = keys.filter((k) => !k.required);
  const missingRequired = required.some((k) => !(values[k.key] ?? '').trim());

  if (!isSecretRequest) return null;
  const { id, prompt, destination } = data;

  const extensionName = destination.kind === 'extensionEnv' ? destination.extensionName : null;
  const providerLine = destination.kind === 'provider' ? destination.line : null;
  const addressField = keys.find((k) => k.hint?.kind === 'address');

  const post = async (
    body: { cancelled: true } | { values: Record<string, string>; saveAnyway?: boolean }
  ) => {
    setStatus({ kind: 'saving' });
    try {
      const response = await submitSecrets({
        body: { id, ...body },
        headers: await userActionHeaders(),
      });
      // ⚠ The response is read for STATUS only. It carries `configuredKeys` and
      // `missing` — names — and the daemon has nowhere in its shape to put a
      // value back. Never widen this to echo one.
      const result = (response.data ?? {}) as {
        status?: string;
        configuredKeys?: string[];
        missing?: string[];
        reason?: string;
        sentence?: string;
        detail?: string | null;
        address?: string | null;
      };
      switch (result.status) {
        case 'configured':
          setStatus({ kind: 'configured', keys: result.configuredKeys ?? [] });
          return;
        case 'cancelled':
          setStatus({ kind: 'cancelled' });
          return;
        case 'incomplete':
          setStatus({ kind: 'editing', missing: result.missing ?? [] });
          return;
        case 'rejected':
          setStatus({
            kind: 'editing',
            rejected: { sentence: result.sentence ?? '', detail: result.detail },
          });
          return;
        case 'unreachable':
          setStatus({
            kind: 'editing',
            unreachable: { sentence: result.sentence ?? '', address: result.address },
          });
          return;
        case 'unknown':
          // The install stopped waiting — the turn ended, or another window
          // answered first. Saying so beats a spinner that never resolves.
          setStatus({ kind: 'gone' });
          return;
        default:
          setStatus({
            kind: 'editing',
            error:
              result.reason ??
              ((response.error as { error?: string } | undefined)?.error ||
                SECRET_COPY.storeFailed),
          });
      }
    } catch (error) {
      setStatus({
        kind: 'editing',
        error: error instanceof Error ? error.message : SECRET_COPY.storeFailed,
      });
    }
  };

  // Resolved states are transcript rows: the card has done its job.
  // A provider card names its provider where an extension card names its extension.
  const subject = extensionName ?? providerLine?.displayName ?? null;
  if (isCancelledMessage || status.kind === 'cancelled') {
    return (
      <div className="biorouter-message-content text-body">
        <TranscriptRow
          icon={X}
          label={
            providerLine
              ? PROVIDER_CARD_COPY.canceled(providerLine.displayName)
              : SECRET_COPY.canceled
          }
        />
      </div>
    );
  }

  if (status.kind === 'gone') {
    return (
      <div className="biorouter-message-content text-body">
        <TranscriptRow
          icon={X}
          label={
            providerLine
              ? PROVIDER_CARD_COPY.gone(providerLine.displayName)
              : SECRET_COPY.gone(extensionName)
          }
        />
      </div>
    );
  }

  if (status.kind === 'configured') {
    // Names, never values: this line is part of the transcript.
    return (
      <div className="biorouter-message-content text-body">
        <TranscriptRow icon={Check} label={SECRET_COPY.configured(subject, status.keys)} />
      </div>
    );
  }

  const busy = status.kind === 'saving';
  const missing = status.kind === 'editing' ? (status.missing ?? []) : [];

  const field = (entry: SecretKeyRequest) => {
    const flagged = missing.includes(entry.key);
    const inputId = `secret-${id}-${entry.key}`;
    const helpId = `${inputId}-help`.replace(/[^a-zA-Z0-9_-]/g, '_');
    return (
      <div key={entry.key} className="flex min-w-0 flex-col gap-1.5">
        <div className="flex min-w-0 items-center gap-1">
          <label htmlFor={inputId} className="truncate text-label text-text-default">
            {entry.label}
            {!entry.required && <span className="text-text-muted"> {SECRET_COPY.optional}</span>}
          </label>
          {/* The description is help, not a second copy of the placeholder: it
              lives in an InfoTip beside the label (never inside it) and the
              field points at the same text. */}
          {entry.description && (
            <InfoTip id={helpId} label={entry.label} help={entry.description} />
          )}
        </div>
        {entry.hint && entry.hint.kind !== 'secret' ? (
          // A provider card's setting or address: shown in clear, prefilled, editable. The
          // daemon decides what is secret from the provider's own declaration, never this hint.
          <Input
            id={inputId}
            machine
            className={flagged ? '!border-border-danger' : undefined}
            aria-invalid={flagged || undefined}
            aria-describedby={entry.description ? helpId : undefined}
            value={values[entry.key] ?? ''}
            onChange={(e) => setValues((prev) => ({ ...prev, [entry.key]: e.target.value }))}
            disabled={busy}
          />
        ) : (
          <SecretInput
            id={inputId}
            revealLabel={entry.label}
            // Masked by default with an intentional reveal, and NEVER pre-filled:
            // a default value here would have to be read back out of the
            // credential store, which is the one thing this whole path exists to
            // avoid.
            className={flagged ? '!border-border-danger' : undefined}
            aria-invalid={flagged || undefined}
            aria-describedby={entry.description ? helpId : undefined}
            value={values[entry.key] ?? ''}
            onChange={(e) => setValues((prev) => ({ ...prev, [entry.key]: e.target.value }))}
            disabled={busy}
          />
        )}
      </div>
    );
  };
  const rejected = status.kind === 'editing' ? status.rejected : undefined;
  const unreachable = status.kind === 'editing' ? status.unreachable : undefined;

  // Asking: the one card recipe. Required fields first, then the optional ones,
  // each marked "(optional)" rather than filed under a second caps heading.
  return (
    <RuntimePrompt key={id} title="Private setup">
      <div className="biorouter-message-content br-action-card br-fill-surface br-enter text-body">
        <div className="flex min-w-0 flex-col gap-1">
          <div className="text-label text-text-default">{prompt || SECRET_COPY.fallbackPrompt}</div>
          {providerLine && (
            <ProviderLine
              line={providerLine}
              address={addressField ? (values[addressField.key] ?? '') : undefined}
              defaultAddress={addressField?.hint?.defaultValue}
            />
          )}
          {/* The decision point, so the reassurance stays visible in one short
            line; the full sentence is in the InfoTip. */}
          <div className="flex items-center gap-1.5 text-supporting text-text-muted">
            <Lock aria-hidden="true" className="size-3.5 shrink-0" />
            <span>{SECRET_COPY.reassurance}</span>
            <InfoTip label={SECRET_COPY.reassuranceName} help={SECRET_COPY.reassuranceHelp} />
          </div>
        </div>

        {required.map(field)}
        {optional.map(field)}

        {status.kind === 'editing' && status.error && (
          <p role="alert" className="text-supporting text-text-danger">
            {status.error}
          </p>
        )}
        {missing.length > 0 && (
          <p className="text-supporting text-text-danger">{SECRET_COPY.stillNeeded(missing)}</p>
        )}
        {rejected && (
          // A quiet note in ink: the provider refused the key and nothing was saved. Its own
          // words are for the person only, in the InfoTip, and never stored.
          <div
            role="status"
            className="flex items-center gap-1.5 text-supporting text-text-default"
          >
            <span>{rejected.sentence}</span>
            {rejected.detail && (
              <InfoTip label={PROVIDER_CARD_COPY.detailName} help={rejected.detail} />
            )}
          </div>
        )}
        {unreachable && (
          <p role="status" className="text-supporting text-text-default">
            {unreachable.sentence}
          </p>
        )}

        <div className="flex items-center justify-end gap-2">
          <RuntimeButton
            variant="ghost"
            size="sm"
            disabled={busy}
            action="cancel"
            onPress={() => post({ cancelled: true })}
          >
            {SECRET_COPY.cancel}
          </RuntimeButton>
          {unreachable ? (
            <>
              <RuntimeButton
                variant="ghost"
                size="sm"
                disabled={busy || missingRequired}
                action="saveAnyway"
                onPress={() => post({ values, saveAnyway: true })}
              >
                {PROVIDER_CARD_COPY.saveAnyway}
              </RuntimeButton>
              <RuntimeButton
                size="sm"
                disabled={busy || missingRequired}
                action="retry"
                onPress={() => post({ values })}
              >
                {busy ? SECRET_COPY.saving : PROVIDER_CARD_COPY.tryAgain}
              </RuntimeButton>
            </>
          ) : (
            <RuntimeButton
              size="sm"
              disabled={busy || missingRequired}
              action="save"
              onPress={() => post({ values })}
            >
              {busy ? SECRET_COPY.saving : SECRET_COPY.save}
            </RuntimeButton>
          )}
        </div>
      </div>
    </RuntimePrompt>
  );
}
