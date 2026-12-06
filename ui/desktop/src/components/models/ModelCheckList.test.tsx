import { render, screen, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import type { StepResult } from '../../api';
import { ModelCheckList, OUTCOME_WORDS } from './ModelCheckList';

/**
 * The one list of a check's steps, drawn by a Models page row's readout card and by the chat's
 * check tool row, so the two never differ (models page design, "Where results show").
 */
const STEPS: StepResult[] = [
  { name: 'Key', outcome: 'passed', sentence: 'The key was accepted.', elapsed_ms: 80 },
  { name: 'Reply', outcome: 'warning', sentence: 'It answered slowly.', elapsed_ms: 4000 },
  { name: 'Tool call', outcome: 'failed', sentence: 'It did not call the tool.', elapsed_ms: 900 },
  { name: 'Streaming', outcome: 'skipped', sentence: 'Skipped after a failure.', elapsed_ms: 0 },
];

describe('ModelCheckList', () => {
  it('draws each step with its outcome, its name and its one line, outcome words for a reader', () => {
    render(<ModelCheckList steps={STEPS} />);
    const items = screen.getAllByTestId('model-check-step');
    expect(items).toHaveLength(4);
    STEPS.forEach((step, index) => {
      expect(items[index]).toHaveAttribute('data-outcome', step.outcome);
      expect(items[index]).toHaveTextContent(step.name);
      expect(items[index]).toHaveTextContent(step.sentence);
      expect(within(items[index]).getByText(`, ${OUTCOME_WORDS[step.outcome]}`)).toHaveClass(
        'sr-only'
      );
    });
  });

  it('names the step under way last, while a check runs', () => {
    render(<ModelCheckList steps={STEPS.slice(0, 1)} running="Checking: Reply" />);
    const items = screen.getAllByTestId('model-check-step');
    expect(items).toHaveLength(2);
    expect(items[1]).toHaveAttribute('data-outcome', 'running');
    expect(items[1]).toHaveTextContent('Checking: Reply');
  });

  it('draws nothing with no steps and nothing running', () => {
    const { container } = render(<ModelCheckList steps={[]} />);
    expect(container).toBeEmptyDOMElement();
  });

  it('draws a failure in ink, never a red class', () => {
    render(<ModelCheckList steps={STEPS} />);
    const failed = screen.getAllByTestId('model-check-step')[2];
    expect(failed.innerHTML).not.toMatch(/danger|red-|critical/);
  });
});
