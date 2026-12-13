import { SettingSelect } from '../SettingSelect';
import { DEFAULT_MODE } from './storedSettings';
import { approvalsCopy } from '../chat/copy';

export interface ApprovalModeSelectProps {
  /** The stored `BIOROUTER_MODE` key, or `null` until it has been read. */
  value: string | null;
  onValueChange: (mode: string) => void;
  /** From `SettingRow`: the row label's id, so the trigger is named by it. */
  'aria-labelledby'?: string;
  'aria-describedby'?: string;
  id?: string;
  disabled?: boolean;
}

const OPTIONS = ['smart_approve', 'auto', 'approve', 'chat']
  .map((key) => approvalsCopy.modes.find((mode) => mode.key === key)!)
  .map((mode) => ({
    value: mode.key as string,
    label: mode.label,
    description: mode.description,
    testId: `approval-mode-${mode.key}`,
  }));

/**
 * Settings > Chat > Approvals > Approval mode: the one settings select (spec §3.13, principle
 * 5: four options that each need a line of explanation). Each item carries its one-line
 * description, so the page needs none. An unknown stored key falls back to the daemon default.
 */
export function ApprovalModeSelect({
  value,
  disabled,
  onValueChange,
  'aria-labelledby': ariaLabelledBy,
  'aria-describedby': ariaDescribedBy,
}: ApprovalModeSelectProps) {
  return (
    <SettingSelect
      options={OPTIONS}
      value={
        value === null || OPTIONS.some((option) => option.value === value) ? value : DEFAULT_MODE
      }
      disabled={disabled}
      onValueChange={onValueChange}
      aria-labelledby={ariaLabelledBy}
      aria-describedby={ariaDescribedBy}
      aria-label={approvalsCopy.mode}
      // A fixed width, so the trigger does not resize as the value changes.
      triggerClassName="w-64"
      contentClassName="w-72"
      data-testid="approval-mode-trigger"
    />
  );
}
