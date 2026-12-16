import { beforeEach, describe, expect, it, vi } from 'vitest';
import { installRegistrySkill } from './installSkill';
import type { RegistrySkill } from './registry';

const mocks = vi.hoisted(() => ({ installSkillPackage: vi.fn() }));

vi.mock('../../api', () => ({
  installSkillPackage: (...args: unknown[]) => mocks.installSkillPackage(...args),
}));

const MISSING = 'This skill has no icon yet, so it shows a plain one.';

beforeEach(() => vi.clearAllMocks());

describe('installRegistrySkill: the icon sentence', () => {
  /** The daemon's sentence reaches the unit it is about, and a unit with a fine icon has none. */
  it('carries each installed unit iconNote through, and leaves it off when absent', async () => {
    mocks.installSkillPackage.mockResolvedValue({
      data: {
        status: 'installed',
        preview: {},
        installed: [
          { displayName: 'alpha', kind: 'single', skills: ['alpha'], iconNote: MISSING },
          { displayName: 'beta', kind: 'single', skills: ['beta'] },
        ],
      },
    });
    const result = await installRegistrySkill({ id: 'pack', name: 'pack' } as RegistrySkill);
    expect(result.installed).toEqual([
      { name: 'alpha', kind: 'single', skills: ['alpha'], replaced: false, iconNote: MISSING },
      { name: 'beta', kind: 'single', skills: ['beta'], replaced: false },
    ]);
  });
});
