import type { RowState } from '../../api';

/**
 * The words of the Models page (`/models`, models page design PR 2). Tests import these instead of
 * retyping them.
 *
 * Help strings are InfoTip text: full sentences, at most two. Labels take no trailing period.
 * A failure is said in ink, never red (design.md 9.14): the words and the glyph carry it.
 */
export const modelsPageCopy = {
  title: 'Models',
  info: 'Set up and check every model Biorouter uses. A check sends one short request and reports each step.',
  checkAll: 'Check all',
  /** The band's primary while the page's check runs. */
  stop: 'Stop',
  more: 'More model actions',
  addCustomProvider: 'Add custom provider…',
  openDocs: 'Open provider documentation',
  docsUrl: 'http://biorouter.ucsf.edu/docs',
  loading: 'Loading models',
  loadFailed: (reason: string) => `Couldn’t read the models. ${reason}`,
  startFailed: (reason: string) => `Couldn’t start the check. ${reason}`,
  stopFailed: (reason: string) => `Couldn’t stop the check. ${reason}`,
} as const;

export const inUseCopy = {
  section: 'In use',
  help: 'The models Biorouter starts on. A chat can switch its own model from its composer without changing these.',
  /** The default model row: the model new chats start on. */
  newChats: 'New chats',
} as const;

export const chatModelsCopy = {
  section: 'Chat models',
  help: 'Providers a chat can run on. Set one up, then check that it answers.',
  /** The disclosure under the Local tab that holds the downloaded local files. */
  downloaded: (count: number) => `Downloaded models (${count})`,
} as const;

export const decisionModelsCopy = {
  section: 'Decision models',
  help: 'Small models that judge a chat’s turns for its monitors. They run beside the chat model.',
  install: 'Install…',
  installName: 'Install a decision model',
  /** DR-33: which decision models a chat counts is chosen in that chat. */
  monitorsLine: 'A chat’s monitors are chosen in that chat’s Monitors dialog.',
  empty: 'No decision models installed.',
  dialogTitle: 'Install a decision model',
  /** A Clef model on Llama Server that has its image projector. */
  readsImages: 'Reads images',
  delete: 'Delete',
  confirmDelete: {
    title: 'Delete this decision model?',
    message: (model: string, size: string) =>
      `${model}’s files${size ? `, about ${size},` : ''} are deleted. Download on its row gets them again.`,
    confirm: 'Delete',
    cancel: 'Cancel',
  },
  deleteFailed: 'Could not delete the decision model',
  /** A Clef file found not to match its published digest; the daemon's sentence sits in the InfoTip. */
  fileMismatch: 'Its files do not match the published ones',
  downloadAgain: 'Download again',
  downloadAgainFailed: 'Could not download the decision model again',
  /** A Clef model on Llama Server that is not on this computer yet: its row's one action. */
  notDownloaded: 'Not downloaded',
  partlyDownloaded: 'Partly downloaded',
  download: (size: string) => `Download (${size})`,
  downloadName: (model: string, size: string) => `Download ${model}, about ${size}`,
  downloadFailed: 'Could not start the download',
  more: (model: string) => `More actions for ${model}`,
} as const;

/** The provider of the Clef decision models on the bundled Llama Server. */
export const LLAMACPP_DECISION_PROVIDER = 'llamacpp_decision';

/** The status chip's word for each row state (one vocabulary, design "One status vocabulary"). */
export const statusWords: Record<RowState, string> = {
  not_set_up: 'Not set up',
  not_checked: 'Not checked',
  checking: 'Checking…',
  works: 'Works',
  limited: 'Limited',
  needs_attention: 'Needs attention',
  signed_out: 'Signed out',
};

/**
 * A row's tier words (`tierWords`), shown where no catalog tab says them: Check all's list, the
 * decision model rows and a row's inline confirm. The tier labels are `PrivacyBadge`'s, and the
 * place is the affiliation chip's word for a local model.
 */
export const tierCopy = {
  public: 'Public',
  private: 'Private',
  onThisMachine: 'On this machine',
} as const;

export const rowCopy = {
  check: 'Check',
  /** A Check button's accessible name: a list of rows is not a list of buttons called Check. */
  checkName: (name: string) => `Check ${name}`,
  checkAnyway: 'Check anyway',
  cancel: 'Cancel',
  /** A chip's accessible name. */
  statusName: (name: string, status: string) => `${name}: ${status}. Show the last check`,
  /** On a `serve` browser without private standing: the row cannot be checked from here. */
  browserPrivate: (id: string) =>
    `Check it from the Biorouter app, or run \`biorouter models check ${id}\` on the server`,
  /** A local model whose server is answering a chat (TargetPhase `waiting`). */
  waiting: 'Waiting for the chat’s reply to finish',
} as const;

export const readoutCopy = {
  label: (name: string) => `${name}, last check`,
  steps: 'Last check',
  notChecked: 'Not checked since its settings last changed.',
  notSetUp: 'Set it up first, then check it.',
  checkedAgo: (ago: string) => `Checked ${ago}`,
  running: (step: string | null | undefined) => (step ? `Checking: ${step}` : 'Checking…'),
  fix: 'Fix',
  checkAgain: 'Check again',
  stepsLabel: 'Steps',
} as const;

export const checkAllCopy = {
  title: 'Check these models',
  cost: 'Sends one short request to each paid provider checked (about 300 tokens each).',
  check: 'Check',
  cancel: 'Cancel',
  leftOut: 'Left out',
  nothing: 'Nothing is set up to check yet.',
  listLabel: 'Models to check',
} as const;

/** A check's row in a chat (`ModelCheckToolSummary`). The verbs are `toolRowLabel`'s gerunds. */
export const modelCheckRowCopy = {
  checking: (name: string | null, count: number) =>
    name
      ? `Checking ${name}`
      : count === 1
        ? 'Checking a model'
        : count > 1
          ? `Checking ${count} models`
          : 'Checking models',
  settingUp: (name: string | null) => `Setting up ${name ?? 'a provider'}`,
  reading: 'Reading model checks',
  /** The list's accessible name, when it lists models rather than one model's steps. */
  list: 'Models checked',
  /** A model whose check was stopped. */
  stopped: 'Stopped',
  /** A call that answered before its check ended. */
  unfinished: 'The check was still running.',
  /** The finished row's counts: "3 work", or "2 need attention, 1 stopped". */
  count: {
    working: (count: number) => `${count} ${count === 1 ? 'works' : 'work'}`,
    attention: (count: number) => `${count} ${count === 1 ? 'needs' : 'need'} attention`,
    stopped: (count: number) => `${count} stopped`,
  },
} as const;

const plural = (count: number, unit: string) => `${count} ${unit}${count === 1 ? '' : 's'}`;

/** "just now", "5 minutes ago", "3 days ago": how long ago a check ran. */
export function checkedAgo(at: string, now: number = Date.now()): string {
  const then = Date.parse(at);
  if (!Number.isFinite(then)) return 'at an unknown time';
  const seconds = Math.max(0, Math.round((now - then) / 1000));
  if (seconds < 60) return 'just now';
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${plural(minutes, 'minute')} ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `${plural(hours, 'hour')} ago`;
  return `${plural(Math.round(hours / 24), 'day')} ago`;
}
