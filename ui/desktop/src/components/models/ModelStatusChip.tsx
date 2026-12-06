import { useId } from 'react';
import type { ModelCheck, RowState, TargetProgress } from '../../api';
import {
  FooterCard,
  FooterCardAction,
  FooterCardActions,
  FooterCardDetail,
  FooterCardNote,
  FooterCardRoot,
  FooterCardSection,
  FooterCardTrigger,
} from '../bottom_menu/FooterCard';
import { useFooterCard } from '../bottom_menu/useFooterCard';
import { StatusPill } from '../onboarding/StatusPill';
import { StatusDot } from '../ui/status-dot';
import { FAILED_GLYPH } from '../TranscriptRow';
import { ModelCheckList } from './ModelCheckList';
import { checkedAgo, readoutCopy, rowCopy, statusWords } from './copy';
import './models.css';

/**
 * The chip's face: words plus a glyph in neutral ink (one status vocabulary, models page design).
 * Works is the success dot, Limited and Signed out the warning dot, Checking… the live neutral
 * dot, Needs attention the transcript's failure glyph in ink, never red (design.md 9.14).
 */
function ChipFace({ state }: { state: RowState }) {
  const word = statusWords[state];
  switch (state) {
    case 'works':
      return <StatusPill tone="success">{word}</StatusPill>;
    case 'limited':
    case 'signed_out':
      return <StatusPill tone="warning">{word}</StatusPill>;
    case 'not_checked':
      return <StatusPill tone="info">{word}</StatusPill>;
    case 'needs_attention':
      return (
        <span className="br-status-pill br-model-chip__failed text-supporting">
          <FAILED_GLYPH aria-hidden className="br-model-chip__glyph" />
          {word}
        </span>
      );
    case 'checking':
      return (
        <span className="br-status-pill text-supporting text-text-muted">
          <StatusDot tone="neutral" live />
          {word}
        </span>
      );
    default:
      return (
        <span className="br-status-pill text-supporting text-text-muted">
          <StatusDot tone="idle" />
          {word}
        </span>
      );
  }
}

export interface ModelStatusChipProps {
  /** The row's id (`chat/openai`), for test ids. */
  id: string;
  /** The row's name, for the chip's and the card's accessible names. */
  name: string;
  state: RowState;
  /** The check the card reads: the last one, or the page job's result once it lands. */
  check: ModelCheck | null;
  /** The page job's progress for this row while it runs. */
  progress?: TargetProgress;
  /** The card's **Check again**, or nothing where this row cannot be checked from here. */
  onCheckAgain?: () => void;
  /** `Date.now()`, injected in tests. */
  now?: number;
}

/**
 * A row's status chip on the Models page. Pressing it opens the readout card, the composer
 * footer's card and its one pointer rule (design.md D-43): a hover previews it after 300 ms, a
 * click, tap, Enter or Space keeps it, Escape or a press outside closes it. The card lists the
 * last check's steps (`ModelCheckList`, the list the chat's check tool row draws), when it ran,
 * the fix for its first failed or warned step, and **Check again**.
 */
export function ModelStatusChip({
  id,
  name,
  state,
  check,
  progress,
  onCheckAgain,
  now,
}: ModelStatusChipProps) {
  const card = useFooterCard();
  const cardId = useId();
  const word = statusWords[state];
  const checking = state === 'checking';
  const runningSteps = progress?.steps ?? [];
  const runningStep =
    progress?.phase === 'waiting' ? rowCopy.waiting : readoutCopy.running(progress?.step);

  return (
    <FooterCardRoot card={card}>
      <FooterCardTrigger
        card={card}
        cardId={cardId}
        aria-label={rowCopy.statusName(name, word)}
        className="br-model-chip"
        data-state={state}
        data-testid={`model-chip-${id}`}
      >
        <ChipFace state={state} />
      </FooterCardTrigger>
      <FooterCard
        card={card}
        id={cardId}
        label={readoutCopy.label(name)}
        align="end"
        testId={`model-readout-${id}`}
      >
        <FooterCardSection label={readoutCopy.steps}>
          {checking ? (
            <ModelCheckList steps={runningSteps} running={runningStep} />
          ) : check ? (
            <>
              <ModelCheckList steps={check.steps} />
              <FooterCardDetail>
                {readoutCopy.checkedAgo(checkedAgo(check.checked_at, now))}
              </FooterCardDetail>
            </>
          ) : (
            <FooterCardNote>
              {state === 'not_set_up' ? readoutCopy.notSetUp : readoutCopy.notChecked}
            </FooterCardNote>
          )}
          {!checking && progress?.note ? <FooterCardNote>{progress.note}</FooterCardNote> : null}
        </FooterCardSection>
        {!checking && check?.fix ? (
          <FooterCardSection label={readoutCopy.fix}>
            <FooterCardNote data-testid={`model-readout-fix-${id}`}>{check.fix}</FooterCardNote>
          </FooterCardSection>
        ) : null}
        {onCheckAgain && !checking && state !== 'not_set_up' ? (
          <FooterCardActions>
            <FooterCardAction
              onClick={() => {
                card.close();
                onCheckAgain();
              }}
            >
              {readoutCopy.checkAgain}
            </FooterCardAction>
          </FooterCardActions>
        ) : null}
      </FooterCard>
    </FooterCardRoot>
  );
}
