/** `a`, `a and b`, `a, b and c`. */
function joinWithAnd(items: string[]): string {
  if (items.length <= 1) return items.join('');
  return `${items.slice(0, -1).join(', ')} and ${items[items.length - 1]}`;
}

/**
 * Every visible string the Skills view and its two dialogs render, in one place.
 *
 * Tests import these rather than restating them (Crew's `copy.ts` pattern;
 * implementation spec §1, copy rules): sentence case, "Biorouter", "chat", the
 * typographic ellipsis, no dashes as punctuation.
 */
export const SKILLS_COPY = {
  title: 'Skills',
  info: 'Instructions Biorouter follows when a task calls for them. What you turn on or off here applies to every new chat; to change one chat, use + in its composer.',

  /** The full name remains available even when the placeholder shortens. */
  filterLabel: 'Search skills and the marketplace',

  /** The band's one primary: "Add <thing>", like Extensions' (`extensions/copy.ts`). */
  add: 'Add skill',
  browse: 'Browse the marketplace',
  bulk: 'Install multiple skills…',
  fromSource: 'From a repository or .zip…',
  write: 'Write a skill…',

  /** The provenance groups. The caps style uppercases them; the count follows. */
  groups: {
    biorouter: 'Biorouter',
    extension: (extension: string) => `From ${extension}`,
    /** One group for all of them; each row names its own. */
    extensions: 'From your extensions',
    other: 'From other agents',
    project: 'From this project',
    matches: 'Matches',
  },

  /**
   * One line when choices saved before a move (for a skill's old name, or for
   * the bundle it sat in) now decide the skill that replaced it. `moves` pairs
   * each old name with its replacement.
   */
  movedChoices: (moves: Array<[string, string]>) =>
    `Moved: ${moves.map(([from, to]) => `${from} is now ${to}`).join('; ')}. Choices saved before the move apply there.`,

  /**
   * One line when skills stay off for every new chat because a bundle an old name of theirs sat
   * in is switched off (the row's `keptOffBy`), so their own switch cannot turn them on. `rows`
   * pairs each name with the bundles keeping it off, both as the list shows them. Not red: nothing
   * failed, and the line names what to switch.
   */
  keptOff: (rows: Array<[string, string[]]>) => {
    const byBundles = new Map<string, { names: string[]; bundles: string[] }>();
    for (const [name, bundles] of rows) {
      const key = JSON.stringify(bundles);
      const group = byBundles.get(key) ?? { names: [], bundles };
      group.names.push(name);
      byBundles.set(key, group);
    }
    return [...byBundles.values()]
      .map(({ names, bundles }) => {
        const who = joinWithAnd(names);
        const stay = names.length === 1 ? 'stays' : 'stay';
        const which =
          bundles.length === 1
            ? `the ${bundles[0]} bundle is`
            : `the ${joinWithAnd(bundles)} bundles are`;
        return `${who} ${stay} off while ${which} off.`;
      })
      .join(' ');
  },
  keptOffTipLabel: 'why it stays off',
  keptOffTip:
    'A skill that moved into it was in that bundle, and switching the bundle off still applies to it. Switch the bundle on, or switch the skill on in a chat.',
  /** The title of the toast a switch that could not turn a skill on shows, with `keptOff`. */
  keptOffTitle: 'Still off',

  /** The `⋯` button's name: every row has one, so each says whose it is. */
  moreActionsNamed: (name: string) => `More actions for ${name}`,
  openFolder: 'Open folder',
  copySkillMd: 'Copy SKILL.md',
  delete: 'Delete…',
  /** A skill whose folder is a link: only the link can go. */
  removeLink: 'Remove link…',

  bundleSummary: (count: number) => `${count} skill${count === 1 ? '' : 's'}`,
  /** What to type in a chat to load the skill. */
  command: 'Command',
  /** The skill a bundle hands a task to first. */
  entryPoint: 'Entry point',
  /** A listing's version and members come from the catalog the app shipped with, so both say so. */
  marketVersion: (version: string) => `${version} in the bundled catalog`,
  marketMembers: 'Active skills in the bundled catalog',

  emptyTitle: 'No skills yet',
  emptyDescription: 'Add one from the marketplace, a repository or a .zip file.',
  noMatchTitle: 'No matching skills',
  noMatchDescription: 'Try a different name, description or package.',

  notSaved: (error: string) => `The change was not saved: ${error}`,
  /** Read before every write, so a file that cannot be read is never written over. */
  choicesUnreadable: 'your saved skill choices could not be read.',
  packageRemoved: 'Package removed',
  skillDeleted: 'Skill deleted',
  deleteFailed: 'Delete failed',
  deleteFailedFallback: 'Could not remove it',
  copied: 'SKILL.md copied',
  copyFailed: 'Copy failed',
  copyFailedMessage: 'Could not copy to the clipboard',

  confirmDeletePackageTitle: (name: string) => `Delete package "${name}"?`,
  confirmDeleteSkillTitle: (name: string) => `Delete "${name}"?`,
  /**
   * One line each (design.md 9.16): what goes, and that it cannot be undone. That is the
   * consequence of an irreversible action, so all of it stays the dialog's visible message.
   */
  confirmDeletePackageMessage: (count: number) =>
    `This removes all ${count} skills in this package from disk and cannot be undone.`,
  confirmDeleteSkillMessage: 'This removes the skill folder from disk and cannot be undone.',
  /**
   * One line: a removal deletes the routine copies with the skill and keeps the saved copies of
   * the person's own edits, which stay listed here to put back or delete. "Earlier", because each
   * was taken when an update replaced the edits: edits made since then are not in it.
   */
  confirmDeleteKeepsEditedCopies: (count: number) =>
    `${count} earlier ${count === 1 ? 'copy' : 'copies'} of your edits ${count === 1 ? 'is' : 'are'} kept; delete ${count === 1 ? 'it' : 'them'} on the Skills page.`,
  confirmRemoveLinkTitle: (name: string) => `Remove the link to "${name}"?`,
  confirmRemoveLinkMessage: (folder: string) =>
    `This removes the link in ${folder}. The skill's own folder stays where it is.`,
  confirmRemoveLink: 'Remove link',
  linkRemoved: 'Link removed',
  confirmDeletePackage: 'Delete package',
  confirmDelete: 'Delete',
  cancel: 'Cancel',
} as const;

