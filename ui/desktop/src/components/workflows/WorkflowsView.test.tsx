import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { load } from 'js-yaml';
import WorkflowsView from './WorkflowsView';
import { workflowListing, workflowYaml } from './workflowListing';
import { workflowsCopy as copy } from './copy';
import { CARD_COPY } from '../library/copy';
import { CURATOR, fact, madeBy } from '../library/cardTestHelpers';
import { menuKeys } from '../../test/menuKeys';

const mocks = vi.hoisted(() => ({
  listSavedWorkflows: vi.fn(),
  saveWorkflow: vi.fn(),
  parseWorkflowFromFile: vi.fn(),
  refreshConfig: vi.fn(),
  setWorkflowSlashCommand: vi.fn(),
  startAgent: vi.fn(),
  setView: vi.fn(),
  userActionHeaders: vi.fn(),
  scheduleWorkflow: vi.fn(),
  toastSuccess: vi.fn(),
  toastError: vi.fn(),
  workflowToYaml: vi.fn(),
  deleteWorkflow: vi.fn(),
}));

vi.mock('../../workflow/workflow_management', () => ({
  listSavedWorkflows: mocks.listSavedWorkflows,
  saveWorkflow: mocks.saveWorkflow,
  parseWorkflowFromFile: mocks.parseWorkflowFromFile,
  convertToLocaleDateString: () => 'Jul 11, 2026',
}));

vi.mock('../baam/registry', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../baam/registry')>()),
  loadRegistry: vi
    .fn()
    .mockResolvedValue({ live: false, registry: { skills: [], extensions: [] } }),
}));

vi.mock('../../hooks/useNavigation', () => ({ useNavigation: () => mocks.setView }));
vi.mock('../../api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api')>()),
  skillCatalogHandler: vi
    .fn()
    .mockResolvedValue({ data: { generation: 0, roots: [], skills: [], bundles: [] } }),
  getExtensions: vi.fn().mockResolvedValue({ data: { extensions: [] } }),
  setWorkflowSlashCommand: mocks.setWorkflowSlashCommand,
  startAgent: mocks.startAgent,
  scheduleWorkflow: mocks.scheduleWorkflow,
  workflowToYaml: mocks.workflowToYaml,
  deleteWorkflow: mocks.deleteWorkflow,
}));
vi.mock('../../toasts', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../toasts')>()),
  toastSuccess: mocks.toastSuccess,
  toastError: mocks.toastError,
}));
vi.mock('../../utils/userAction', () => ({ userActionHeaders: mocks.userActionHeaders }));
vi.mock('../../utils/workingDir', () => ({ getInitialWorkingDir: () => '/tmp/workspace' }));
vi.mock('../ConfigContext', () => ({
  useConfig: () => ({ refreshConfig: mocks.refreshConfig }),
}));
// The editor is a dialog of its own with its own tests; here it only has to open.
vi.mock('./CreateEditWorkflowModal', () => ({
  default: ({ isOpen, isCreateMode }: { isOpen: boolean; isCreateMode?: boolean }) =>
    isOpen ? <div data-testid={isCreateMode ? 'workflow-creator' : 'workflow-editor'} /> : null,
}));
/** Radix opens a dropdown on pointerdown, not click. */
async function openRowMenu(title: string) {
  fireEvent.pointerDown(await screen.findByRole('button', { name: copy.moreActionsNamed(title) }), {
    button: 0,
    ctrlKey: false,
  });
}

/** Open a row's `⋯` menu and pick one of its items. */
async function chooseFromRowMenu(title: string, item: string) {
  await openRowMenu(title);
  fireEvent.click(await screen.findByRole('menuitem', { name: item }));
}

afterEach(() => {
  vi.unstubAllGlobals();
});

beforeEach(() => {
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  );

  vi.clearAllMocks();
  mocks.refreshConfig.mockResolvedValue(undefined);
  mocks.setWorkflowSlashCommand.mockResolvedValue({ data: undefined });
  mocks.userActionHeaders.mockResolvedValue({ 'X-User-Action': 'proof-of-user' });
  mocks.deleteWorkflow.mockResolvedValue({ data: undefined });
});

describe('WorkflowsView scheduled deletion', () => {
  it('names the future-schedule consequence and carries the person’s proof before refreshing', async () => {
    mocks.listSavedWorkflows
      .mockResolvedValueOnce([
        {
          id: 'scheduled-workflow',
          file_path: '/tmp/scheduled-workflow.yaml',
          last_modified: '2026-07-11',
          schedule_cron: '0 0 14 * * *',
          workflow: { title: 'Scheduled cohort fixture', description: 'Synthetic fixture' },
        },
      ])
      .mockResolvedValueOnce([]);
    render(
      <MemoryRouter>
        <WorkflowsView />
      </MemoryRouter>
    );
    await chooseFromRowMenu('Scheduled cohort fixture', copy.delete);
    const confirmation = await screen.findByRole('dialog');
    expect(confirmation).toHaveAccessibleDescription(/future schedules/i);
    expect(mocks.deleteWorkflow).not.toHaveBeenCalled();
    fireEvent.click(within(confirmation).getByRole('button', { name: copy.deleteConfirm }));
    await waitFor(() =>
      expect(mocks.deleteWorkflow).toHaveBeenCalledWith({
        body: { id: 'scheduled-workflow' },
        headers: { 'X-User-Action': 'proof-of-user' },
        throwOnError: true,
      })
    );
    await waitFor(() => expect(mocks.listSavedWorkflows).toHaveBeenCalledTimes(2));
    expect(await screen.findByRole('button', { name: 'Create a workflow' })).toBeInTheDocument();
    expect(mocks.toastSuccess).toHaveBeenCalledWith({
      title: copy.deleted('Scheduled cohort fixture'),
    });
  });
});

