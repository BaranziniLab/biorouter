/**
 * ipcActivityInstall.ts
 *
 * Imported for its side effect, as the FIRST import of `main.ts`: it starts
 * recording IPC calls (see `ipcActivity.ts`) before any module registers a
 * handler. `utils/workflowHash.ts` registers two at import time, and imports run
 * in order, so this has to come before every other import there to see them.
 */
import { ipcMain } from 'electron';
import { instrumentIpcMain } from './ipcActivity';

instrumentIpcMain(ipcMain);
