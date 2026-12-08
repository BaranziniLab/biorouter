/**
 * The words of first run (codex simplicity redesign, R-34): the page's band and the setup panels a
 * provider row opens in place. Tests import these instead of retyping them.
 *
 * Help strings are InfoTip text: full sentences, at most two, about 160 characters. Labels and
 * buttons take no trailing period and no arrow. Toasts are sentence case with no exclamation mark.
 *
 * ⚠ Privacy copy is not here and never moves here: the tier notes (`providerOrdering.ts`), the
 * host-managed panel (`privacy/hostManagedModelCopy.ts`) and the non-private disclosure are their
 * own files, frozen by ruling.
 */

/** The first-run page's band (`ProviderGuard`). */
export const firstRunCopy = {
  /** The desktop's title: the same task, and the same words, as the `#/welcome` page. */
  title: 'Choose a provider',
  /** A browser served by `biorouter serve`, where the choice is the host's. */
  hostTitle: 'Get started',
  /** Into the app with no provider bound; the composer says why it cannot send. */
  skip: 'Explore Biorouter first',
  openCrew: 'Open Crew',
} as const;

/** Llama Server's panel (`LlamaServerInlineCard`), the row first run opens by default. */
export const llamaCopy = {
  model: 'Model',
  /**
   * The disclosure holding what the facts line leaves out: the ids, the paths, the fit. It says
   * "Advanced", the one word every disclosure on the first-run path says (Versa's form and every
   * Configure dialog too), with a `·` summary beside it (vision FR-R4-5: it read "Details" here,
   * "Advanced" on Versa and "Show 4 options" in a dialog).
   */
  advanced: 'Advanced',
  /** Only news is a status: a running server, or one that cannot start. */
  binaryMissing: 'llama-server binary not found',
  /**
   * Under that status: one instruction and the command, with the other ways out in an InfoTip
   * (owner, 2026-11-13). It was a two-sentence paragraph with the command and the variable inline.
   */
  binaryMissingInstruction: 'Install llama.cpp, for example with Homebrew:',
  binaryMissingCommand: 'brew install llama.cpp',
  binaryMissingTipLabel: 'the missing llama-server',
  binaryMissingTip:
    'A development build may ship without the bundled llama-server. You can also set BIOROUTER_LLAMACPP_BIN to its full path.',
  running: 'Running · ready',
  warmUpNeeded: 'Running · warm-up needed',
  checking: 'Checking Llama Server…',
  /** The one action, on the control ladder's 32px rung, with the size it will download. */
  start: 'Start',
  downloadAndStart: (size?: string) =>
    size ? `Download and start (${size})` : 'Download and start',
  resumeAndStart: (size: string) => `Resume and start (${size})`,
  warmUp: 'Warm up model',
  settingUp: 'Setting up…',
  use: 'Use Llama Server',
  connecting: 'Connecting…',
  ready: 'Local model ready',
  readyDetail: (model: string) => `Llama Server is running ${model} on your computer.`,
  /** The Details rows the Settings info dialog does not have; the rest share its labels. */
  download: 'Download',
  /** Where the fallback download stands, after its spec in the "Fallback download" row. */
  fallbackDownloaded: 'Downloaded',
  fallbackPartial: 'Partial',
  fallbackIfNeeded: 'Only if needed',
  /**
   * The confirmation before a start the daemon did not rate suitable: its sentence is the shared
   * memory warning (`llamaMemoryWarning`), said at the moment of decision.
   */
  confirmLoadTitle: (name?: string) => `Load ${name ?? 'this model'} anyway?`,
  confirmLoad: 'Load model',
  chooseAnother: 'Choose another model',
  confirmLoadFallback: 'This model may exceed the available GPU memory.',
  /**
   * The disclosure under that confirmation's sentence, holding what the memory figure means on
   * this kind of machine: the word Settings' Local models confirmation uses for the same fold.
   */
  why: 'Why?',
} as const;

