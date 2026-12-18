import { isA2uiName } from '../../../utils/a2uiName';
import builtInExtensionsData from '../../../built-in-extensions.json';
import { FALLBACK_REGISTRY, marketplaceEntryFor, type BaamRegistry } from '../../baam/registry';
import { CAPABILITIES } from '../capabilities/capabilities';

/**
 * The name a person reads for an extension, wherever Biorouter says one (principle 10: names,
 * not ids).
 *
 * An extension reaches the interface under three spellings, and only the last is ever fit to
 * show: the config KEY the daemon reports (`cdwagent`, `computercontroller`), the config entry's
 * own name, and the name its catalogue gives it (`CDWAgent`, `Biorouter Copilot`). Title-casing
 * the key, which every caller used to do alone, reads `Cdwagent failed to load` on the Extensions
 * page, `Failed: Cdwagent` in the load toast and `Computercontroller, Cdwagent` in a History row,
 * while the same extensions are `CDWAgent` and `Biorouter Copilot` in the marketplace and in the
 * composer. One function now decides, so the surfaces cannot name the same thing three ways.
 *
 * It lives in its own module, apart from the Extensions list, so a toast or a History row can ask
 * it without importing the page that renders the rows.
 */

/**
 * Bundled capabilities are compiled into the agent and have no marketplace entry, so their display
 * name is the one the Capabilities list states (`CAPABILITIES` in `capabilities.ts`, spelled as
 * the daemon's `bundled_extension_display_name` serves it), by the lowercased name with its
 * whitespace dropped. `workspace` is Workspace Control there, `chatrecall` Chat Recall and
 * `code_execution` Code Execution. A `Map`, so a name such as `constructor` finds nothing.
 */
const CAPABILITY_NAMES: ReadonlyMap<string, string> = new Map(
  CAPABILITIES.map(({ key, label }) => [key, label])
);

/**
 * Brand words a key cannot spell, because a key is lowercased (`name_to_key` in
 * `config/extensions.rs`), as their makers spell them. Matched whatever the case, as whole words.
 */
const BRAND_WORDS: ReadonlyMap<string, string> = new Map([
  ['github', 'GitHub'],
  ['gitlab', 'GitLab'],
  ['openai', 'OpenAI'],
  ['pubmed', 'PubMed'],
]);

/**
 * A name nothing knows, read as words: a hyphen or an underscore is a space, a brand word is
 * spelled as its maker spells it (`github` is GitHub), and every other letter stays as written
 * (`my-lab_tool` is `my lab tool`). Capitals added here would be guesses, and a guess reads
 * `Github` or `Cdwagent`; the letters the person or the server wrote are never wrong.
 */
function readAsWords(name: string): string {
  return name
    .split(/[-_\s]+/)
    .filter((word) => word !== '')
    .map((word) => BRAND_WORDS.get(word.toLowerCase()) ?? word)
    .join(' ');
}

/** The name a bundled capability is given, by its key, or `undefined`. */
function platformNameFor(name: string): string | undefined {
  return CAPABILITY_NAMES.get(name.toLowerCase().replace(/\s+/g, ''));
}

/**
 * The last resort: a bundled capability's stated name (`code_execution` is `Code Execution`),
 * else the name read as words, its own letters kept (`my-lab_tool` is `my lab tool`).
 */
export function formatExtensionName(name: string): string {
  return platformNameFor(name) ?? readAsWords(name);
}

/**
 * What a caller knows about an extension. A bare string is a key with nothing else attached (a
 * load failure, a toast); an object is a config entry, which may also state its own display name.
 */
export interface ExtensionNameEntry {
  name: string;
  type?: string;
  display_name?: string | null;
}

export type ExtensionNameSource = string | ExtensionNameEntry;

/** Case, spaces, hyphens and underscores do not tell two spellings of one key apart. */
function squash(name: string): string {
  return name.toLowerCase().replace(/[\s_-]+/g, '');
}

/** The bundled capability a key names, by its id or by its name, or `null`. */
function builtInNameFor(key: string): string | null {
  const wanted = isA2uiName(key) ? 'a2ui' : squash(key);
  const match = builtInExtensionsData.find(
    (entry) => squash(entry.id) === wanted || squash(entry.name) === wanted
  );
  return match?.name ?? null;
}

/**
 * The display name for an extension, from the most specific source that has one:
 *
 *   1. for a `builtin` entry, the bundled capabilities' catalogue (`computercontroller` is
 *      `Biorouter Copilot`), and only when the catalogue does not know it, the entry's own
 *      `display_name`;
 *   2. the capability names (`Chat Recall`, `Workspace Control`), never for an installed entry;
 *   3. the bundled capabilities' catalogue again, for a bare key or a platform entry;
 *   4. the marketplace catalogue (`cdwagent` is `CDWAgent`), for anything that is not bundled;
 *   5. the name read as words, its own letters kept and brand words spelled as their makers
 *      spell them (`github` is `GitHub`), only when nothing above knows it.
 *
 * The marketplace lookup is for prose only and is as loose as `marketplaceEntryFor` is, so it
 * is never a reason to treat an extension as a different one. It reads the snapshot bundled with
 * the app unless the caller holds a fresher catalogue: a name changes far less often than a
 * version, and a synchronous answer is what lets a toast name its extension at all.
 */
export function extensionDisplayName(
  source: ExtensionNameSource,
  registry: BaamRegistry = FALLBACK_REGISTRY
): string {
  const entry: ExtensionNameEntry = typeof source === 'string' ? { name: source } : source;
  const type = entry.type;
  const bundled = type === 'builtin' || type === 'platform';
  // A string, or an entry that does not say what it is, may be either; an entry that says it is
  // an installed one (stdio, http, inline) is never a bundled capability, whatever it is called.
  const installed = type !== undefined && !bundled;

  if (type === 'builtin') {
    // The catalogue's name beats a stored one: a chat records the extensions it ran with, display
    // names included, so one from before a rename still says the legacy Computer Controller name
    // where the Extensions page, Settings and the pickers say `Biorouter Copilot` (V3-R2-6). A
    // stored name is kept only for a bundled entry the catalogue does not know, so it keeps its
    // own name.
    const catalogued = builtInNameFor(entry.name);
    if (catalogued) return catalogued;
    if (entry.display_name) return formatExtensionName(entry.display_name);
  }

  if (!installed) {
    // A platform name is a bundled capability's, so an entry that says it is an installed one is
    // not given it: `workspace` is as likely to be somebody's own MCP server as the capability.
    const platform = platformNameFor(entry.name);
    if (platform) return platform;

    const builtIn = builtInNameFor(entry.name);
    if (builtIn) return builtIn;
  }

  if (!bundled) {
    const listed = marketplaceEntryFor(registry, entry.name)?.name;
    if (listed) return listed;
  }

  return installed ? readAsWords(entry.name) : formatExtensionName(entry.name);
}
