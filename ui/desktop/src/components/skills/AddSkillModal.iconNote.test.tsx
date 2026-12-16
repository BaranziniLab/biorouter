import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import AddSkillModal from './AddSkillModal';
import type { ImportPreview, InstalledPackage } from '../../api';

const mocks = vi.hoisted(() => ({
  previewSkillPackage: vi.fn(),
  installSkillPackage: vi.fn(),
  toastSuccess: vi.fn(),
  toastError: vi.fn(),
}));

vi.mock('../../api', () => ({
  previewSkillPackage: (...args: unknown[]) => mocks.previewSkillPackage(...args),
  installSkillPackage: (...args: unknown[]) => mocks.installSkillPackage(...args),
}));

vi.mock('../../toasts', () => ({
  toastSuccess: mocks.toastSuccess,
  toastError: mocks.toastError,
}));

const MISSING = 'This skill has no icon yet, so it shows a plain one.';

const PREVIEW: ImportPreview = {
  kind: 'single',
  id: 'tube-keeper',
  displayName: 'tube-keeper',
  version: null,
  entryPoint: null,
  groups: {},
  components: [
    {
      name: 'tube-keeper',
      description: 'Keeps a freezer list',
      directory: '',
      group: null,
      entryPoint: false,
    },
  ],
  evidence: 'singleSkill',
  ambiguity: null,
  source: { url: null, reference: null, resolvedCommit: null, installer: null },
  shadows: [],
  fileCount: 1,
};

function unit(iconNote?: string): InstalledPackage {
  return {
    id: 'tube-keeper',
    displayName: 'tube-keeper',
    kind: 'single',
    skills: ['tube-keeper'],
    entryPoint: null,
    directory: '/skills/tube-keeper',
    replaced: false,
    catalogGeneration: 2,
    ...(iconNote ? { iconNote } : {}),
  };
}

beforeEach(() => vi.clearAllMocks());

/** The install notice says the daemon's icon sentence once, and only when there is one. */
describe('AddSkillModal: the icon sentence', () => {
  for (const iconNote of [MISSING, undefined]) {
    it(iconNote ? 'adds the sentence to the notice' : 'says only that it installed', async () => {
      mocks.previewSkillPackage.mockResolvedValue({
        data: { status: 'needsChoice', planId: 'plan-1', preview: PREVIEW },
      });
      mocks.installSkillPackage.mockResolvedValue({
        data: { status: 'installed', preview: PREVIEW, installed: [unit(iconNote)] },
      });
      const onSaved = vi.fn();
      render(<AddSkillModal onClose={() => {}} onSaved={onSaved} />);
      fireEvent.change(screen.getByPlaceholderText('https://github.com/owner/repo'), {
        target: { value: 'https://github.com/example/tube-keeper' },
      });
      fireEvent.click(screen.getByRole('button', { name: 'Look up' }));
      await screen.findAllByText('tube-keeper');
      fireEvent.click(screen.getByRole('button', { name: /^Install/ }));
      await waitFor(() => expect(onSaved).toHaveBeenCalled());
      const { msg } = mocks.toastSuccess.mock.calls[0][0] as { msg: string };
      expect(msg.split(MISSING).length - 1).toBe(iconNote ? 1 : 0);
    });
  }
});
