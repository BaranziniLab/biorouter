import { useEffect, useRef, useState } from 'react';
import { MoreHorizontal } from '../../icons/app-icons';
import { Avatar } from '../../ui/avatar';
import { Badge } from '../../ui/badge';
import { Button } from '../../ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '../../ui/dropdown-menu';
import { cn } from '../../../utils';
import {
  channelName,
  OnlineMark,
  PersonName,
  personLabel,
  personLayout,
  type CrewPerson,
} from '../identity';
import { currentMembers } from '../channel/MemberStack';
import type { Channel } from '../crewApi';
import { managesChannel } from '../dialogs/governance';
import type { CrewController } from '../state/types';
import { membersCopy } from './copy';
import {
  COPY_FEEDBACK_MS,
  copyText,
  MENU_COPY_CLOSE_MS,
  usePanePresentation,
} from './presentation';

export interface MembersTabProps {
  className?: string;
}

interface MemberRow {
  id: string;
  person: CrewPerson | null;
  isOwner: boolean;
}

/**
 * The Members tab's order — the shared member-order contract (Q4-32): the channel's owner, then
 * you, then everyone else by the name the row shows with a leading "@" ignored, case aside, then
 * by username; then a member the viewer has no projection for, then former members (Q3-32). The
 * rank the header's member stack (`channel/MemberStack.tsx`) and Workspace settings → People apply
 * too, so the lists of one channel's people read in one order, and so setting your own display
 * name never moves "you" — Erin's row went from fifth to last when she did.
 */
function memberRank(row: MemberRow, actorId: string): number {
  if (row.isOwner) return 0;
  if (row.person?.isFormer) return 4;
  if (row.id === actorId) return 1;
  return row.person ? 2 : 3;
}

/**
 * The name a row shows, as it sorts: what `PersonName` leads with at this tab's authority point —
 * the display name, or `@username` for someone who has not chosen one — with that leading "@"
 * ignored (Q4-32). Otherwise "@crew_bob" would sort before "Aaron Park" (a symbol before a letter)
 * and a person without a chosen name would sort ahead of everyone who has one.
 */
function visibleSortName(person: CrewPerson | null): string {
  if (!person) return '';
  const layout = personLayout(person, 'authority');
  if (layout.kind !== 'person') return '';
  const shown = layout.lead === 'handle' ? layout.handle : layout.displayName;
  return shown.replace(/^@/, '');
}

function memberOrder(actorId: string) {
  const byText = (a: string, b: string) => a.localeCompare(b, undefined, { sensitivity: 'base' });
  return (a: MemberRow, b: MemberRow): number =>
    memberRank(a, actorId) - memberRank(b, actorId) ||
    byText(visibleSortName(a.person), visibleSortName(b.person)) ||
    byText(a.person?.username ?? '', b.person?.username ?? '') ||
    a.id.localeCompare(b.id);
}

type CopyItem = 'username' | 'id';

/**
 * One member's `⋯`. A copy answers ON THE ITEM (Q2-34): the menu stays open, the item reads
 * "Copied" for a moment and then the menu closes, returning focus to the `⋯`. A refused copy
 * reads "Couldn't copy" and leaves the menu open, so the person can try again or leave. Either
 * result is also spoken through the tab's live region, since a menu item's new name is not.
 *
 * Copy username is a human copy and stays top level. Copy person ID is a machine ID, for a support
 * request, so it sits in the "Copy for support" submenu, last, after a separator (Q3-26). A
 * separator only ever sits between two groups: an unknown member has no username, so the owner's
 * menu for them opens on Make owner…, not on a rule.
 *
 * The `⋯` is hidden at rest and shown on the row's hover and focus, and while its menu is open
 * (`.crew-member-actions` in `pane.css`, design.md §4.14): opacity only, so it stays in the tab
 * order and the accessibility tree.
 */
