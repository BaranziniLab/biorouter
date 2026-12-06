/**
 * Census 16 of the agent settings design: every section path the registry names resolves to the
 * Settings tab it says, through the same `resolveSettingsDeepLink` a deep link uses, so a chat's
 * "Open in Settings" always lands on a section that exists.
 */
import { describe, expect, it } from 'vitest';
import {
  resolveSettingsDeepLink,
  SETTINGS_GROUPS,
  SETTINGS_SECTIONS,
} from '../components/settings/settingsSections';
import { SETTINGS_REGISTRY, SETTINGS_SECTION_PATHS, SETTING_IDS } from './registry.generated';

const TAB_WORD = { models: 'Models', chat: 'Chat', app: 'App' } as const;

describe('every section key resolves', () => {
  it.each(Object.entries(SETTINGS_SECTION_PATHS))('%s lands on %s', (key, path) => {
    const target = resolveSettingsDeepLink(key);
    expect(target, `${key} is not a deep-link key`).not.toBeNull();
    expect(path.startsWith(`Settings > ${TAB_WORD[target!.tab]} > `)).toBe(true);
  });

  it('every entry shown in Settings names a section with a path', () => {
    const unknown = SETTING_IDS.filter((id) => {
      const section = SETTINGS_REGISTRY[id].section;
      return section !== undefined && !(section in SETTINGS_SECTION_PATHS);
    });
    expect(unknown).toEqual([]);
  });

  it('every Settings section and group has a path, so a new section joins the registry', () => {
    const keys = [...Object.keys(SETTINGS_SECTIONS), ...Object.keys(SETTINGS_GROUPS)];
    expect(keys.filter((key) => !(key in SETTINGS_SECTION_PATHS))).toEqual([]);
  });
});