describe('WorkflowsView loading transition', () => {
  it('announces loading immediately and reveals loaded workflows without a blank timer gap', async () => {
    let finishLoad: ((value: unknown[]) => void) | undefined;
    mocks.listSavedWorkflows.mockReturnValueOnce(
      new Promise<unknown[]>((resolve) => {
        finishLoad = resolve;
      })
    );

    render(
      <MemoryRouter>
        <WorkflowsView />
      </MemoryRouter>
    );

    expect(screen.getByText('Loading workflows…')).toBeInTheDocument();
    finishLoad?.([
      {
        id: 'workflow-1',
        file_path: '/tmp/workflow.yaml',
        last_modified: '2026-07-11',
        workflow: { title: 'Cohort Review', description: 'Review cohort results' },
      },
    ]);

    expect(await screen.findByText('Cohort Review')).toBeInTheDocument();
    await waitFor(() => {
      expect(screen.queryByText('Loading workflows…')).not.toBeInTheDocument();
    });
  });

  it('refreshes the config cache after writing a workflow slash command', async () => {
    mocks.listSavedWorkflows.mockResolvedValue([
      {
        id: 'workflow-1',
        file_path: '/tmp/workflow.yaml',
        last_modified: '2026-07-11',
        workflow: { title: 'Cohort Review', description: 'Review cohort results' },
      },
    ]);

    render(
      <MemoryRouter>
        <WorkflowsView />
      </MemoryRouter>
    );

    await chooseFromRowMenu('Cohort Review', copy.slashCommandItem);
    const dialog = await screen.findByRole('dialog');
    // The dialog names the workflow it acts on, and says its one live line.
    expect(dialog).toHaveAccessibleDescription('Cohort Review');
    fireEvent.change(within(dialog).getByPlaceholderText(copy.slash.placeholder), {
      target: { value: 'cohort-review' },
    });
    expect(within(dialog).getByText(copy.slash.helper('cohort-review'))).toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole('button', { name: copy.slash.save }));

    await waitFor(() => expect(mocks.setWorkflowSlashCommand).toHaveBeenCalledOnce());
    expect(mocks.refreshConfig).toHaveBeenCalledOnce();
    // One line: the command, saved.
    await waitFor(() =>
      expect(mocks.toastSuccess).toHaveBeenCalledWith({ title: copy.slash.saved('cohort-review') })
    );
  });

  it.each(['Save', 'Remove'])(
    'keeps slash-command errors in the dialog when %s fails',
    async (action) => {
      mocks.listSavedWorkflows.mockResolvedValue([
        {
          id: 'workflow-1',
          file_path: '/tmp/workflow.yaml',
          last_modified: '2026-07-11',
          slash_command: 'cohort-review',
          workflow: { title: 'Cohort Review', description: 'Review cohort results' },
        },
      ]);
      mocks.setWorkflowSlashCommand.mockRejectedValue(
        '/effort is reserved. Choose a different name.'
      );
      render(
        <MemoryRouter>
          <WorkflowsView />
        </MemoryRouter>
      );
      await chooseFromRowMenu('Cohort Review', copy.slashCommandItem);
      fireEvent.change(await screen.findByPlaceholderText(copy.slash.placeholder), {
        target: { value: 'effort' },
      });
      fireEvent.click(screen.getByRole('button', { name: action }));
      expect(await screen.findByRole('alert')).toHaveTextContent('/effort is reserved');
      expect(screen.getByRole('dialog')).toBeInTheDocument();
      expect(screen.getByPlaceholderText(copy.slash.placeholder)).toHaveValue('effort');
      // The error replaces the live helper line, in danger ink.
      expect(screen.queryByText(copy.slash.helper('effort'))).not.toBeInTheDocument();
      expect(screen.queryByText('Couldn’t load workflows')).not.toBeInTheDocument();
      expect(mocks.setWorkflowSlashCommand).toHaveBeenCalledWith(
        expect.objectContaining({ throwOnError: true })
      );
      expect(mocks.refreshConfig).not.toHaveBeenCalled();
      expect(mocks.toastSuccess).not.toHaveBeenCalled();
    }
  );

  it('offers creation in an empty personal section alongside the marketplace', async () => {
    mocks.listSavedWorkflows.mockResolvedValueOnce([]);
    render(
      <MemoryRouter>
        <WorkflowsView />
      </MemoryRouter>
    );
    const create = await screen.findByRole('button', { name: 'Create a workflow' });
    expect(screen.getByText(workflowListing.name)).toBeInTheDocument();
    fireEvent.click(create);
    expect(screen.getByTestId('workflow-creator')).toBeInTheDocument();
  });

  it('proves that starting a workflow came from the renderer user', async () => {
    const workflow = { title: 'Cohort Review', description: 'Review cohort results' };
    mocks.listSavedWorkflows.mockResolvedValueOnce([
      {
        id: 'workflow-1',
        file_path: '/tmp/workflow.yaml',
        last_modified: '2026-07-11',
        workflow,
      },
    ]);
    mocks.startAgent.mockResolvedValueOnce({ data: { id: 'workflow-session' } });

    render(
      <MemoryRouter>
        <WorkflowsView />
      </MemoryRouter>
    );

    await chooseFromRowMenu('Cohort Review', copy.run);

    await waitFor(() => {
      expect(mocks.startAgent).toHaveBeenCalledWith({
        body: { working_dir: '/tmp/workspace', workflow },
        headers: { 'X-User-Action': 'proof-of-user' },
        throwOnError: true,
      });
    });
    expect(mocks.setView).toHaveBeenCalledWith('pair', {
      disableAnimation: true,
      resumeSessionId: 'workflow-session',
    });
  });

  it('cancels the export without writing or claiming success', async () => {
    mocks.listSavedWorkflows.mockResolvedValueOnce([
      {
        id: 'a',
        file_path: '/tmp/export.yaml',
        workflow: { title: 'Export test', description: 'Test' },
      },
    ]);
    mocks.workflowToYaml.mockResolvedValueOnce({ data: { yaml: 'title: Export test' } });
    const original = window.electron;
    const showSaveDialog = vi.fn().mockResolvedValue({ canceled: true });
    const writeFile = vi.fn();
    window.electron = { ...original, showSaveDialog, writeFile };
    try {
      render(
        <MemoryRouter>
          <WorkflowsView />
        </MemoryRouter>
      );
      await chooseFromRowMenu('Export test', copy.exportToFile);
      await waitFor(() => expect(showSaveDialog).toHaveBeenCalledOnce());
      expect(writeFile).not.toHaveBeenCalled();
      expect(mocks.toastSuccess).not.toHaveBeenCalled();
      expect(mocks.toastError).not.toHaveBeenCalled();
    } finally {
      window.electron = original;
    }
  });

  it('reports a refused file write without saying the workflow was exported', async () => {
    mocks.listSavedWorkflows.mockResolvedValueOnce([
      {
        id: 'workflow-1',
        file_path: '/tmp/workflow.yaml',
        last_modified: '2026-07-11',
        workflow: { title: 'Cohort Review', description: 'Review cohort results' },
      },
    ]);
    mocks.workflowToYaml.mockResolvedValueOnce({ data: { yaml: 'title: Cohort Review' } });
    const writeFile = vi.fn().mockResolvedValue(false);
    const errorLog = vi.spyOn(console, 'error').mockImplementation(() => {});
    const original = window.electron;
    window.electron = {
      showSaveDialog: vi
        .fn()
        .mockResolvedValue({ canceled: false, filePath: '/Volumes/export.yaml' }),
      writeFile,
    } as unknown as typeof window.electron;
    try {
      render(
        <MemoryRouter>
          <WorkflowsView />
        </MemoryRouter>
      );
      await chooseFromRowMenu('Cohort Review', copy.exportToFile);
      await waitFor(() =>
        expect(mocks.toastError).toHaveBeenCalledWith({
          title: copy.couldNotExport,
          msg: copy.couldNotWriteFile,
        })
      );
      expect(writeFile).toHaveBeenCalledWith('/Volumes/export.yaml', 'title: Cohort Review');
      expect(mocks.toastSuccess).not.toHaveBeenCalled();
    } finally {
      window.electron = original;
      errorLog.mockRestore();
    }
  });
});

