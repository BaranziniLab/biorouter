/**
 * Settings sections a deep link can land on, and the keys callers pass.
 *
 * This is the WS-SETTINGS-A wave-0 contract (codex simplicity redesign, spec
 * §3.13 and §3.19). Every section listed here renders its root with
 * `id={SETTINGS_SECTION_IDS.<key>}`, normally through
 * `<SettingSection id={SETTINGS_SECTION_IDS.<key>} …>`. `SettingsView`
 * resolves `viewOptions.section` with {@link resolveSettingsDeepLink}, selects
 * the tab, then scrolls the section into view and highlights it.
 *
 * Owners of the sections that live outside WS-SETTINGS-A's files:
 * - `defaultModel`, `localModels`, `modelsDangerZone`: WS-SETTINGS-M
 *   (`settings/models/**`, `settings/reset_provider/**`).
 * - `dictation`: local dictation's Speech models (`settings/models/SpeechModelSection.tsx`,
 *   DD-66 in `docs/history/local-dictation-2026-11/implementation-plan.md`).
 * - `dictionary`: the dictionary's rows inside Speech models
 *   (`settings/models/DictionarySettingsRows.tsx`), a group of rows rather than a section.
 * - `dictation-history` ({@link SETTINGS_GROUPS}): the dictation history's rows at the end of
 *   Speech models (`settings/models/DictationHistorySettingsRows.tsx`).
 * - `memory`, `configuration`: WS-SETTINGS-B (`settings/memory/**`,
 *   `settings/config/**`).
 * - `usage`: WS-USAGE (`settings/usage/**`).
 * Every other id is rendered by WS-SETTINGS-A (`SettingsView`,
 * `settings/{app,chat,mode,response_styles,privacy}/**`).
 *
 * ⚠ The deep-link KEYS in {@link SETTINGS_DEEP_LINKS} are an API: callers pass
 * them in route state or the `?section=` query (`PrivacyTiersOffNote.tsx`,
 * `ConfigureProvidersRoute.tsx`, `IngestModelPicker.tsx`, Crew's
 * `AgentTaskPane.tsx`, the main process's `set-view` for `update` and
 * `models`). Never rename or drop one; add a key instead.
 */

export type SettingsTab = 'models' | 'chat' | 'app';

/** Tab order, left to right. The names are pinned by daemon copy (§3.13). */
export const SETTINGS_TABS: readonly SettingsTab[] = ['models', 'chat', 'app'];

/** Each section's DOM id and the tab that holds it. */
export const SETTINGS_SECTIONS = {
  // Models tab
  defaultModel: { id: 'settings-default-model', tab: 'models' },
  localModels: { id: 'settings-local-models', tab: 'models' },
  // Speech models (DD-66): the setup popover's More in Settings lands here, by this key.
  dictation: { id: 'settings-dictation', tab: 'models' },
  // The dictionary's rows at the end of Speech models (owner, 2026-11-19): the Dictionary
  // page band's Dictionary settings icon lands on them, by this key.
  dictionary: { id: 'settings-dictionary', tab: 'models' },
  modelsDangerZone: { id: 'settings-models-danger-zone', tab: 'models' },
  // Chat tab
  approvals: { id: 'settings-approvals', tab: 'chat' },
  display: { id: 'settings-display', tab: 'chat' },
  capabilities: { id: 'settings-capabilities', tab: 'chat' },
  memory: { id: 'settings-memory', tab: 'chat' },
  contexts: { id: 'settings-contexts', tab: 'chat' },
  appSdk: { id: 'settings-app-sdk', tab: 'chat' },
  project: { id: 'settings-project', tab: 'chat' },
  // App tab
  configuration: { id: 'settings-configuration', tab: 'app' },
  privacy: { id: 'settings-privacy', tab: 'app' },
  general: { id: 'settings-general', tab: 'app' },
  appearance: { id: 'settings-appearance', tab: 'app' },
  // The Biorouter Browser: what was imported from Chrome, and Import from Chrome (BB-25).
  browser: { id: 'settings-browser', tab: 'app' },
  usage: { id: 'settings-usage', tab: 'app' },
  about: { id: 'settings-about', tab: 'app' },
  appDangerZone: { id: 'settings-app-danger-zone', tab: 'app' },
} as const satisfies Record<string, { id: string; tab: SettingsTab }>;

export type SettingsSectionKey = keyof typeof SETTINGS_SECTIONS;

/** `SETTINGS_SECTION_IDS.privacy === 'settings-privacy'`, and so on. */
export const SETTINGS_SECTION_IDS = Object.fromEntries(
  Object.entries(SETTINGS_SECTIONS).map(([key, section]) => [key, section.id])
) as { readonly [K in SettingsSectionKey]: (typeof SETTINGS_SECTIONS)[K]['id'] };

export type SettingsSectionId = (typeof SETTINGS_SECTIONS)[SettingsSectionKey]['id'];

/**
 * Groups of rows inside a section that a deep link lands on by a key of its own. A group is not a
 * section (it has no heading and is not in the tab's section order), so it is kept out of
 * {@link SETTINGS_SECTIONS}; its root renders `id={SETTINGS_GROUP_IDS.<key>}` and `SettingsView`
 * scrolls to it and highlights its first row exactly as it does a section.
 *
 * - `dictation-history`: the **Dictation history** rows at the end of Speech models (DD-96,
 *   `settings/models/DictationHistorySettingsRows.tsx`). The Dictionary page's History tab links
 *   to them.
 */
