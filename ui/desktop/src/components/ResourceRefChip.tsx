/**
 * The chip a `<biorouter-ref …>` tag renders as (issue #65).
 *
 * The tag is the canonical way a message carries a skill, extension or
 * knowledge-base reference, because it is the only form that survives a name
 * with a space, a quote or an ampersand in it. That makes it ~45 characters of
 * XML in the middle of a sentence, which is exactly what the compact
 * `/skill:name` markers existed to avoid — so the tag is only acceptable once
 * the interface draws it as a first-class object instead.
 *
 * Everything here is presentation over the parse in `utils/resourceRefs`. The
 * chip never re-derives what counts as a reference: it renders what that parser
 * (a port of the backend's) claimed, so a chip on screen is always a resource
 * the agent will actually load.
 */
import {
  CHIP_COMMANDS,
  commandToken,
  splitSentCommand,
  type ChipCommand,
} from '../utils/composerCommand';
import { splitComposerText } from '../utils/composerRefs';
import type { QuoteReference } from '../utils/quotedText';
import { QuotedTextChip } from './QuotedTextChip';
import { COMPOSER_COPY } from './composer/copy';
import { Bug, X } from './icons/app-icons';
import { ENTITY_ICONS, type EntityIcon, type EntityKind } from './icons/entity-icons';
import { Badge } from './ui/badge';
import { type RefKind, type RefSpan } from '../utils/resourceRefs';
import './composer/composer.css';

/** How each kind is named to the user. */
export const REF_KIND_LABEL: Record<RefKind, string> = {
  skill: 'Skill',
  extension: 'Extension',
  knowledge_base: 'Knowledge base',
};

// One glyph, one meaning (design.md §3.9): the chip reuses the marks the
// sidebar, the mention popover and the settings views already use for these
// three entities rather than inventing a fourth spelling of "skill".
const REF_KIND_ENTITY: Record<RefKind, EntityKind> = {
  skill: 'skill',
  extension: 'extension',
  knowledge_base: 'knowledge',
};

/**
 * What the chip reads as.
 *
 * The label when the tag carries one — a knowledge base's id is a slug nobody
 * chose to look at — and the identity otherwise.
 */
export const refDisplayName = (ref: Pick<RefSpan, 'value' | 'label'>): string =>
  ref.label?.trim() || ref.value;

interface ResourceRefChipProps {
  refSpan: Pick<RefSpan, 'kind' | 'value' | 'label'> | QuoteReference;
  /** Renders a remove control. Omitted where the reference is already sent. */
  onRemove?: () => void;
  className?: string;
}

/**
 * One reference, drawn as a chip.
 *
 * Rendered through {@link Badge}, the app's one small-label primitive, so it
 * shares the chip radius (`--radius-sm`), size and weight with every other chip
 * instead of being a bespoke pill that drifts. The accent tone is the ~12% fill
 * the primitive documents, not a solid block: the chip has to read as an
 * attached object inside a message bubble that is itself tinted, while staying
 * quiet enough for a canvas whose thesis is calm.
 *
 * Colour comes only from semantic tokens, so the chip follows all three theme
 * families across light and dark with no per-theme branch here.
 *
 * **The name is `--text-default`, not the tone's `--text-accent`.** Measured in
 * a browser on the real composite, accent ink on the 12% accent fill fell under
 * AA for 11px text in five of eighteen theme/surface combinations — worst
 * `alma-mater:light` inside a user bubble at 3.08:1, where the bubble's own
 * `--background-medium` sits under the tint. Nothing caught it: the shipped
 * contrast guard only measured opaque token pairs, and jsdom neither applies
 * Tailwind nor composites alpha. The accent now carries the *fill and the
 * glyph*, which are decoration and afford 3:1, while the label — the part that
 * has to be read — uses the ink the audit already guarantees on every ground.
 * `check-contrast.mjs` asserts the blended pair for every discovered family.
 */
