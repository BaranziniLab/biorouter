/**
 * Signing a Claude Code or Codex account in from the app (provider accounts, Change 4).
 *
 * The renderer sends main only an account id (`terminal:sign-in`). Main checks it against the
 * selector rule here, builds the argv itself from its own bundled `biorouter`, and starts a pane
 * whose program is that argv, with no shell. So nothing a message, a transcript or a daemon reply
 * carries is ever run, and there is nothing to quote.
 *
 * Pure, so the rules are tested without Electron.
 */

/** The two providers whose accounts sign in through a terminal. */
export const SIGN_IN_PROVIDERS = ['claude_code', 'codex'] as const;

/**
 * A stored account: a provider that signs in through a terminal, `@`, then a slug the daemon's
 * `valid_component` accepts (lowercase ASCII letters, digits, `-` and `_`, starting and ending
 * with a letter or digit, at most 64 characters). A bare provider id is the person's main
 * account, which Biorouter never signs in or out.
 */
const ACCOUNT = /^(claude_code|codex)@[a-z0-9](?:[a-z0-9_-]{0,62}[a-z0-9])?$/;

export function isSignInAccount(account: unknown): account is string {
  return typeof account === 'string' && ACCOUNT.test(account);
}

/**
 * The argv that signs the account in: the bundled CLI's absolute path, then
 * `models profile login <account>`. Null for anything that is not a stored account.
 */
export function signInArgv(cli: string, account: unknown): string[] | null {
  if (!cli || !isSignInAccount(account)) return null;
  return [cli, 'models', 'profile', 'login', account];
}

/** Characters a POSIX shell reads as themselves, so a word made only of them needs no quotes. */
const POSIX_PLAIN = /^[A-Za-z0-9_@%+=:,./-]+$/;

function posixWord(word: string): string {
  if (word !== '' && POSIX_PLAIN.test(word)) return word;
  return `'${word.replace(/'/g, `'\\''`)}'`;
}

function powershellWord(word: string): string {
  if (word !== '' && /^[A-Za-z0-9_@:,./\\-]+$/.test(word)) return word;
  return `'${word.replace(/'/g, "''")}'`;
}

/**
 * The argv as one line a person could read or copy, quoted for the platform's shell: POSIX words,
 * or PowerShell's call operator and single quotes on Windows. It is shown on the card and as the
 * pane's title, and never parsed back or run.
 */
export function displayCommandLine(argv: readonly string[], platform: string): string {
  if (argv.length === 0) return '';
  if (platform === 'win32') {
    const [program, ...rest] = argv;
    return ['&', powershellWord(program), ...rest.map(powershellWord)].join(' ');
  }
  return argv.map(posixWord).join(' ');
}

/**
 * The pane's environment: the in-app terminal's, plus `BIOROUTER_PATH_ROOT` as main gave it to
 * the daemon, so the CLI signs in the account the daemon reads.
 */
export function signInEnvironment(
  terminal: Record<string, string | undefined>,
  pathRoot: string | undefined
): Record<string, string | undefined> {
  return pathRoot ? { ...terminal, BIOROUTER_PATH_ROOT: pathRoot } : { ...terminal };
}

/** What main starts for a sign-in: a program and its arguments, never a shell line. */
export interface SignInLaunch {
  file: string;
  args: string[];
  cwd: string;
  env: Record<string, string | undefined>;
  /** The same argv as one line, for display only. */
  line: string;
}

/**
 * Everything main needs to start the sign-in pane, or null for an id that is not a stored
 * account. The working folder is the person's home folder, never a chat's, so a project's own
 * `.claude` or `.codex` settings cannot reach the sign-in.
 */
export function signInLaunch(
  cli: string,
  account: unknown,
  options: {
    home: string;
    terminalEnv: Record<string, string | undefined>;
    pathRoot: string | undefined;
    platform: string;
  }
): SignInLaunch | null {
  const argv = signInArgv(cli, account);
  if (!argv) return null;
  const [file, ...args] = argv;
  return {
    file,
    args,
    cwd: options.home,
    env: signInEnvironment(options.terminalEnv, options.pathRoot),
    line: displayCommandLine(argv, options.platform),
  };
}

/** The command a person types, for the card where main cannot run it (no bundled CLI, a browser). */
export function typedSignInCommand(account: string): string {
  return `biorouter models profile login ${account}`;
}

/**
 * The command that adds a named Claude Code or Codex account, for a page that cannot add and sign
 * in itself (a browser connected to `biorouter serve`): the person runs it in a terminal on the
 * computer running Biorouter, and it prints the account's own sign-in command. The name is quoted
 * for a POSIX shell; an empty name reads `<name>`.
 */
export function typedAddAccountCommand(provider: string, name: string): string {
  const word = name.trim() ? posixWord(name.trim()) : '<name>';
  return `biorouter models profile set ${provider} --name ${word}`;
}
