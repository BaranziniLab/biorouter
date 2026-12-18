import { useAppCommands } from '../shortcuts/useAppCommands';

/**
 * The app's keys, as `App` mounts them, for a test of one part of the page. Render it inside the
 * same router as the part, and press the key where the person is.
 */
export function AppKeys() {
  useAppCommands();
  return null;
}
