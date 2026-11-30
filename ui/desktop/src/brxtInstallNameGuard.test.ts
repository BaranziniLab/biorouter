import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const MAIN_TS = readFileSync(join(__dirname, 'main.ts'), 'utf8');

/** The body of one `ipcMain.handle('<channel>', …)` registration. */
function handlerBody(channel: string): string {
  const start = MAIN_TS.indexOf(`'${channel}',`);
  expect(start, `${channel} handler not found — did the channel get renamed?`).toBeGreaterThan(-1);
  // Enough of the body to cover the guard, without depending on brace matching.
  return MAIN_TS.slice(start, start + 4000);
}

describe('package operations use the selected window daemon', () => {
  it('uploads the selected bytes and reviewed identity without supplying a workstation path', () => {
    const install = handlerBody('brxt:install').split("ipcMain.handle('brxt:uninstall'")[0];
    expect(install).toContain('biorouterdClients.get(owner.id)');
    expect(install).toContain('readBoundedFile(request.filePath');
    expect(install).toMatch(
      /postPackageBytes\(\s*client,\s*'\/headless\/brxt\/upload-install',\s*bytes,/
    );
    expect(install).toContain('reviewedBrxt.verify(event.sender, client');
    expect(install).toContain('reviewedManifest');
    expect(install).not.toContain('installCheckedZip');
  });

  it('sends removal to the same window daemon', () => {
    const uninstall = handlerBody('brxt:uninstall');
    expect(uninstall).toContain('biorouterdClients.get(windowId)');
    expect(uninstall).toContain("url: '/headless/brxt/uninstall'");
  });
});
