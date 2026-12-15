import { describe, expect, it } from 'vitest';
import {
  MODELS_PAGE_LINKS,
  MODELS_PAGE_SECTIONS,
  SETTINGS_DEEP_LINKS,
  SETTINGS_GROUPS,
  SETTINGS_SECTIONS,
  SETTINGS_SECTION_IDS,
  SETTINGS_TABS,
  isAdvancedSection,
  modelsPageRedirect,
  resolveModelsPageSection,
  resolveSettingsDeepLink,
} from './settingsSections';

describe('settings deep links', () => {
  /**
   * These keys have callers outside Settings (route state, the `?section=`
   * query from the main process). Dropping one silently strands its caller on
   * whatever tab was open, so the whole set is pinned.
   */
  it('keeps every key a caller already passes', () => {
    expect(Object.keys(SETTINGS_DEEP_LINKS).sort()).toEqual(
      ['app', 'chat', 'models', 'modes', 'privacy', 'styles', 'tools', 'update'].sort()
    );
  });

  it('lands each legacy key on the tab and section it names', () => {
    expect(resolveSettingsDeepLink('update')).toEqual({
      tab: 'app',
      sectionId: 'settings-about',
    });
    expect(resolveSettingsDeepLink('models')).toEqual({ tab: 'models' });
    expect(resolveSettingsDeepLink('modes')).toEqual({
      tab: 'chat',
      sectionId: 'settings-approvals',
    });
    expect(resolveSettingsDeepLink('styles')).toEqual({
      tab: 'chat',
      sectionId: 'settings-display',
    });
    expect(resolveSettingsDeepLink('tools')).toEqual({
      tab: 'chat',
      sectionId: 'settings-capabilities',
    });
    expect(resolveSettingsDeepLink('privacy')).toEqual({
      tab: 'app',
      sectionId: 'settings-privacy',
    });
    expect(resolveSettingsDeepLink('app')).toEqual({
      tab: 'app',
      sectionId: 'settings-appearance',
    });
    expect(resolveSettingsDeepLink('chat')).toEqual({
      tab: 'chat',
      sectionId: 'settings-approvals',
    });
  });

  it('accepts any section key as well', () => {
    expect(resolveSettingsDeepLink('memory')).toEqual({
      tab: 'chat',
      sectionId: 'settings-memory',
    });
    expect(resolveSettingsDeepLink('usage')).toEqual({ tab: 'app', sectionId: 'settings-usage' });
  });

  it('keeps Usage and cost out of Advanced, so a link to it never has to open the disclosure', () => {
    expect(isAdvancedSection(SETTINGS_SECTION_IDS.usage)).toBe(false);
    expect(isAdvancedSection(SETTINGS_SECTION_IDS.about)).toBe(true);
  });

  /**
   * DD-66: Speech models is a section of the Models tab, not a fourth tab, and the setup
   * popover's More in Settings (PR-19) lands on it by the section key `dictation`. A section key,
   * not a new deep link: the legacy set pinned above is unchanged.
   */
  it('lands `dictation` on the Speech models section of the Models tab, with no fourth tab', () => {
    expect(resolveSettingsDeepLink('dictation')).toEqual({
      tab: 'models',
      sectionId: 'settings-dictation',
    });
    expect(SETTINGS_TABS).toEqual(['models', 'chat', 'app']);
    expect(Object.prototype.hasOwnProperty.call(SETTINGS_DEEP_LINKS, 'dictation')).toBe(false);
    const modelsTab = Object.entries(SETTINGS_SECTIONS)
      .filter(([, section]) => section.tab === 'models')
      .map(([key]) => key);
    // Between the local model inventory and the danger zone, as the tab draws them; the
    // dictionary's rows sit at the end of Speech models (owner, 2026-11-19).
    expect(modelsTab).toEqual([
      'defaultModel',
      'localModels',
      'dictation',
      'dictionary',
      'modelsDangerZone',
    ]);
    expect(resolveSettingsDeepLink('dictionary')).toEqual({
      tab: 'models',
      sectionId: 'settings-dictionary',
    });
  });

  it('ignores unknown, empty and prototype keys', () => {
    expect(resolveSettingsDeepLink(undefined)).toBeNull();
    expect(resolveSettingsDeepLink('')).toBeNull();
    expect(resolveSettingsDeepLink('unrecognized')).toBeNull();
    expect(resolveSettingsDeepLink('toString')).toBeNull();
    expect(resolveSettingsDeepLink('__proto__')).toBeNull();
  });

  it('gives every section a unique id on a known tab', () => {
    const ids = Object.values(SETTINGS_SECTIONS).map((section) => section.id);
    expect(new Set(ids).size).toBe(ids.length);
    for (const section of Object.values(SETTINGS_SECTIONS)) {
      expect(SETTINGS_TABS).toContain(section.tab);
      expect(section.id).toMatch(/^(settings-[a-z-]+|external-backend)$/);
    }
    expect(SETTINGS_SECTION_IDS.privacy).toBe('settings-privacy');
  });

  it('never points a deep link at a section on another tab', () => {
    for (const target of Object.values(SETTINGS_DEEP_LINKS)) {
      if (!target.sectionId) continue;
      const section = Object.values(SETTINGS_SECTIONS).find((s) => s.id === target.sectionId);
      expect(section?.tab).toBe(target.tab);
    }
  });
});

