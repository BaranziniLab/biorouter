import { isA2uiName } from '../../../utils/a2uiName';
import { nameToKey } from '../extensions/utils';
import type { ExtensionConfig } from '../../../api/types.gen';

/**
 * Built-in capabilities of Biorouter.
 *
 * Their new-chat defaults live in Settings → Advanced or on each feature’s page.
 *
 * Keys are the normalized (whitespace-stripped, lower-cased) extension names,
 * matching `nameToKey(extension.name)`.
 */
export interface CapabilityMeta {
  /** Normalized extension key — see nameToKey(). */
  key: string;
  /**
   * The capability's own name, spelled as the daemon serves it (`bundled_extension_display_name`
   * in `config/extensions.rs`) and as the transcript's tool rows, the permission dialogs and the
   * CLI show it. These are product names, so "Web & Documents", "Code Execution", "Extension
   * Manager" and "Workspace Control" stay in Title Case beside the sentence-case rows around them
   * (vision finding V4-27): a label spelled differently here would name a different thing from the
   * one the transcript says ran. Change the daemon's name and this one together.
   */
  label: string;
  description: string;
  defaultEnabled: boolean;
  /**
   * The capability gives its key up to an extension of the person's own (Model setup's `models`,
   * a word an extension may already be named), as the daemon's configuration does: it is the
   * capability only as the expected type, and it is not offered while the person's own
   * extension holds the key ({@link yieldsToPersonsOwn}).
   */
  yieldsItsKey?: true;
}

export const CAPABILITIES: CapabilityMeta[] = [
  {
    key: 'developer',
    label: 'Developer',
    description: 'Read, write and run code, and run shell commands.',
    defaultEnabled: true,
  },
  {
    key: 'computercontroller',
    label: 'Biorouter Copilot',
    description:
      'Look at and use the apps on this computer. You allow it from the chat, to look and control or only to look, and Stop stays above the composer.',
    defaultEnabled: true,
  },
  {
    /*
     * The Biorouter Browser (BB-09): the side panel browser the agent can drive. A platform
     * capability (`PLATFORM_EXTENSIONS["browser"]`), on by default like Copilot; using it still
     * needs the person's grants, asked from the chat.
     */
    key: 'browser',
    label: 'Biorouter Browser',
    description:
      'Browse and use websites in Biorouter’s own browser. You allow it from the chat, and Stop stays above the composer.',
    defaultEnabled: true,
  },
  {
    key: 'webdocuments',
    label: 'Web & Documents',
    description: 'Fetch web pages and read spreadsheets, documents, and PDFs.',
    defaultEnabled: true,
  },
  {
    key: 'a2ui',
    yieldsItsKey: true,
    label: 'A2UI',
    description: 'Show interactive answers, scientific charts, and figures in chat.',
    defaultEnabled: true,
  },
  {
    key: 'code_execution',
    label: 'Code Execution',
    description: 'Execute JavaScript in a sandboxed environment for programmatic tool use.',
    defaultEnabled: true,
  },
  {
    key: 'extensionmanager',
    label: 'Extension Manager',
    description:
      'Lets Biorouter find, install, attach and detach marketplace extensions on its own, and permanently delete one once you approve.',
    defaultEnabled: true,
  },
  {
    key: 'skills',
    label: 'Skills',
    description: 'Load and use reusable skills from your skill directories.',
    defaultEnabled: true,
  },
  {
    key: 'todo',
    label: 'Todo',
    description: 'Keep track of multi-step tasks with a working to-do list.',
    defaultEnabled: true,
  },
  {
    key: 'memory',
    label: 'Memory',
    description: 'Teach Biorouter your preferences so it remembers them as you go.',
    defaultEnabled: true,
  },
  {
    key: 'knowledge',
    label: 'Knowledge',
    description:
      'Personal knowledge bases Biorouter builds and maintains for you, stored as markdown with full history.',
    defaultEnabled: true,
  },
  {
    key: 'agent_drafter',
    label: 'Application Drafter',
    description:
      'Build static pages or interactive applications with an embedded Biorouter agent, and export them as standalone projects.',
    defaultEnabled: true,
  },
  {
    key: 'dictionary',
    label: 'Dictionary',
    description: 'Suggest words, add the terms you ask for, and find what you dictated.',
    // On by default (owner, 2026-11-19), as `PLATFORM_EXTENSIONS` has it; a saved choice
    // in `config.yaml` is the row's value whenever one exists.
    defaultEnabled: true,
  },
  {
    key: 'chatrecall',
    label: 'Chat Recall',
    description: 'Search past chats and load their summaries for context.',
    defaultEnabled: false,
  },
  {
    /*
     * ⚠ Workspace is a capability, not an extension (#76).
     *
     * This one entry is the whole UI half of that change. The Extensions
     * tab and the composer popup both filter on `isCapabilityExtension`,
     * and the chip count, the bulk Enable/Disable counts and the load
     * toast's denominator all derive from the same predicate, so adding
     * the key here removes it from every one of them at once.
     *
     * Lowercase `workspace`: the daemon sends `name: "Workspace"` and the
     * match runs through `nameToKey`.
     */
    key: 'workspace',
    label: 'Workspace Control',
    description:
      'Work across several chats: open, read and steer other chats, and run subagents in visible tabs.',
    defaultEnabled: true,
  },
  {
    /*
     * Crew ships with Biorouter (`PLATFORM_EXTENSIONS["crew"]`), so it is a
     * capability like Workspace Control above, and this entry moves it off the
     * Extensions page, its count, the Tools popover and the load toast's
     * denominator at once. The switch writes the same `crew` entry in
     * `config.yaml` the Extensions page did, so a saved on or off carries over.
     *
     * It is the default for new chats only. A chat a person connects with
     * `/crew`, and a Crew task, get the tools from their grant
     * (`grant_session` and `configure_run_agent` in `routes/crew.rs`), and only
     * Revoke ends that access.
     */
    key: 'crew',
    label: 'Crew',
    description:
      'Lets a chat you connect with /crew read its Crew channels and post updates there.',
    defaultEnabled: true,
  },
  {
    /*
     * The decision-model tools (`decide`, `decision_models`) ship with Biorouter
     * (`PLATFORM_EXTENSIONS["decisions"]`), so like Workspace Control and Crew
     * they are a capability, kept off the Extensions page, the Tools popover, the
     * chip count and the load toast's denominator.
     */
    key: 'decisions',
    label: 'Decisions',
    description:
      'Ask fast decision models typed questions (yes or no, a choice, a score) about many pieces of text at once.',
    defaultEnabled: true,
  },
  {
    /*
     * Model setup (`PLATFORM_EXTENSIONS["models"]`, Models pull request 4): a chat
     * reads what is set up and, on a card the person answers for each change, sets up
     * a provider, checks models, switches the chat or picks the default. The model
     * never sees a key: the card's password box writes it straight to storage.
     */
    key: 'models',
    label: 'Model setup',
    description:
      'Set up providers and choose models from a chat. Every change waits for your approval, and keys go in a password box, never the chat.',
    defaultEnabled: true,
    yieldsItsKey: true,
  },
  {
    /*
     * Settings (`PLATFORM_EXTENSIONS["settings"]`, agent-settings S5): a chat reads and changes
     * Biorouter's own settings when the person asks. A change that loosens an approval, safety,
     * spending, privacy or dictation setting waits for the person's card, and what only the
     * person can do is named with its place in Settings.
     */
    key: 'settings',
    label: 'Settings',
    description:
      "Read and change Biorouter's own settings from a chat when you ask. Changes that loosen a safeguard wait for your approval.",
    defaultEnabled: true,
    yieldsItsKey: true,
  },
];