/**
 * A memory warning (`llamaMemoryWarning`) split for a surface that says one thing up front: the
 * consequence (the figures and what may happen), and the sentence that says what the memory figure
 * means on this kind of machine (`acceleratorMemoryExplanation`), which folds behind "Why?". A
 * warning that does not carry that sentence stays whole. Settings' Local models confirmation folds
 * the same sentence the same way, so the two surfaces that say this warning agree.
 */
export function splitMemoryWarning(
  warning: string,
  meaning: string | null | undefined
): { consequence: string; meaning: string | null } {
  if (!meaning || !warning.includes(meaning)) return { consequence: warning, meaning: null };
  const consequence = warning
    .replace(meaning, '')
    .replace(/\s{2,}/g, ' ')
    .trim();
  return consequence ? { consequence, meaning } : { consequence: warning, meaning: null };
}

/** The institutional gateway form a Versa row opens in place (`InstitutionalSetupCard`). */
export const institutionalCopy = {
  apiKey: 'API key',
  accessKeyId: 'Access key ID',
  secretAccessKey: 'Secret access key',
  advanced: 'Advanced',
  /** What the closed disclosure holds: its fields' labels, joined with `·` as every summary is. */
  azureSummary: 'Endpoint · API version',
  bedrockSummary: 'Endpoint · Region',
  endpoint: 'Endpoint',
  apiVersion: 'API version',
  region: 'Region',
  /** A field's InfoTip: the config key it writes is machine text, so it is the tip, not the label. */
  savedAs: (key: string) => `Saved as ${key}.`,
  connect: 'Connect',
  connecting: 'Connecting…',
  /** The daemon's refusal is the sentence that says what is wrong, so it is shown as it came. */
  refused: (said: string) => `Could not connect: ${said}`,
  refusedPlain: 'Could not connect with these credentials.',
} as const;

/**
 * The coding agents' rows and panels (`codingAgentControls`). Each state says one instruction and
 * keeps its reason in an InfoTip beside it (vision FR-S-3); the command a person runs is a copy
 * field; errors and the pill stay visible.
 */
export const agentCopy = {
  /** The row's second line, in place of the daemon's long sentence. */
  rowSummary: (plan: string) => `Your ${plan} subscription · no API key`,
  notInstalled: 'Run this in a terminal, then choose Check again.',
  notInstalledTipLabel: 'installing',
  notInstalledTip: (key: string) =>
    `Installed somewhere unusual (nvm, volta, bun, asdf)? Set ${key} to its full path in Settings instead.`,
  signedOut: "Sign in with your subscription in a terminal, then choose I've signed in.",
  signedOutTipLabel: 'signing in',
  signedOutTip:
    'Biorouter does not perform the sign-in. The credential stays between you and the vendor and never passes through Biorouter.',
  /** Signed in with an API key: not a fault, so an instruction with two ways out. */
  apiKeyLead: 'Sign in with your subscription, or use the metered',
  apiKeyTail: 'provider under API providers.',
  apiKeyTipLabel: 'API key sign-in',
  apiKeyTip:
    'With an API key a run would bill per token. This provider removes API credentials from the CLI it starts, so it cannot run that way.',
  indeterminate: 'Biorouter could not tell whether this CLI is usable.',
  /** The panel's version line: "Version 2.1.283 · Max plan · ada@example.edu" (FR-R3-6). */
  version: 'Version',
  /** A CLI found on disk that printed no version. */
  installed: 'Installed',
  plan: (name: string) => `${name} plan`,
  checkAgain: 'Check again',
  signedIn: "I've signed in",
  checking: 'Checking…',
  openTerminal: 'Open a terminal here',
  hideTerminal: 'Hide terminal',
  use: (name: string) => `Use ${name}`,
  connecting: 'Connecting…',
  retryConfiguration: 'Retry configuration',
  checkingConfiguration: 'Checking configuration…',
  couldNotCheck: 'Could not check',
  tryAgain: 'Try again',
  /** The CLI's installer, run by main only after this button, on this computer. */
  install: 'Install',
  installing: 'Installing…',
  installFailed: 'The install did not finish.',
  /** The vendor's own updater, run only after this button (a person's proof). */
  update: 'Update',
  updating: 'Updating…',
  updateFailed: 'The update could not be started.',
  /** Why Update cannot work in a `biorouter serve` browser, said before it is touched. */
  updateUnavailableInBrowser:
    'Updating needs the desktop app. On the server, run the command in a terminal.',
  /** The model list's notes, worded the same in the model menu and `biorouter configure`. */
  catalogLastSignIn: 'the list from your last sign-in',
  catalogBuiltIn: "Biorouter's built-in list",
  catalogSignedOut: (name: string, whose: string) =>
    `${name} is not signed in, so this is ${whose}.`,
  catalogDidNotAnswer: (name: string, whose: string) =>
    `${name} did not list its models, so this is ${whose}.`,
  catalogRefreshing: (name: string, whose: string) =>
    `${name} is still listing its models, so this is ${whose}.`,
  catalogDefaultNotOffered: (model: string, name: string) =>
    `${model} is not offered for this account, so ${name}'s own default is first.`,
  /** A row's mark: the CLI's own default, when another row leads. */
  catalogCliDefault: (name: string) => `${name}'s default`,
  /** A row's mark: the CLI names a newer model for this one. */
  catalogOlder: 'Older',
} as const;

