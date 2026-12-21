import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { copilotSetupCopy } from '../../copilot/copy';
import { MemoryRouter } from 'react-router-dom';
import {
  CapabilitiesSection,
  CapabilityDefault,
  PAGE_CAPABILITIES,
  ADVANCED_CAPABILITIES,
} from './CapabilitiesSection';
import { CAPABILITIES } from './capabilities';

const mocks = vi.hoisted(() => ({
  extensionsList: [] as Array<Record<string, unknown>>,
  addExtension: vi.fn(async () => undefined),
  getExtensions: vi.fn(async () => []),
  toggleExtensionDefault: vi.fn(async () => undefined),
  copilotSetup: vi.fn(),
}));

vi.mock('../../ConfigContext', () => ({
  useConfig: () => ({
    extensionsList: mocks.extensionsList,
    addExtension: mocks.addExtension,
    getExtensions: mocks.getExtensions,
  }),
}));

vi.mock('../extensions', () => ({
  toggleExtensionDefault: mocks.toggleExtensionDefault,
}));

vi.mock('../../copilot/copilotApi', () => ({ copilotSetup: mocks.copilotSetup }));

const labelOf = (key: string) => CAPABILITIES.find((capability) => capability.key === key)!.label;
const helpOf = (key: string) =>
  CAPABILITIES.find((capability) => capability.key === key)!.description;

