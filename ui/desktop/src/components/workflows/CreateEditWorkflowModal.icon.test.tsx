import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import CreateEditWorkflowModal from './CreateEditWorkflowModal';
import { workflowFormCopy as copy } from './copy';

vi.mock('../../api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api')>()),
  getExtensions: vi.fn().mockResolvedValue({ data: { extensions: [] } }),
}));

const saving = vi.hoisted(() => ({ save: vi.fn() }));
vi.mock('../../workflow/workflow_management', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../workflow/workflow_management')>()),
  saveWorkflow: saving.save,
}));

// The maker's guide's example, as a workflow carries it under `icon: |`.
const ICON = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#4b7d36" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">
  <rect x="4.25" y="2" width="7.5" height="3" rx="1"/>
  <path d="M5.5 5v4.75L8 14.25l2.5-4.5V5"/>
  <path d="M11.75 3.5h1c.5 0 .75.25.75.75v3"/>
  <path d="M6.6 11h2.8L8 13.4Z" fill="#3a62a3" stroke="none"/>
</svg>
`;

// Not a literal typed as `Workflow`, so this compiles before the generated type has `icon`.
const withIcon = {
  title: 'Tube log',
  description: "Keep the freezer's tubes",
  instructions: 'Log each tube',
  icon: ICON,
};

describe('CreateEditWorkflowModal and the icon', () => {
  it.each([
    ['Save', copy.save],
    ['Save and run', copy.saveAndRun],
  ])('%s keeps the icon as written, and the editor never shows its text', async (_, label) => {
    saving.save.mockReset();
    saving.save.mockResolvedValue('wf-1');
    Object.assign(window, { electron: { ...window.electron, createChatWindow: vi.fn() } });
    render(<CreateEditWorkflowModal isOpen onClose={vi.fn()} workflow={withIcon} />);

    const dialog = screen.getByRole('dialog', { name: copy.editTitle });
    expect(dialog.textContent).not.toContain('viewBox');
    expect(dialog.innerHTML).not.toContain('M5.5 5v4.75');

    fireEvent.change(screen.getByRole('textbox', { name: copy.title }), {
      target: { value: 'Tube log, renamed' },
    });
    fireEvent.click(screen.getByRole('button', { name: label }));
    await waitFor(() => expect(saving.save).toHaveBeenCalledTimes(1));
    expect(saving.save.mock.calls[0][0]).toMatchObject({
      title: 'Tube log, renamed',
      icon: ICON,
    });
  });

  it('saves no icon for a workflow that has none', async () => {
    saving.save.mockReset();
    saving.save.mockResolvedValue('wf-2');
    const { icon: _icon, ...plain } = withIcon;
    render(<CreateEditWorkflowModal isOpen onClose={vi.fn()} workflow={plain} />);
    fireEvent.click(screen.getByRole('button', { name: copy.save }));
    await waitFor(() => expect(saving.save).toHaveBeenCalledTimes(1));
    expect(saving.save.mock.calls[0][0]).not.toHaveProperty('icon');
  });
});
