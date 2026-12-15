import { useId } from 'react';
import { Switch } from '../ui/switch';
import BuiltInBadge from '../ui/BuiltInBadge';
import { RowActions, RowContextMenu, type RowActionItem } from '../ui/row-actions';
import type { CatalogSkill } from '../../api';
import { CreditTip } from '../baam/CreditTip';
import type { ItemCredit } from '../baam/credits';
import { CREDITS_COPY } from '../baam/copy';
import { SKILLS_COPY } from './copy';
import {
  UpdateVersion,
  WaitingActions,
  rowWaits,
  updateMenuItems,
  waitingLine,
  type RowUpdateHandlers,
  type RowUpdates,
} from './SkillUpdateControls';

interface SkillItemProps {
  skill: CatalogSkill;
  enabled: boolean;
  /** Open the skill's folder in the system file browser. */
  onOpen: () => void;
  /**
   * Omitted where the skill is not the user's to delete: one Biorouter ships
   * and re-seeds on every start, or one an installed extension supplies. A
   * delete that succeeds and silently reverts is worse than no item — the
   * lesson `BUILTIN_SKILL_NAMES` was written for, applied to a second case.
   */
  onDelete?: () => void;
  onShare: () => void;
  onToggle: (enabled: boolean) => void;
  /** Where the skill came from (`baam/credits.ts`), in an InfoTip after its name. */
  credit?: ItemCredit | null;
  /** Open the skill's PROVENANCE.md in the side panel; omitted when it has none. */
  onShowProvenance?: () => void;
  /** Its BAAM updates, for a skill in Biorouter's own root (`SkillUpdateControls`). */
  updates?: RowUpdates | null;
  updateHandlers?: RowUpdateHandlers;
}

/**
 * One skill: Crew's row (spec 3.11). The name and one muted line, then a `⋯`
 * menu revealed on hover or focus, then the switch. The same menu opens on
 * right-click, Shift+F10 and the ContextMenu key.
 *
 * The text block is not a button: it used to open the folder, which the
 * folder button beside it also did, so one action had two targets. And no
 * third line names the source folder: the group heading already says where the
 * skill came from, and "Open folder" goes there.
 */
export default function SkillItem({
  skill,
  enabled,
  onOpen,
  onDelete,
  onShare,
  onToggle,
  credit = null,
  onShowProvenance,
  updates = null,
  updateHandlers,
}: SkillItemProps) {
  const titleId = useId();
  // ⚠ From the daemon, not from the hand-synced `BUILTIN_SKILL_NAMES` copy.
  // Rust owns the seeder, so Rust owns the answer.
  const builtin = skill.builtin;
  const menu: RowActionItem[] = [
    { label: SKILLS_COPY.openFolder, action: 'open', onSelect: onOpen },
    { label: SKILLS_COPY.copySkillMd, action: 'copy', onSelect: onShare },
    ...(onShowProvenance
      ? ([
          {
            label: CREDITS_COPY.showProvenance,
            action: 'provenance',
            onSelect: onShowProvenance,
          },
        ] satisfies RowActionItem[])
      : []),
    ...(updateHandlers ? updateMenuItems(updates, updateHandlers) : []),
    ...(onDelete && !builtin
      ? ([
          { kind: 'separator' },
          {
            label: SKILLS_COPY.delete,
            action: 'delete',
            onSelect: onDelete,
            destructive: true,
            testId: 'skill-row-delete',
          },
        ] satisfies RowActionItem[])
      : []),
  ];
  return (
    <RowContextMenu items={menu}>
      <div
        className="biorouter-list-row flex items-center gap-3 px-3 py-2.5"
        data-skill-row="single"
      >
        <div className="min-w-0 flex-1">
          {/* ⚠ `min-w-0` on the name, `flex-shrink-0` on the badge (the `Badge`
              primitive carries its own). A flex item's `min-width: auto` is its
              min-content width, so a long skill name would otherwise push the
              "Built-in" badge out of the row rather than ellipsing. */}
          <div className="flex min-w-0 items-center gap-1.5">
            <p id={titleId} className="min-w-0 truncate text-label text-text-default">
              {skill.name}
            </p>
            {builtin && <BuiltInBadge />}
            <UpdateVersion name={skill.name} updates={updates} />
            <CreditTip credit={credit} name={skill.name} className="shrink-0" />
          </div>
          {/* A skill that waits for the person says why in place of its description: the
              one line the row shows (docs/extensions/skill-updates.md). */}
          <p className="truncate text-supporting text-text-muted">
            {updates && rowWaits(updates) ? waitingLine(updates) : skill.description}
          </p>
        </div>
        {updateHandlers && (
          <WaitingActions name={skill.name} updates={updates} handlers={updateHandlers} />
        )}
        <RowActions menu={menu} menuLabel={SKILLS_COPY.moreActionsNamed(skill.name)} />
        {/* Named by the row's title, the same in both states: the state is the
            switch's `aria-checked`, not part of its name (spec 2.6). */}
        <Switch checked={enabled} onCheckedChange={onToggle} aria-labelledby={titleId} />
      </div>
    </RowContextMenu>
  );
}
