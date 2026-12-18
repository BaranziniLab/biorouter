import type { Destination } from '../../api';
import { cn } from '../../utils';
import './models.css';

export interface ProviderLineProps {
  /** The address the key goes to, without a scheme (`api.openai.com`). */
  host?: string | null;
  /**
   * One plain warning line, or none: "Sends your key to X, not Y." for an address that is not
   * the provider's default, or "Sends the key saved for Anthropic." for a custom provider whose
   * key belongs to another provider. Written by the daemon (`Destination.note`) for a row, and by
   * the provider dialog for an address being typed.
   */
  note?: string | null;
  /**
   * Whether the note warns, which is the default. `false` for a note beside the provider's own
   * address ("Sends the key saved for Baseten decision models."): the key goes where it should, so
   * the line is as quiet as the address over it.
   */
  warns?: boolean;
  /**
   * The target's tier and institution (`tierWords`: "Public", "Private · UCSF"), before the
   * address, where no catalog tab says them: Check all's list, the decision model rows.
   */
  tier?: string | null;
  className?: string;
  testId?: string;
}

/**
 * Where a saved key is sent, under a row's name (models page design, "Sections"; decision 10 as
 * reversed: every action that sends a saved key shows its provider, tier, institution and
 * destination). The tier words when given, and the address, in muted ink on one line, then the
 * note: in ink when the address is not the default, never red (the words carry it, design.md 9.14),
 * and muted when it is. Draws nothing for a target with no tier words that sends no key anywhere a
 * person names (a coding agent's own CLI, a speech model).
 */
export function ProviderLine({
  host,
  note,
  warns = true,
  tier,
  className,
  testId = 'provider-line',
}: ProviderLineProps) {
  if (!host && !note && !tier) return null;
  return (
    <span className={cn('br-provider-line', className)} data-testid={testId}>
      {tier || host ? (
        <span className="br-provider-line__where">
          {tier ? (
            <span className="br-provider-line__tier" data-testid={`${testId}-tier`}>
              {tier}
            </span>
          ) : null}
          {tier && host ? ' · ' : null}
          {host ? (
            <span className="br-provider-line__address" data-testid={`${testId}-address`}>
              {host}
            </span>
          ) : null}
        </span>
      ) : null}
      {note ? (
        <span
          className={warns ? 'br-provider-line__warning' : 'br-provider-line__note'}
          data-testid={`${testId}-${warns ? 'warning' : 'note'}`}
        >
          {note}
        </span>
      ) : null}
    </span>
  );
}

/** A row's line, from its `destination`. */
export function lineFor(destination: Destination | null | undefined): ProviderLineProps {
  return {
    host: destination?.host ?? null,
    note: destination?.note ?? null,
    warns: destination?.default.kind !== 'default',
  };
}
