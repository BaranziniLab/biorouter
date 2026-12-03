/**
 * The extension ids Biorouter has renamed, `from` -> `to`: the desktop's mirror
 * of `crates/biorouter/src/config/extension_renames.json`.
 *
 * ⚠ **A mirror, pinned by `extensionRenames.test.ts`, which reads the JSON.**
 * The table is the JSON; `crates/biorouter/src/config/extension_renames.rs`
 * reads it compiled in, and `landing/scripts/build-registry.mjs` reads it from
 * disk. The desktop keeps its own copy only because main-process and renderer
 * code does not import files from outside `ui/desktop`. Edit the two together.
 *
 * What the desktop uses it for: installing a bundle whose manifest still says
 * an old id (`gptragent.brxt` installs as `gptr`), knowing that a marketplace
 * row with the old id is installed under the new one, and the extension
 * updater's expected bundle names. It decides no privacy: both names of a
 * renamed private extension are in the private set
 * (`components/settings/extensions/extensionPrivacy.ts`).
 *
 * A row is never removed: old transcripts and workflows keep naming the old id.
 */

export interface ExtensionRename {
  /** The id the extension had before. Already a `nameToKey` key. */
  readonly from: string;
  /** The id it has now. */
  readonly to: string;
  readonly previous_ids?: readonly string[];
}

export const EXTENSION_RENAMES: readonly ExtensionRename[] = [
  { from: 'cdwagent', to: 'cdw' },
  { from: 'ucsfomopagent', to: 'ucsfomop' },
  { from: 'playwrightagent', to: 'biorouter-playwright' },
  { from: 'spokeagent', to: 'spoke' },
  { from: 'codegraphagent', to: 'biorouter-codegraph' },
  { from: 'benchlingagent', to: 'benchling' },
  { from: 'dnanexusagent', to: 'dnanexus' },
  { from: 'protocolsioagent', to: 'protocolsio' },
  { from: 'idcagent', to: 'idc' },
  { from: 'literatureagent', to: 'literature' },
  {
    from: 'chemoinformaticsagent',
    to: 'chemoinformatics-tools',
    previous_ids: ['chemoinformatics'],
  },
  { from: 'proteinstructureagent', to: 'proteinstructure' },
  { from: 'opentronsagent', to: 'opentrons' },
  { from: 'lamindbagent', to: 'lamindb' },
  { from: 'cellxgenecensusagent', to: 'cellxgenecensus' },
  { from: 'primekgagent', to: 'primekg' },
  { from: 'zoteroagent', to: 'zotero' },
  { from: 'markitdownagent', to: 'biorouter-markitdown' },
  { from: 'adaptyvbiofoundryagent', to: 'adaptyvbiofoundry' },
  { from: 'scientificwebresearchagent', to: 'scientificwebresearch' },
  { from: 'tamarindbioagent', to: 'tamarindbio' },
  { from: 'rowanmolecularmodelingagent', to: 'rowanmolecularmodeling' },
  { from: 'unifiedpublicdatabaselookupagent', to: 'publicbiodatabases' },
  { from: 'gptragent', to: 'gptr' },
  { from: 'opencomputeruseagent', to: 'biorouter-open-computer-use' },
  { from: 'biomcpagent', to: 'biorouter-biomcp' },
];

/** The same reduction as Rust's `name_to_key`: whitespace stripped, lowercased. */
function toKey(name: string): string {
  return name.replace(/\s+/g, '').toLowerCase();
}

/** The id an extension known as `name` has now: `gptragent` -> `gptr`. */
export function currentExtensionKey(name: string): string {
  const key = toKey(name);
  return (
    EXTENSION_RENAMES.find(({ from, previous_ids }) => from === key || previous_ids?.includes(key))
      ?.to ?? key
  );
}

/** Every id the extension known as `name` has had, its current id first. */
export function allExtensionKeys(name: string): string[] {
  const current = currentExtensionKey(name);
  const rename = EXTENSION_RENAMES.find(({ to }) => to === current);
  return rename ? [current, rename.from, ...(rename.previous_ids ?? [])] : [current];
}

/** True when `name` is an id that was renamed away (`gptragent`). */
export function isRenamedAway(name: string): boolean {
  const key = toKey(name);
  return currentExtensionKey(key) !== key;
}

/**
 * The folder and config name a bundle whose manifest says `manifestName` installs
 * under: the current id of a renamed one (`gptragent` installs as `gptr`), and
 * any other name exactly as the manifest declares it, case included (`BiorOffice`
 * stays `BiorOffice`). The file install modal asks it, and `brxt:install` asks it
 * again of the manifest it extracts, so a bundle cannot install under a name
 * its own manifest does not give.
 */
export function installedExtensionName(manifestName: string): string {
  return isRenamedAway(manifestName) ? currentExtensionKey(manifestName) : manifestName;
}

/** Whether two names are ids of the same extension, before or after a rename. */
export function sameExtension(a: string, b: string): boolean {
  return currentExtensionKey(a) === currentExtensionKey(b);
}
