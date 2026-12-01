import { Note } from '../ui/note';
import { AlertCircle } from '../icons/app-icons';
import { useConfig } from '../ConfigContext';

/** The words on the fold that holds every warning after the first. */
export const MORE_WARNINGS_LABEL = 'More warnings';

/**
 * The daemon's standing warnings about the configured extensions
 * (`config::get_warnings`, served with `GET /config/extensions`), on the page
 * they are about. The command line prints the same list when a session starts
 * and in `biorouter configure`; until this note the desktop fetched it and
 * showed it nowhere.
 *
 * One of them is the one notice for an extension installed under its old id and
 * its new one (`gptragent` and `gptr`, `config::extension_renames`): both load
 * as written, nothing is renamed, and the person resolves it by removing one,
 * which this page is where they do.
 *
 * One line up front, the rest folded (owner, 2026-11-13): the first warning is
 * the note's sentence, every other one is behind its disclosure.
 */
export function ExtensionConfigWarnings() {
  const { extensionWarnings } = useConfig();
  const warnings = extensionWarnings ?? [];
  if (warnings.length === 0) return null;
  const [first, ...rest] = warnings;
  return (
    <Note
      tone="warning"
      role="status"
      icon={AlertCircle}
      testId="extension-config-warnings"
      className="mb-4"
      details={
        rest.length > 0 ? (
          <ul className="list-disc space-y-1 pl-4">
            {rest.map((warning) => (
              <li key={warning}>{warning}</li>
            ))}
          </ul>
        ) : undefined
      }
      detailsLabel={MORE_WARNINGS_LABEL}
    >
      {first}
    </Note>
  );
}
