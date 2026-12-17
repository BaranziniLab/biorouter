/**
 * E2E test: Full SPOKE .brxt install flow
 *
 * Connects to the forge-launched Electron app via Chrome DevTools Protocol on
 * port 9222 (enabled by ENABLE_PLAYWRIGHT=true → app.commandLine.appendSwitch).
 * PLAYWRIGHT_BRXT_FILE bypasses the native file dialog in main.ts.
 *
 * SPOKE 0.5.3 and 0.5.4 need no passcode: they connect through the SPOKE
 * gateway with a shared read-only account. Their manifest declares only optional
 * settings, so the install needs nothing typed in. From 0.5.5 the gateway
 * username and password are required, so this test stays on the v0.5.4 asset.
 *
 * Prerequisites:
 *  - biorouterd backend running on port 3000 (start with: just debug-server)
 *  - /tmp/bundle-work/spokeagent.brxt must exist: the v0.5.4 release asset,
 *    https://github.com/BaranziniLab/biorouter-spoke/releases/download/v0.5.4/spokeagent.brxt
 */

import { test, expect, chromium } from '@playwright/test';
import { join } from 'path';
import { spawn } from 'child_process';
import type { Page, Browser } from '@playwright/test';
import { createSandbox, type Sandbox } from './helpers/sandbox';
import { openSidebarEntry } from './helpers/sidebar';

const BRXT_PATH = '/tmp/bundle-work/spokeagent.brxt';
// What the v0.5.4 manifest declares: five settings, none required. The four
// KNOWLEDGE_GRAPH_* ones choose another server or a personal account.
const SPOKE_VERSION = '0.5.4';
const OPTIONAL_SETTINGS = [
  'SPOKE_LOG_LEVEL',
  'KNOWLEDGE_GRAPH_URI',
  'KNOWLEDGE_GRAPH_USERNAME',
  'KNOWLEDGE_GRAPH_PASSWORD',
  'KNOWLEDGE_GRAPH_DATABASE',
];
const CDP_PORT = 9223; // use non-standard port to avoid colliding with existing apps

let browser: Browser;
let mainWindow: Page;
let forgeProcess: ReturnType<typeof spawn>;
let sandbox: Sandbox;

