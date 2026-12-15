import * as React from 'react';

import { cn } from '../../utils';
import type { SettingId } from '../../settings/registry.generated';
import { InfoTip, plainTextOf, useInfoTipId } from './info-tip';

/**
 * SettingSection and SettingRow: the one settings recipe (spec 2.6), shared by every Settings
 * workstream and by Crew-like rows elsewhere.
 *
 * ```tsx
 * <SettingSection title="General" help="…" action={<Button variant="ghost" shape="round" …/>}>
 *   <SettingRow label="Prevent sleep while running" help="The screen can still lock."
 *               status="Restart to apply" controlId="prevent-sleep">
 *     <Switch id="prevent-sleep" checked={…} onCheckedChange={…} />
 *   </SettingRow>
 * </SettingSection>
 * ```
 *
 * Row (`.biorouter-settings-row`, 40px minimum, padding 10px 12px, gap 12px):
 *   - left: a real `<label htmlFor={controlId}>` in `text-label`, truncated, then the InfoTip as
 *     the label's SIBLING (never inside it: a click on the glyph would toggle the control). Its
 *     words are `help`, or `helpCard` for the rare text that has to keep its paragraphs;
 *   - an optional `status` line under the label in `text-supporting` muted, for transient state
 *     only ("Restart to apply", "Up to date", "Managed by your organization");
 *   - an optional `value` in `text-secondary` muted before the control;
 *   - ONE control at the trailing edge, which the row gives `id`, `aria-labelledby` (the label)
 *     and `aria-describedby` (the help) unless the control already names itself.
 * A click on the row's empty space toggles a switch or checkbox control, the way a click on the
 * label does; clicks on the InfoTip, on its open tip and on any other interactive element are left
 * alone.
 *
 * Section: a `text-section` heading with an optional InfoTip and an optional action at its end,
 * then the rows in `.biorouter-settings-list`. No paragraph under the header: the explanation is
 * the InfoTip.
 */

export const settingLabelId = (controlId: string) => `${controlId}-label`;
export const settingStatusId = (controlId: string) => `${controlId}-status`;

const NO_ROW_TOGGLE_SELECTOR =
  'button, a[href], input, select, textarea, label, [role="switch"], [role="checkbox"], [role="radio"], [role="combobox"], [role="menuitem"], .br-info-tip, .br-info-tip-target, [data-row-no-toggle]';

export interface SettingRowProps {
  /** The row's name; it is also the control's accessible name. */
  label: React.ReactNode;
  /** Plain-text explanation (two sentences at most). */
  help?: string;
  /** Help in paragraphs, behind the same glyph (InfoTip's `card`). In place of `help`. */
  helpCard?: React.ReactNode;
  /** Defaults to an InfoTip. Inline and screen reader-only help still describe the control. */
  helpDisplay?: 'tip' | 'inline' | 'hidden';
  /** A muted current value shown before the control (`mono` for versions and IDs only). */
  value?: React.ReactNode;
  /** Draw `value` in the mono face: versions and IDs only. */
  valueMono?: boolean;
  /** A transient state line under the label ("Restart to apply"). */
  status?: React.ReactNode;
  /** The control's id. Generated (and given to the control) when omitted. */
  controlId?: string;
  /** The one control, at the trailing edge. */
  children?: React.ReactNode;
  disabled?: boolean;
  className?: string;
  'data-testid'?: string;
  /**
   * The settings registry id the row's control changes (`settings/registry.generated.ts`). Every
   * control in Settings sits inside an element carrying this or `data-setting-exempt`, which
   * `settingsRegistryCensus.test.tsx` checks.
   */
  'data-setting-id'?: SettingId;
  /** Why the row's control is not a registry setting: an action, a list, a picker owned elsewhere. */
  'data-setting-exempt'?: string;
}

function mergeIds(...ids: Array<string | undefined | null | false>): string | undefined {
  const joined = ids.filter(Boolean).join(' ').trim();
  return joined.length > 0 ? joined : undefined;
}