describe('CapabilitiesSection', () => {
  beforeEach(() => {
    mocks.extensionsList = [];
    vi.clearAllMocks();
    Object.assign(window, { electron: { platform: 'darwin', getConfig: () => ({}) } });
  });

  it('shows only Advanced capabilities and uses their declared defaults while config loads', () => {
    render(<CapabilitiesSection />);

    expect(screen.getAllByRole('switch')).toHaveLength(11);
    expect(screen.getByRole('switch', { name: 'A2UI' })).toBeChecked();
    expect(screen.getByRole('switch', { name: 'Code Execution' })).toBeChecked();
    expect(screen.getByRole('switch', { name: 'Biorouter Copilot' })).toBeChecked();
    expect(screen.queryByRole('switch', { name: 'Application Drafter' })).toBeNull();
    expect(screen.getByRole('switch', { name: 'Chat Recall' })).toBeChecked();
    expect(screen.queryByRole('switch', { name: 'Crew' })).toBeNull();
    expect(screen.queryByRole('switch', { name: 'Decisions' })).toBeNull();
    expect(screen.getByRole('switch', { name: 'Settings' })).toBeChecked();
  });

  it('shows a legacy disabled choice and writes only the original restricted entry', async () => {
    const entry = {
      type: 'builtin',
      name: 'autovisualiser',
      enabled: false,
      available_tools: ['describe_figure'],
    };
    mocks.extensionsList = [entry];
    render(<CapabilitiesSection />);
    const control = screen.getByRole('switch', { name: 'A2UI' });
    expect(control).not.toBeChecked();
    fireEvent.click(control);
    await waitFor(() =>
      expect(mocks.toggleExtensionDefault).toHaveBeenCalledWith(
        expect.objectContaining({ toggle: 'toggleOn', extensionConfig: entry })
      )
    );
  });

  it('gives every default one home, leaving dictionary to its policy-gated row', () => {
    expect(
      [...ADVANCED_CAPABILITIES.map(({ key }) => key), ...PAGE_CAPABILITIES, 'dictionary'].sort()
    ).toEqual(CAPABILITIES.map(({ key }) => key).sort());
    expect(ADVANCED_CAPABILITIES.map(({ key }) => key)).toEqual([
      'developer',
      'computercontroller',
      'browser',
      'webdocuments',
      'a2ui',
      'code_execution',
      'todo',
      'memory',
      'chatrecall',
      'workspace',
      'settings',
    ]);
  });

  it.each(PAGE_CAPABILITIES)('shows the %s default disabled until loaded', (capability) => {
    render(<CapabilityDefault capability={capability} />, { wrapper: MemoryRouter });
    const control = screen.getByRole('switch');
    expect(control).toBeDisabled();
    expect(control).toBeChecked();
    expect(control).toHaveAccessibleDescription(expect.stringContaining(helpOf(capability)));
    expect(control.closest('[data-setting-id]')).toHaveAttribute(
      'data-setting-id',
      `capabilities.${capability}`
    );
  });

  it('waits for a deep-linked switch and refreshes after a refused write', async () => {
    const view = () => (
      <MemoryRouter initialEntries={['/skills?section=skillsCapability']}>
        <CapabilityDefault capability="skills" />
      </MemoryRouter>
    );
    const { rerender } = render(view());
    expect(screen.getByRole('switch')).toBeDisabled();
    mocks.extensionsList = [{ type: 'platform', name: 'skills', enabled: true }];
    mocks.toggleExtensionDefault.mockRejectedValueOnce(new Error('refused'));
    rerender(view());
    const control = screen.getByRole('switch');
    expect(control).toHaveFocus();
    fireEvent.click(control);
    expect(control).toBeDisabled();
    await waitFor(() => expect(control).toBeEnabled());
    expect(mocks.getExtensions).toHaveBeenCalledWith(true);
    expect(control).toBeChecked();
  });

  it('has no Model setup switch while the person’s own extension is named models', () => {
    mocks.extensionsList = [
      {
        type: 'stdio',
        name: 'models',
        description: 'Their own',
        cmd: 'node',
        args: ['server.js'],
        enabled: true,
      },
      { type: 'builtin', name: 'a2ui', description: '', bundled: true, enabled: true },
      // Settings keeps its own entry, so only Model setup's row is given up.
      { type: 'platform', name: 'settings', description: '', bundled: true, enabled: true },
    ];
    const { unmount } = render(
      <>
        <CapabilitiesSection />
        <CapabilityDefault capability="models" />
      </>
    );
    expect(screen.getAllByRole('switch')).toHaveLength(ADVANCED_CAPABILITIES.length);
    expect(
      screen.queryByRole('switch', { name: 'Model setup for new chats' })
    ).not.toBeInTheDocument();
    unmount();

    mocks.extensionsList = [
      { type: 'platform', name: 'models', description: '', bundled: true, enabled: true },
    ];
    render(
      <>
        <CapabilitiesSection />
        <CapabilityDefault capability="models" />
      </>
    );
    expect(screen.getByRole('switch', { name: 'Model setup for new chats' })).toBeEnabled();
  });

  // Theirs may be stored under the key with a name of its own, which no name in the list shows.
  // The daemon then leaves Model setup's own entry out, so its absence is what gives the row up.
  it('has no Model setup switch while theirs holds the key under a name of its own', () => {
    mocks.extensionsList = [
      { type: 'platform', name: 'developer', description: '', bundled: true, enabled: true },
      { type: 'stdio', name: 'My Models', description: 'Their own', cmd: 'node', enabled: true },
    ];
    render(
      <>
        <CapabilitiesSection />
        <CapabilityDefault capability="models" />
      </>
    );
    expect(
      screen.queryByRole('switch', { name: 'Model setup for new chats' })
    ).not.toBeInTheDocument();
    expect(screen.getByRole('switch', { name: labelOf('developer') })).toBeEnabled();
  });

  // Spec 2.6: a switch is named by its row's visible label, never by "Toggle …" and never by its
  // state. The explanation is not a line under the label: it is the row's help, which the
  // switch hears through aria-describedby.
  it('names every switch by its row label and describes it with the row help', () => {
    render(<CapabilitiesSection />);

    for (const capability of ADVANCED_CAPABILITIES) {
      const control = screen.getByRole('switch', { name: capability.label });
      expect(control).toHaveAccessibleDescription(capability.description);
    }
    expect(screen.queryByRole('switch', { name: /toggle/i })).toBeNull();
  });

  it('prints one line per row: the description is help, not a paragraph', () => {
    const { container } = render(<CapabilitiesSection />);

    expect(container.querySelectorAll('.biorouter-settings-row')).toHaveLength(11);
    expect(container.querySelectorAll('p')).toHaveLength(0);
    expect(screen.getByRole('button', { name: 'About Biorouter Copilot' })).toBeInTheDocument();
  });

  it('toggles the persisted capability state through the shared extension flow', async () => {
    mocks.extensionsList = [
      {
        type: 'platform',
        name: 'chatrecall',
        description: 'Recall chats',
        enabled: false,
      },
    ];
    render(<CapabilitiesSection />);

    const recall = screen.getByRole('switch', { name: 'Chat Recall' });
    expect(recall).not.toBeChecked();
    fireEvent.click(recall);

    await waitFor(() =>
      expect(mocks.toggleExtensionDefault).toHaveBeenCalledWith(
        expect.objectContaining({
          toggle: 'toggleOn',
          extensionConfig: expect.objectContaining({ name: 'chatrecall', enabled: false }),
          addToConfig: mocks.addExtension,
          itemKind: 'capability',
        })
      )
    );
    expect(mocks.getExtensions).toHaveBeenCalledWith(true);
  });

  it('keeps a saved Crew off and turns it on through the same config entry', async () => {
    mocks.extensionsList = [
      {
        type: 'platform',
        name: 'crew',
        description: 'Use saved Crew connections',
        bundled: true,
        enabled: false,
      },
    ];
    render(<CapabilityDefault capability="crew" />, { wrapper: MemoryRouter });

    const crew = screen.getByRole('switch', { name: 'New chats with Crew' });
    expect(crew).not.toBeChecked();
    expect(crew).toBeEnabled();
    expect(crew).toHaveAccessibleDescription(expect.stringContaining(helpOf('crew')));

    fireEvent.click(crew);
    await waitFor(() =>
      expect(mocks.toggleExtensionDefault).toHaveBeenCalledWith(
        expect.objectContaining({
          toggle: 'toggleOn',
          extensionConfig: expect.objectContaining({
            type: 'platform',
            name: 'crew',
            enabled: false,
          }),
          addToConfig: mocks.addExtension,
          itemKind: 'capability',
        })
      )
    );
  });

  it('disables a switch whose config entry has not loaded yet', () => {
    render(<CapabilitiesSection />);
    // No entry yet (config still loading): shown at its default, and not togglable.
    expect(screen.getByRole('switch', { name: 'Developer' })).toBeDisabled();
  });
});