/**
 * The visual vocabulary, where a DOM test can actually see it.
 *
 * jsdom runs no Tailwind, so nothing here reads a colour or a width — a class
 * string that paints a row computes to nothing in this environment. What these
 * assertions prove is which class string is PRESENT, which is the same
 * statement `Layout/PageHeader.test.tsx` makes about the strip and the
 * hairline, and the companion `styles/measures.test.ts` makes at the source.
 */
/**
 * Vision round 1, V3: the slash dialog's one live helper line and its in-field "/", Cancel as the
 * filled secondary in every Views-A dialog, "Delete…" for an item that opens a confirmation, and a
 * built-in row that does not claim to have just been edited.
 */
describe('WorkflowsView dialogs and rows after vision round 1', () => {
  const PLAIN = {
    id: 'workflow-1',
    file_path: '/tmp/workflow.yaml',
    last_modified: '2026-07-11',
    workflow: { title: 'Cohort Review', description: 'Review cohort results' },
  };

  const renderView = () =>
    render(
      <MemoryRouter>
        <WorkflowsView />
      </MemoryRouter>
    );

  it('says its one helper line before anything is typed, then follows the name (V3-19)', async () => {
    mocks.listSavedWorkflows.mockResolvedValue([PLAIN]);
    renderView();

    await chooseFromRowMenu('Cohort Review', copy.slashCommandItem);
    const dialog = await screen.findByRole('dialog');
    const input = within(dialog).getByPlaceholderText(copy.slash.placeholder);

    // Empty: the line is already there, and the field is described by it.
    const helper = within(dialog).getByText(copy.slash.helperEmpty);
    expect(helper).toHaveAttribute('id', 'workflow-slash-command-help');
    expect(input).toHaveAttribute('aria-describedby', 'workflow-slash-command-help');
    expect(helper).toHaveClass('text-supporting');

    fireEvent.change(input, { target: { value: 'cohort-review' } });
    expect(within(dialog).queryByText(copy.slash.helperEmpty)).toBeNull();
    expect(within(dialog).getByText(copy.slash.helper('cohort-review'))).toBeInTheDocument();
  });

  it('draws the "/" inside the command field, not loose beside it (V3-19)', async () => {
    mocks.listSavedWorkflows.mockResolvedValue([PLAIN]);
    renderView();

    await chooseFromRowMenu('Cohort Review', copy.slashCommandItem);
    const dialog = await screen.findByRole('dialog');
    const input = within(dialog).getByPlaceholderText(copy.slash.placeholder);

    const field = input.parentElement as HTMLElement;
    expect(field).toHaveClass('br-workflow-slash-field');
    const glyph = field.querySelector('.br-workflow-slash-glyph');
    expect(glyph).toHaveTextContent('/');
    expect(glyph).toHaveAttribute('aria-hidden', 'true');
    expect(input).toHaveClass('br-workflow-slash-input');
    // The field sits straight under its label, with no loose "/" element beside it.
    expect(field.previousElementSibling?.tagName).toBe('LABEL');
    expect(field.parentElement?.querySelectorAll(':scope > span')).toHaveLength(0);
  });

  it('keeps the spellchecker and the keyboard out of the command name (V4-R7-5)', async () => {
    mocks.listSavedWorkflows.mockResolvedValue([PLAIN]);
    renderView();

    await chooseFromRowMenu('Cohort Review', copy.slashCommandItem);
    const dialog = await screen.findByRole('dialog');
    const input = within(dialog).getByPlaceholderText(copy.slash.placeholder);

    // A command name is a machine string: no red line under `cohort-review`, no capital on the
    // first letter of a touch keyboard. (jsdom has no spellchecker; this is the markup it reads.)
    expect(input).toHaveAttribute('spellcheck', 'false');
    expect(input).toHaveAttribute('autocorrect', 'off');
    expect(input).toHaveAttribute('autocapitalize', 'off');
  });

  it('draws Cancel as the filled secondary in the slash and schedule dialogs (V3-06)', async () => {
    mocks.listSavedWorkflows.mockResolvedValue([PLAIN]);
    renderView();

    await chooseFromRowMenu('Cohort Review', copy.slashCommandItem);
    let dialog = await screen.findByRole('dialog');
    const cancel = within(dialog).getByRole('button', { name: copy.cancel });
    expect(cancel).toHaveClass('br-fill-rest');
    expect(cancel).not.toHaveClass('bg-transparent');
    fireEvent.click(cancel);
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());

    await chooseFromRowMenu('Cohort Review', copy.scheduleItem);
    dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByRole('button', { name: copy.cancel })).toHaveClass('br-fill-rest');
  });

  it('opens the Schedule dialog on the dialog, not on a closed Select (V3-20)', async () => {
    mocks.listSavedWorkflows.mockResolvedValue([PLAIN]);
    renderView();

    await chooseFromRowMenu('Cohort Review', copy.scheduleItem);
    const dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByRole('combobox', { name: 'Repeat every' })).toBeInTheDocument();
    await waitFor(() => expect(document.activeElement).toBe(dialog));
  });

  it('marks the row item that opens a confirmation with an ellipsis (V3-21)', async () => {
    mocks.listSavedWorkflows.mockResolvedValue([PLAIN]);
    renderView();
    await openRowMenu('Cohort Review');

    expect(await screen.findByRole('menuitem', { name: 'Delete…' })).toBeInTheDocument();
    expect(copy.delete).toBe('Delete…');
    // The confirmation's own button is the plain verb.
    expect(copy.deleteConfirm).toBe('Delete');
  });

  it('shows no modified time on a built-in, whose file is rewritten at every launch (V3-22)', async () => {
    mocks.listSavedWorkflows.mockResolvedValue([
      { ...PLAIN, id: 'built-in', file_path: '/tmp/workflows/meditation.yaml' },
      {
        ...PLAIN,
        id: 'plain',
        file_path: '/tmp/workflows/other.yaml',
        workflow: { title: 'Other', description: 'Another one' },
      },
    ]);
    renderView();

    expect(await screen.findByText('Other')).toBeInTheDocument();
    // A built-in sits in Local, which the page opens on.
    expect(screen.getByText('Cohort Review').closest('#workflow-installed')).not.toBeNull();
    fireEvent.click(screen.getByRole('button', { name: /^Cohort Review/ }));
    const dialog = await screen.findByRole('dialog');
    // The heading over it says it is built in; what deleting it does is said when it is deleted.
    expect(document.body).not.toHaveTextContent(/Recreated automatically|Ships with Biorouter/);
    expect(fact(dialog, copy.file)).toBe(copy.file + ' /tmp/workflows/meditation.yaml');
    expect(dialog.querySelector('time')).toBeNull();
  });

  it('says a built-in comes back before it is deleted, and promises that of nothing else', async () => {
    mocks.listSavedWorkflows.mockResolvedValue([
      { ...PLAIN, id: 'built-in', file_path: '/tmp/workflows/meditation.yaml' },
      {
        ...PLAIN,
        id: 'plain',
        file_path: '/tmp/workflows/other.yaml',
        workflow: { title: 'Other', description: 'Another one' },
      },
    ]);
    renderView();
    for (const [name, message] of [
      ['Cohort Review', copy.deleteBuiltInMessage],
      ['Other', copy.deleteMessage],
    ]) {
      await chooseFromRowMenu(name, copy.delete);
      const dialog = await screen.findByRole('dialog');
      expect(dialog).toHaveAccessibleDescription(new RegExp(message.replace(/\./g, '\\.')));
      fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }));
      await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    }
    expect(copy.deleteMessage).not.toMatch(/back/);
  });
});