/**
 * The Models page (models page design PR 2): the default model rows, local models and speech
 * models moved to `/models`, and every Settings deep link that named one of them redirects there,
 * to the same section id. The danger zone stays in Settings.
 */
describe('settings deep links that moved to the Models page', () => {
  it('redirects every old Models tab key to its /models anchor', () => {
    expect(modelsPageRedirect('models')).toBe('/models');
    expect(modelsPageRedirect('defaultModel')).toBe('/models?section=defaultModel');
    expect(modelsPageRedirect('localModels')).toBe('/models?section=localModels');
    expect(modelsPageRedirect('dictation')).toBe('/models?section=dictation');
    expect(modelsPageRedirect('dictionary')).toBe('/models?section=dictionary');
    expect(modelsPageRedirect('dictation-history')).toBe('/models?section=dictation-history');
  });

  it('covers every section and group of the old Models tab except the danger zone', () => {
    const oldTab = [...Object.entries(SETTINGS_SECTIONS), ...Object.entries(SETTINGS_GROUPS)]
      .filter(([, section]) => section.tab === 'models')
      .map(([key]) => key)
      .filter((key) => key !== 'modelsDangerZone');
    for (const key of oldTab) expect(modelsPageRedirect(key)).not.toBeNull();
    expect(modelsPageRedirect('modelsDangerZone')).toBeNull();
  });

  it('lands each redirected key on the section id it always had', () => {
    expect(resolveModelsPageSection('models')).toBeNull();
    expect(resolveModelsPageSection('defaultModel')).toBe('settings-default-model');
    expect(resolveModelsPageSection('localModels')).toBe('settings-local-models');
    expect(resolveModelsPageSection('dictation')).toBe('settings-dictation');
    expect(resolveModelsPageSection('dictionary')).toBe('settings-dictionary');
    expect(resolveModelsPageSection('dictation-history')).toBe('settings-dictation-history');
    for (const [key, id] of Object.entries(MODELS_PAGE_LINKS)) {
      if (id === null || key in MODELS_PAGE_SECTIONS) continue;
      expect(resolveSettingsDeepLink(key)?.sectionId).toBe(id);
    }
  });

  it('lands on the page’s own sections, which Settings never held', () => {
    expect(modelsPageRedirect('chatModels')).toBe('/models?section=chatModels');
    expect(resolveModelsPageSection('chatModels')).toBe('models-chat-models');
    expect(modelsPageRedirect('decisionModels')).toBe('/models?section=decisionModels');
    expect(resolveModelsPageSection('decisionModels')).toBe('models-decision-models');
    for (const key of Object.keys(MODELS_PAGE_SECTIONS)) {
      expect(resolveSettingsDeepLink(key), `${key} is not a Settings key`).toBeNull();
    }
  });

  it('leaves every other key in Settings, and ignores unknown and prototype keys', () => {
    for (const key of ['update', 'modes', 'styles', 'tools', 'app', 'chat', 'privacy', 'usage']) {
      expect(modelsPageRedirect(key)).toBeNull();
    }
    expect(modelsPageRedirect(undefined)).toBeNull();
    expect(modelsPageRedirect('')).toBeNull();
    expect(modelsPageRedirect('toString')).toBeNull();
    expect(modelsPageRedirect('__proto__')).toBeNull();
    expect(resolveModelsPageSection('__proto__')).toBeNull();
  });
});
