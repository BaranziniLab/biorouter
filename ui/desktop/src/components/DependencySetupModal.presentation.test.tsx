/**
 * The startup dependency prompt's presentation (first run, FR-S-7): one coral button per view,
 * help in tooltips and never in `title=`, glyphs from the icon registry, commands drawn as code,
 * and one sentence saying why. The real `ModalShell` renders here, so the subtitle is the dialog's
 * description and the footer is the real one.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import type { DependencyEvent, DependencyInfo } from '../utils/dependencyChecker';
import * as dictation from './dictation/dictationSession';
import DependencySetupModal, { DEPENDENCY_COPY, splitInstallNote } from './DependencySetupModal';

type CliStatus = Awaited<ReturnType<typeof window.electron.cliStatus>>;

let emit: (e: DependencyEvent) => void = () => {};
let cliStatus: CliStatus | null = null;

function dep(name: string, overrides: Partial<DependencyInfo> = {}): DependencyInfo {
  return {
    name,
    displayName: name,
    version: null,
    installed: false,
    installCmd: `brew install ${name}`,
    requiresSudo: false,
    downloadUrl: `https://example.org/${name}`,
    required: true,
    ...overrides,
  };
}

beforeEach(() => {
  cliStatus = null;
  window.electron = {
    on: (_channel: string, handler: (e: unknown, ...args: unknown[]) => void) => {
      emit = (payload: DependencyEvent) => handler({}, payload);
      return () => {};
    },
    cliStatus: async () => cliStatus,
    installCli: vi.fn(),
    installDependency: vi.fn().mockResolvedValue({ started: true }),
    openExternal: vi.fn(),
    createChatWindow: vi.fn(),
    dependencyEnvironment: async () => ({}),
  } as unknown as typeof window.electron;
  sessionStorage.clear();
  localStorage.clear();
});

/** What a text query skips to see only what is drawn: an InfoTip's hidden description. */
const HIDDEN_HELP = 'script, style, [data-slot="info-tip-description"]';

const isCoral = (button: HTMLElement) => button.classList.contains('bg-background-accent');
const coralButtons = () => screen.getAllByRole('button').filter(isCoral);

async function show(deps: DependencyInfo[]) {
  render(<DependencySetupModal />);
  await act(async () => emit({ type: 'check-results', deps }));
  return screen.findByRole('dialog');
}

describe('DependencySetupModal startup dismissal', () => {
  const rust = dep('rustc', { required: false });

  beforeEach(() => {
    cliStatus = {
      bundled: '/app/biorouter',
      onPath: false,
      pathLocation: null,
      bundledVersion: '1.92.1',
      pathVersion: null,
      needsUpdate: false,
      brokenOnPath: false,
    } as CliStatus;
  });

  it('keeps a late optional result dismissed across navigation but allows a manual check', async () => {
    const view = render(<DependencySetupModal />);
    fireEvent.click(await screen.findByRole('button', { name: 'Dismiss' }));
    await act(async () => emit({ type: 'check-results', deps: [rust] }));
    expect(screen.queryByRole('dialog')).toBeNull();

    view.unmount();
    render(<DependencySetupModal />);
    await act(async () => emit({ type: 'check-results', deps: [rust] }));
    expect(screen.queryByRole('dialog')).toBeNull();

    await act(async () => emit({ type: 'check-results', deps: [rust], manual: true }));
    expect(screen.getByText('rustc')).toBeVisible();
    expect(screen.queryByText('Biorouter CLI')).toBeNull();
    expect(window.electron.installCli).not.toHaveBeenCalled();
    expect(window.electron.installDependency).not.toHaveBeenCalled();
  });

  it('keeps a required result pending while dictating and respects dismissal when it opens', async () => {
    const view = render(<DependencySetupModal />);
    const dismiss = await screen.findByRole('button', { name: 'Dismiss' });
    const running = vi.spyOn(dictation, 'isDictationRunning').mockReturnValue(true);
    try {
      await act(async () => emit({ type: 'check-results', deps: [rust, dep('git')] }));
      expect(screen.queryByText('git')).toBeNull();
      fireEvent.click(dismiss);
      expect(screen.queryByRole('dialog')).toBeNull();
    } finally {
      running.mockRestore();
    }
    view.rerender(<DependencySetupModal />);
    expect(await screen.findByText('git')).toBeVisible();
    expect(screen.queryByText('rustc')).toBeNull();
    expect(screen.queryByText('Biorouter CLI')).toBeNull();
  });
});

