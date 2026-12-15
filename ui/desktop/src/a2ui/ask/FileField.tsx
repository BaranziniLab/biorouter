import { Button } from '../../components/ui/button';
import { File, FileSpreadsheet, Folder } from '../../components/icons/app-icons';
import { homeFolder, tildePath } from '../../utils/folderPath';
import { isBrowserSurface } from '../../utils/surface';
import { TextBox } from './TextBox';
import type { FieldProps } from './types';

/**
 * A path on this computer, chosen in the system's own dialog and sent as words: nothing is attached
 * and no folder is opened to the agent by it. A served page has no such dialog, so there it is typed.
 */
export function FileField({
  field,
  value,
  change,
  id,
  describedBy,
  invalid,
  labelledBy,
}: FieldProps<string> & { labelledBy?: string }) {
  const folder = field.folder === true;
  if (isBrowserSurface())
    return (
      <TextBox
        machine
        id={id}
        value={value ?? ''}
        change={(path) => change(path || undefined)}
        labelledBy={labelledBy}
        describedBy={describedBy}
        invalid={invalid}
        placeholder={folder ? 'Path to a folder' : 'Path to a file'}
      />
    );
  const choose = async () => {
    // Only the folder dialog can pick a folder on Windows and Linux, and make a new one.
    const path = folder
      ? (await window.electron.directoryChooser()).filePaths[0]
      : await window.electron.selectFileOrDirectory(value);
    if (path) change(tildePath(path, homeFolder()));
  };
  if (!value)
    return (
      <Button
        type="button"
        id={id}
        variant="secondary"
        aria-describedby={describedBy}
        onClick={() => void choose()}
      >
        {folder ? 'Choose a folder…' : 'Choose a file…'}
      </Button>
    );
  const Icon = folder ? Folder : /\.(csv|tsv|xlsx?|parquet)$/i.test(value) ? FileSpreadsheet : File;
  return (
    <div className="br-ask-file">
      <span>
        <Icon aria-hidden />
        <bdi>{value}</bdi>
      </span>
      <Button
        type="button"
        id={id}
        size="sm"
        variant="secondary"
        aria-describedby={describedBy}
        onClick={() => void choose()}
      >
        Change…
      </Button>
    </div>
  );
}
