import { useState } from 'react';
import type { ModelRow, TargetProgress } from '../../api';
import { Button } from '../ui/button';
import { SettingSection } from '../ui/setting-row';
import { DecisionModelInstall } from '../decisions/DecisionModelInstall';
import { MODELS_PAGE_SECTIONS } from '../settings/settingsSections';
import { CheckConfirm, ModelRowSlot, RowLine } from './ModelRowControls';
import { decisionModelsCopy } from './copy';
import './models.css';

export interface DecisionModelsSectionProps {
  /** The status rows whose target is a decision model, in the daemon's order. */
  rows: readonly ModelRow[];
  progressFor: (row: ModelRow) => TargetProgress | undefined;
  onCheck: (row: ModelRow) => void;
  /** The row whose Check is waiting on its inline confirm, if any. */
  confirming: string | null;
  onConfirm: (row: ModelRow) => void;
  onCancelConfirm: () => void;
  /** An install ended: the page reads its rows again. */
  onInstalled: () => void;
}

/**
 * The Models page's **Decision models** section: one row per installed decision model (its name,
 * the address its key goes to, its status chip and Check) and **Install…**, which opens the
 * install panel the model picker and the Monitors dialog use (`DecisionModelInstall`). Which
 * decision models a chat counts is chosen in that chat's Monitors dialog, because they count
 * toward the chat's tier (DR-33); the section says so and offers no switch.
 */
export default function DecisionModelsSection({
  rows,
  progressFor,
  onCheck,
  confirming,
  onConfirm,
  onCancelConfirm,
  onInstalled,
}: DecisionModelsSectionProps) {
  const [installing, setInstalling] = useState(false);

  return (
    <SettingSection
      id={MODELS_PAGE_SECTIONS.decisionModels}
      title={decisionModelsCopy.section}
      help={decisionModelsCopy.help}
      data-testid="models-decision-models"
      data-setting-id="elsewhere.decision_model"
      action={
        <Button
          type="button"
          size="sm"
          variant="ghost"
          aria-expanded={installing}
          aria-label={decisionModelsCopy.installName}
          onClick={() => setInstalling((open) => !open)}
          data-testid="models-decision-install"
        >
          {decisionModelsCopy.install}
        </Button>
      }
    >
      {installing ? (
        <div className="br-models-decision-install" data-testid="models-decision-install-panel">
          <DecisionModelInstall onInstalled={onInstalled} />
        </div>
      ) : null}
      {rows.length === 0 ? (
        <p className="br-models-empty">{decisionModelsCopy.empty}</p>
      ) : (
        <ul className="br-models-rows" aria-label={decisionModelsCopy.section}>
          {rows.map((row) => (
            <li
              key={row.id}
              className="biorouter-list-row br-models-row"
              data-testid={`model-row-${row.id}`}
            >
              <div className="br-models-row__main">
                <div className="br-models-row__identity">
                  <span className="br-models-row__name">{row.display_name}</span>
                  <RowLine row={row} showTier />
                </div>
                <ModelRowSlot
                  row={row}
                  progress={progressFor(row)}
                  onCheck={onCheck}
                  confirming={confirming === row.id}
                />
              </div>
              {confirming === row.id ? (
                <CheckConfirm
                  row={row}
                  onConfirm={() => onConfirm(row)}
                  onCancel={onCancelConfirm}
                />
              ) : null}
            </li>
          ))}
        </ul>
      )}
      <p className="br-models-footnote">{decisionModelsCopy.monitorsLine}</p>
    </SettingSection>
  );
}
