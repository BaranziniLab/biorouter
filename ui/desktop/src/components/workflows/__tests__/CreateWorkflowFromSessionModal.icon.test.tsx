import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import CreateWorkflowFromSessionModal from '../CreateWorkflowFromSessionModal';
import { createWorkflow } from '../../../api/sdk.gen';
import type { CreateWorkflowResponse } from '../../../api/types.gen';
import { saveWorkflow } from '../../../workflow/workflow_management';

vi.mock('../../../api/sdk.gen', () => ({
  createWorkflow: vi.fn(),
  getExtensions: vi.fn().mockResolvedValue({ data: { extensions: [] }, error: undefined }),
  getSessionExtensions: vi.fn().mockResolvedValue({ data: { extensions: [] }, error: undefined }),
  listBases: vi.fn().mockResolvedValue({ data: [], error: undefined }),
  getActive: vi.fn().mockResolvedValue({
    data: { active_kb: null, hidden_kbs: [] },
    error: undefined,
  }),
  skillCatalogHandler: vi.fn().mockResolvedValue({
    data: { generation: 1, roots: [], skills: [], bundles: [] },
    error: undefined,
  }),
}));

vi.mock('../../../toasts', () => ({
  toastError: vi.fn(),
}));

vi.mock('../../../workflow/workflow_management', () => ({
  saveWorkflow: vi.fn().mockResolvedValue('saved-workflow-id'),
}));

const mockCreateWorkflow = vi.mocked(createWorkflow);
const mockSaveWorkflow = vi.mocked(saveWorkflow);

// What the daemon sends for an icon the generator drew: the reader's clean form.
const ICON = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#9a6a1c" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">
  <path d="M3 2.5L10 2.5L13 5.5L13 13.5L3 13.5Z"/>
  <path d="M10 2.5L10 5.5L13 5.5"/>
  <path d="M6.5 10A1.5 1.5 0 1 1 9.5 10A1.5 1.5 0 1 1 6.5 10Z" fill="#3a62a3" stroke="none"/>
</svg>
`;

/** The generation answers with this workflow. Not typed as `Workflow`, so it compiles before
 * the generated type has `icon`. */
function generating(workflow: Record<string, unknown>) {
  mockCreateWorkflow.mockResolvedValue({
    data: { workflow } as unknown as CreateWorkflowResponse,
    error: undefined,
    request: new globalThis.Request('http://localhost/test'),
    response: new globalThis.Response(),
  } as never);
}

const PLAIN = {
  title: 'Freezer tube log',
  description: "Keeps the freezer's sample list",
  instructions: 'Log each tube with its box and position',
};

/** Wait for the form, press "Create workflow", and return what was saved. */
async function saveTheWorkflow() {
  const user = userEvent.setup();
  render(
    <CreateWorkflowFromSessionModal
      isOpen
      onClose={vi.fn()}
      sessionId="test-session-id"
      onWorkflowCreated={vi.fn()}
    />
  );
  await waitFor(() => expect(screen.getByTestId('create-workflow-button')).toBeEnabled(), {
    timeout: 2000,
  });
  const modal = screen.getByTestId('create-workflow-modal');
  // No field shows the icon: it is kept for saving and drawn only by the icon reader's numbers.
  expect(modal.textContent).not.toContain('viewBox');
  expect(modal.innerHTML).not.toContain('M3 2.5L10 2.5');
  await user.click(screen.getByTestId('create-workflow-button'));
  await waitFor(() => expect(mockSaveWorkflow).toHaveBeenCalledTimes(1));
  return mockSaveWorkflow.mock.calls[0]?.[0];
}

describe('CreateWorkflowFromSessionModal and the icon', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    Object.assign(window, {
      electron: { listSkillDirs: vi.fn().mockResolvedValue([]) },
    });
  });

  it('saves the icon the generator drew, exactly as it came', async () => {
    generating({ ...PLAIN, icon: ICON });
    const saved = await saveTheWorkflow();
    expect(saved).toMatchObject({ title: PLAIN.title, icon: ICON });
  });

  it.each([
    ['no icon', PLAIN],
    ['a null icon', { ...PLAIN, icon: null }],
    ['an icon that is not text', { ...PLAIN, icon: { svg: ICON } }],
  ])('saves no icon key when the generation brings %s', async (_, workflow) => {
    generating(workflow);
    const saved = await saveTheWorkflow();
    expect(saved?.title).toBe(PLAIN.title);
    expect(saved).not.toHaveProperty('icon');
  });
});