test.describe('SPOKE .brxt install flow', () => {
  test.skip(
    process.env.BIOROUTER_E2E_EXTERNAL !== '1',
    'Set BIOROUTER_E2E_EXTERNAL=1, with the backend and bundle in place.'
  );

  test.setTimeout(300_000); // 5 min — uv sync downloads deps

  test.beforeAll(async () => {
    // The install this drives is real, so it needs somewhere real to install to
    // that is not the operator's own config.
    sandbox = createSandbox();
    process.env.BIOROUTER_PATH_ROOT = sandbox.root;

    console.log('Starting electron-forge dev server…');

    forgeProcess = spawn('npm', ['run', 'start-gui'], {
      cwd: join(__dirname, '../..'),
      stdio: 'pipe',
      shell: true,
      env: {
        ...process.env,
        ELECTRON_IS_DEV: '1',
        NODE_ENV: 'development',
        BIOROUTER_ALLOWLIST_BYPASS: 'true',
        BIOROUTER_DISABLE_KEYRING: 'true',
        BIOROUTER_PATH_ROOT: sandbox.root,
        BIOROUTER_EXTERNAL_BACKEND: 'true',
        BIOROUTER_EXTERNAL_PORT: '3000',
        // Enables app.commandLine.appendSwitch('remote-debugging-port', CDP_PORT)
        ENABLE_PLAYWRIGHT: 'true',
        PLAYWRIGHT_CDP_PORT: String(CDP_PORT),
        // Bypasses native file dialog for Browse file button
        PLAYWRIGHT_BRXT_FILE: BRXT_PATH,
      },
    });

    forgeProcess.stdout?.on('data', (d) => process.stdout.write('[forge] ' + d));
    forgeProcess.stderr?.on('data', (d) => process.stderr.write('[forge] ' + d));

    // Poll until the CDP port is available (forge builds Vite + Electron starts)
    console.log(`Waiting for Electron CDP port ${CDP_PORT}…`);
    const deadline = Date.now() + 90_000;
    while (Date.now() < deadline) {
      try {
        const b = await chromium.connectOverCDP(`http://127.0.0.1:${CDP_PORT}`);
        await b.close();
        break;
      } catch {
        await new Promise((r) => setTimeout(r, 2000));
      }
    }

    // Connect to the running Electron app
    browser = await chromium.connectOverCDP(`http://127.0.0.1:${CDP_PORT}`);

    // Find the main renderer page (the React app window)
    const pages = browser.contexts().flatMap((ctx) => ctx.pages());
    mainWindow =
      pages.find((p) => p.url().includes('localhost') || p.url().startsWith('file://')) ?? pages[0];

    await mainWindow.waitForLoadState('domcontentloaded');

    try {
      await mainWindow.waitForLoadState('networkidle', { timeout: 15000 });
    } catch {
      // Backend activity prevents networkidle — continue anyway
    }

    await mainWindow.waitForFunction(() => {
      const root = document.getElementById('root');
      return root && root.children.length > 0;
    });
    await mainWindow.waitForTimeout(2000);

    console.log('App ready. PLAYWRIGHT_BRXT_FILE hook active → returns:', BRXT_PATH);
    await mainWindow.screenshot({ path: 'test-results/brxt-spoke-0-initial.png' });
  });

  test.afterAll(async () => {
    if (browser) await browser.close().catch(() => {});
    try {
      forgeProcess?.kill();
    } catch {
      /* ignore */
    }
  });

  test('1. Navigate to Extensions tab', async () => {
    // Behind the `Components` disclosure; `extensions-heading` has never existed
    // in this tree, so the `h1` was the only half of that pair that matched.
    await openSidebarEntry(mainWindow, 'Extensions');
    await mainWindow.waitForTimeout(1000);
    await expect(mainWindow.locator('h1:has-text("Extensions")').first()).toBeVisible({
      timeout: 10000,
    });
    await mainWindow.screenshot({ path: 'test-results/brxt-spoke-1-extensions-tab.png' });
    console.log('✓ Extensions tab');
  });

  test('2. Add, then "Install from file (.brxt)" opens the modal', async () => {
    // The Extensions band has one "Add extension" menu (Browse marketplace, Install from file, Custom extension…).
    await mainWindow
      .getByRole('button', { name: 'Add extension', exact: true })
      .click({ timeout: 5000 });
    await mainWindow.getByRole('menuitem', { name: 'Install from file (.brxt)' }).click();
    // Verify the modal dialog is open (avoid strict-mode by targeting the dialog role)
    await expect(mainWindow.locator('[role="dialog"]')).toBeVisible({ timeout: 5000 });
    await mainWindow.screenshot({ path: 'test-results/brxt-spoke-2-modal-open.png' });
    console.log('✓ Modal opened');
  });

  test('3. Click the drop zone: PLAYWRIGHT_BRXT_FILE hook returns SPOKEAgent .brxt', async () => {
    // The PLAYWRIGHT_BRXT_FILE env var makes the main-process IPC handler return
    // the preset path without opening a native dialog. The one-line drop zone is
    // itself the file control (it calls openBrxtFilePicker()).
    await mainWindow
      .getByRole('button', { name: /Drop a \.brxt file here/ })
      .click({ timeout: 5000 });

    // Validation runs; manifest preview card should appear
    await expect(mainWindow.locator('text=SPOKEAgent').first()).toBeVisible({ timeout: 20000 });
    await mainWindow.screenshot({ path: 'test-results/brxt-spoke-3-manifest-loaded.png' });
    console.log('✓ Manifest preview loaded: the drop zone opens the file picker');
  });

  test('4. Manifest info card shows name, version, two skills and no required setting', async () => {
    const dialog = mainWindow.locator('[role="dialog"]');
    // Use .first() to avoid strict-mode on multiple SPOKEAgent text nodes
    await expect(dialog.locator('text=SPOKEAgent').first()).toBeVisible();
    await expect(dialog.getByText(`v${SPOKE_VERSION}`).first()).toBeVisible();
    await expect(dialog.getByText('2 skills', { exact: false }).first()).toBeVisible();
    await expect(
      dialog.getByText('0 required env vars, 5 optional', { exact: false })
    ).toBeVisible();
    // Only optional settings, so the first step's button says so.
    const nextBtn = dialog.getByRole('button', { name: 'Next: optional settings' });
    await expect(nextBtn).toBeEnabled({ timeout: 5000 });
    await mainWindow.screenshot({ path: 'test-results/brxt-spoke-4-manifest-card.png' });
    console.log('✓ Manifest card OK, Next: optional settings enabled');
  });

  test('5. Next → the optional settings, and no passcode', async () => {
    const dialog = mainWindow.locator('[role="dialog"]');
    await dialog.getByRole('button', { name: 'Next: optional settings' }).click({ timeout: 5000 });
    await expect(dialog.getByText('Configure SPOKEAgent')).toBeVisible({ timeout: 5000 });
    await expect(dialog.getByText('Optional settings', { exact: true })).toBeVisible();
    for (const key of OPTIONAL_SETTINGS)
      await expect(dialog.getByText(key, { exact: true })).toBeVisible();
    await expect(dialog.getByText('SPOKEAGENT_PASSCODE')).toHaveCount(0);
    await mainWindow.screenshot({ path: 'test-results/brxt-spoke-5-env-form.png' });
    console.log('✓ Optional settings shown, no passcode asked for');
  });

  test('6. Every setting left as it is → Install asks for nothing', async () => {
    const dialog = mainWindow.locator('[role="dialog"]');
    for (const key of OPTIONAL_SETTINGS.filter((k) => k !== 'SPOKE_LOG_LEVEL'))
      await expect(dialog.getByLabel(key, { exact: true })).toHaveValue('');
    const installBtn = dialog.getByRole('button', { name: 'Install extension' });
    await expect(installBtn).toBeEnabled({ timeout: 3000 });
    await expect(dialog.getByText('Enter a value')).toHaveCount(0);
    await mainWindow.screenshot({ path: 'test-results/brxt-spoke-6-nothing-required.png' });
    console.log('✓ Nothing required, Install enabled');
  });

  test('7. Install SPOKE (uv sync runs)', async () => {
    await mainWindow
      .locator('[role="dialog"]')
      .getByRole('button', { name: 'Install extension' })
      .click();
    await expect(mainWindow.locator('button:has-text("Installing")')).toBeVisible({
      timeout: 5000,
    });
    console.log('Installing… (uv sync may take ~60s)');

    // Wait for modal to close (success) or error banner
    const closed = mainWindow
      .waitForSelector('dialog', { state: 'hidden', timeout: 180000 })
      .catch(() => null);
    const errBanner = mainWindow
      .waitForSelector('.bg-red-50', { timeout: 180000 })
      .catch(() => null);
    await Promise.race([closed, errBanner]);

    await mainWindow.screenshot({ path: 'test-results/brxt-spoke-7-post-install.png' });

    const hasError = await mainWindow
      .locator('.bg-red-50')
      .isVisible()
      .catch(() => false);
    if (hasError) {
      const msg = await mainWindow
        .locator('.bg-red-50')
        .innerText()
        .catch(() => '?');
      throw new Error('Install failed: ' + msg);
    }
    console.log('✓ Install succeeded');
  });

  test('8. SPOKE appears in Extensions list', async () => {
    // After modal closes, the extension appears in the list. Biorouter renamed
    // spokeagent to spoke locally, so either spelling may be shown.
    await expect(mainWindow.locator('text=/spoke/i').first()).toBeVisible({
      timeout: 10000,
    });
    await mainWindow.screenshot({ path: 'test-results/brxt-spoke-8-extension-listed.png' });
    console.log('✓ SPOKE in Extensions list');
  });
});