/** Set of normalized capability keys, for quick membership checks. */
export const CAPABILITY_KEYS: ReadonlySet<string> = new Set(CAPABILITIES.map((c) => c.key));

const CAPABILITIES_BY_KEY: ReadonlyMap<string, CapabilityMeta> = new Map(
  CAPABILITIES.map((capability) => [capability.key, capability])
);

/** An extension as a caller knows it: its entry, or only its name. */
type NamedExtension = { name: string; type?: string };

export function capabilityEntryKey(extension: NamedExtension): string {
  return isA2uiName(extension.name) &&
    (extension.type === 'builtin' || extension.type === undefined)
    ? 'a2ui'
    : nameToKey(extension.name);
}

export function capabilityEntries<T extends NamedExtension & { enabled: boolean }>(
  entries: readonly T[]
) {
  const byKey = new Map<string, T>();
  for (const entry of entries) {
    const key = capabilityEntryKey(entry);
    if (key === 'a2ui' && byKey.get(key)?.enabled === false) continue;
    byKey.set(key, entry);
  }
  return byKey;
}

/**
 * True when the given extension is one of the shipped capabilities. A capability that yields its
 * key requires the daemon's own type, so an entry of another type under that
 * name is the person's. A caller with only a name gets the capability's answer.
 */
export function isCapabilityExtension(extension: NamedExtension): boolean {
  if (isA2uiName(extension.name))
    return extension.type === undefined || extension.type === 'builtin';
  const capability = CAPABILITIES_BY_KEY.get(nameToKey(extension.name));
  if (!capability) return false;
  return !capability.yieldsItsKey || (extension.type ?? 'platform') === 'platform';
}

/**
 * True when an extension of the person's own holds the capability's key, so the capability is
 * not offered: it has no switch, and theirs is listed as any extension is.
 *
 * Theirs is found among `extensions` by its name. A caller that also has the whole configuration,
 * as `/config/extensions` lists it, passes it as `configuration`: the daemon leaves the
 * capability's own entry out whenever theirs holds the key, also when theirs is stored under the
 * key with a name of its own, which no name here shows. An empty list has not loaded yet.
 */
export function yieldsToPersonsOwn(
  capability: CapabilityMeta,
  extensions: readonly NamedExtension[],
  configuration?: readonly NamedExtension[]
): boolean {
  if (capability.yieldsItsKey !== true) return false;
  const holdsKey = (extension: NamedExtension) => capabilityEntryKey(extension) === capability.key;
  const theirsByName = extensions.some(
    (extension) => holdsKey(extension) && !isCapabilityExtension(extension)
  );
  const leftOut =
    configuration !== undefined &&
    configuration.length > 0 &&
    !configuration.some((extension) => holdsKey(extension) && isCapabilityExtension(extension));
  return theirsByName || leftOut;
}

export function isCapabilityDefaultEnabled(extension: { name: string } | ExtensionConfig): boolean {
  if (!isCapabilityExtension(extension)) return false;
  return CAPABILITIES_BY_KEY.get(capabilityEntryKey(extension))?.defaultEnabled ?? false;
}