function MemberActions({
  crew,
  channel,
  memberId,
  username,
  label,
  canTransfer,
  canRemove,
  announce,
}: {
  crew: CrewController;
  channel: Channel;
  memberId: string;
  username: string;
  label: string;
  /** Make owner…: the owner's alone, in either governance. */
  canTransfer: boolean;
  /** Remove from {channel}…: whoever manages the channel (OW-2). */
  canRemove: boolean;
  announce(text: string): void;
}) {
  const [open, setOpen] = useState(false);
  const [outcome, setOutcome] = useState<{ item: CopyItem; copied: boolean } | null>(null);
  const timer = useRef<number | null>(null);
  const clearTimer = () => {
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = null;
  };
  useEffect(
    () => () => {
      if (timer.current !== null) window.clearTimeout(timer.current);
    },
    []
  );

  const copy = async (item: CopyItem, value: string) => {
    const copied = await copyText(value);
    setOutcome({ item, copied });
    announce(copied ? membersCopy.copied : membersCopy.copyFailed);
    clearTimer();
    timer.current = window.setTimeout(
      () => {
        timer.current = null;
        // The label stays "Copied" while the menu fades out; it is reset when the menu next opens.
        if (copied) setOpen(false);
        else setOutcome(null);
      },
      copied ? MENU_COPY_CLOSE_MS : COPY_FEEDBACK_MS
    );
  };
  const stateOf = (item: CopyItem) =>
    outcome?.item === item ? (outcome.copied ? 'copied' : 'failed') : undefined;
  const itemLabel = (item: CopyItem, idle: string) =>
    outcome?.item === item ? (outcome.copied ? membersCopy.copied : membersCopy.copyFailed) : idle;
  const name = channelName(channel);

  return (
    <DropdownMenu
      open={open}
      onOpenChange={(next) => {
        clearTimer();
        if (next) setOutcome(null);
        setOpen(next);
      }}
    >
      <DropdownMenuTrigger asChild>
        <Button
          type="button"
          variant="ghost"
          shape="round"
          size="sm"
          className="crew-member-actions"
          aria-label={membersCopy.more(label)}
        >
          <MoreHorizontal aria-hidden="true" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-56">
        {username !== '' && (
          <DropdownMenuItem
            action="copy"
            data-crew-copy-state={stateOf('username')}
            onSelect={(event) => {
              // Stay open: the item itself shows whether the copy landed.
              event.preventDefault();
              void copy('username', username);
            }}
          >
            {itemLabel('username', membersCopy.copyUsername)}
          </DropdownMenuItem>
        )}
        {(canTransfer || canRemove) && (
          <>
            {/* Never the menu's first line: nothing sits above it without a username. */}
            {username !== '' && <DropdownMenuSeparator />}
            {canTransfer && (
              <DropdownMenuItem
                action="transfer"
                onSelect={() =>
                  crew.openDialog({
                    kind: 'transfer-ownership',
                    channelId: channel.id,
                    successorId: memberId,
                  })
                }
              >
                {membersCopy.makeOwner}
              </DropdownMenuItem>
            )}
            {canRemove && (
              <DropdownMenuItem
                action="delete"
                variant="destructive"
                onSelect={() =>
                  crew.openDialog({
                    kind: 'confirm',
                    confirm: {
                      action: 'remove-channel-member',
                      channelId: channel.id,
                      principalId: memberId,
                    },
                  })
                }
              >
                {membersCopy.remove(name)}
              </DropdownMenuItem>
            )}
          </>
        )}
        <DropdownMenuSeparator />
        <DropdownMenuSub>
          <DropdownMenuSubTrigger action="support">
            {membersCopy.copyForSupport}
          </DropdownMenuSubTrigger>
          <DropdownMenuSubContent>
            <DropdownMenuItem
              action="copy-id"
              data-crew-copy-state={stateOf('id')}
              onSelect={(event) => {
                event.preventDefault();
                void copy('id', memberId);
              }}
            >
              {itemLabel('id', membersCopy.copyPersonId)}
            </DropdownMenuItem>
          </DropdownMenuSubContent>
        </DropdownMenuSub>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/**
 * The details pane's Members tab (ui-redesign-spec, "The details pane"): the CHANNEL's members —
 * the same set, and the same count, as the header's member stack — never the team's people.
 *
 * Every row names the person at an authority point, "Display name (@username)", with Channel
 * owner (never a bare "Owner", which read as the workspace's Host, Q2-69), you and former-member
 * markers. The rows run owner, you, everyone else by name, then former members (Q3-32,
 * `memberOrder`). A name wraps rather than truncating, and the owner's "Channel owner" badge sits
 * on its own line under the name, so the handle beside it is never cut to "@crew_henr…" (Q3-33).
 * The row's `⋯` holds Copy username, for the owner acting on someone else Make owner… and Remove
 * from #name… (which open the transfer dialog and the removal confirmation), and last "Copy for
 * support" › Copy person ID — the only place a person's ID appears (Q3-26). A `⋯` is never drawn
 * for Copy person ID alone (T-33): a machine string is not worth a menu of its own, so a row with
 * nothing else to offer (an unknown member) has no `⋯`. Channel invitations the viewer sent and
 * nobody has accepted yet appear as muted "invited" rows.
 *
 * The owner adds people from here, and in an open workspace every member does (OW-2), removing
 * anyone but the owner too; anyone else is told who can, instead of being shown nothing. Make
 * owner… stays the owner's. The broker decides every one of these actions.
 */
export function MembersTab({ className }: MembersTabProps) {
  const { crew, snapshot, channel, dir, isOwner, online } = usePanePresentation();
  const [announcement, setAnnouncement] = useState('');
  const announceTimer = useRef<number | null>(null);
  useEffect(
    () => () => {
      if (announceTimer.current !== null) window.clearTimeout(announceTimer.current);
    },
    []
  );
  if (!snapshot || !channel) return null;

  const announce = (text: string) => {
    if (announceTimer.current !== null) window.clearTimeout(announceTimer.current);
    setAnnouncement(text);
    announceTimer.current = window.setTimeout(() => {
      announceTimer.current = null;
      setAnnouncement('');
    }, COPY_FEEDBACK_MS);
  };

  const name = channelName(channel);
  const actorId = snapshot.actor.id;
  const members: MemberRow[] = channel.members
    .map((id) => ({ id, person: dir.byId(id), isOwner: id === channel.owner_id }))
    .sort(memberOrder(actorId));
  const now = Date.now() / 1000;
  const invited = snapshot.invitations.filter(
    (invitation) =>
      invitation.kind === 'channel' &&
      invitation.target_id === channel.id &&
      invitation.inviter_id === actorId &&
      !invitation.expired &&
      !(typeof invitation.expires_at === 'number' && invitation.expires_at < now) &&
      !channel.members.includes(invitation.principal_id)
  );
  const owner = dir.byId(channel.owner_id);
  const ownerTools = isOwner && !channel.archived;
  const manageTools = managesChannel(snapshot, channel) && !channel.archived;

  return (
    <div className={cn('flex flex-col gap-3', className)}>
      {manageTools ? (
        <div>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            onClick={() =>
              crew.openDialog({ kind: 'add-people', target: 'channel', targetId: channel.id })
            }
          >
            {membersCopy.addPeople}
          </Button>
        </div>
      ) : !channel.archived ? (
        <p className="text-supporting text-text-muted">
          {membersCopy.askBefore}
          <PersonName person={owner ?? channel.owner_id} dir={dir} context="inline" />
          {membersCopy.askAfter}
        </p>
      ) : null}

      {/* The people in the channel now, as the header's stack and `biorouter crew` count them: a
          former member keeps a row here, marked so, but is not counted. */}
      <p className="text-caps text-text-muted tabular-nums">
        {membersCopy.count(currentMembers(channel.members, dir, channel.owner_id).length)}
      </p>

      <ul role="list" aria-label={membersCopy.listLabel(name)} className="flex flex-col">
        {members.map(({ id, person, isOwner: rowIsOwner }) => {
          const label = personLabel(person ?? id, 'authority', dir);
          const other = id !== actorId && !(person?.isFormer ?? false);
          const canTransfer = ownerTools && other;
          // A member of an open workspace removes anyone but the channel's owner.
          const canRemove = manageTools && other && (isOwner || !rowIsOwner);
          const username = person?.username ?? '';
          // Copy person ID never stands alone in a menu (T-33).
          const hasMenu = canTransfer || canRemove || username !== '';
          return (
            <li
              key={id}
              className="crew-member-row flex min-h-row items-center gap-3 border-b border-border-subtle py-2 last:border-b-0"
            >
              <Avatar
                size={24}
                fallback={person?.avatar}
                name={person?.displayName}
                username={person?.username}
              />
              {/* The name wraps rather than truncating, and the owner's badge takes its own line
                  under it, so neither ever cuts the other's words (Q3-33). */}
              <span className="flex min-w-0 flex-1 flex-col items-start gap-1">
                <span className="crew-member-name text-label">
                  <PersonName
                    person={person ?? id}
                    dir={dir}
                    context="authority"
                    you={id === actorId}
                  />
                  <OnlineMark online={online?.has(id) ?? false} />
                </span>
                {rowIsOwner && <Badge tone="neutral">{membersCopy.owner}</Badge>}
              </span>
              {hasMenu && (
                <MemberActions
                  crew={crew}
                  channel={channel}
                  memberId={id}
                  username={username}
                  label={label}
                  canTransfer={canTransfer}
                  canRemove={canRemove}
                  announce={announce}
                />
              )}
            </li>
          );
        })}
        {invited.map((invitation) => {
          const invitee = dir.byId(invitation.principal_id);
          return (
            <li
              key={invitation.id}
              className="flex min-h-row items-center gap-3 border-b border-border-subtle py-2 text-text-muted last:border-b-0"
            >
              <Avatar size={24} name={invitee?.displayName} username={invitee?.username} />
              <span className="crew-member-name min-w-0 flex-1 text-label">
                <PersonName person={invitation.principal_id} dir={dir} context="authority" />
              </span>
              <span className="text-supporting">{membersCopy.invited}</span>
            </li>
          );
        })}
      </ul>
      <span className="sr-only" aria-live="polite" aria-atomic="true">
        {announcement}
      </span>
    </div>
  );
}
