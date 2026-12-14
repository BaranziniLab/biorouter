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
    expect(install).toMatch(/reviewedBrxt\.verify\(\s*event\.sender,\s*client,/);
    expect(install).toContain('reviewedManifest');
    expect(install).not.toContain('installCheckedZip');
  });

  /**
   * OP-P0-11. The daemon's update response says when the new bundle shipped no
   * `uv.lock`. The updater's host must hand that back rather than discard it,
   * or the update notice cannot say it.
   */
  it('hands the update response’s lock-file signal back to the updater', () => {
    const start = MAIN_TS.indexOf('async update(bytes, input)');
    expect(start, 'the extension update host was not found').toBeGreaterThan(-1);
    const update = MAIN_TS.slice(start, start + 800);
    expect(update).toMatch(
      /const (\w+) = await postPackageBytes\(\s*client,\s*'\/headless\/brxt\/upload-update',/
    );
    expect(update).toMatch(/dependenciesUnpinned: (\w+)\.dependenciesUnpinned === true/);
  });

  /**
   * OP-P0-11, review round 2. The background updater holds an update that would
   * resolve the packages of a pinned install. The notice's one action reaches
   * the updater through this channel, and the update host sends the input it is
   * given, so the acceptance the updater adds reaches the daemon.
   */
  it('wires the person’s acceptance of a held update from the window to the daemon', () => {
    const accept = handlerBody('extension-update:accept-unpinned');
    expect(accept).toContain('acceptUnpinnedExtensionUpdate(heldId, extensionUpdateSender(event))');
    expect(accept).toContain("typeof heldId !== 'string'");
    const start = MAIN_TS.indexOf('async update(bytes, input)');
    expect(MAIN_TS.slice(start, start + 800)).toMatch(
      /postPackageBytes\(\s*client,\s*'\/headless\/brxt\/upload-update',\s*bytes,\s*input,/
    );
    const preload = readFileSync(join(__dirname, 'preload.ts'), 'utf8');
    expect(preload).toMatch(
      /acceptUnpinnedExtensionUpdate: \(heldId\) =>\s*ipcRenderer\.invoke\('extension-update:accept-unpinned', heldId\)/
    );
  });

  it('binds page operations to the app main frame and its attached daemon proof', () => {
    const sender = MAIN_TS.split('function extensionUpdateSender(')[1].split('ipcMain.handle')[0];
    expect(sender).toContain('appFrameOwner(event)');
    expect(sender).toContain('biorouterdClients.get(owner.id)');
    expect(sender).toContain('windowDaemons.get(owner.id)');
    expect(sender).toContain('!daemon?.userActionKey');
    expect(sender).toContain('daemon.baseUrl');
    expect(sender).toContain('packageUpdateHost(client, id, daemon.userActionKey)');
    expect(sender).not.toMatch(/selectUpdateOwner|getFocusedWindow|loadSettings/);
    const frame = MAIN_TS.split('function appFrameOwner(')[1].split('return owner;')[0];
    expect(frame).toContain('windowMap.get(owner.id) !== owner');
    expect(frame).toContain('frame !== event.sender.mainFrame');
    expect(frame).toContain('!isAppOrigin(frame.url, rendererEntryUrl())');
    const upload = MAIN_TS.split('async update(bytes, input)')[1].split('return {')[0];
    expect(upload).toContain("'X-User-Action': proof");
    const preload = readFileSync(join(__dirname, 'preload.ts'), 'utf8');
    for (const action of ['inventory', 'check', 'apply']) {
      const channel = 'extension-update:' + action;
      const body = handlerBody(channel).split('ipcMain.handle')[0];
      expect(body).toContain('extensionUpdateSender(event)');
      expect(body).not.toMatch(/runExtension|acceptUnpinned/);
      expect(preload).toContain(`ipcRenderer.invoke('${channel}'`);
    }
  });

  it('sends removal with the same window daemon’s user action proof', () => {
    const uninstall = handlerBody('brxt:uninstall');
    expect(uninstall).toContain('biorouterdClients.get(owner.id)');
    expect(uninstall).toContain("attachedDaemonKey(windowDaemons, owner.id, 'userActionKey'");
    expect(uninstall.indexOf('if (!proof)')).toBeGreaterThan(-1);
    expect(uninstall.indexOf('if (!proof)')).toBeLessThan(uninstall.indexOf('client.post'));
    expect(uninstall).toContain("headers: { 'X-User-Action': proof }");
    expect(uninstall).toContain("url: '/headless/brxt/uninstall'");
  });
});