describe('WorkflowsView library controls', () => {
  const WORKFLOW = {
    id: 'workflow-1',
    file_path: '/tmp/workflow.yaml',
    last_modified: '2026-07-11',
    schedule_cron: '0 0 14 * * *',
    slash_command: 'cohort-review',
    workflow: {
      title:
        'A workflow whose title is long enough to need the whole column and then some more besides',
      description: 'Review cohort results across every arm of the study, then summarise them',
    },
  };

  const renderView = () =>
    render(
      <MemoryRouter>
        <WorkflowsView />
      </MemoryRouter>
    );

  it('groups creation, import and marketplace browsing under Add workflow', async () => {
    mocks.listSavedWorkflows.mockResolvedValueOnce([]);
    const { container } = renderView();
    expect(screen.getByRole('heading', { level: 1, name: copy.title })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: `About ${copy.title}` })).toHaveAccessibleDescription(
      copy.info
    );
    const band = within(container.querySelector<HTMLElement>('.biorouter-page-header-actions')!);
    expect(band.getByRole('searchbox', { name: copy.filterLabel })).toBeInTheDocument();
    const add = band.getByRole('button', { name: 'Add workflow' });
    expect(add).not.toHaveClass('bg-background-accent');
    fireEvent.pointerDown(add, { button: 0, ctrlKey: false });
    expect(menuKeys(await screen.findByRole('menu'))).toEqual([
      ['New workflow…', 'N'],
      ['Import workflow…', 'M'],
      ['Browse the marketplace', 'B'],
    ]);
    fireEvent.click(screen.getByRole('menuitem', { name: 'Import workflow…' }));
    expect(
      await screen.findByRole('dialog', { name: copy.importDialog.title })
    ).toBeInTheDocument();
  });

  it('filters the rows from the band', async () => {
    mocks.listSavedWorkflows.mockResolvedValueOnce([
      WORKFLOW,
      {
        ...WORKFLOW,
        id: 'workflow-2',
        slash_command: null,
        workflow: { title: 'Variant calling', description: 'Call variants' },
      },
    ]);
    renderView();
    await screen.findByText('Variant calling');

    fireEvent.change(screen.getByRole('searchbox', { name: copy.filterLabel }), {
      target: { value: 'variant' },
    });
    expect(
      screen.getByRole('button', { name: copy.moreActionsNamed('Variant calling') })
    ).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: WORKFLOW.workflow.title })).not.toBeInTheDocument();

    fireEvent.change(screen.getByRole('searchbox', { name: copy.filterLabel }), {
      target: { value: 'nothing like it' },
    });
    expect(
      screen.queryByRole('button', { name: copy.moreActionsNamed('Variant calling') })
    ).not.toBeInTheDocument();
    fireEvent.change(screen.getByRole('searchbox', { name: copy.filterLabel }), {
      target: { value: '/cohort-review' },
    });
    expect(
      screen.getByRole('button', { name: copy.moreActionsNamed(WORKFLOW.workflow.title) })
    ).toBeInTheDocument();
  });

  it('shows one library measure with the personal row and a real marketplace listing', async () => {
    mocks.listSavedWorkflows.mockResolvedValueOnce([WORKFLOW]);
    const { container } = renderView();
    const row = await screen.findByRole('button', { name: WORKFLOW.workflow.title });
    const measures = container.querySelectorAll('.br-library-measure');
    expect(measures).toHaveLength(1);
    expect(measures[0]).toContainElement(row);
    expect(measures[0]).toContainElement(
      screen.getByRole('button', { name: workflowListing.name })
    );
    expect(row).toHaveAccessibleDescription(
      'Daily 2 PM · /cohort-review · ' + WORKFLOW.workflow.description
    );
    expect(row).not.toHaveAttribute('title');
  });

  it('keeps who made the listing, its version and its instructions in its card', async () => {
    mocks.listSavedWorkflows.mockResolvedValueOnce([]);
    renderView();
    const opener = await screen.findByRole('button', { name: workflowListing.name });
    expect(opener.closest('[data-library-id]')).not.toHaveTextContent(/Baranzini|Curated|1\.0\.0/);
    fireEvent.click(opener);
    const card = await screen.findByRole('dialog', { name: workflowListing.name });
    const template = load(workflowYaml) as { version: string; instructions: string };
    expect(fact(card, CARD_COPY.madeBy)).toBe(madeBy(workflowListing.credit!.line));
    expect(fact(card, CARD_COPY.curatedBy)).toBe(CURATOR);
    expect(fact(card, CARD_COPY.version)).toBe(CARD_COPY.version + ' ' + template.version);
    expect(card).toHaveTextContent(copy.reviewData);
    expect(card).toHaveTextContent(template.instructions);
  });

  it('keeps a long title accessible with the actual schedule and slash command', async () => {
    mocks.listSavedWorkflows.mockResolvedValueOnce([WORKFLOW]);
    renderView();
    await screen.findByRole('button', { name: copy.moreActionsNamed(WORKFLOW.workflow.title) });
    expect(screen.getByText(/Daily 2 PM/)).toHaveTextContent('/cohort-review');
    fireEvent.click(screen.getByText(WORKFLOW.workflow.title));
    const dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByRole('button', { name: copy.run })).toBeInTheDocument();
    // All of it as the card opens, with nothing to unfold.
    expect(within(dialog).queryByRole('button', { name: 'Details' })).toBeNull();
    expect(dialog).toHaveTextContent('Every day at 2:00 PM');
    expect(dialog).toHaveTextContent('/cohort-review');
    expect(dialog.querySelector('time')).toHaveAttribute('datetime', WORKFLOW.last_modified);
    expect(mocks.startAgent).not.toHaveBeenCalled();
  });

  it('offers Run first, preserves the destructive Delete item and adds Show details', async () => {
    mocks.listSavedWorkflows.mockResolvedValueOnce([WORKFLOW]);
    renderView();
    await openRowMenu(WORKFLOW.workflow.title);

    expect(menuKeys(await screen.findByRole('menu'))).toEqual([
      [copy.run, 'N'],
      [copy.runInNewWindow, 'W'],
      [copy.edit, 'E'],
      [copy.slashCommandItem, 'M'],
      [copy.scheduleItem, 'S'],
      [copy.copyLink, 'L'],
      [copy.copyYaml, 'C'],
      [copy.exportToFile, 'X'],
      [copy.delete, 'Backspace'],
      ['Show details', 'V'],
    ]);
    expect(screen.getByRole('menuitem', { name: copy.delete })).toHaveAttribute(
      'data-variant',
      'destructive'
    );
  });

  it('opens the same menu on a right-click of the row, and runs an item by its letter', async () => {
    mocks.listSavedWorkflows.mockResolvedValueOnce([WORKFLOW]);
    renderView();
    fireEvent.contextMenu(await screen.findByText(WORKFLOW.workflow.title));
    expect(await screen.findByRole('menuitem', { name: copy.delete })).toBeInTheDocument();
    fireEvent.keyDown(screen.getByRole('menu'), { key: 'e', code: 'KeyE' });
    expect(await screen.findByTestId('workflow-editor')).toBeInTheDocument();
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('omits the unsupported second window in a served browser', async () => {
    mocks.listSavedWorkflows.mockResolvedValueOnce([WORKFLOW]);
    document.documentElement.dataset.biorouterSurface = 'headless';
    try {
      renderView();
      await openRowMenu(WORKFLOW.workflow.title);
      expect(await screen.findByRole('menuitem', { name: copy.run })).toBeInTheDocument();
      expect(screen.queryByRole('menuitem', { name: copy.runInNewWindow })).toBeNull();
    } finally {
      delete document.documentElement.dataset.biorouterSurface;
    }
  });

  it('keeps identically titled files distinct through confirmation and deletion', async () => {
    const first = { ...WORKFLOW, workflow: { title: 'Review', description: 'One' } };
    const second = { ...first, id: 'another', file_path: '/tmp/other.yaml' };
    mocks.listSavedWorkflows.mockResolvedValueOnce([first, second]).mockResolvedValueOnce([first]);
    renderView();
    await chooseFromRowMenu('Review · other.yaml', copy.delete);
    const dialog = await screen.findByRole('dialog');
    expect(dialog).toHaveTextContent('Review · other.yaml');
    fireEvent.click(within(dialog).getByRole('button', { name: copy.deleteConfirm }));
    await waitFor(() =>
      expect(mocks.deleteWorkflow).toHaveBeenCalledWith(
        expect.objectContaining({ body: { id: second.id } })
      )
    );
    expect(
      await screen.findByRole('button', { name: copy.moreActionsNamed('Review') })
    ).toBeInTheDocument();
  });

  it('opens the editor only through Edit', async () => {
    mocks.listSavedWorkflows.mockResolvedValueOnce([WORKFLOW]);
    renderView();
    await chooseFromRowMenu(WORKFLOW.workflow.title, copy.edit);
    expect(screen.getByTestId('workflow-editor')).toBeInTheDocument();
    expect(mocks.startAgent).not.toHaveBeenCalled();
  });

  it('reports a failed load through the shared empty state, with a retry', async () => {
    mocks.listSavedWorkflows.mockRejectedValueOnce(new Error('the daemon is not reachable'));
    renderView();

    const title = await screen.findByRole('heading', { name: copy.loadFailedTitle });
    expect(title.closest('section')).toHaveAccessibleDescription('the daemon is not reachable');

    mocks.listSavedWorkflows.mockResolvedValueOnce([WORKFLOW]);
    fireEvent.click(screen.getByRole('button', { name: copy.tryAgain }));
    expect(
      await screen.findByRole('button', { name: copy.moreActionsNamed(WORKFLOW.workflow.title) })
    ).toBeInTheDocument();
  });
});

