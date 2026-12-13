import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fireEvent, render, screen, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import ImportWorkflowForm from './ImportWorkflowForm';
import { workflowsCopy } from './copy';

const mocks = vi.hoisted(() => ({ parse: vi.fn(), save: vi.fn() }));

vi.mock('../../api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api')>()),
  parseWorkflow: mocks.parse,
  saveWorkflow: mocks.save,
}));

const copy = workflowsCopy.importDialog;
const CSS = readFileSync(join(__dirname, 'workflows.css'), 'utf8');

/**
 * Vision round 1, V3-08 (and R-27). The Import dialog's drop zone was a dashed, bare-icon, two-line
 * box beside Knowledge's and Add skill's solid, plated, one-line one. It is one recipe now, on the
 * fill ground with no resting outline.
 */
describe('ImportWorkflowForm', () => {
  beforeEach(() => vi.clearAllMocks());
  const renderForm = () =>
    render(<ImportWorkflowForm isOpen onClose={vi.fn()} onSuccess={vi.fn()} />);

  it('draws one plate over one line in the drop zone', () => {
    renderForm();
    const zone = screen.getByRole('button', { name: copy.drop });

    expect(copy.drop).toBe('Drop a .yaml or .json file here');
    expect(zone).toHaveClass('br-workflow-dropzone');
    expect(zone.querySelector('.br-workflow-drop-plate svg')).not.toBeNull();
    // One line: the old "or click to browse" second line is gone.
    expect(within(zone).queryByText(/click to browse/i)).toBeNull();
    expect(zone.querySelectorAll('p')).toHaveLength(0);
  });

  it('keeps the import dialog open on a parse refusal and does not save', async () => {
    mocks.parse.mockRejectedValueOnce({ message: 'Invalid workflow format' });
    renderForm();
    const file = { name: 'invalid.yaml', text: async () => 'title: [' };
    fireEvent.drop(screen.getByRole('button', { name: copy.drop }), {
      dataTransfer: { files: [file] },
    });
    expect(await screen.findByRole('alert')).toHaveTextContent('Invalid workflow format');
    expect(mocks.parse).toHaveBeenCalledWith({ body: { content: 'title: [' }, throwOnError: true });
    expect(mocks.save).not.toHaveBeenCalled();
    expect(screen.getByRole('dialog')).toBeInTheDocument();
  });

  it('reports a read error before trying to parse the workflow', async () => {
    renderForm();
    const file = {
      name: 'unavailable.yaml',
      text: async () => {
        throw new Error('Access refused');
      },
    };
    fireEvent.drop(screen.getByRole('button', { name: copy.drop }), {
      dataTransfer: { files: [file] },
    });
    expect(await screen.findByRole('alert')).toHaveTextContent('Access refused');
    expect(mocks.parse).not.toHaveBeenCalled();
    expect(mocks.save).not.toHaveBeenCalled();
  });

  it('rests on the fill, not on a dashed outline', () => {
    const zone = /\.br-workflow-dropzone\s*\{([^}]*)\}/.exec(CSS)?.[1] ?? '';
    expect(zone).toMatch(/background-color:\s*var\(--background-fill\)/);
    expect(zone).toMatch(/border:\s*1px solid transparent/);
    expect(zone).not.toMatch(/dashed/);
    expect(CSS).toMatch(/\.br-workflow-dropzone:hover\s*\{[^}]*var\(--background-fill-strong\)/);
  });

  it('draws Cancel as the filled secondary', () => {
    renderForm();
    expect(screen.getByRole('button', { name: copy.cancel })).toHaveClass('br-fill-rest');
  });
});
