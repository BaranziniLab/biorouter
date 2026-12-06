import { beforeEach, describe, expect, it, vi } from 'vitest';
import { installRegistrySkill } from './installSkill';
import type { RegistrySkill } from './registry';

const mocks = vi.hoisted(() => ({
  installSkillPackage: vi.fn(),
  downloadRegistryAsset: vi.fn(),
}));

vi.mock('../../api', () => ({
  installSkillPackage: (...args: unknown[]) => mocks.installSkillPackage(...args),
}));

const skill = {
  id: 'single-cell',
  name: 'single-cell',
  download: 'https://example/x.zip',
} as RegistrySkill;

beforeEach(() => {
  vi.clearAllMocks();
  mocks.downloadRegistryAsset.mockResolvedValue({ path: '/tmp/single-cell.zip' });
  // @ts-expect-error test shim
  window.electron = { downloadRegistryAsset: mocks.downloadRegistryAsset };
});

describe('installRegistrySkill', () => {
  /**
   * Parity: a marketplace asset goes through the same import pipeline a
   * repository URL, a local ZIP and the CLI do. It used to be extracted by the
   * renderer and written file by file, so a multi-skill asset got the same
   * flattening a pasted URL did.
   */
  /**
   * The daemon fetches the release from its pinned address and checks the
   * digest BAAM publishes; the renderer only names the id. A download in the
   * main process gave the daemon a bare file and no way to tell it was BAAM's.
   */
  it('installs through the shared importer rather than unzipping in the renderer', async () => {
    mocks.installSkillPackage.mockResolvedValue({
      data: {
        status: 'installed',
        preview: {},
        installed: [{ displayName: 'single-cell', kind: 'single', skills: ['single-cell'] }],
      },
    });
    const result = await installRegistrySkill(skill);
    expect(result).toEqual({
      ok: true,
      name: 'single-cell',
      installed: [
        { name: 'single-cell', kind: 'single', skills: ['single-cell'], replaced: false },
      ],
    });
    expect(mocks.installSkillPackage.mock.calls[0][0].body).toEqual({
      registryId: 'single-cell',
    });
    expect(mocks.downloadRegistryAsset).not.toHaveBeenCalled();
  });

  /// A marketplace package is ONE installed unit holding several skills. The
  /// modal's toast counts skills from this, so it must come back whole.
  it("returns the daemon's account of a package: its name and every component", async () => {
    const components = ['single-cell-qc', 'single-cell-clustering', 'single-cell-annotation'];
    mocks.installSkillPackage.mockResolvedValue({
      data: {
        status: 'installed',
        preview: {},
        installed: [{ displayName: 'single-cell', kind: 'bundle', skills: components }],
      },
    });
    const result = await installRegistrySkill(skill);
    expect(result.installed).toEqual([
      { name: 'single-cell', kind: 'bundle', skills: components, replaced: false },
    ]);
  });

  it('surfaces an ambiguous asset as a question rather than resolving it', async () => {
    mocks.installSkillPackage.mockResolvedValue({
      data: {
        status: 'needsChoice',
        planId: 'plan-3',
        preview: {
          ambiguity: { reason: 'Cannot tell', components: ['a', 'b'] },
          components: [{ name: 'a' }, { name: 'b' }],
        },
      },
    });
    const result = await installRegistrySkill(skill);
    expect(result.ok).toBe(false);
    expect(result.needsChoice).toEqual({
      planId: 'plan-3',
      reason: 'Cannot tell',
      components: ['a', 'b'],
    });
  });

  it('reports an install refusal', async () => {
    mocks.installSkillPackage.mockRejectedValue(new Error('disk full'));
    const result = await installRegistrySkill(skill);
    expect(result).toEqual({ ok: false, name: 'single-cell', error: 'disk full' });
  });

  /// The generated client throws the response BODY, and this route answers a
  /// refusal with a plain string. Only an `Error` was read, so every explained
  /// refusal surfaced as "Could not install <name>".
  it("keeps the daemon's reason when it refuses the install", async () => {
    mocks.installSkillPackage.mockRejectedValue(
      'could not install `single-cell`: the skills directory is read-only'
    );
    expect((await installRegistrySkill(skill)).error).toBe(
      'could not install `single-cell`: the skills directory is read-only'
    );
    mocks.installSkillPackage.mockRejectedValue({ message: 'nothing selected to install' });
    expect((await installRegistrySkill(skill)).error).toBe('nothing selected to install');
    mocks.installSkillPackage.mockRejectedValue({});
    expect((await installRegistrySkill(skill)).error).toBe('Could not install single-cell');
  });

  it('says when an install replaced one already there', async () => {
    mocks.installSkillPackage.mockResolvedValue({
      data: {
        status: 'installed',
        preview: {},
        installed: [{ displayName: 'single-cell', kind: 'bundle', skills: ['a'], replaced: true }],
      },
    });
    expect((await installRegistrySkill(skill)).installed?.[0].replaced).toBe(true);
  });
});
