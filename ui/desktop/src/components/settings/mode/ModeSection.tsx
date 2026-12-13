import {
  createContext,
  useContext,
  type ReactNode,
  useEffect,
  useState,
  useRef,
  useCallback,
} from 'react';
import { useConfig } from '../../ConfigContext';
import { Button } from '../../ui/button';
import { SettingRow } from '../../ui/setting-row';
import PermissionRulesModal from '../permission/PermissionRulesModal';
import { SETTINGS_SECTION_IDS } from '../settingsSections';
import { approvalsCopy } from '../chat/copy';
import { recall, useLastKnown } from '../lastKnown';
import { useSettingRevision } from '../../../settings/useSettingValue';
import { ApprovalModeSelect } from './ApprovalModeSelect';
import { MaxTurnsRow } from './ConversationLimitsDropdown';
import {
  APPROVAL_MODE_KEY,
  DEFAULT_MODE,
  MAX_TURNS_KEY,
  approvalModeFromConfig,
  maxTurnsFromConfig,
} from './storedSettings';

/** The modes whose approvals the per-tool permissions shape. */
const MODES_WITH_TOOL_PERMISSIONS = new Set(['approve', 'smart_approve']);

// Settings tabs unmount. Keep writes ordered across visits so a late finite write cannot
// replace Unlimited, and a new visit reads only after the previous visit's saves have landed.
let pendingMaxTurnsSave = Promise.resolve();
let pendingMaxTurnsSaveCount = 0;

function useModeSettings() {
  // `undefined` until the daemon has answered, and only the first time this window asks: each
  // visit then starts from what the last answer was and replaces it when the new one lands (V4-R7-2).
  // The select stays blank and disabled while nothing is known: showing "Autonomous" first and
  // correcting it a moment later told a person who chose Manual that nothing would ask them,
  // which is the one setting that must never read wrong. A remembered answer is not that guess.
  const [currentMode, setCurrentMode] = useLastKnown<string>('approvalMode');
  // `undefined` until a read has answered; `null` once it has and nothing is saved, so the field
  // shows the agent's default rather than a number it does not use. The field is blank and
  // disabled until it is known, not typed into (or read) as the default for the moment before
  // the answer.
  const [maxTurns, setMaxTurns] = useLastKnown<number | null>('maxTurns');
  // An earlier visit can still be changing the cached answer. Let those saves and the fresh
  // read finish before accepting a draft that their answers would otherwise replace.
  const [maxTurnsReady, setMaxTurnsReady] = useState(() => pendingMaxTurnsSaveCount === 0);
  const currentRead = useRef(0);
  const [modeError, setModeError] = useState<string>();
  const [savingMode, setSavingMode] = useState(false);
  const { read, upsert } = useConfig();

  const handleModeChange = async (newMode: string) => {
    currentRead.current += 1;
    setSavingMode(true);
    setModeError(undefined);
    try {
      await upsert(APPROVAL_MODE_KEY, newMode, false);
      currentRead.current += 1;
      setCurrentMode(newMode);
    } catch (error) {
      setModeError(error instanceof Error ? error.message : 'Could not save the approval mode.');
    } finally {
      setSavingMode(false);
    }
  };

  const fetchCurrentMode = useCallback(async () => {
    const request = ++currentRead.current;
    try {
      const stored = approvalModeFromConfig(await read(APPROVAL_MODE_KEY, false));
      if (request === currentRead.current) setCurrentMode(stored);
    } catch (error) {
      if (request !== currentRead.current) return;
      console.error('Error fetching current mode:', error);
      // A failed read keeps what the last one said, and with none the daemon's default.
      if (recall('approvalMode') === undefined) setCurrentMode(DEFAULT_MODE);
    }
  }, [read, setCurrentMode]);

  const fetchMaxTurns = useCallback(async () => {
    try {
      while (true) {
        const pending = pendingMaxTurnsSave;
        await pending;
        const stored = maxTurnsFromConfig(await read(MAX_TURNS_KEY, false));
        if (pending === pendingMaxTurnsSave) {
          setMaxTurns(stored);
          break;
        }
      }
    } catch (error) {
      console.error('Error fetching max turns:', error);
      // Queued writes may have refreshed the cache since this visit mounted.
      setMaxTurns(recall<number | null>('maxTurns') ?? null);
    } finally {
      setMaxTurnsReady(true);
    }
  }, [read, setMaxTurns]);

  const handleMaxTurnsChange = (value: number) => {
    pendingMaxTurnsSaveCount += 1;
    const saved = pendingMaxTurnsSave.then(async () => {
      await upsert(MAX_TURNS_KEY, value, false);
      setMaxTurns(value);
    });
    pendingMaxTurnsSave = saved
      .catch((error) => {
        console.error('Error updating max turns:', error);
      })
      .finally(() => {
        pendingMaxTurnsSaveCount -= 1;
      });
    return saved;
  };

  // A chat or a hand edit can change either while this tab is open; the row reads it again.
  const modeRevision = useSettingRevision('approvals.mode');
  const maxTurnsRevision = useSettingRevision('approvals.max_turns');

  useEffect(() => {
    void fetchCurrentMode();
    return () => {
      currentRead.current += 1;
    };
  }, [fetchCurrentMode, modeRevision]);

  useEffect(() => {
    void fetchMaxTurns();
  }, [fetchMaxTurns, maxTurnsRevision]);

  return {
    currentMode,
    savingMode,
    modeError,
    handleModeChange,
    maxTurns,
    maxTurnsReady,
    handleMaxTurnsChange,
  };
}