export const SETTINGS_GROUPS = {
  'dictation-history': { id: 'settings-dictation-history', tab: 'models' },
} as const satisfies Record<string, { id: string; tab: SettingsTab }>;

export type SettingsGroupKey = keyof typeof SETTINGS_GROUPS;

export type SettingsGroupId = (typeof SETTINGS_GROUPS)[SettingsGroupKey]['id'];

/** `SETTINGS_GROUP_IDS.dictationHistory === 'settings-dictation-history'`. */
export const SETTINGS_GROUP_IDS = {
  dictationHistory: SETTINGS_GROUPS['dictation-history'].id,
} as const;

export interface SettingsDeepLinkTarget {
  tab: SettingsTab;
  /** Absent when the link lands on the top of the tab. A section's id, or a group's. */
  sectionId?: SettingsSectionId | SettingsGroupId;
}

/**
 * The keys callers already pass. `modes` lands on Approvals (it used to be
 * called Mode) and `styles` on Display (it used to be Response styles).
 * `tools` predates both and lands on Capabilities, the built-in tools.
 */
export const SETTINGS_DEEP_LINKS: Readonly<Record<string, SettingsDeepLinkTarget>> = {
  update: { tab: 'app', sectionId: SETTINGS_SECTIONS.about.id },
  models: { tab: 'models' },
  modes: { tab: 'chat', sectionId: SETTINGS_SECTIONS.approvals.id },
  styles: { tab: 'chat', sectionId: SETTINGS_SECTIONS.display.id },
  tools: { tab: 'chat', sectionId: SETTINGS_SECTIONS.capabilities.id },
  app: { tab: 'app' },
  chat: { tab: 'chat' },
  // Privacy used to be a tab of its own. It is a section of App now, so an
  // old link still lands somewhere that exists.
  privacy: { tab: 'app', sectionId: SETTINGS_SECTIONS.privacy.id },
};

/**
 * Resolve a `section` key to the tab and section it names. A legacy key wins;
 * otherwise any {@link SettingsSectionKey} (`memory`, `usage`, …) works too, and
 * then any {@link SettingsGroupKey} (`dictation-history`).
 * Unknown keys return null, so the view stays on its current tab.
 */
export function resolveSettingsDeepLink(
  section: string | null | undefined
): SettingsDeepLinkTarget | null {
  if (!section) return null;
  if (Object.prototype.hasOwnProperty.call(SETTINGS_DEEP_LINKS, section)) {
    return SETTINGS_DEEP_LINKS[section];
  }
  if (Object.prototype.hasOwnProperty.call(SETTINGS_SECTIONS, section)) {
    const target = SETTINGS_SECTIONS[section as SettingsSectionKey];
    return { tab: target.tab, sectionId: target.id };
  }
  if (Object.prototype.hasOwnProperty.call(SETTINGS_GROUPS, section)) {
    const target = SETTINGS_GROUPS[section as SettingsGroupKey];
    return { tab: target.tab, sectionId: target.id };
  }
  return null;
}

/**
 * The Models page's own sections, which Settings never held, by the key a link names them with.
 * The settings registry names these keys too (`sections` in `registry.json`), so a chat can point
 * a person at one.
 */
export const MODELS_PAGE_SECTIONS = {
  chatModels: 'models-chat-models',
  decisionModels: 'models-decision-models',
} as const;

/**
 * The Models page (`/models`, models page design PR 2): the default model rows, local models and
 * speech models moved there from the Models tab, and kept their DOM ids, so every deep-link key
 * that named one still lands on it. {@link MODELS_PAGE_SECTIONS} are the page's own. Settings' Models tab keeps only the link to the page and the
 * danger zone (`modelsDangerZone`, which is NOT here and stays in Settings).
 *
 * ⚠ Every key here is a key callers pass (see {@link SETTINGS_DEEP_LINKS}). Never drop
 * one: a link to Settings with one of these keys is redirected by `SettingsRoute` (App.tsx) to
 * {@link modelsPageRedirect}'s answer.
 */
export const MODELS_PAGE_LINKS: Readonly<Record<string, string | null>> = {
  /** The old Models tab itself: the top of the page. */
  models: null,
  ...MODELS_PAGE_SECTIONS,
  defaultModel: SETTINGS_SECTIONS.defaultModel.id,
  localModels: SETTINGS_SECTIONS.localModels.id,
  dictation: SETTINGS_SECTIONS.dictation.id,
  dictionary: SETTINGS_SECTIONS.dictionary.id,
  'dictation-history': SETTINGS_GROUPS['dictation-history'].id,
};

function isModelsPageKey(section: string): boolean {
  return Object.prototype.hasOwnProperty.call(MODELS_PAGE_LINKS, section);
}

/**
 * Where a Settings deep link goes now that its section lives on the Models page: `/models` for
 * the old tab, `/models?section=<key>` for a section on it, or `null` for every key that still
 * lands in Settings (the danger zone, the Chat and App tabs).
 */
export function modelsPageRedirect(section: string | null | undefined): string | null {
  if (!section || !isModelsPageKey(section)) return null;
  return MODELS_PAGE_LINKS[section] === null
    ? '/models'
    : `/models?section=${encodeURIComponent(section)}`;
}

/**
 * The DOM id a `/models?section=<key>` link scrolls to and highlights on the Models page, or
 * `null` for the top of the page and for a key the page does not hold.
 */
export function resolveModelsPageSection(section: string | null | undefined): string | null {
  if (!section || !isModelsPageKey(section)) return null;
  return MODELS_PAGE_LINKS[section];
}