describe('DependencySetupModal: one coral button (principle 7)', () => {
  it('makes "Install all" the one primary and every row Install secondary', async () => {
    await show([dep('node'), dep('uv')]);
    const all = screen.getByRole('button', { name: 'Install all (2)' });
    expect(coralButtons()).toEqual([all]);
    for (const row of screen.getAllByRole('button', { name: 'Install' })) {
      expect(row.className).toContain('br-fill-rest');
    }
  });

  it('keeps a lone Install coral when there is no batch', async () => {
    await show([dep('node')]);
    expect(coralButtons()).toEqual([screen.getByRole('button', { name: 'Install' })]);
  });

  it('keeps the lone real Install coral beside a row that has no installer', async () => {
    // Only one of the two has an automated installer, so there is no "Install all", and the row
    // without one offers no Install: Node.js's is the one install action on screen.
    await show([
      dep('node'),
      dep('rust', { installCmd: '# Install rust via your package manager' }),
    ]);
    expect(screen.queryByRole('button', { name: /install all/i })).toBeNull();
    expect(coralButtons()).toEqual([screen.getByRole('button', { name: 'Install' })]);
  });

  it('draws no coral when two single actions stand side by side with no batch', async () => {
    // One row and the CLI card: two install actions, no "Install all", so neither is the primary.
    cliStatus = {
      bundled: '/app/biorouter',
      onPath: true,
      pathLocation: '/usr/local/bin/biorouter',
      bundledVersion: '1.92.1',
      pathVersion: '1.90.4',
      needsUpdate: true,
      brokenOnPath: false,
    } as CliStatus;
    render(<DependencySetupModal />);
    await screen.findByRole('button', { name: 'Update' });
    await act(async () => emit({ type: 'check-results', deps: [dep('node')] }));
    expect(screen.getByRole('button', { name: 'Install' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /install all/i })).toBeNull();
    expect(coralButtons()).toEqual([]);
  });

  it('ends the footer like every other dialog on this path: Dismiss, then the primary, both 32px', async () => {
    // FR-R2-2: the coral "Install all" sat before "Dismiss", and both were the 28px `sm` rung
    // while the Configure and privacy dialogs end Cancel, primary on the 32px default.
    await show([dep('node'), dep('uv')]);
    const dismiss = screen.getByRole('button', { name: 'Dismiss' });
    const all = screen.getByRole('button', { name: 'Install all (2)' });
    expect(dismiss.parentElement).toBe(all.parentElement);
    const footerButtons = Array.from(dismiss.parentElement!.querySelectorAll('button'));
    expect(footerButtons).toEqual([dismiss, all]);
    for (const button of footerButtons) {
      expect(button).toHaveClass('h-control-md');
      expect(button).not.toHaveClass('h-control-sm');
    }
  });

  it('counts the CLI card with the rows', async () => {
    cliStatus = {
      bundled: '/app/biorouter',
      onPath: true,
      pathLocation: '/usr/local/bin/biorouter',
      bundledVersion: '1.92.1',
      pathVersion: '1.90.4',
      needsUpdate: true,
      brokenOnPath: false,
    } as CliStatus;
    render(<DependencySetupModal />);
    const update = await screen.findByRole('button', { name: 'Update' });
    // The CLI card alone: its button is the view's primary.
    expect(coralButtons()).toEqual([update]);
    await act(async () => emit({ type: 'check-results', deps: [dep('node'), dep('uv')] }));
    // With a batch beside it, the batch is.
    expect(coralButtons()).toEqual([screen.getByRole('button', { name: 'Install all (2)' })]);
    expect(isCoral(update)).toBe(false);
  });
});

