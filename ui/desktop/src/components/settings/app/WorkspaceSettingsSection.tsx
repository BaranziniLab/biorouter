import { useCallback, useEffect, useRef, useState } from 'react';
import { useLastKnown } from '../lastKnown';
import { useSettingRevision } from '../../../settings/useSettingValue';
import { SettingRow } from '../../ui/setting-row';
import { useConfig } from '../../ConfigContext';
import { SettingSelect } from '../SettingSelect';
import { SETTINGS_SECTION_IDS } from '../settingsSections';

export const ANNOUNCE_ONLY_KEY = 'WORKSPACE_ANNOUNCE_ONLY';
export const OPEN_SUBAGENT_TABS_KEY = 'BIOROUTER_WORKSPACE_OPEN_SUBAGENT_TABS';

const choices = [
  { value: 'always', label: 'Always' },
  { value: 'background', label: 'Not for subagents' },
  { value: 'never', label: 'Never' },
] as const;
type Choice = (typeof choices)[number]['value'];

// A remount during the two-key transition must wait for both writes before reading.
let pending: Promise<void> | undefined;

export function AutomaticTabsRow() {
  const { upsert, read } = useConfig();
  const [announceOnly, setAnnounceOnly] = useLastKnown<boolean>('announceOnly');
  const [openTabs, setOpenTabs] = useLastKnown<boolean>('openSubagentTabs');
  const [saving, setSaving] = useState(() => !!pending);
  const [error, setError] = useState<string>();
  const [readFailed, setReadFailed] = useState(false);
  const generation = useRef(0);
  const revision = useSettingRevision(['general.never_open_tabs', 'general.open_subagent_tabs']);

  const readPair = useCallback(async () => {
    const request = ++generation.current;
    if (pending) await pending;
    if (request !== generation.current) return;
    try {
      const [never, subagents] = await Promise.all([
        read(ANNOUNCE_ONLY_KEY, false),
        read(OPEN_SUBAGENT_TABS_KEY, false),
      ]);
      if (request !== generation.current) return;
      setAnnounceOnly(never === true);
      setOpenTabs(subagents === true);
      setReadFailed(false);
    } catch {
      if (request === generation.current) setReadFailed(true);
    } finally {
      if (request === generation.current) setSaving(false);
    }
  }, [read, setAnnounceOnly, setOpenTabs]);

  useEffect(() => {
    void readPair();
    return () => {
      generation.current += 1;
    };
  }, [readPair, revision]);

  const value =
    announceOnly === undefined || openTabs === undefined
      ? null
      : announceOnly
        ? 'never'
        : openTabs
          ? 'always'
          : 'background';

  const choose = (next: Choice) => {
    if (pending || value === null || next === value) return;
    generation.current += 1;
    setSaving(true);
    setError(undefined);
    let partial = false;
    const save = async () => {
      if (next === 'never') {
        await upsert(ANNOUNCE_ONLY_KEY, true, false);
        setAnnounceOnly(true);
        return;
      }
      // Never overrides even explicit placement. Restore the preference before lifting it.
      const subagents = next === 'always';
      if (subagents !== openTabs) {
        await upsert(OPEN_SUBAGENT_TABS_KEY, subagents, false);
        setOpenTabs(subagents);
        partial = true;
      }
      if (announceOnly) {
        await upsert(ANNOUNCE_ONLY_KEY, false, false);
        setAnnounceOnly(false);
      }
    };
    pending = save().then(
      () => {
        pending = undefined;
        setSaving(false);
      },
      () => {
        pending = undefined;
        setError(
          partial
            ? 'The subagent preference was saved, but Never could not be turned off.'
            : 'Could not save how tabs open.'
        );
        void readPair();
      }
    );
  };

  return (
    <div id={SETTINGS_SECTION_IDS.automaticTabs} data-setting-id="general.open_subagent_tabs">
      <SettingRow
        data-setting-id="general.never_open_tabs"
        label="Open tabs automatically"
        help="Subagents can run in the background unless a tab is explicitly requested. Never sends a notification instead, even for requested tabs."
        status={
          error || readFailed ? (
            <span role="alert">
              {error}{' '}
              {readFailed && (
                <>
                  Could not read tab preferences.{' '}
                  <button type="button" className="underline" onClick={() => void readPair()}>
                    Try again
                  </button>
                </>
              )}
            </span>
          ) : undefined
        }
      >
        <SettingSelect
          options={choices}
          value={value}
          disabled={saving || readFailed}
          onValueChange={choose}
          data-testid="automatic-tabs-trigger"
          triggerClassName="w-64"
        />
      </SettingRow>
    </div>
  );
}