/**
 * Defect 3.4. This is a MIS-ACTION risk, not missing copy: with two rows and
 * two identically-titled "Add schedule" buttons, QA scheduled the wrong
 * workflow on the first try. The dialog held the subject in state the whole
 * time (`scheduleWorkflowManifest`) and simply never showed it, and
 * `aria-describedby={undefined}` opted the dialog out of a description, so a
 * screen reader heard "Add schedule" and nothing else either.
 */
describe('the schedule dialog names the workflow it is about to schedule', () => {
  const rows = [
    {
      id: 'workflow-1',
      file_path: '/tmp/one.yaml',
      last_modified: '2026-07-11',
      workflow: { title: 'Cohort review', description: 'one' },
    },
    {
      id: 'workflow-2',
      file_path: '/tmp/two.yaml',
      last_modified: '2026-07-11',
      workflow: { title: 'Variant calling nightly', description: 'two' },
    },
  ];

  it('names the row the button belonged to, not merely "Add schedule"', async () => {
    mocks.listSavedWorkflows.mockResolvedValue(rows);
    render(
      <MemoryRouter>
        <WorkflowsView />
      </MemoryRouter>
    );

    await screen.findByText('Variant calling nightly');
    await chooseFromRowMenu('Variant calling nightly', copy.scheduleItem);

    const dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByText(/Variant calling nightly/)).toBeInTheDocument();
    // The wrong subject must not be reachable from the dialog at all.
    expect(within(dialog).queryByText(/Cohort review/)).not.toBeInTheDocument();
  });

  it('describes itself to assistive technology instead of opting out', async () => {
    mocks.listSavedWorkflows.mockResolvedValue(rows);
    render(
      <MemoryRouter>
        <WorkflowsView />
      </MemoryRouter>
    );

    await screen.findByText('Cohort review');
    await chooseFromRowMenu('Cohort review', copy.scheduleItem);

    const dialog = await screen.findByRole('dialog');
    expect(dialog).toHaveAttribute('aria-describedby');
    expect(dialog).toHaveAccessibleDescription('Cohort review');
  });
});