describe('DependencySetupModal: a row with no installer offers no Install', () => {
  /** The row (the panel holding the name) for one dependency. */
  const rowOf = (name: string) =>
    screen.getByText(name, { selector: 'p' }).closest('.br-fill-surface') as HTMLElement;

  it('prints a shell comment as a prose note, keeps Download, and has no Install', async () => {
    await show([
      dep('node'),
      dep('git', { installCmd: '# Install git via your system package manager' }),
    ]);
    const row = rowOf('git');
    expect(within(row).queryByRole('button', { name: 'Install' })).toBeNull();
    expect(within(row).getByRole('button', { name: 'Download' })).toBeInTheDocument();
    const note = within(row).getByText('Install git via your system package manager');
    expect(note.textContent).not.toContain('#');
    expect(note).not.toHaveClass('font-mono');
    // The row with a real command still prints it as code, with its Install.
    const node = rowOf('node');
    // Code at the code role, 12/20, as every code surface in the app.
    expect(within(node).getByText('brew install node')).toHaveClass('font-mono', 'text-code');
    expect(within(node).getByRole('button', { name: 'Install' })).toBeInTheDocument();
  });

  it('leaves Download as the only action, with no empty line, for an empty command and a page', async () => {
    await show([dep('node'), dep('llama-server', { installCmd: '' })]);
    const row = rowOf('llama-server');
    expect(within(row).queryByRole('button', { name: 'Install' })).toBeNull();
    expect(
      within(row)
        .getAllByRole('button')
        .map((b) => b.textContent)
    ).toEqual(['Download']);
    // The name is the row's one line: no empty paragraph under it.
    const lines = Array.from(row.querySelectorAll('p'));
    expect(lines.map((p) => p.textContent)).toEqual(['llama-server']);
  });

  it('says what to do when there is neither an installer nor a download page', async () => {
    await show([
      dep('node'),
      dep('python', { displayName: 'Python', installCmd: '', downloadUrl: '' }),
    ]);
    const row = rowOf('Python');
    expect(within(row).queryAllByRole('button')).toEqual([]);
    const note = within(row).getByText('Install Python via your system package manager');
    expect(note).not.toHaveClass('font-mono');
  });

  it('keeps Install on a failed row as the retry', async () => {
    await show([dep('node'), dep('uv')]);
    await act(async () => emit({ type: 'install-error', dep: 'uv', error: 'no network' }));
    expect(within(rowOf('uv')).getByRole('button', { name: 'Install' })).toBeInTheDocument();
  });
});