export function SettingRow({
  label,
  help,
  helpCard,
  helpDisplay = 'tip',
  value,
  valueMono = false,
  status,
  controlId: controlIdProp,
  children,
  disabled,
  className,
  'data-testid': testId,
  'data-setting-id': settingId,
  'data-setting-exempt': settingExempt,
}: SettingRowProps) {
  const generatedId = React.useId();
  const controlId = controlIdProp ?? `setting-${generatedId.replace(/[^a-zA-Z0-9_-]/g, '')}`;
  const helpId = useInfoTipId();
  const labelId = settingLabelId(controlId);
  const statusId = settingStatusId(controlId);
  // A node label names its InfoTip by the words it shows (V3-R3-3), never by an id.
  const labelText = plainTextOf(label) || undefined;

  // One element is enhanced; anything else (a fragment, several nodes) renders as given.
  const control = React.isValidElement<Record<string, unknown>>(children) ? children : null;
  const controlProps = (control ? control.props : {}) as Record<string, unknown>;
  const describedBy = mergeIds(
    controlProps['aria-describedby'] as string | undefined,
    help || helpCard ? helpId : undefined,
    status ? statusId : undefined
  );
  const enhancedControl = control
    ? React.cloneElement(control, {
        id: (controlProps.id as string | undefined) ?? controlId,
        'aria-labelledby':
          controlProps['aria-labelledby'] ??
          (controlProps['aria-label'] === undefined ? labelId : undefined),
        'aria-describedby': describedBy,
        // A disabled row disables its control, so the control draws its own disabled look and the
        // row only dims what it says (main.css `.br-setting-row[data-disabled]`).
        ...(disabled ? { disabled: controlProps.disabled ?? true } : {}),
      })
    : (children ?? null);

  const rowRef = React.useRef<HTMLDivElement>(null);
  const onRowClick = (event: React.MouseEvent<HTMLDivElement>) => {
    if (disabled) return;
    const target = event.target as Element | null;
    if (!target || target.closest(NO_ROW_TOGGLE_SELECTOR)) return;
    const row = rowRef.current;
    // React carries a click in the row's open tip here too, though the tip is portaled out of it:
    // a press on the words to keep them must not flip the switch they explain.
    if (!row?.contains(target)) return;
    const toggle = row.ownerDocument.getElementById(controlId);
    if (!toggle || !row.contains(toggle)) return;
    const isToggle =
      toggle.getAttribute('role') === 'switch' ||
      toggle.getAttribute('role') === 'checkbox' ||
      (toggle instanceof HTMLInputElement && toggle.type === 'checkbox');
    if (!isToggle) return;
    if (toggle.hasAttribute('disabled') || toggle.getAttribute('aria-disabled') === 'true') return;
    toggle.click();
  };

  return (
    <div
      ref={rowRef}
      className={cn('biorouter-settings-row br-setting-row', className)}
      data-slot="setting-row"
      data-disabled={disabled ? 'true' : undefined}
      data-testid={testId}
      data-setting-id={settingId}
      data-setting-exempt={settingExempt}
      onClick={onRowClick}
    >
      <div className="br-setting-row-text">
        <div className="br-setting-row-head">
          <label
            id={labelId}
            htmlFor={controlId}
            className="br-setting-row-label text-label text-text-default"
          >
            {label}
          </label>
          {helpCard || (help && helpDisplay === 'tip') ? (
            <InfoTip label={labelText ?? 'this setting'} help={help} card={helpCard} id={helpId} />
          ) : null}
        </div>
        {help && !helpCard && helpDisplay !== 'tip' && (
          <span id={helpId} className={helpDisplay === 'inline' ? 'br-setting-help' : 'sr-only'}>
            {help}
          </span>
        )}
        {status ? (
          <span id={statusId} className="br-setting-row-status text-supporting text-text-muted">
            {status}
          </span>
        ) : null}
      </div>
      {value !== undefined && value !== null ? (
        <span
          className={cn(
            'br-setting-row-value text-secondary text-text-muted',
            valueMono && 'font-mono'
          )}
        >
          {value}
        </span>
      ) : null}
      {enhancedControl ? <div className="br-setting-row-control">{enhancedControl}</div> : null}
    </div>
  );
}

export interface SettingSectionProps {
  /** The section heading. */
  title: React.ReactNode;
  /** Plain-text explanation behind an InfoTip beside the label. */
  help?: string;
  /** One optional action at the header's end (a ghost round button, a link). */
  action?: React.ReactNode;
  /** The section's id; deep links scroll to it. The heading is `${id}-title`. */
  id?: string;
  children?: React.ReactNode;
  className?: string;
  'data-testid'?: string;
  /**
   * A registry id for the control in the header (`action`), as on `SettingRow`. It is drawn on
   * the header alone, so it never covers the rows below it.
   */
  'data-setting-id'?: SettingId;
  /** Why the header's `action` is not a registry setting, as on `SettingRow`. */
  'data-setting-exempt'?: string;
}

export function SettingSection({
  title,
  help,
  action,
  id,
  children,
  className,
  'data-testid': testId,
  'data-setting-id': settingId,
  'data-setting-exempt': settingExempt,
}: SettingSectionProps) {
  const generatedId = React.useId();
  const titleId = `${id ?? `section-${generatedId.replace(/[^a-zA-Z0-9_-]/g, '')}`}-title`;
  const titleText = plainTextOf(title) || undefined;
  return (
    <section
      id={id}
      aria-labelledby={titleId}
      className={cn('biorouter-settings-section br-setting-section', className)}
      data-slot="setting-section"
      data-testid={testId}
    >
      <div
        className="biorouter-settings-section-header br-setting-section-header"
        data-setting-id={settingId}
        data-setting-exempt={settingExempt}
      >
        <h2 id={titleId} className="br-setting-section-title text-section text-text-default">
          {title}
        </h2>
        {help ? <InfoTip label={titleText ?? 'this section'} help={help} /> : null}
        {action ? <div className="br-setting-section-action">{action}</div> : null}
      </div>
      <div className="biorouter-settings-list">{children}</div>
    </section>
  );
}