/**
 * Issue #56. The daemon refuses `POST /workflows/schedule` for a schedule whose
 * work is private unless the request carries the person's proof. This page
 * called the generated client itself, sent no proof and never read the answer,
 * so in the dev GUI on a private default (measured 2026-09-14) "Save" got a 403
 * and toasted "Schedule saved", and "Remove schedule" got a 403 and toasted
 * "will no longer run automatically" while the row still read "Runs at 03:00 am"
 * and the scheduler still held the job.
 */
describe("the Workflows page's schedule writes carry the proof and read the answer", () => {
  const REFUSAL = "That schedule's work is private, or there is no schedule with that id.";
  const unscheduled = {
    id: 'workflow-1',
    file_path: '/tmp/one.yaml',
    last_modified: '2026-07-11',
    workflow: { title: 'Cohort review', description: 'one' },
  };
  const scheduled = { ...unscheduled, schedule_cron: '0 0 3 * * *' };

  async function openDialog(row: typeof unscheduled) {
    mocks.listSavedWorkflows.mockResolvedValue([row]);
    render(
      <MemoryRouter>
        <WorkflowsView />
      </MemoryRouter>
    );
    await screen.findByText('Cohort review');
    await chooseFromRowMenu('Cohort review', copy.scheduleItem);
    return screen.findByRole('dialog');
  }

  it('Save sends the proof, and a refusal is an error rather than "Schedule saved"', async () => {
    mocks.scheduleWorkflow.mockResolvedValue({
      error: REFUSAL,
      response: { ok: false, status: 403 },
    });
    const dialog = await openDialog(unscheduled);
    fireEvent.click(within(dialog).getByRole('button', { name: 'Save' }));

    await waitFor(() => expect(mocks.toastError).toHaveBeenCalledTimes(1));
    expect(mocks.scheduleWorkflow).toHaveBeenCalledTimes(1);
    expect(mocks.scheduleWorkflow.mock.calls[0][0]).toEqual(
      expect.objectContaining({
        body: expect.objectContaining({ id: 'workflow-1' }),
        headers: { 'X-User-Action': 'proof-of-user' },
      })
    );
    expect(mocks.toastError.mock.calls[0][0].msg).toContain(REFUSAL);
    expect(mocks.toastSuccess).not.toHaveBeenCalled();
    // The dialog stays on the schedule as it still is, and the list is not
    // replaced by "Couldn't load workflows".
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    expect(screen.queryByText(/Couldn.t load workflows/)).not.toBeInTheDocument();
  });

  it('Remove schedule sends the proof, and a refusal never says the schedule stopped', async () => {
    mocks.scheduleWorkflow.mockResolvedValue({
      error: REFUSAL,
      response: { ok: false, status: 403 },
    });
    const dialog = await openDialog(scheduled);
    fireEvent.click(within(dialog).getByRole('button', { name: copy.schedule.remove }));

    await waitFor(() => expect(mocks.toastError).toHaveBeenCalledTimes(1));
    expect(mocks.scheduleWorkflow.mock.calls[0][0]).toEqual(
      expect.objectContaining({
        body: { id: 'workflow-1', cron_schedule: null },
        headers: { 'X-User-Action': 'proof-of-user' },
      })
    );
    expect(mocks.toastError.mock.calls[0][0].msg).toContain(REFUSAL);
    expect(mocks.toastSuccess).not.toHaveBeenCalled();
    expect(screen.getByRole('dialog')).toBeInTheDocument();
  });

  it('an accepted save still says so, and closes the dialog', async () => {
    mocks.scheduleWorkflow.mockResolvedValue({ data: {}, response: { ok: true, status: 200 } });
    const dialog = await openDialog(unscheduled);
    fireEvent.click(within(dialog).getByRole('button', { name: 'Save' }));

    await waitFor(() => expect(mocks.toastSuccess).toHaveBeenCalledTimes(1));
    // One line, and it names the workflow: the last chance to notice the wrong row.
    expect(mocks.toastSuccess.mock.calls[0][0]).toEqual({
      title: copy.schedule.saved('Cohort review'),
    });
    expect(mocks.toastError).not.toHaveBeenCalled();
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
  });
});