export const ADD_SKILL_COPY = {
  title: 'Add skill',
  repositoryLabel: 'From a repository',
  repositoryHelp:
    'A repository holding several skills stays one package, with its own name and entry point.',
  repositoryPlaceholder: 'https://github.com/owner/repo',
  lookUp: 'Look up',
  dropZone: 'Drop a .zip here',
  /** The drop zone's name: it also opens a file chooser, which the visible line does not say. */
  dropZoneName: 'Drop a .zip here, or choose a file',
  cancel: 'Cancel',
  install: 'Install',
  installing: 'Installing…',
  installSkill: 'Install skill',
  installSkills: (n: number) => `Install ${n} skills`,
  installSeparately: 'Install separately',
  installBundle: 'Install as one bundle',
  installFailed: 'Install failed',
  installed: (n: number) => `Installed ${n} skill${n === 1 ? '' : 's'}`,
  fileCount: (n: number) => `${n} file${n === 1 ? '' : 's'}`,
  entryPoint: (name: string) => `Entry point: ${name}`,
  /**
   * A refusal, so its reason is the visible line; how to install the skill on that machine folds
   * under it, with the command as a value to copy (the .brxt dialog's `noLocalPath*` pattern).
   */
  remoteDaemon: 'Biorouter is running on another machine, so it cannot read a file you drop here.',
  remoteDaemonHow: 'How to install it on that machine',
  remoteDaemonSteps: 'Copy the skill onto that machine, then run this command there:',
  remoteDaemonCommand: 'biorouter skill install <path>',
  remoteDaemonCommandLabel: 'install command',
  remoteDaemonUrl: 'Or paste a repository URL above.',
  requestFailed: 'the request failed.',
} as const;

export const CUSTOM_SKILL_COPY = {
  title: 'Write a skill',
  help: 'Name and description are required. Saved as a folder with SKILL.md in Biorouter Skills.',
  editorLabel: 'SKILL.md',
  invalid: 'Add YAML frontmatter with a name and a description.',
  cancel: 'Cancel',
  save: 'Save skill',
  saving: 'Saving…',
  saved: 'Skill saved',
  saveFailed: 'Save failed',
  couldNotWrite: (path: string) => `Could not write to ${path}`,
  /**
   * A refused save, one line each, and nothing is written. A shipped name would overwrite
   * Biorouter's own file until the seeder put it back, losing the person's text; an installed
   * name would overwrite or shadow a skill they already have.
   */
  shipped: (name: string) => `Biorouter ships a skill named ${name}. Choose another name.`,
  exists: (name: string) => `A skill named ${name} is already installed. Choose another name.`,
  cannotCheck: 'Could not read your installed skills to check this name. Try again.',
} as const;

/**
 * Every visible string the skill update surfaces render (docs/extensions/skill-updates.md): the
 * row's quiet version and its InfoTip, the strip above the list, the row and page menus, the
 * history dialog and the notices. No success toast for an automatic update.
 */
