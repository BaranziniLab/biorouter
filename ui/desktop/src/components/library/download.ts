import { openInBrowser } from '../../utils/openInBrowser';
import { isBrowserSurface } from '../../utils/surface';
import { trustedUrl } from './search';
import type { LibraryItem, LibraryKind } from './types';

// Only the reviewed workflow ships in full. For BRXT and ZIP releases the
// approved external-browser handoff keeps downloads separate from installation.
export async function downloadListing(kind: LibraryKind, item: LibraryItem) {
  if (!item.download || !trustedUrl(item.download.url, true)) return;
  if (kind !== 'workflow') return openInBrowser(item.download.url);
  const { workflowListing, workflowYaml } = await import('../workflows/workflowListing');
  if (
    !workflowListing.download ||
    item.registryId !== workflowListing.registryId ||
    item.download.url !== workflowListing.download.url
  )
    return openInBrowser(item.download.url);
  const { filename } = workflowListing.download;
  if (isBrowserSurface()) {
    const anchor = document.createElement('a');
    anchor.href = URL.createObjectURL(new Blob([workflowYaml], { type: 'application/yaml' }));
    anchor.download = filename;
    try {
      document.body.appendChild(anchor);
      anchor.click();
    } finally {
      anchor.remove();
      URL.revokeObjectURL(anchor.href);
    }
    return;
  }
  const { workflowsCopy: copy } = await import('../workflows/copy');
  const result = await window.electron.showSaveDialog({
    title: copy.exportDialogTitle,
    defaultPath: filename,
    filters: [{ name: copy.yamlFiles, extensions: ['yaml', 'yml'] }],
  });
  if (result.canceled || !result.filePath) return;
  if (!(await window.electron.writeFile(result.filePath, workflowYaml)))
    throw new Error(copy.couldNotWriteFile);
}
