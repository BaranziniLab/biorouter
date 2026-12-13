/** Keep registry destinations in sync with Settings, Models and the capability pages. */
import { describe, expect, it } from 'vitest';
import {
  CAPABILITY_PAGES,
  isAdvancedSection,
  settingsPageRedirect,
  MODELS_PAGE_LINKS,
  modelsPageRedirect,
  resolveModelsPageSection,
  resolveSettingsDeepLink,
  SETTINGS_GROUPS,
  SETTINGS_SECTIONS,
} from '../components/settings/settingsSections';
import { SETTINGS_REGISTRY, SETTINGS_SECTION_PATHS, SETTING_IDS } from './registry.generated';

describe('every section key resolves', () => {
  it.each(Object.entries(SETTINGS_SECTION_PATHS))('%s lands on %s', (key, path) => {
    if (modelsPageRedirect(key) !== null) {
      expect(resolveModelsPageSection(key), `${key} names no section of the page`).not.toBeNull();
      expect(path.startsWith('Models > ')).toBe(true);
      return;
    }
    if (Object.prototype.hasOwnProperty.call(CAPABILITY_PAGES, key)) {
      const page = CAPABILITY_PAGES[key];
      expect(settingsPageRedirect(key)).toBe(`${page}?section=${key}`);
      expect(path.toLowerCase().startsWith(`${page.slice(1)} > `)).toBe(true);
      return;
    }
    const target = resolveSettingsDeepLink(key);
    expect(target, `${key} is not a deep-link key`).not.toBeNull();
    expect(target?.sectionId).toBeTruthy();
    expect(path.startsWith('Settings > ')).toBe(true);
    expect(path.startsWith('Settings > Advanced')).toBe(isAdvancedSection(target?.sectionId));
  });

  it('places the primary controls and resets in their visible sections', () => {
    expect(SETTINGS_SECTION_PATHS).toMatchObject({
      appearance: 'Settings > Appearance',
      approvals: 'Settings > Chats > Approval mode',
      display: 'Settings > Chats',
      automaticTabs: 'Settings > Chats > Open tabs automatically',
      privacy: 'Settings > Privacy',
      general: 'Settings > On this Mac',
      advanced: 'Settings > Advanced',
      appDangerZone: 'Settings > Reset',
      modelsDangerZone: 'Settings > Reset',
    });
  });

  it('every entry shown in Settings names a section with a path', () => {
    const unknown = SETTING_IDS.filter((id) => {
      const section = SETTINGS_REGISTRY[id].section;
      return section !== undefined && !(section in SETTINGS_SECTION_PATHS);
    });
    expect(unknown).toEqual([]);
  });

  it('every section and group has a path, so a new section joins the registry', () => {
    const keys = [
      ...Object.keys(CAPABILITY_PAGES),
      ...Object.keys(SETTINGS_SECTIONS),
      ...Object.keys(SETTINGS_GROUPS),
      ...Object.keys(MODELS_PAGE_LINKS).filter((key) => MODELS_PAGE_LINKS[key] !== null),
    ];
    expect(keys.filter((key) => !(key in SETTINGS_SECTION_PATHS))).toEqual([]);
  });
});
