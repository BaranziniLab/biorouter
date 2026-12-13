import { useSyncExternalStore } from 'react';
import { SettingRow } from '../../ui/setting-row';
import { SegmentedControl } from '../../ui/segmented-control';
import { isBrowserSurface } from '../../../utils/surface';
import {
  readLinkTarget,
  subscribeLinkTarget,
  writeLinkTarget,
  type LinkTarget,
} from '../../artifacts/linkPreference';
import { displayCopy } from './copy';

/**
 * Settings > Chat > Display > Open links in (BB-02): the Biorouter Browser in the chat's panel,
 * or the default browser. Not shown on a `biorouter serve` page, which has no built-in browser:
 * its links always open in a new tab of the person's own browser.
 *
 * The row follows the stored choice rather than holding its own copy, so a change made in another
 * window, or by a chat in this one, shows here at once.
 */
export function OpenLinksInRow() {
  const target = useSyncExternalStore(subscribeLinkTarget, readLinkTarget, readLinkTarget);
  if (isBrowserSurface()) return null;
  return (
    <SettingRow
      helpDisplay="hidden"
      data-setting-id="display.open_links_in"
      label={displayCopy.openLinksIn}
      help={displayCopy.openLinksInHelp}
    >
      <SegmentedControl<LinkTarget>
        fill
        options={displayCopy.openLinksOptions.map((option) => ({
          value: option.key as LinkTarget,
          label: option.key === 'biorouter' ? 'Biorouter' : option.label,
          ariaLabel: option.label,
          testId: `open-links-in-${option.key}`,
        }))}
        value={target}
        onValueChange={(next) => writeLinkTarget(next)}
      />
    </SettingRow>
  );
}
