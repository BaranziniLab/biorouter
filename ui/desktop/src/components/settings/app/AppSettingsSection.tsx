import { useState, useEffect } from 'react';
import { ChevronDown } from '../../icons/app-icons';
import { useServeUpdate } from '../../serveUpdate/useServeUpdate';
import { ModeSection, ModeSettingsProvider } from '../mode/ModeSection';
import { SpellcheckRow } from '../chat/SpellcheckToggle';
import { OpenLinksInRow } from '../chat/OpenLinksInRow';
import { ProjectHintsRow } from '../chat/BioRouterHintsSection';
import ChatSettingsSection from '../chat/ChatSettingsSection';
import ConfigSettings from '../config/ConfigSettings';
import PrivacyPanel from '../privacy/PrivacyPanel';
import { Switch } from '../../ui/switch';
import { StoredSwitch } from '../StoredSwitch';
import { recall, useLastKnown, type LastKnownKey } from '../lastKnown';
import { Button } from '../../ui/button';
import { SettingRow, SettingSection } from '../../ui/setting-row';
import UpdateSection from './UpdateSection';
import { isBrowserSurface } from '../../../utils/surface';
import UsageSection from '../usage/UsageSection';
import ResetPanel from './ResetPanel';
import FontSizeSelector from './FontSizeSelector';
import { AutomaticTabsRow } from './WorkspaceSettingsSection';
import { CONFIGURATION_ENABLED, COST_TRACKING_ENABLED, UPDATES_ENABLED } from '../../../updates';
import ThemeSelector from '../../BioRouterSidebar/ThemeSelector';
import ThemeFamilySelector from '../../BioRouterSidebar/ThemeFamilySelector';
import { isAdvancedSection, SETTINGS_SECTION_IDS } from '../settingsSections';
import { useTransientFlag } from '../../../hooks/useTransientFlag';
import { aboutCopy, appearanceCopy, generalCopy } from './copy';
import { shortcutsCopy } from '../../shortcuts/copy';
import FeedbackLinks from './FeedbackLinks';
import ExternalBackendSection from './ExternalBackendSection';
import BrowserSettingsSection from './BrowserSettingsSection';
import { setDockIcon, setMenuBarIcon, type MenuBarDockState } from '../../../settings/menuBarDock';
import { useSettingRevision } from '../../../settings/useSettingValue';
import { noteWindowSettingChanged } from '../../../settings/windowSettingChanged';
import { askCommandSlot } from '../../../shortcuts/commandSlots';

const MAIN_ROWS = ['general.menu_bar_icon', 'general.dock_icon', 'general.prevent_sleep'] as const;

/** Whether costs are shown; on unless the person turned them off (and on when storage is closed). */
function readShowPricing(): boolean {
  try {
    return localStorage.getItem('show_pricing') !== 'false';
  } catch {
    return true;
  }
}

const ADVANCED_STORAGE_KEY = 'biorouter:settings-advanced';
const ICON_STORAGE_KEY = 'biorouter:settings-kept-icon';

function readViewState(key: string) {
  try {
    return sessionStorage.getItem(key);
  } catch {
    return null;
  }
}

function writeViewState(key: string, value: string | null) {
  try {
    if (value === null) sessionStorage.removeItem(key);
    else sessionStorage.setItem(key, value);
  } catch {
    // The disclosure and notice still work in windows without storage.
  }
}

function InstalledVersion({ pinned }: { pinned: unknown }) {
  const { view } = useServeUpdate();
  const version = isBrowserSurface()
    ? (view.status?.current ?? view.status?.version)
    : pinned || window.electron?.getVersion?.();
  return version ? <p className="br-settings-version">Biorouter {String(version)}</p> : null;
}

