/**
 * Fixed words for a chat's model step card (`ModelStepCard`, models page design PR 5). Card copy
 * is this fixed text plus the daemon's own values, each passed through `sanitizeDisplayText`;
 * nothing the model wrote reaches a card.
 *
 * A card shows the one line a person needs and folds the rest behind an info icon (design.md
 * 9.16). Help strings are at most two sentences.
 */
export const modelStepCopy = {
  installTitle: (name: string) => `Install ${name}?`,
  /** An install card whose name did not survive sanitising. */
  thisTool: 'this tool',
  signInTitle: (name: string) => `Sign in to ${name}`,
  /** A stored account before its name is read: "Claude Code account lab". */
  accountFallback: (cli: string, account: string) =>
    `${cli} account ${account.slice(account.indexOf('@') + 1)}`,
  /** Under an install card whose button runs here. */
  runsHere: 'Runs on this computer.',
  /** Behind the install title's info icon. */
  installHelpLabel: 'installing',
  installHelp:
    "It downloads from the vendor and runs with your account's permissions. The chat checks for it and carries on once it is found.",
  /** A command that needs sudo, or a daemon on another computer: the person runs it. */
  runItYourself: 'Run this in a terminal on the computer Biorouter runs on.',
  sudoHelpLabel: 'sudo',
  sudoHelp: 'It asks for your password through sudo, so Biorouter never runs it for you.',
  /** Ollama on macOS and Windows: an application, not a command. */
  downloadLead: 'Download and open the app. The chat carries on once it is found.',
  openDownloadPage: 'Open the download page',
  install: 'Install',
  installing: 'Installing…',
  installed: 'Installed. The chat carries on.',
  installFailed: 'The install did not finish.',
  openTerminal: 'Open in terminal',
  hideTerminal: 'Hide terminal',
  /** A sign-in card while the coding agent's status is read. */
  reading: 'Checking…',
  signedIn: 'Signed in. The chat carries on.',
  signInLead: 'Sign in with your subscription in a terminal.',
  signInHelpLabel: 'signing in',
  signInHelp:
    'The sign-in is between you and the vendor and never passes through Biorouter. The chat checks for it and carries on.',
  notNow: 'Not now',
  dismissed: 'Skipped. The chat carries on.',
  gone: 'This step no longer waits for you.',
  /** A step this app does not know how to draw (a newer daemon's). */
  unknownTitle: 'A model setup step needs you.',
  unknownLead: 'Open Models to finish it.',
  /**
   * The one line a step draws where nothing waits on it: a saved or imported transcript, or a
   * chat whose turn has ended. It names nothing from the card.
   */
  notWaiting: 'This model setup step is over.',
  ended: {
    answered: 'This step is over. The chat carries on.',
    dismissed: 'Skipped. The chat carries on.',
    timed_out: 'This step timed out. The chat carries on.',
    withdrawn: 'This step no longer waits for you. The chat carries on.',
  },
} as const;
