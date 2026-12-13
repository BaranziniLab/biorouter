import { afterEach, describe, expect, it, vi } from 'vitest';
import { BROWSER_SURFACE_MARKER } from '../../utils/surface';
import { workflowListing, workflowYaml } from '../workflows/workflowListing';
import { downloadListing } from './download';

describe('bundled workflow downloads', () => {
  const original = window.electron;
  const create = URL.createObjectURL;
  const revoke = URL.revokeObjectURL;
  afterEach(() => {
    window.electron = original;
    URL.createObjectURL = create;
    URL.revokeObjectURL = revoke;
    delete document.documentElement.dataset.biorouterSurface;
    vi.restoreAllMocks();
  });

  it('saves verified YAML only after the person selects a path and surfaces write refusals', async () => {
    const showSaveDialog = vi
      .fn()
      .mockResolvedValueOnce({ canceled: true })
      .mockResolvedValue({ canceled: false, filePath: '/chosen/workflow.yaml' });
    const writeFile = vi.fn().mockResolvedValue(false);
    window.electron = { ...original, showSaveDialog, writeFile };
    await downloadListing('workflow', workflowListing);
    expect(writeFile).not.toHaveBeenCalled();
    await expect(downloadListing('workflow', workflowListing)).rejects.toThrow(/written/);
    expect(writeFile).toHaveBeenCalledExactlyOnceWith('/chosen/workflow.yaml', workflowYaml);
  });
  it('downloads directly to the browser without a server write', async () => {
    const showSaveDialog = vi.fn(),
      writeFile = vi.fn();
    window.electron = { ...original, showSaveDialog, writeFile };
    document.documentElement.dataset.biorouterSurface = BROWSER_SURFACE_MARKER;
    URL.createObjectURL = vi.fn(() => 'blob:workflow');
    URL.revokeObjectURL = vi.fn();
    const downloads: string[] = [];
    vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (
      this: HTMLAnchorElement
    ) {
      downloads.push(this.download);
    });
    await downloadListing('workflow', workflowListing);
    expect(downloads).toEqual(['ehr-diabetes-dashboard.yaml']);
    expect(URL.revokeObjectURL).toHaveBeenCalledWith('blob:workflow');
    expect(showSaveDialog).not.toHaveBeenCalled();
    expect(writeFile).not.toHaveBeenCalled();
  });
});
