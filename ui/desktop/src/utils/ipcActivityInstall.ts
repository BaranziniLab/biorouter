/**
 * ipcActivityInstall.ts
 *
 * Imported for its side effect, as the second import of `main.ts` (the first
 * chooses the user data folder and must stay first): it starts recording IPC
 * calls (see `ipcActivity.ts`) before any module registers a handler.
 * `utils/workflowHash.ts` registers two at import time, and imports run in
 * order, so this has to come before it to see them. `ipcActivity.test.ts` pins
 * the order.
 */
import { ipcMain } from 'electron';
import { instrumentIpcMain } from './ipcActivity';

instrumentIpcMain(ipcMain);