describe('DependencySetupModal: names, glyphs and words', () => {
  it('keeps each button named by its visible label, with the help in a tooltip, not a title', async () => {
    await show([dep('node')]);
    const download = screen.getByRole('button', { name: 'Download' });
    expect(download).not.toHaveAttribute('title');
    const dialog = screen.getByRole('dialog');
    expect(dialog.querySelectorAll('[title]')).toHaveLength(0);

    await act(async () => emit({ type: 'install-error', dep: 'node', error: 'no network' }));
    const debug = screen.getByRole('button', { name: 'Debug with Biorouter' });
    expect(debug).not.toHaveAttribute('title');
  });

  it('marks a finished or failed row with registry glyphs, named, and no Unicode marks', async () => {
    await show([dep('node'), dep('uv')]);
    await act(async () => emit({ type: 'install-done', dep: 'node', installed: true }));
    await act(async () => emit({ type: 'install-error', dep: 'uv', error: 'no network' }));
    const dialog = screen.getByRole('dialog');
    expect(within(dialog).getByRole('img', { name: 'Installed' }).tagName.toLowerCase()).toBe(
      'svg'
    );
    expect(within(dialog).getByRole('img', { name: 'Failed' }).tagName.toLowerCase()).toBe('svg');
    expect(dialog.textContent).not.toMatch(/[✓✗→]/);
  });

  it('gives row titles the label role with no extra weight', async () => {
    await show([dep('node')]);
    const title = screen.getByText('node', { selector: 'p' });
    expect(title).toHaveClass('text-label');
    expect(title).not.toHaveClass('font-semibold');
  });

  it('says why once: the subtitle is the description and the footer does not repeat it', async () => {
    const dialog = await show([dep('node')]);
    // One clause under the title; what to do about it is the title's InfoTip (owner, 2026-11-13).
    expect(dialog).toHaveAccessibleDescription(DEPENDENCY_COPY.requiredSubtitle);
    expect(
      within(dialog).getByRole('button', { name: `About ${DEPENDENCY_COPY.tipLabel}` })
    ).toHaveAccessibleDescription(DEPENDENCY_COPY.requiredTip);
    expect(screen.queryByText(/may be limited until these are installed/)).toBeNull();
  });

  it('keeps the sudo note in the Install button’s InfoTip, as the button’s description', async () => {
    await show([dep('node'), dep('git', { requiresSudo: true })]);
    const row = screen
      .getByText('git', { selector: 'p' })
      .closest('.br-fill-surface') as HTMLElement;
    // No warning line under the row any more: the words live only in the InfoTip's hidden
    // description (and its floating copy while it is open).
    expect(within(row).queryByText(DEPENDENCY_COPY.sudoTip, { ignore: HIDDEN_HELP })).toBeNull();
    const tip = within(row).getByRole('button', { name: `About ${DEPENDENCY_COPY.sudoTipLabel}` });
    expect(tip).toHaveAccessibleDescription(DEPENDENCY_COPY.sudoTip);
    expect(within(row).getByRole('button', { name: 'Install' })).toHaveAccessibleDescription(
      DEPENDENCY_COPY.sudoTip
    );
    // A row that needs no sudo carries no such tip.
    const node = screen
      .getByText('node', { selector: 'p' })
      .closest('.br-fill-surface') as HTMLElement;
    expect(within(node).queryByRole('button', { name: /About/ })).toBeNull();
  });

  it('keeps a note’s first sentence on the row and the rest in its InfoTip', async () => {
    const note =
      'Install Java 21 from your vendor. Set JAVA_HOME afterwards so Biorouter can find it.';
    await show([dep('node'), dep('java', { displayName: 'Java', installCmd: `# ${note}` })]);
    const row = screen
      .getByText('Java', { selector: 'p' })
      .closest('.br-fill-surface') as HTMLElement;
    expect(within(row).getByText('Install Java 21 from your vendor.')).toBeInTheDocument();
    expect(within(row).queryByText(/Set JAVA_HOME afterwards/, { ignore: HIDDEN_HELP })).toBeNull();
    expect(
      within(row).getByRole('button', { name: 'About installing Java' })
    ).toHaveAccessibleDescription('Set JAVA_HOME afterwards so Biorouter can find it.');
    expect(splitInstallNote('One sentence only')).toEqual({
      lead: 'One sentence only',
      tip: null,
      details: null,
    });
  });

  // An InfoTip holds two sentences at most (design.md 9.16); a longer rest folds under the row.
  it('folds a note longer than an InfoTip holds into a disclosure under the row', async () => {
    const rest =
      'Set JAVA_HOME afterwards so Biorouter can find it. Restart the app once it is set. ' +
      'On Linux, your package manager may name it openjdk-21-jdk.';
    const note = `Install Java 21 from your vendor. ${rest}`;
    expect(splitInstallNote(note)).toEqual({
      lead: 'Install Java 21 from your vendor.',
      tip: null,
      details: rest,
    });
    await show([dep('node'), dep('java', { displayName: 'Java', installCmd: `# ${note}` })]);
    const row = screen
      .getByText('Java', { selector: 'p' })
      .closest('.br-fill-surface') as HTMLElement;
    expect(within(row).getByText('Install Java 21 from your vendor.')).toBeInTheDocument();
    expect(within(row).queryByRole('button', { name: 'About installing Java' })).toBeNull();
    expect(within(row).queryByText(/Restart the app once it is set/)).toBeNull();
    fireEvent.click(within(row).getByRole('button', { name: 'How to install Java' }));
    expect(await within(row).findByText(rest)).toBeVisible();
  });

  it('draws a command as code instead of printing Markdown backticks', async () => {
    cliStatus = {
      bundled: '/app/biorouter',
      onPath: true,
      pathLocation: '/usr/local/bin/biorouter',
      bundledVersion: '1.92.1',
      pathVersion: '1.90.4',
      needsUpdate: false,
      brokenOnPath: true,
    } as CliStatus;
    render(<DependencySetupModal />);
    const dialog = await screen.findByRole('dialog');
    expect(dialog.textContent).not.toContain('`');
    const code = Array.from(dialog.querySelectorAll('code')).map((c) => c.textContent);
    expect(code).toContain('biorouter');
    expect(dialog).toHaveAccessibleDescription(
      'The biorouter on your PATH no longer runs. Reinstall it from this app.'
    );
  });

  it('draws the version step with the registry arrow, read as "to"', async () => {
    cliStatus = {
      bundled: '/app/biorouter',
      onPath: true,
      pathLocation: '/usr/local/bin/biorouter',
      bundledVersion: '1.92.1',
      pathVersion: '1.90.4',
      needsUpdate: true,
      brokenOnPath: false,
    } as CliStatus;
    render(<DependencySetupModal />);
    const dialog = await screen.findByRole('dialog');
    const arrow = within(dialog).getByRole('img', { name: 'to' });
    expect(arrow.tagName.toLowerCase()).toBe('svg');
    expect(arrow.parentElement).toHaveTextContent(/Update 1\.90\.4\s*1\.92\.1 to match this app\./);
  });
});