export const SKILL_UPDATES_COPY = {
  /** The quiet version after a BAAM item's name. */
  version: (version: string) => `v${version}`,
  /** The InfoTip beside the version. */
  infoLabel: (name: string) => `updates for ${name}`,
  automatic: 'Updates automatically from BAAM.',

  /** The strip above the list when something waits for the person. */
  needYou: (count: number) => `${count} skill${count === 1 ? ' needs' : 's need'} you.`,
  review: 'Review',
  showAll: 'Show all',

  /** The row's two actions for a waiting item. */
  update: 'Update',
  switch: 'Switch',
  keepMine: 'Keep my version',
  updateNamed: (name: string) => `Update ${name}`,
  switchNamed: (name: string) => `Switch ${name}`,
  keepMineNamed: (name: string) => `Keep my version of ${name}`,

  /** The row menu. */
  checkNow: 'Check for updates',
  stop: 'Stop automatic updates',
  resume: 'Resume automatic updates',
  restore: 'Restore previous version',
  restoreFrom: (when: string, what: string) => `${when} · ${what}`,
  replace: 'Replace with the BAAM version',
  deleteSaved: 'Delete saved copies',
  deleteSavedTitle: (name: string) => `Delete saved copies of ${name}?`,
  deleteSavedMessage: (count: number) =>
    `This deletes ${count} saved ${count === 1 ? 'copy' : 'copies'} from disk and cannot be undone. The skill itself stays as it is.`,
  deleteSavedConfirm: 'Delete',
  deletedSaved: 'Saved copies deleted.',

  /** Saved copies of skills that are no longer installed. */
  leftoverTitle: 'Saved copies of removed skills',
  leftoverInfo:
    'Copies of your edits Biorouter kept when it replaced these skills. Removing a skill keeps them; put one back or delete it.',
  leftoverRestore: 'Put back',
  leftoverRestoreNamed: (name: string) => `Put back ${name}`,
  leftoverDeleteNamed: (name: string) => `Delete saved copies of ${name}`,
  leftoverCount: (count: number) => `${count} saved ${count === 1 ? 'copy' : 'copies'}`,

  /** The page menu. */
  pageMenu: 'More skill actions',
  checkAll: 'Check for skill updates',
  history: 'Update history',

  /** One line per state, when the engine gave no sentence of its own. */
  state: {
    upToDate: 'Up to date with BAAM.',
    updated: 'Updated from BAAM.',
    adopted: 'Linked to its BAAM release, so it updates automatically.',
    adoptedUpdated: 'Updated from BAAM. The earlier copy is kept as a backup.',
    switched: 'Switched to the skill that replaced it.',
    updateListed: 'A newer release is listed. Biorouter updates it once it can reach BAAM.',
    superseded: 'Replaced in BAAM by another skill.',
    changedLocally: 'You changed your copy, so it was not updated.',
    switchWaiting: 'Another skill holds the name of the skill that replaced it.',
    newerThanBaam: "Your copy is newer than BAAM's, so it is left as it is.",
    waitingForBaam: 'BAAM lists a release that is not published yet. Biorouter tries again later.',
    failed: 'The last update failed.',
    retired: 'Retired from BAAM. It keeps working and gets no more updates.',
    notListed: 'BAAM no longer lists this skill. It keeps working.',
    notInRelease: "No longer part of its bundle's release. It stays installed.",
    notTracked:
      'Nothing shows this copy came from BAAM, so it is not updated. Replace it with the BAAM version to get updates.',
    stopped: 'Automatic updates are off.',
  },
  available: (version: string) => `${version} is available.`,

  /** The history, as one line each. */
  historyResult: {
    updated: 'Updated',
    adopted: 'Linked to BAAM',
    adoptedUpdated: 'Updated, earlier copy kept',
    switched: 'Switched',
    restored: 'Restored a backup',
    kept: 'Kept your version',
    heldChanged: 'Not updated: you changed it',
    heldNewer: 'Not updated: your copy is newer',
    waitingForBaam: 'Waiting for BAAM',
    failed: 'Update failed',
    retired: 'Retired from BAAM',
    stopped: 'Automatic updates stopped',
    resumed: 'Automatic updates resumed',
  },
  fromTo: (from: string | null, to: string | null) =>
    from && to && from !== to ? `${from} to ${to}` : (to ?? from ?? ''),
  historyTitle: 'Update history',
  historyEmpty: 'No skill has been updated yet.',
  historyClose: 'Close',
  historyFailed: 'Could not read the update history.',

  /** Backup reasons, as the restore menu names them. */
  backupReason: {
    update: 'before an update',
    adopted: 'before linking to BAAM',
    switch: 'before a switch',
    changed: 'your changed copy',
    restore: 'before a restore',
    replaced: 'before a replace',
  },

  /** What a person's action reports. */
  checkedNothing: 'Every BAAM skill is up to date.',
  checkedTitle: 'Skills checked',
  offline: 'BAAM could not be reached. Biorouter tries again later.',
  deferred: 'A chat is running. Updates apply once it finishes.',
  restored: 'Previous version restored. Automatic updates are off for it.',
  replaced: 'Replaced with the BAAM version. Your copy is kept as a backup.',
  actionFailed: (name: string) => `Could not change ${name}`,

  /** The notices toast. */
  noticeChangedTitle: (count: number) =>
    count === 1 ? 'A skill update needs you' : `${count} skill updates need you`,
  noticeFailedTitle: (count: number) =>
    count === 1 ? 'A skill could not be updated' : `${count} skills could not be updated`,
  noticeReview: 'Review',
} as const;
