import type { Outcome, StepResult } from '../../api';
import { AlertTriangle, Check, CircleIcon } from '../icons/app-icons';
import { FAILED_GLYPH } from '../TranscriptRow';
import { Spinner } from '../ui/spinner';
import { readoutCopy } from './copy';
import './models.css';

/** The words a screen reader hears for each outcome glyph (the glyph itself is hidden). */
export const OUTCOME_WORDS: Record<Outcome, string> = {
  passed: 'Passed',
  warning: 'Warning',
  failed: 'Failed',
  skipped: 'Skipped',
};

function OutcomeGlyph({ outcome }: { outcome: Outcome }) {
  switch (outcome) {
    case 'passed':
      return <Check aria-hidden className="br-model-check__glyph" />;
    case 'warning':
      return <AlertTriangle aria-hidden className="br-model-check__glyph" />;
    case 'failed':
      // The transcript's failure glyph, in ink: red is held for real danger (design.md 9.14).
      return <FAILED_GLYPH aria-hidden className="br-model-check__glyph" />;
    default:
      return <CircleIcon aria-hidden className="br-model-check__glyph" />;
  }
}

/**
 * The steps of one model check, each a glyph, its name and one line in Biorouter's own words:
 * the readout card of a Models page row and the chat's check tool row draw this one list, so the
 * two never differ (models page design, "Where results show").
 *
 * `running` names what is under way while a check runs (a step, or each model of a chat's check);
 * it is drawn last, with a spinner.
 */
export function ModelCheckList({
  steps,
  running,
  label = readoutCopy.stepsLabel,
}: {
  steps: ReadonlyArray<StepResult>;
  running?: string | ReadonlyArray<string> | null;
  label?: string;
}) {
  const underWay = typeof running === 'string' ? [running] : (running ?? []);
  if (steps.length === 0 && underWay.length === 0) return null;
  return (
    <ul className="br-model-check" aria-label={label} data-testid="model-check-list">
      {steps.map((step, index) => (
        <li
          key={`${step.name}-${index}`}
          className="br-model-check__step"
          data-outcome={step.outcome}
          data-testid="model-check-step"
        >
          <OutcomeGlyph outcome={step.outcome} />
          <span className="br-model-check__text">
            <span className="br-model-check__name">
              {step.name}
              <span className="sr-only">{`, ${OUTCOME_WORDS[step.outcome]}`}</span>
            </span>
            <span className="br-model-check__sentence">{step.sentence}</span>
          </span>
        </li>
      ))}
      {underWay.map((name, index) => (
        <li
          key={`${name}-${index}`}
          className="br-model-check__step"
          data-outcome="running"
          data-testid="model-check-step"
        >
          <Spinner size={14} className="br-model-check__glyph" />
          <span className="br-model-check__text">
            <span className="br-model-check__name">{name}</span>
          </span>
        </li>
      ))}
    </ul>
  );
}