/** The key detector at the top of Public's API providers (`CommercialSetupCard`). */
export const commercialCopy = {
  apiKey: 'API key',
  /**
   * The key field's InfoTip. It used to run the whole detectable list into the clause ("…, OpenAI,
   * z.ai, Xiaomi MiMo and Biorouter detects the provider.", vision FR-R3-4): the first three names
   * now stand for the rest, and the no-match error still names them all.
   */
  help: (supported: readonly string[]) => {
    const named = supported.slice(0, 3);
    const more = supported.length > named.length;
    const list =
      named.length <= 1
        ? (named[0] ?? 'a listed provider')
        : more
          ? `${named.join(', ')} or another listed provider`
          : `${named.slice(0, -1).join(', ')} or ${named[named.length - 1]}`;
    return `Paste a key from ${list}; Biorouter detects which.`;
  },
  detect: 'Detect provider',
  detecting: 'Detecting…',
  detected: (provider: string) => `Detected ${provider}`,
  detectedDetail: (model: string, count: number) => `${model} · ${count} models available`,
  errors: {
    timeout: {
      title: 'Detection timed out',
      detail: 'The provider took too long to respond. Check your connection and try again.',
    },
    network: {
      title: 'Could not reach the provider',
      detail: 'A network error occurred while validating the key. Check your connection.',
    },
    configuration: {
      title: 'Could not save provider',
      detail: 'The key was valid, but Biorouter could not save the provider configuration.',
    },
    invalidKey: {
      title: 'Key was rejected',
      detail:
        "The key matched a provider but was rejected. Check that it's complete, active and has credit.",
    },
    noMatch: (supported: string) => ({
      title: 'Could not detect provider',
      detail: `This key didn't match a supported provider (${supported}). Pick yours from the list below.`,
    }),
  },
} as const;

/**
 * Ollama's panel (`OllamaInlineCard`). Sentence case, and no exclamation marks in a toast.
 *
 * The models are the daemon's recommendations (`GET /ollama/recommended`), never a tag written
 * here. Every status names a host the user chose, so "not detected" says where it looked.
 */