export default function AppSettingsSection({ sectionId }: { sectionId?: string }) {
  const [expanded, setExpanded] = useState(
    () => isAdvancedSection(sectionId) || readViewState(ADVANCED_STORAGE_KEY) === 'open'
  );
  const [kept, setKept] = useState(() => readViewState(ICON_STORAGE_KEY));
  const desktop = !isBrowserSurface();
  const [savingIcons, setSavingIcons] = useState(false);
  const [iconError, setIconError] = useState<string>();
  useEffect(() => {
    if (isAdvancedSection(sectionId)) setExpanded(true);
  }, [sectionId]);
  const toggleAdvanced = () => {
    setExpanded(!expanded);
    writeViewState(ADVANCED_STORAGE_KEY, expanded ? null : 'open');
  };
  // `undefined` until the main process has answered, and only the first time this window asks:
  // each visit starts from the last answer and replaces it when the new one lands (V4-R7-2).
  // These three switches hold their place unpainted until one is known (`StoredSwitch`): a
  // placeholder `true` flashed the coral ON track on every open for a person who had turned the
  // setting off (vision V4-01), and starting each visit unread painted the column of switches in
  // two steps. A remembered answer is not that placeholder.
  const [menuBarIconEnabled, setMenuBarIconEnabled] = useLastKnown<boolean>('menuBarIcon');
  const [dockIconEnabled, setDockIconEnabled] = useLastKnown<boolean>('dockIcon');
  const [wakelockEnabled, setWakelockEnabled] = useLastKnown<boolean>('wakelock');
  // Known on the first render: the platform is synchronous, and a row that appears one frame
  // later (Show in Dock) shifts every row below it.
  const [isMacOS] = useState(() => window.electron.platform === 'darwin');
  // The dock switch is held down for a second while the OS applies the change.
  const [isDockSwitchDisabled, disableDockSwitch] = useTransientFlag(1000);
  // Read before the first paint, so Usage does not appear and vanish for a person who hid it.
  const [showPricing, setShowPricing] = useState(readShowPricing);
  const [usageVersion, setUsageVersion] = useState(0);

  const pinnedVersion = window.appConfig.get('BIOROUTER_VERSION');
  // A `biorouter serve` page pins the placeholder "Headless" here, yet its daemon
  // reports its own version and updates itself (SD-19), so it shows the updater.
  const shouldShowUpdates = !pinnedVersion || isBrowserSurface();

  // A chat's change, applied by this window (`settings/appliers.ts`), re-reads the rows in place.
  const mainRevision = useSettingRevision(MAIN_ROWS);
  const costsRevision = useSettingRevision('display.show_costs');
  useEffect(() => {
    if (costsRevision > 0) setShowPricing(readShowPricing());
  }, [costsRevision]);
  // Another window's change reaches this one as a `storage` event naming the key (or none, when
  // storage was cleared).
  useEffect(() => {
    const onStorage = (event: StorageEvent) => {
      if (event.key === null || event.key === 'show_pricing') setShowPricing(readShowPricing());
    };
    window.addEventListener('storage', onStorage);
    return () => window.removeEventListener('storage', onStorage);
  }, []);

  useEffect(() => {
    if (!desktop) return;
    // A state that cannot be read leaves the setting at what the last read said and, with none, at
    // its default, which is on for all three, rather than a switch that never appears.
    const read = (
      key: LastKnownKey,
      ask: () => Promise<boolean>,
      set: (enabled: boolean) => void
    ) => {
      ask().then(set, () => {
        if (recall(key) === undefined) set(true);
      });
    };
    read('menuBarIcon', () => window.electron.getMenuBarIconState(), setMenuBarIconEnabled);
    read('wakelock', () => window.electron.getWakelockState(), setWakelockEnabled);
    if (isMacOS) read('dockIcon', () => window.electron.getDockIconState(), setDockIconEnabled);
  }, [
    desktop,
    isMacOS,
    setMenuBarIconEnabled,
    setWakelockEnabled,
    setDockIconEnabled,
    mainRevision,
  ]);

  // At least one of the two must stay on, or the app has no visible handle (`menuBarDock.ts`,
  // which a chat's change goes through too).
  const showMenuBarDock = (next: MenuBarDockState, changed: 'dock' | 'menuBar') => {
    const restored =
      changed === 'dock' && menuBarIconEnabled === false && next.menuBar
        ? 'menuBar'
        : changed === 'menuBar' && dockIconEnabled === false && next.dock
          ? 'dock'
          : null;
    setKept(restored);
    writeViewState(ICON_STORAGE_KEY, restored);
    if (next.menuBar !== undefined) setMenuBarIconEnabled(next.menuBar);
    if (next.dock !== undefined) setDockIconEnabled(next.dock);
  };

  const handleIconToggle = async (icon: 'menuBar' | 'dock') => {
    if (
      savingIcons ||
      menuBarIconEnabled === undefined ||
      (isMacOS && dockIconEnabled === undefined)
    )
      return;
    const state = { menuBar: menuBarIconEnabled, dock: dockIconEnabled };
    setSavingIcons(true);
    setIconError(undefined);
    if (icon === 'dock') disableDockSwitch();
    try {
      const next =
        icon === 'dock'
          ? await setDockIcon(!dockIconEnabled, state, { isMacOS })
          : await setMenuBarIcon(!menuBarIconEnabled, state, { isMacOS });
      showMenuBarDock(next, icon);
      if (next[icon] === state[icon]) setIconError('Could not change the icon. Try again.');
    } catch {
      setIconError('Could not change the icon. Try again.');
    } finally {
      setSavingIcons(false);
    }
  };

  const handleWakelockToggle = async () => {
    if (wakelockEnabled === undefined) return;
    const newState = !wakelockEnabled;
    const success = await window.electron.setWakelock(newState);
    if (success) {
      setWakelockEnabled(newState);
    }
    noteWindowSettingChanged();
  };

  const handleShowPricingToggle = (checked: boolean) => {
    setShowPricing(checked);
    localStorage.setItem('show_pricing', String(checked));
    // A real `StorageEvent` naming the key, which the cost readout hears; a bare `storage` event
    // has no `key`, and the reasoning-effort store's listener threw on it.
    window.dispatchEvent(
      new StorageEvent('storage', { key: 'show_pricing', newValue: String(checked) })
    );
  };

  const openNotificationsLabel = isMacOS
    ? generalCopy.openNotificationsMac
    : generalCopy.openNotificationsOther;

  const notice = <span role="status">Back on, because Biorouter keeps at least one icon.</span>;

  return (
    <ModeSettingsProvider>
      <SettingSection id={SETTINGS_SECTION_IDS.appearance} title={appearanceCopy.section}>
        <SettingRow data-setting-id="appearance.palette" label={appearanceCopy.palette}>
          <ThemeFamilySelector />
        </SettingRow>
        <SettingRow data-setting-id="appearance.theme" label={appearanceCopy.theme}>
          <ThemeSelector />
        </SettingRow>
      </SettingSection>

      <SettingSection id="settings-chats" title="Chats">
        <ModeSection />
        <div id={SETTINGS_SECTION_IDS.display}>
          <OpenLinksInRow />
          <AutomaticTabsRow />
          {COST_TRACKING_ENABLED && (
            <SettingRow
              data-setting-id="display.show_costs"
              label={generalCopy.showCosts}
              help={generalCopy.showCostsHelp}
              helpDisplay="hidden"
            >
              <Switch checked={showPricing} onCheckedChange={handleShowPricingToggle} />
            </SettingRow>
          )}
          {desktop && <SpellcheckRow />}
          <SettingRow data-setting-id="elsewhere.keyboard_shortcuts" label={shortcutsCopy.title}>
            <Button
              type="button"
              variant="secondary"
              size="sm"
              aria-label={shortcutsCopy.showNamed}
              aria-haspopup="dialog"
              onClick={() => askCommandSlot('shortcuts')}
            >
              {shortcutsCopy.show}
            </Button>
          </SettingRow>
        </div>
      </SettingSection>

      {/*
        Usage and cost: billed tokens, cost, the report and the limits, visible without opening
        Advanced. It stays mounted when Show costs goes off and only drops its dollar figures:
        unmounting it took 110px out of the page, which clamped the scroll and moved every row
        under the pointer, and it hid token counts and turns that are not costs (vision V4-02).
      */}
      {COST_TRACKING_ENABLED && <UsageSection key={usageVersion} showCosts={showPricing} />}

      <PrivacyPanel />

      {desktop && (
        <SettingSection
          id={SETTINGS_SECTION_IDS.general}
          title={isMacOS ? generalCopy.section : 'On this computer'}
        >
          <SettingRow
            data-setting-id="general.menu_bar_icon"
            label={isMacOS ? generalCopy.menuBar : 'Show in system tray'}
            status={
              kept === 'menuBar' && menuBarIconEnabled && !dockIconEnabled ? notice : undefined
            }
          >
            <StoredSwitch
              checked={menuBarIconEnabled ?? null}
              disabled={savingIcons || (isMacOS && dockIconEnabled === undefined)}
              onCheckedChange={() => void handleIconToggle('menuBar')}
            />
          </SettingRow>

          {isMacOS && (
            <SettingRow
              data-setting-id="general.dock_icon"
              label={generalCopy.dock}
              status={
                kept === 'dock' && dockIconEnabled && !menuBarIconEnabled ? notice : undefined
              }
            >
              <StoredSwitch
                disabled={isDockSwitchDisabled || savingIcons || menuBarIconEnabled === undefined}
                checked={dockIconEnabled ?? null}
                onCheckedChange={() => void handleIconToggle('dock')}
              />
            </SettingRow>
          )}

          {iconError && (
            <p role="alert" className="br-settings-note">
              {iconError}
            </p>
          )}
          <SettingRow
            data-setting-id="general.prevent_sleep"
            label={generalCopy.preventSleep}
            help={generalCopy.preventSleepHelp}
            helpDisplay="hidden"
          >
            <StoredSwitch
              checked={wakelockEnabled ?? null}
              onCheckedChange={handleWakelockToggle}
            />
          </SettingRow>
        </SettingSection>
      )}

      <SettingSection
        id={SETTINGS_SECTION_IDS.advanced}
        title="Advanced"
        data-setting-exempt="opens advanced settings"
        action={
          <Button
            variant="ghost"
            size="sm"
            className="br-settings-disclosure"
            aria-expanded={expanded}
            aria-controls="settings-advanced-body"
            aria-label={expanded ? 'Hide advanced settings' : 'Show advanced settings'}
            onClick={toggleAdvanced}
          >
            {expanded ? 'Hide' : 'Show'}
            <ChevronDown aria-hidden size={16} />
          </Button>
        }
      >
        {!expanded && (
          <p className="br-settings-summary">
            Max turns, tool permissions, project hints{desktop && ', external server'} and
            capabilities.
          </p>
        )}
        <div
          id="settings-advanced-body"
          className="br-settings-collapse"
          inert={!expanded}
          aria-hidden={!expanded}
        >
          <div>
            <ModeSection advanced />
            <div id={SETTINGS_SECTION_IDS.project}>
              <ProjectHintsRow />
            </div>
            {desktop && <ExternalBackendSection />}
            <ChatSettingsSection />
            <div id={SETTINGS_SECTION_IDS.textSize}>
              <SettingRow data-setting-id="appearance.text_size" label={appearanceCopy.textSize}>
                <FontSizeSelector />
              </SettingRow>
            </div>
            {desktop && (
              <div id={SETTINGS_SECTION_IDS.notifications}>
                <SettingRow
                  data-setting-id="elsewhere.notifications"
                  label={generalCopy.notifications}
                  help={generalCopy.notificationsHelp}
                >
                  {/* The visible words are the name (label in name), not the row's label. */}
                  <Button
                    variant="secondary"
                    size="sm"
                    aria-label={openNotificationsLabel}
                    onClick={async () => {
                      try {
                        await window.electron.openNotificationsSettings();
                      } catch (error) {
                        console.error('Failed to open notification settings:', error);
                      }
                    }}
                  >
                    {openNotificationsLabel}
                  </Button>
                </SettingRow>
              </div>
            )}
            {CONFIGURATION_ENABLED && <ConfigSettings />}
            <BrowserSettingsSection />

            <SettingSection id={SETTINGS_SECTION_IDS.about} title={aboutCopy.section}>
              {UPDATES_ENABLED && shouldShowUpdates ? (
                <UpdateSection />
              ) : (
                // A build pinned to a version has no updater.
                <SettingRow
                  data-setting-id="elsewhere.updates"
                  label={aboutCopy.version}
                  value={String(pinnedVersion || aboutCopy.development)}
                  valueMono
                />
              )}
              <SettingRow
                data-setting-exempt="links to file feedback"
                label={aboutCopy.feedback}
                help={aboutCopy.feedbackHelp}
              >
                <FeedbackLinks />
              </SettingRow>
            </SettingSection>
          </div>
        </div>
      </SettingSection>
      <ResetPanel
        onReset={(categories) => {
          if (categories.includes('history')) setUsageVersion((version) => version + 1);
        }}
      />
      <InstalledVersion pinned={pinnedVersion} />
    </ModeSettingsProvider>
  );
}