describe('adding the bundled marketplace workflow', () => {
  const workflow = load(workflowYaml) as import('../../api').Workflow;
  const manifest = {
    id: 'saved-copy',
    file_path: '/tmp/dashboard.yaml',
    last_modified: '2026-12-12',
    workflow,
  };

  async function review() {
    render(
      <MemoryRouter>
        <WorkflowsView />
      </MemoryRouter>
    );
    await waitFor(() => expect(screen.queryByText('Loading workflows…')).toBeNull());
    fireEvent.click(await screen.findByRole('button', { name: 'Add ' + workflowListing.name }));
    const dialog = await screen.findByRole('dialog');
    expect(mocks.saveWorkflow).not.toHaveBeenCalled();
    expect(mocks.parseWorkflowFromFile).not.toHaveBeenCalled();
    const add = within(dialog).getByRole('button', { name: copy.addToMine });
    expect(add).toBeEnabled();
    return add;
  }

  it('saves a fresh copy alongside an edited namesake and never starts or schedules it', async () => {
    const edited = {
      ...manifest,
      id: 'edited',
      file_path: '/tmp/edited.yaml',
      workflow: { ...workflow, prompt: 'Modified' },
    };
    mocks.listSavedWorkflows
      .mockResolvedValueOnce([edited])
      .mockResolvedValueOnce([edited, manifest]);
    mocks.parseWorkflowFromFile.mockResolvedValueOnce(workflow);
    mocks.saveWorkflow.mockResolvedValueOnce(manifest.id);
    fireEvent.click(await review());
    await waitFor(() =>
      expect(mocks.toastSuccess).toHaveBeenCalledWith({
        title: copy.importDialog.imported(workflow.title),
      })
    );
    expect(mocks.parseWorkflowFromFile).toHaveBeenCalledWith(workflowYaml);
    expect(mocks.saveWorkflow).toHaveBeenCalledExactlyOnceWith(workflow, null);
    expect(mocks.listSavedWorkflows).toHaveBeenCalledTimes(2);
    expect(mocks.startAgent).not.toHaveBeenCalled();
    expect(mocks.scheduleWorkflow).not.toHaveBeenCalled();
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: copy.addToMine })).toBeNull();
  });

  it('shows a daemon validation refusal and writes nothing', async () => {
    mocks.listSavedWorkflows.mockResolvedValueOnce([]);
    mocks.parseWorkflowFromFile.mockRejectedValueOnce(new Error('Invalid YAML'));
    fireEvent.click(await review());
    await waitFor(() => expect(screen.getByRole('dialog')).toHaveTextContent('Invalid YAML'));
    expect(mocks.saveWorkflow).not.toHaveBeenCalled();
    expect(mocks.startAgent).not.toHaveBeenCalled();
  });

  it('does not claim success until the returned id is in the reloaded list', async () => {
    mocks.listSavedWorkflows.mockResolvedValueOnce([]).mockResolvedValueOnce([]);
    mocks.parseWorkflowFromFile.mockResolvedValueOnce(workflow);
    mocks.saveWorkflow.mockResolvedValueOnce('missing');
    fireEvent.click(await review());
    await waitFor(() => expect(screen.getByRole('dialog')).toHaveTextContent(copy.unconfirmed));
    expect(mocks.toastSuccess).not.toHaveBeenCalled();
    expect(mocks.startAgent).not.toHaveBeenCalled();
  });
});