export const ollamaCopy = {
  checking: 'Checking for Ollama…',
  checkingModels: 'Checking for models…',
  /** "Ollama not detected", or "Ollama not detected at http://127.0.0.1:11500" for a chosen host. */
  notDetected: (host?: string) => `Ollama not detected${host ? ` at ${host}` : ''}`,
  /**
   * "Ollama running", or "Ollama running at http://127.0.0.1:11500" for a chosen host. Whether the
   * chosen model is pulled is its option's word in the picker ("Installed", "Needs download"); the
   * status used to say it again with the model's tag (principles 4 and 10).
   */
  running: (host?: string) => `Ollama running${host ? ` at ${host}` : ''}`,
  /**
   * The first word of the status line on a server the provider's tier makes Public (another
   * computer, or `0.0.0.0`): the row sits under Local, whose tier line says nothing leaves this
   * machine, so the panel says it first. The note under it says what that means.
   */
  publicTier: 'Public',
  /**
   * The public server's privacy note, in two layers (owner, 2026-11-13; design.md 9.16). The
   * consequence is always visible (principle 2: it is a privacy disclosure); what counts as this
   * computer and what is sent are the InfoTip at its end. Together they say every word the one
   * paragraph said ("public, not private: it counts only localhost, 127.0.0.1 and ::1 as this
   * computer. Chats send their prompts and files to that server, and a private chat cannot use it").
   */
  publicNoteShort: (host: string) =>
    `Biorouter treats the Ollama server at ${host} as public, so a private chat cannot use it.`,
  publicTierTipLabel: 'public Ollama servers',
  publicTierTip:
    'Only localhost, 127.0.0.1 and ::1 count as this computer. Chats send their prompts and files to any other server.',
  /** A server this screen cannot ask (the CSP admits only 127.0.0.1): this computer's, at ::1. */
  atHost: (host: string) => `Ollama at ${host}`,
  /** The same, on another computer. */
  onAnotherComputer: (host: string) => `Ollama on another computer · ${host}`,
  /**
   * A server this screen cannot ask: one instruction, with its reason in an InfoTip (vision
   * FR-S-3). It was a three-sentence paragraph that named the host a third time.
   */
  remoteInstruction: 'Pull the model on that server first, then check again.',
  remoteTipLabel: 'pulling on that server',
  remoteTip:
    'Biorouter checks this server from its daemon. Download the model on that server, then check again; this screen cannot download it there.',
  pullCommand: (tag: string) => `ollama pull ${tag}`,
  /** The daemon answered with nothing usable; a refusal is shown in its own words instead. */
  noRecommendations: 'Biorouter could not read its recommended Ollama models.',
  tryAgain: 'Try again',
  model: 'Model',
  /**
   * An option of the Model picker: "Qwen3.8 27B (recommended) · ~18 GB · Needs download", the
   * Llama Server picker's words. A server this screen cannot ask has no state word: it is not
   * guessed.
   */
  recommended: (name: string) => `${name} (recommended)`,
  approxSize: (gb: number) => `~${gb} GB`,
  installed: 'Installed',
  needsDownload: 'Needs download',
  install: 'Install Ollama',
  waiting: 'Waiting for Ollama to start…',
  /** The model's name is in the picker above; the button says what it does and its size. */
  downloadModel: (gb: number) => `Download model (~${gb} GB)`,
  downloading: (tag: string) => `Downloading ${tag}…`,
  startingDownload: 'Starting download…',
  use: 'Use Ollama',
  connecting: 'Connecting…',
  detectedToast: 'Ollama is running',
  detectedToastDetail: 'You can connect to it now.',
  downloadedToast: 'Model downloaded',
  downloadedToastDetail: (name: string, tag: string) => `${name} (${tag}) is ready in Ollama.`,
  downloadFailed: 'Download failed',
  /** Ollama's own reason: a failed pull used to be reported as a download. */
  downloadFailedDetail: (tag: string, reason: string) =>
    `Ollama could not download ${tag}: ${reason}`,
  connectedToast: 'Connected to Ollama',
  connectedToastDetail: (model: string) => `Chats start on ${model}.`,
  connectFailed: 'Connection failed',
  connectFailedDetail: (reason: string) => `Could not connect to Ollama: ${reason}`,
} as const;

