/**
 * The data a settings tool row draws its buttons from (agent-settings S5): the user-audience
 * content item the settings host attaches to its own result, never text the model wrote. No
 * provider format sends that item to a model. Undo posts the change id it carries to
 * `POST /sessions/{session}/settings/changes/{change}/undo`, which checks that the journal holds
 * the change and that this chat made it, so an item forged in another tool's output draws
 * nothing here (only the settings tools' rows read it) and, were it drawn, would post a change
 * id that fails that check. A `settings__read` row offers only Open in Settings, for a setting
 * only the person changes; it never offers Undo.
 */
import { settingsPageRedirect, resolveSettingsDeepLink } from '../settingsSections';

/** The key the item's JSON is under (`TOOL_ROW_ITEM` in `settings_extension.rs`). */
export const SETTINGS_TOOL_ROW_ITEM = 'settings_row';

/** The tools whose rows read the item. */
export const SETTINGS_CHANGE_TOOL = 'settings__change';
export const SETTINGS_READ_TOOL = 'settings__read';

function isSettingsTool(toolName: string): boolean {
  return toolName === SETTINGS_CHANGE_TOOL || toolName === SETTINGS_READ_TOOL;
}

/** One change that applied. */
export type SettingsRowChange = {
  changeId: string;
  id: string;
  label: string;
  before: string;
  after: string;
  /** A `resolveSettingsDeepLink` key, when Settings shows the setting. */
  section: string | null;
};

/** A Settings section the call named. */
export type SettingsRowSection = { label: string; section: string };

export type SettingsToolRow = {
  changes: SettingsRowChange[];
  sections: SettingsRowSection[];
};

const CHANGE_ID = /^c[0-9a-f]{32}$/;

/**
 * Whether `section` is a key Open in Settings can land on: one Settings resolves, or one the
 * Settings route sends on to the Models page. The keys are the registry's `ui.section` values,
 * camelCase among them (`appDangerZone`, `defaultModel`); a pattern of lowercase letters dropped
 * those, and the row drew no button (preview 5).
 */
export function isSettingsRowSection(section: string): boolean {
  return resolveSettingsDeepLink(section) !== null || settingsPageRedirect(section) !== null;
}

function recordOf(value: unknown): Record<string, unknown> | null {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

/** Text no longer than a row can hold. */
function bounded(value: unknown, limit = 200): string | null {
  return typeof value === 'string' ? value.slice(0, limit) : null;
}

/** Whether a content item is for the person alone: its audience is exactly `user`. */
function isForThePersonOnly(content: unknown): boolean {
  const audience = recordOf(recordOf(content)?.annotations)?.audience;
  return Array.isArray(audience) && audience.length === 1 && audience[0] === 'user';
}

/** The item's parsed row, or null when `content` is not the settings tool row's item. */
export function settingsRowOf(content: unknown): SettingsToolRow | null {
  const record = recordOf(content);
  if (!record || typeof record.text !== 'string' || !isForThePersonOnly(content)) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(record.text);
  } catch {
    return null;
  }
  const row = recordOf(recordOf(parsed)?.[SETTINGS_TOOL_ROW_ITEM]);
  if (!row) return null;
  const changes: SettingsRowChange[] = [];
  for (const raw of Array.isArray(row.changes) ? row.changes : []) {
    const change = recordOf(raw);
    const changeId = bounded(change?.changeId, 80);
    const id = bounded(change?.id);
    const label = bounded(change?.label);
    if (!change || !changeId || !CHANGE_ID.test(changeId) || !id || !label) continue;
    const section = bounded(change.section, 64);
    changes.push({
      changeId,
      id,
      label,
      before: bounded(change.before) ?? '',
      after: bounded(change.after) ?? '',
      section: section && isSettingsRowSection(section) ? section : null,
    });
  }
  const sections: SettingsRowSection[] = [];
  for (const raw of Array.isArray(row.sections) ? row.sections : []) {
    const entry = recordOf(raw);
    const section = bounded(entry?.section, 64);
    const label = bounded(entry?.label);
    if (section && label && isSettingsRowSection(section)) sections.push({ label, section });
  }
  return { changes, sections };
}

/**
 * Whether `content` is a settings tool row's item, which the row's body leaves out (its buttons
 * say what it holds). Another tool's result is drawn as it is.
 */
export function isSettingsRowItem(toolName: string, content: unknown): boolean {
  return isSettingsTool(toolName) && settingsRowOf(content) !== null;
}

/**
 * The row a settings call's results carry, or null. A read changes nothing, so a read's row
 * keeps only its sections: it can offer Open in Settings, never Undo.
 */
export function settingsToolRowFrom(
  toolName: string,
  results: readonly unknown[]
): SettingsToolRow | null {
  if (!isSettingsTool(toolName)) return null;
  for (const content of results) {
    const parsed = settingsRowOf(content);
    const row =
      parsed && toolName === SETTINGS_READ_TOOL
        ? { changes: [], sections: parsed.sections }
        : parsed;
    if (row && (row.changes.length > 0 || row.sections.length > 0)) return row;
  }
  return null;
}

/** The section Open in Settings lands on: the first the call named. */
export function settingsRowSection(row: SettingsToolRow): string | null {
  return row.sections[0]?.section ?? row.changes.find((change) => change.section)?.section ?? null;
}

/** The route Open in Settings follows. */
export function settingsSectionHash(section: string): string {
  return `#/settings?section=${encodeURIComponent(section)}`;
}