// CA2: Biorouter Copilot's setup check is the row's trailing button, and its result is a block
// AFTER the row, so a result of several lines can no longer swell the row or take its hover wash.
describe('Biorouter Copilot row', () => {
  beforeEach(() => {
    mocks.extensionsList = [];
    vi.clearAllMocks();
    Object.assign(window, { electron: { platform: 'darwin', getConfig: () => ({}) } });
  });

  const copilotRow = () =>
    screen
      .getByRole('switch', { name: labelOf('computercontroller') })
      .closest('.biorouter-settings-row')!;

  it('puts "Check setup" in the row, before the switch', () => {
    render(<CapabilitiesSection />);

    const row = copilotRow() as HTMLElement;
    const check = within(row).getByRole('button', { name: copilotSetupCopy.check });
    const control = within(row).getByRole('switch');
    expect(check.compareDocumentPosition(control) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // The bare verb is still tied to its row for assistive technology.
    expect(check).toHaveAccessibleDescription(labelOf('computercontroller'));
    // No other capability row has a button besides its InfoTip.
    for (const other of ADVANCED_CAPABILITIES.filter((c) => c.key !== 'computercontroller')) {
      const otherRow = screen
        .getByRole('switch', { name: other.label })
        .closest('.biorouter-settings-row') as HTMLElement;
      expect(within(otherRow).queryByRole('button', { name: copilotSetupCopy.check })).toBeNull();
    }
  });

  it('shows the result as a block after the row, never inside it', async () => {
    mocks.copilotSetup.mockResolvedValue({
      status: 'ready',
      permissions: { accessibility: true, screen_recording: true },
      target: 'darwin-arm64',
    });
    render(<CapabilitiesSection />);
    const row = copilotRow() as HTMLElement;

    fireEvent.click(within(row).getByRole('button', { name: copilotSetupCopy.check }));
    const runtime = await screen.findByText('Runtime ready');

    expect(row.contains(runtime)).toBe(false);
    // The panel is the row's next sibling in the list, so the row keeps its 40px.
    const panel = runtime.closest('#copilot-setup-details') as HTMLElement;
    expect(panel).not.toBeNull();
    expect(row.nextElementSibling).toBe(panel);
    // The row's own button now hides what is shown, and says what it controls.
    const hide = within(row).getByRole('button', { name: copilotSetupCopy.hide });
    expect(hide).toHaveAttribute('aria-expanded', 'true');
    expect(hide).toHaveAttribute('aria-controls', 'copilot-setup-details');
  });

  it('hides and re-shows the result without asking the backend again', async () => {
    mocks.copilotSetup.mockResolvedValue({
      status: 'ready',
      permissions: { accessibility: true, screen_recording: true },
    });
    render(<CapabilitiesSection />);
    const row = copilotRow() as HTMLElement;

    fireEvent.click(within(row).getByRole('button', { name: copilotSetupCopy.check }));
    await screen.findByText('Runtime ready');
    fireEvent.click(within(row).getByRole('button', { name: copilotSetupCopy.hide }));
    expect(screen.queryByText('Runtime ready')).toBeNull();
    fireEvent.click(within(row).getByRole('button', { name: copilotSetupCopy.show }));
    expect(await screen.findByText('Runtime ready')).toBeVisible();
    expect(mocks.copilotSetup).toHaveBeenCalledTimes(1);
  });

  it('reports a failed check as an alert after the row', async () => {
    mocks.copilotSetup.mockRejectedValue(new Error('backend down'));
    render(<CapabilitiesSection />);
    const row = copilotRow() as HTMLElement;

    fireEvent.click(within(row).getByRole('button', { name: copilotSetupCopy.check }));
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('backend down');
    expect(row.contains(alert)).toBe(false);
  });

  it('keeps the switch working while the result is open', async () => {
    mocks.extensionsList = [
      { type: 'platform', name: 'computercontroller', description: 'Copilot', enabled: true },
    ];
    mocks.copilotSetup.mockResolvedValue({
      status: 'ready',
      permissions: { accessibility: true, screen_recording: true },
    });
    render(<CapabilitiesSection />);
    const row = copilotRow() as HTMLElement;
    fireEvent.click(within(row).getByRole('button', { name: copilotSetupCopy.check }));
    await screen.findByText('Runtime ready');

    fireEvent.click(within(row).getByRole('switch'));
    await waitFor(() =>
      expect(mocks.toggleExtensionDefault).toHaveBeenCalledWith(
        expect.objectContaining({ toggle: 'toggleOff' })
      )
    );
  });
});