/**
 * A stored Claude Code or Codex account's sign-in (provider accounts, Change 4): the body shared
 * by the account dialog, the account row and a chat's sign-in card. One needed line each; the
 * reasons sit behind an InfoTip.
 */
export const accountSignInCopy = {
  /** The vendor whose page the sign-in opens, by provider. */
  vendor: (provider: string) => (provider === 'codex' ? "OpenAI's" : "Claude's"),
  /** The plan a Claude Code or Codex account in Biorouter runs on. */
  planOf: (provider: string) => (provider === 'codex' ? 'ChatGPT' : 'Claude'),
  notChecked: 'Not checked yet',
  notInstalled: (cli: string) => `${cli} is not installed on this computer.`,
  notSignedIn: 'Not signed in',
  signedInAs: (who: string, plan: string | null) =>
    plan ? `Signed in as ${who} · ${plan}` : `Signed in as ${who}`,
  /** A signed-in account whose address the daemon did not report. */
  someone: 'your account',
  apiKey: (cli: string, plan: string) =>
    `Signed in with an API key. ${cli} accounts in Biorouter use your ${plan} plan; sign out and sign in with your plan.`,
  unknown: 'Biorouter could not tell whether this account is signed in.',
  sameAccount: (other: string) => `Same account as ${other}.`,
  signIn: 'Sign in',
  /** The copy button's name: "Copy sign-in command". */
  commandLabel: 'sign-in command',
  recheck: 'Check again',
  checking: 'Checking…',
  /** Where the button cannot work: no in-app terminal, a browser, no bundled CLI. */
  runItYourself: 'Run this in a terminal on the computer running Biorouter.',
  helpLabel: 'signing in',
  help: (vendor: string) =>
    `The sign-in opens ${vendor} own page in your browser. Biorouter never sees your password or the token.`,
  /** macOS keys a Claude Code sign-in to the folder's path (the Keychain item's name). */
  helpMovingSignsOut: "On macOS, moving Biorouter's data folder signs this account out.",
  /** The sign-in pane's dialog. */
  dialogTitle: (name: string) => `Sign in to ${name}`,
  waiting: (vendor: string) =>
    `Finish signing in on ${vendor} page. This checks every few seconds.`,
  ended: 'The sign-in program ended.',
  stoppedWaiting: 'Stopped checking. Choose Check again once you have signed in.',
  close: 'Close',
  done: 'Done',
  signOut: 'Sign out',
  signOutTitle: (name: string) => `Sign ${name} out?`,
  signOutMessage: (name: string) =>
    `Signs ${name} out on this computer. Chats on it stop until you sign in again.`,
  signOutConfirm: 'Sign out',
  signOutFailed: 'Could not sign the account out.',
  cancel: 'Cancel',
  /** The account dialog for a new Claude Code or Codex account. */
  addTitle: (cli: string) => `Add another ${cli} account`,
  addLine: (vendor: string) =>
    `Biorouter keeps this account in its own folder. You sign in on ${vendor} own page.`,
  addAndSignIn: 'Add and sign in',
  /** The same dialog in a browser connected to `biorouter serve`, which cannot run a sign-in. */
  addInTerminal:
    'Run this in a terminal on the computer running Biorouter. It adds the account and prints its sign-in command; run that too, then choose Check again.',
  /** The copy button's name: "Copy add command". */
  addCommandLabel: 'add command',
  addNotFoundYet: (name: string) =>
    `No account named ${name} yet. Run the command above, then choose Check again.`,
  namePlaceholder: 'For example, Lab',
  /** A removal whose sign-out did not finish (the daemon's 424). */
  removeAnyway: 'Remove anyway',
  removeAnywayLine:
    'The sign-in may keep working until it ends; you can end it from your Claude account settings.',
  removeAnywayLineCodex:
    'The sign-in may keep working until it ends; you can end it from your ChatGPT account settings.',
} as const;
