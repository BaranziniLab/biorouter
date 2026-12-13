import type { ExtensionConfig } from '../../../api/types.gen';
import { toastService } from '../../../toasts';
import { ExtensionWriteRefused, extensionWriteRefusal } from './extensionWriteRefusal';

interface DeleteExtensionProps {
  name: string;
  removeFromConfig: (name: string) => Promise<void>;
  extensionConfig?: ExtensionConfig;
}

/**
 * Deletes an extension from config (will no longer be loaded in new sessions)
 */
export async function deleteExtension({ name, removeFromConfig }: DeleteExtensionProps) {
  try {
    await removeFromConfig(name);
    toastService.success({
      title: name,
      msg: 'Extension removed. Saved credentials were retained and may be reused on reinstall.',
    });
  } catch (error) {
    console.error('Failed to remove extension from config:', error);
    throw error;
  }
}

interface ToggleExtensionDefaultProps {
  toggle: 'toggleOn' | 'toggleOff';
  extensionConfig: ExtensionConfig;
  addToConfig: (name: string, extensionConfig: ExtensionConfig, enabled: boolean) => Promise<void>;
  itemKind?: 'capability' | 'extension';
}

/**
 * Turn an extension (or a capability) on or off for new chats.
 *
 * ⚠ **No success toast** (owner decision 6.9, spec 3.11): the switch IS the confirmation, and a
 * toast for it put a second, slower voice on every flip. A failure still raises one, because then
 * the switch is the thing that is wrong. Capabilities share this call, so the same holds for them.
 */
export async function toggleExtensionDefault({
  toggle,
  extensionConfig,
  addToConfig,
  itemKind = 'extension',
}: ToggleExtensionDefaultProps) {
  const enabled = toggle === 'toggleOn';

  try {
    await addToConfig(extensionConfig.name, extensionConfig, enabled);
  } catch (error) {
    console.error(`Failed to update ${itemKind} default in config:`, error);
    // The title is the name, so the message is only what could not be done; "default" was the
    // config's word for it, not the person's.
    toastService.error({
      title: extensionConfig.name,
      msg: enabled ? 'Could not turn on' : 'Could not turn off',
    });
    throw error;
  }
}

interface ActivateExtensionDefaultProps {
  addToConfig: (name: string, extensionConfig: ExtensionConfig, enabled: boolean) => Promise<void>;
  extensionConfig: ExtensionConfig;
}

/**
 * Add an extension and turn it on for new chats.
 *
 * A write the daemon refused with a sentence (a name Biorouter keeps for its own capability)
 * raises no toast: it rejects with {@link ExtensionWriteRefused}, and the dialog that asked shows
 * the sentence and stays open. Any other failure raises the error toast and rethrows. The success
 * toast is only ever for a write the daemon accepted.
 */
export async function activateExtensionDefault({
  addToConfig,
  extensionConfig,
}: ActivateExtensionDefaultProps): Promise<void> {
  try {
    await addToConfig(extensionConfig.name, extensionConfig, true);
    toastService.success({
      title: extensionConfig.name,
      msg: 'Extension added and enabled',
    });
  } catch (error) {
    const refusal = extensionWriteRefusal(error);
    if (refusal) throw new ExtensionWriteRefused(refusal);
    console.error('Failed to add extension to config:', error);
    toastService.error({
      title: extensionConfig.name,
      msg: 'Failed to add extension',
    });
    throw error;
  }
}