const ModeContext = createContext<ReturnType<typeof useModeSettings> | null>(null);

export function ModeSettingsProvider({ children }: { children: ReactNode }) {
  const settings = useModeSettings();
  return <ModeContext.Provider value={settings}>{children}</ModeContext.Provider>;
}

export function ModeSection({ advanced = false }: { advanced?: boolean }) {
  const settings = useContext(ModeContext);
  const [permissionsOpen, setPermissionsOpen] = useState(false);
  if (!settings) {
    return (
      <ModeSettingsProvider>
        <ModeSection />
        <ModeSection advanced />
      </ModeSettingsProvider>
    );
  }
  const {
    currentMode,
    savingMode,
    modeError,
    handleModeChange,
    maxTurns,
    maxTurnsReady,
    handleMaxTurnsChange,
  } = settings;
  if (!advanced) {
    return (
      <div id={SETTINGS_SECTION_IDS.approvals}>
        <SettingRow
          data-setting-id="approvals.mode"
          label={approvalsCopy.mode}
          help={approvalsCopy.modeHelp}
          helpDisplay="inline"
          status={modeError && <span role="alert">{modeError}</span>}
        >
          <ApprovalModeSelect
            disabled={savingMode}
            value={currentMode ?? null}
            onValueChange={handleModeChange}
          />
        </SettingRow>
      </div>
    );
  }

  const permissionsApply =
    currentMode !== undefined && MODES_WITH_TOOL_PERMISSIONS.has(currentMode);

  return (
    <>
      <div id={SETTINGS_SECTION_IDS.maxTurns}>
        <MaxTurnsRow
          maxTurns={maxTurns ?? null}
          onMaxTurnsChange={handleMaxTurnsChange}
          loaded={maxTurnsReady && maxTurns !== undefined}
        />
      </div>
      <div id={SETTINGS_SECTION_IDS.toolPermissions}>
        <SettingRow
          data-setting-id="approvals.tool_permission"
          label={approvalsCopy.toolPermissions}
          help={approvalsCopy.toolPermissionsHelp}
        >
          <Button
            type="button"
            variant="link"
            size="sm"
            className="br-settings-edit"
            disabled={!permissionsApply || savingMode}
            aria-label={approvalsCopy.editToolPermissions}
            onClick={() => setPermissionsOpen(true)}
          >
            {approvalsCopy.edit}
          </Button>
        </SettingRow>
      </div>
      <PermissionRulesModal isOpen={permissionsOpen} onClose={() => setPermissionsOpen(false)} />
    </>
  );
}
