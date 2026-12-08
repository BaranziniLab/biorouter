import { describe, expect, it } from 'vitest';
import {
  displayCommandLine,
  isSignInAccount,
  signInArgv,
  signInEnvironment,
  signInLaunch,
  typedAddAccountCommand,
  typedSignInCommand,
} from './accountSignIn';

describe('the account a sign-in pane may start for', () => {
  it('is a stored Claude Code or Codex account', () => {
    expect(isSignInAccount('claude_code@lab')).toBe(true);
    expect(isSignInAccount('codex@work-2')).toBe(true);
    expect(isSignInAccount('codex@a')).toBe(true);
  });

  it('is never a main account, another provider, or anything a shell would read', () => {
    for (const refused of [
      'claude_code',
      'codex',
      'openai@lab',
      'codex@',
      'codex@Lab',
      'codex@lab ',
      'codex@la b',
      "codex@la'b",
      'codex@la"b',
      'codex@lab;rm',
      'codex@lab/x',
      'codex@lab\\x',
      'codex@-lab',
      'codex@lab-',
      'codex@lab\nx',
      `codex@${'a'.repeat(65)}`,
      42,
      null,
    ]) {
      expect(isSignInAccount(refused)).toBe(false);
      expect(signInArgv('/Applications/Biorouter.app/bin/biorouter', refused)).toBeNull();
    }
  });
});

describe('the argv main starts', () => {
  it('is the bundled CLI, then models profile login and the id, one word each', () => {
    const cli = '/Users/a b/$HOME/Biorouter.app/Contents/Resources/bin/biorouter';
    expect(signInArgv(cli, 'claude_code@lab')).toEqual([
      cli,
      'models',
      'profile',
      'login',
      'claude_code@lab',
    ]);
  });

  it('needs a bundled CLI: there is no fallback to one on PATH', () => {
    expect(signInArgv('', 'codex@lab')).toBeNull();
  });

  it('runs in the home folder, with the daemon path root when main has one', () => {
    const launch = signInLaunch('/opt/bio router/biorouter', 'codex@lab', {
      home: '/Users/someone',
      terminalEnv: { TERM: 'xterm-256color' },
      pathRoot: '/tmp/root',
      platform: 'darwin',
    });
    expect(launch).toEqual({
      file: '/opt/bio router/biorouter',
      args: ['models', 'profile', 'login', 'codex@lab'],
      cwd: '/Users/someone',
      env: { TERM: 'xterm-256color', BIOROUTER_PATH_ROOT: '/tmp/root' },
      line: "'/opt/bio router/biorouter' models profile login codex@lab",
    });
    expect(
      signInLaunch('/opt/biorouter', 'openai@lab', {
        home: '/Users/someone',
        terminalEnv: {},
        pathRoot: undefined,
        platform: 'darwin',
      })
    ).toBeNull();
  });

  it('adds no path root the daemon was not given', () => {
    expect(signInEnvironment({ A: '1' }, undefined)).toEqual({ A: '1' });
  });
});

describe('the display line', () => {
  it('quotes a POSIX word that holds a space, a quote or a dollar sign', () => {
    expect(
      displayCommandLine(
        ["/Users/o'neil/$x/biorouter", 'models', 'profile', 'login', 'codex@lab'],
        'linux'
      )
    ).toBe("'/Users/o'\\''neil/$x/biorouter' models profile login codex@lab");
  });

  it("uses PowerShell's call operator and single quotes on Windows", () => {
    expect(
      displayCommandLine(
        ['C:\\Program Files\\Biorouter\\biorouter.exe', 'models', 'profile', 'login', 'codex@lab'],
        'win32'
      )
    ).toBe("& 'C:\\Program Files\\Biorouter\\biorouter.exe' models profile login codex@lab");
  });

  it('is what a person types where main cannot run it', () => {
    expect(typedSignInCommand('claude_code@lab')).toBe(
      'biorouter models profile login claude_code@lab'
    );
  });

  it('adds a named account the way the terminal does, with the name quoted for a shell', () => {
    expect(typedAddAccountCommand('claude_code', 'Lab')).toBe(
      'biorouter models profile set claude_code --name Lab'
    );
    expect(typedAddAccountCommand('codex', " Wet lab's ")).toBe(
      "biorouter models profile set codex --name 'Wet lab'\\''s'"
    );
    expect(typedAddAccountCommand('codex', '')).toBe(
      'biorouter models profile set codex --name <name>'
    );
  });
});
