import { useState, useEffect } from 'react';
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
import { NeverOpenTabsRow, OpenSubagentTabsRow } from './WorkspaceSettingsSection';
import { COST_TRACKING_ENABLED, UPDATES_ENABLED } from '../../../updates';
import ThemeSelector from '../../BioRouterSidebar/ThemeSelector';
import ThemeFamilySelector from '../../BioRouterSidebar/ThemeFamilySelector';
import { SETTINGS_SECTION_IDS } from '../settingsSections';
import { useTransientFlag } from '../../../hooks/useTransientFlag';
import { aboutCopy, appearanceCopy, generalCopy } from './copy';
import FeedbackLinks from './FeedbackLinks';
import ExternalBackendSection from './ExternalBackendSection';
import BrowserSettingsSection from './BrowserSettingsSection';
import { setDockIcon, setMenuBarIcon, type MenuBarDockState } from '../../../settings/menuBarDock';
import { useSettingRevision } from '../../../settings/useSettingValue';
import { noteWindowSettingChanged } from '../../../settings/windowSettingChanged';

const MAIN_ROWS = ['general.menu_bar_icon', 'general.dock_icon', 'general.prevent_sleep'] as const;

/** Whether costs are shown; on unless the person turned them off (and on when storage is closed). */
function readShowPricing(): boolean {
  try {
    return localStorage.getItem('show_pricing') !== 'false';
  } catch {
    return true;
  }
}

/**
 * Settings > App, after Configuration and Privacy (the operator's order, kept by `SettingsView`):
 * General, Appearance, Browser (BB-25, desktop only), Usage, About (spec §3.13), then Server
 * (PR-29, `ExternalBackendSection`) and the Danger zone, which stays last.
 *
 * Every row is one `SettingRow`: a label (which is also the control's accessible name, so a
 * person driving the app by voice says what they read), an optional InfoTip, and ONE control
 * at the trailing edge. No row carries a paragraph.
 *
 * Returns a fragment: these sections are siblings of Configuration's and Privacy's, so the
 * `.biorouter-settings-section + .biorouter-settings-section` adjacency fires across all of
 * them. The tail spacer lives once, on the App tab's own wrapper in `SettingsView`.
 */
export default function AppSettingsSection() {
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
  }, [isMacOS, setMenuBarIconEnabled, setWakelockEnabled, setDockIconEnabled, mainRevision]);

  // At least one of the two must stay on, or the app has no visible handle (`menuBarDock.ts`,
  // which a chat's change goes through too).
  const showMenuBarDock = (next: MenuBarDockState) => {
    if (next.menuBar !== undefined) setMenuBarIconEnabled(next.menuBar);
    if (next.dock !== undefined) setDockIconEnabled(next.dock);
  };

  const handleMenuBarIconToggle = async () => {
    if (menuBarIconEnabled === undefined) return;
    const state = { menuBar: menuBarIconEnabled, dock: dockIconEnabled };
    showMenuBarDock(await setMenuBarIcon(!menuBarIconEnabled, state, { isMacOS }));
  };

  const handleDockIconToggle = async () => {
    if (dockIconEnabled === undefined) return;
    const state = { menuBar: menuBarIconEnabled, dock: dockIconEnabled };
    // The page's one second hold guards a stray click; a chat's change does not replay it.
    disableDockSwitch();
    showMenuBarDock(await setDockIcon(!dockIconEnabled, state, { isMacOS }));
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

  return (
    <>
      <SettingSection id={SETTINGS_SECTION_IDS.general} title={generalCopy.section}>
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

        <SettingRow data-setting-id="general.menu_bar_icon" label={generalCopy.menuBar}>
          <StoredSwitch
            checked={menuBarIconEnabled ?? null}
            onCheckedChange={handleMenuBarIconToggle}
          />
        </SettingRow>

        {isMacOS && (
          <SettingRow data-setting-id="general.dock_icon" label={generalCopy.dock}>
            <StoredSwitch
              disabled={isDockSwitchDisabled}
              checked={dockIconEnabled ?? null}
              onCheckedChange={handleDockIconToggle}
            />
          </SettingRow>
        )}

        <SettingRow
          data-setting-id="general.prevent_sleep"
          label={generalCopy.preventSleep}
          help={generalCopy.preventSleepHelp}
        >
          <StoredSwitch checked={wakelockEnabled ?? null} onCheckedChange={handleWakelockToggle} />
        </SettingRow>

        <NeverOpenTabsRow />
        <OpenSubagentTabsRow />

        {COST_TRACKING_ENABLED && (
          <SettingRow
            data-setting-id="display.show_costs"
            label={generalCopy.showCosts}
            help={generalCopy.showCostsHelp}
          >
            <Switch checked={showPricing} onCheckedChange={handleShowPricingToggle} />
          </SettingRow>
        )}
      </SettingSection>

      <SettingSection id={SETTINGS_SECTION_IDS.appearance} title={appearanceCopy.section}>
        <SettingRow data-setting-id="appearance.theme" label={appearanceCopy.theme}>
          <ThemeSelector />
        </SettingRow>
        <SettingRow data-setting-id="appearance.palette" label={appearanceCopy.palette}>
          <ThemeFamilySelector />
        </SettingRow>
        <SettingRow data-setting-id="appearance.text_size" label={appearanceCopy.textSize}>
          <FontSizeSelector />
        </SettingRow>
      </SettingSection>

      <BrowserSettingsSection />

      {/*
        Usage: accumulated (billed) tokens and cost. WS-USAGE owns the section. It stays mounted
        when Show costs goes off and only drops its dollar figures: unmounting it took 110px out of
        the page, which clamped the scroll and moved every row under the pointer, and it hid token
        counts and turns that are not costs (vision V4-02).
      */}
      {COST_TRACKING_ENABLED && <UsageSection key={usageVersion} showCosts={showPricing} />}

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

      <ExternalBackendSection />

      <ResetPanel
        onReset={(categories) => {
          if (categories.includes('history')) setUsageVersion((version) => version + 1);
        }}
      />
    </>
  );
}