export function ResourceRefChip({ refSpan, onRemove, className }: ResourceRefChipProps) {
  if (refSpan.kind === 'quote') return <QuotedTextChip quote={refSpan} onRemove={onRemove} />;
  const Icon = ENTITY_ICONS[REF_KIND_ENTITY[refSpan.kind]];
  const name = refDisplayName(refSpan);
  const kindLabel = REF_KIND_LABEL[refSpan.kind];
  // The identity is worth showing next to a label only when they differ — a
  // knowledge base is picked by name and resolved by id.
  const title =
    name === refSpan.value ? `${kindLabel}: ${name}` : `${kindLabel}: ${name} (${refSpan.value})`;

  return (
    <Badge
      tone="accent"
      data-testid="resource-ref-chip"
      data-ref-kind={refSpan.kind}
      title={title}
      // `max-w-full` + `min-w-0` are load-bearing, not decoration: the Badge
      // primitive is `flex-shrink-0`, and a flex item's `min-width: auto` would
      // otherwise hold the chip at the full width of an unbroken name and bleed
      // it past the bubble it sits in.
      className={`max-w-full min-w-0 align-middle ${className ?? ''}`}
    >
      <Icon className="size-4 shrink-0" aria-hidden />
      {/* The glyph carries the kind visually; a screen reader gets it in words,
          because "rna-qc" alone does not say what was attached. */}
      <span className="sr-only">{kindLabel}: </span>
      <span data-testid="resource-ref-chip-name" className="min-w-0 truncate text-text-default">
        {name}
      </span>
      {onRemove && (
        // The composer's 16px chip action: muted ink, a neutral hover.
        <button
          type="button"
          onClick={onRemove}
          aria-label={`Remove ${kindLabel.toLowerCase()} ${name}`}
          className="br-composer-chip-action"
        >
          <X className="size-4" aria-hidden />
        </button>
      )}
    </Badge>
  );
}

// The glyph a chip command is drawn with. Lucide's own mark for the thing, as
// the entity chips use theirs.
const COMMAND_ICONS: Record<ChipCommand, EntityIcon> = {
  bug: Bug,
  multiplex: ENTITY_ICONS.agent,
};

interface CommandChipProps {
  command: ChipCommand;
  /** Renders a remove control. Omitted where the command is already sent. */
  onRemove?: () => void;
  className?: string;
}

/**
 * A slash command drawn as a chip (`/bug`), in the composer and in a sent
 * message.
 *
 * Presentation only: the message still starts with `/bug ` on the wire, which
 * is where the daemon reads a command (`utils/composerCommand.ts`). It is the
 * same accent {@link Badge} as a reference chip, with the same 16px glyph, name
 * ink and 16px remove control (`.br-composer-chip-action`), so a command and a
 * reference read as one kind of attached object; `composer/commandChip.browser.test.tsx`
 * compares the two in Chromium. The command is said in words for a screen
 * reader and on hover, since the label alone does not say a command will run.
 */
export function CommandChip({ command, onRemove, className }: CommandChipProps) {
  const Icon = COMMAND_ICONS[command];
  const { label, title } = CHIP_COMMANDS[command];
  const token = commandToken(command);

  return (
    <Badge
      tone="accent"
      data-testid="command-chip"
      data-command={command}
      title={title}
      className={`max-w-full min-w-0 align-middle ${className ?? ''}`}
    >
      <Icon className="size-4 shrink-0" aria-hidden />
      <span className="sr-only">{COMPOSER_COPY.chipCommandSpoken(token)}</span>
      <span data-testid="command-chip-name" className="min-w-0 truncate text-text-default">
        {label}
      </span>
      {onRemove && (
        // The composer's 16px chip action, as a reference chip's.
        <button
          type="button"
          onClick={onRemove}
          aria-label={COMPOSER_COPY.removeChipCommand(token)}
          className="br-composer-chip-action"
        >
          <X className="size-4" aria-hidden />
        </button>
      )}
    </Badge>
  );
}

interface ResourceRefTextProps {
  text: string;
  className?: string;
}

/**
 * `text` with every reference tag drawn as a chip and everything else left
 * exactly as written.
 *
 * A tag the parser refuses comes back as text, so a message the user typed by
 * hand — or one truncated mid-attribute — degrades to something readable rather
 * than to a blank where a reference used to be. That is also honest: the
 * backend will not resolve it either.
 *
 * A message that starts with a chip command (`/bug`) draws it as the command
 * chip, first, the way the composer did before it was sent.
 */
export function ResourceRefText({ text, className }: ResourceRefTextProps) {
  const { command, rest } = splitSentCommand(text);
  const { refs } = splitComposerText(rest);
  let cursor = 0;
  const nodes = refs.map((ref, index) => {
    const preceding = rest.slice(cursor, ref.start);
    cursor = ref.end;
    return (
      <span key={index}>
        {preceding}
        <ResourceRefChip refSpan={ref} className={className} />
      </span>
    );
  });
  return (
    <>
      {command && <CommandChip command={command} className={className} />}
      {nodes}
      {rest.slice(cursor)}
    </>
  );
}
