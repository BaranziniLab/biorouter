/**
 * App icon library — Lucide React (ISC, lucide.dev)
 * app-icons.css keeps the strokes at 1.25px across icon sizes.
 */

import React, { useId } from 'react';
import {
  Activity as _Activity,
  AlertTriangle as _AlertTriangle,
  Compass as _Compass,
  Archive as _Archive,
  ArrowDown as _ArrowDown,
  ArrowLeft as _ArrowLeft,
  ArrowRight as _ArrowRight,
  ArrowUp as _ArrowUp,
  BookA as _BookA,
  BookMarked as _BookMarked,
  Bookmark as _Bookmark,
  BookmarkPlus as _BookmarkPlus,
  Bot as _Bot,
  Brain as _Brain,
  Bug as _Bug,
  Calendar as _Calendar,
  Camera as _Camera,
  ChartColumn as _ChartColumn,
  Check as _Check,
  ChevronDown as _ChevronDown,
  ChevronLeft as _ChevronLeft,
  ChevronRight as _ChevronRight,
  ChevronUp as _ChevronUp,
  ChevronsDownUp as _ChevronsDownUp,
  Clipboard as _Clipboard,
  ClipboardList as _ClipboardList,
  Clock as _Clock,
  Clock9 as _Clock9,
  Code as _Code,
  Copy as _Copy,
  Database as _Database,
  Delete as _Delete,
  Download as _Download,
  ExternalLink as _ExternalLink,
  Eye as _Eye,
  EyeOff as _EyeOff,
  File as _File,
  FileCode2 as _FileCode2,
  FilePen as _FilePen,
  FilePlus as _FilePlus,
  FileSpreadsheet as _FileSpreadsheet,
  FileStack as _FileStack,
  FileText as _FileText,
  FileX as _FileX,
  Filter as _Filter,
  Fingerprint as _Fingerprint,
  Flag as _Flag,
  FlaskConical as _FlaskConical,
  Folder as _Folder,
  FolderInput as _FolderInput,
  FolderKey as _FolderKey,
  FolderOpen as _FolderOpen,
  FolderPlus as _FolderPlus,
  FolderTree as _FolderTree,
  Gauge as _Gauge,
  GitBranch as _GitBranch,
  Github as _Github,
  Globe as _Globe,
  GripVertical as _GripVertical,
  Hash as _Hash,
  HeartPulse as _HeartPulse,
  History as _History,
  Home as _Home,
  Image as _Image,
  Inbox as _Inbox,
  KeyRound as _KeyRound,
  Landmark as _Landmark,
  Laptop as _Laptop,
  Layers as _Layers,
  LayoutGrid as _LayoutGrid,
  Link as _Link,
  ListTodo as _ListTodo,
  Loader2 as _Loader2,
  LoaderCircle as _LoaderCircle,
  Lock as _Lock,
  LogOut as _LogOut,
  Maximize2 as _Maximize2,
  MessageSquare as _MessageSquare,
  Mic as _Mic,
  MessageSquarePlus as _MessageSquarePlus,
  MessageSquareText as _MessageSquareText,
  MessagesSquare as _MessagesSquare,
  Monitor as _Monitor,
  Moon as _Moon,
  MoreHorizontal as _MoreHorizontal,
  Music as _Music,
  Package as _Package,
  Palette as _Palette,
  PanelLeftIcon as _PanelLeftIcon,
  PanelRight as _PanelRight,
  Paperclip as _Paperclip,
  Pause as _Pause,
  Pencil as _Pencil,
  PictureInPicture2 as _PictureInPicture2,
  Pill as _Pill,
  Play as _Play,
  Plus as _Plus,
  Puzzle as _Puzzle,
  QrCode as _QrCode,
  RefreshCw as _RefreshCw,
  Rocket as _Rocket,
  RotateCcw as _RotateCcw,
  Save as _Save,
  ScrollText as _ScrollText,
  Search as _Search,
  SearchCode as _SearchCode,
  Send as _Send,
  Server as _Server,
  Settings as _Settings,
  Share2 as _Share2,
  Sliders as _Sliders,
  SlidersHorizontal as _SlidersHorizontal,
  Sparkles as _Sparkles,
  SquareDashedMousePointer as _SquareDashedMousePointer,
  Square as _Square,
  SquareCheck as _SquareCheck,
  SquarePause as _SquarePause,
  SquarePen as _SquarePen,
  SquareSlash as _SquareSlash,
  SquareStop as _SquareStop,
  SquareX as _SquareX,
  Sun as _Sun,
  Target as _Target,
  Terminal as _Terminal,
  TextQuote as _TextQuote,
  Tornado as _Tornado,
  Trash2 as _Trash2,
  Upload as _Upload,
  UserPlus as _UserPlus,
  Users as _Users,
  Video as _Video,
  Wrench as _Wrench,
  X as _X,
  type LucideIcon,
  type LucideProps,
} from 'lucide-react';

const LINE_PROPS = {
  'data-br-icon': '',
  stroke: 'currentColor',
  strokeWidth: 1.25,
} as const;

// Scaling belongs to CSS because the rendered size can differ from the size prop.
const light = (Icon: LucideIcon): React.FC<LucideProps> => {
  const Wrapped: React.FC<LucideProps> = (props) => (
    <Icon size={16} {...props} color="currentColor" absoluteStrokeWidth={false} {...LINE_PROPS} />
  );
  // Name the wrapper so React DevTools (and react/display-name) can identify it.
  Wrapped.displayName = `light(${Icon.displayName ?? Icon.name ?? 'Icon'})`;
  return Wrapped;
};

// ---------------------------------------------------------------------------
// Named exports — same names as the original file so no consumer changes.
// ---------------------------------------------------------------------------

export const Activity = light(_Activity);
export const AlertTriangle = light(_AlertTriangle);
export const Archive = light(_Archive);
export const ArrowDown = light(_ArrowDown);
export const ArrowLeft = light(_ArrowLeft);
/** Go on: Resume a saved chat (was Sparkles, which also meant ingest and an
 * empty graph). */
export const ArrowRight = light(_ArrowRight);
export const ArrowUp = light(_ArrowUp);
/** Dictation: the composer's microphone (DD-60). */
export const Mic = light(_Mic);
/**
 * The Dictionary (DD-67): the sidebar row, the page and its empty state. A book with an "A",
 * not reused for memory or knowledge, which have their own glyphs.
 */
export const Dictionary = light(_BookA);
export const BookMarked = light(_BookMarked);
export const Bookmark = light(_Bookmark);
export const BookmarkPlus = light(_BookmarkPlus);
export const Bot = light(_Bot);
export const Brain = light(_Brain);
/** `platform__report_bug` rows. */
export const Bug = light(_Bug);
export const Calendar = light(_Calendar);
export const Camera = light(_Camera);
/** A figure: Auto Visualiser tool rows and `ui://` figure tabs. */
export const ChartColumn = light(_ChartColumn);
export const Check = light(_Check);
export const CheckIcon = Check;
export const CheckCircle = light(_SquareCheck);
export const CheckCircle2 = CheckCircle;
export const ChevronUp = light(_ChevronUp);
export const ChevronDown = light(_ChevronDown);
export const ChevronDownIcon = ChevronDown;
export const ChevronRight = light(_ChevronRight);
export const ChevronRightIcon = ChevronRight;
export const ChevronLeft = light(_ChevronLeft);
export const ChevronsDownUp = light(_ChevronsDownUp);
export const CircleIcon = light(_Square);
/** A failed transcript line's glyph (`FAILED_GLYPH`). */
export const CircleX = light(_SquareX);
export const Clipboard = light(_Clipboard);
export const ClipboardList = light(_ClipboardList);
export const Clock = light(_Clock);
export const Code = light(_Code);
export const CodeAnalysis = light(_SearchCode);
export const Copy = light(_Copy);
export const Database = light(_Database);
/** The Backspace key, drawn beside the item of a menu that deletes (`ui/menu-key.tsx`). */
export const Backspace = light(_Delete);
export const Download = light(_Download);
export const ExternalLink = light(_ExternalLink);
export const Eye = light(_Eye);
export const EyeOff = light(_EyeOff);
export const File = light(_File);
export const FileCode2 = light(_FileCode2);
/** Writing or editing a file (tool rows). Reading one is `FileText`. */
export const FilePen = light(_FilePen);
export const FilePlus = light(_FilePlus);
export const FileSpreadsheet = light(_FileSpreadsheet);
export const FileStack = light(_FileStack);
export const FileText = light(_FileText);
export const FileX = light(_FileX);
/** A key fingerprint a person compares out of band before trusting it (Crew's
 * host-key and join screens). Not a sign-in or a biometric. */
export const Fingerprint = light(_Fingerprint);
export const FlaskConical = light(_FlaskConical);
export const Folder = light(_Folder);
export const FolderInput = light(_FolderInput);
export const FolderKey = light(_FolderKey);
export const FolderOpen = light(_FolderOpen);
export const FolderPlus = light(_FolderPlus);
export const FolderTree = light(_FolderTree);
// The Knowledge section's two `EmptyState` icons (ui-spec §4.12). Every other
// icon that section names was already re-exported here; these two were the gap,
// and a call site reaching past this module for them is how a second stroke
// weight gets into the app.
export const Filter = light(_Filter);
export const Inbox = light(_Inbox);
// The change log's `flag` kind glyph (ui-spec §4.10) — the one kind whose tone
// stays `danger`, because a flag genuinely is a problem marker.
export const Flag = light(_Flag);
export const Gauge = light(_Gauge);
export const GitBranch = light(_GitBranch);
export const Github = light(_Github);
export const Globe = light(_Globe);
/**
 * The Biorouter Browser (BB-09): the side panel browser the agent drives. Its own glyph, so a
 * browser row reads apart from Copilot's desktop control and from Web & Documents' fetch (Globe).
 */
export const Compass = light(_Compass);
export const GripVertical = light(_GripVertical);
/** A Crew channel (`# methods`). The channel glyph and nothing else. */
export const Hash = light(_Hash);
export const HeartPulse = light(_HeartPulse);
export const History = light(_History);
export const Home = light(_Home);
export const Image = light(_Image);
/** A device key a person holds (Crew's Keys dialog). Deliberately not `Lock`,
 * which is the privacy tier and nothing else. */
export const KeyRound = light(_KeyRound);
// ⚠ **The glyph-to-meaning mapping is argued in `AffiliationBadge` and must not
// be re-decided here.** A laptop says where the work happens; a landmark is an
// institution; and `local` must never take a landmark, because that would file
// it as "an institution, but smaller" when it is in fact the most permissive
// affiliation there is (DR-26).
export const Landmark = light(_Landmark);
export const LandmarkIcon = Landmark;
export const Laptop = light(_Laptop);
export const LaptopIcon = Laptop;
export const Layers = light(_Layers);
export const LayoutGrid = light(_LayoutGrid);
export const Link = light(_Link);
/** A plan or to-do list (`todo__*` tool rows). */
export const ListTodo = light(_ListTodo);
export const Loader2 = light(_Loader2);
export const LoaderCircle = light(_LoaderCircle);
/**
 * **The one mark for the private privacy tier** (issue #56) — `PrivacyBadge`,
 * in both its pill and its dense form.
 *
 * ⚠ It is the same padlock the lock badge (`withPrivateBadge`, below) hangs on
 * every private chat glyph, and that is the whole point: a private chat, a private model
 * and a private extension are one fact — the tier that decides which models may
 * see the data — and were once drawn with three unrelated figures (a padlocked
 * bubble, a bare dot, and a shield). The shield is gone; do not reintroduce a
 * second privacy glyph for a fourth subject. Name the subject in words beside
 * the padlock instead (DR-53: one glyph, one meaning).
 *
 * Its older, unrelated uses — the Keychain notice, a permission prompt, an
 * `EACCES` artifact — are "this is locked to you", not the tier, and are why
 * the glyph reads correctly here in the first place.
 */
export const Lock = light(_Lock);
/** Disconnect / sign out of a connection. */
export const LogOut = light(_LogOut);
export const Maximize2 = light(_Maximize2);
export const MessageSquare = light(_MessageSquare);
export const MessageSquarePlus = light(_MessageSquarePlus);
export const MessageSquareText = light(_MessageSquareText);
/** Other chats: the `workspace__workspace_*` tool rows (read, steer, open). */
export const MessagesSquare = light(_MessagesSquare);
export const Monitor = light(_Monitor);
export const Moon = light(_Moon);
export const MoreHorizontal = light(_MoreHorizontal);
export const Music = light(_Music);
export const Package = light(_Package);
export const Palette = light(_Palette);
export const PanelLeftIcon = light(_PanelLeftIcon);
/** Toggles a right-hand details pane (Crew's channel details). The mirror of
 * `PanelLeftIcon`, which toggles the app sidebar. */
export const PanelRight = light(_PanelRight);
/** Attach a file to a message (Crew's composer Attach menu). */
export const Paperclip = light(_Paperclip);
export const Pause = light(_Pause);
export const PauseCircle = light(_SquarePause);
export const Pencil = light(_Pencil);
export const Pill = light(_Pill);
export const Play = light(_Play);
// `Plus` means *add*: a provider, an extension, a variable, a schedule, a
// terminal. A new chat is `NewChat` (the compose mark) and a new window is
// `NewWindow`, so neither borrows the add mark (DR-53: one glyph, one meaning).
export const Plus = light(_Plus);
export const PlusIcon = Plus;
export const Puzzle = light(_Puzzle);
export const QrCode = light(_QrCode);
export const RefreshCw = light(_RefreshCw);
export const Rocket = light(_Rocket);
export const RotateCcw = light(_RotateCcw);
export const Save = light(_Save);
export const ScrollText = light(_ScrollText);
export const Search = light(_Search);
export const SearchIcon = Search;
/** Drag a rectangle over the content to ask about it or copy it. */
export const SelectArea = light(_SquareDashedMousePointer);
export const Send = light(_Send);
/** A server path or a remote machine (Crew's server-path rows and hosting). */
export const Server = light(_Server);
export const Settings = light(_Settings);
export const Share2 = light(_Share2);
// `Shield` / `ShieldIcon` were the Private-tier mark and have been REMOVED
// rather than left exported unused. They had exactly one consumer,
// `PrivacyBadge`, which now draws the padlock every other private surface
// draws; an idle shield sitting in this barrel is an invitation to mark the
// next privacy surface with it and split the vocabulary again. Re-add it only
// for a meaning that is genuinely not "private tier" — and then say which.
export const Sliders = light(_Sliders);
export const SlidersHorizontal = light(_SlidersHorizontal);
export const Sparkles = light(_Sparkles);
// Opening a *new window* — the ⧉ mark the cohesion spec draws for the titlebar
// control (two offset windows). Deliberately not `Plus` (that is New chat),
// not `AppWindow` (that is the Applications route), and not `Copy`, whose
// geometry the spec's drawing actually matches but which already means copy.
/** "Open in a new window" — a second window appearing beside the first.
 *
 * Was `SquareStack`: two equally-sized offset squares, which is the same
 * figure `Copy` draws (36 call sites), so the titlebar control read as a
 * duplicate button. The alternatives collide too — an arrow leaving a box is
 * `ExternalLink` (20 sites, and it means "leave the app"), and a rounded
 * square with a stroke inside is `PanelLeftIcon`, this button's immediate
 * neighbour. PictureInPicture2 is the one glyph in the set that depicts the
 * actual outcome, and its two unequal shapes stay legible at 16px. */
export const NewWindow = light(_PictureInPicture2);
// The framed stop control and the plain stop outline retain their distinct meanings.
export const Square = light(_SquareStop);
export const StopCircle = Square;
export const StopSquare = CircleIcon;
/** A slash command (the mention popover's built-in commands, a workflow's
 * command). Not `Terminal`, which means a shell. */
export const SquareSlash = light(_SquareSlash);
/** **New chat**: the compose mark Codex and ChatGPT use. It frees `Plus` to
 * mean add. Crew keeps importing `Plus` for its own add actions, so the glyph
 * behind that name does not change. */
export const NewChat = light(_SquarePen);
export const Sun = light(_Sun);
export const Target = light(_Target);
export const Terminal = light(_Terminal);
/** Quote the selected text into the chat (the preview panel's selection action). */
export const TextQuote = light(_TextQuote);
export const Tornado = light(_Tornado);
export const Trash2 = light(_Trash2);
export const Upload = light(_Upload);
/** Invite or add a person. Deliberately not the bare `Plus` (add an item):
 * a person is not a row in a list (DR-53: one glyph, one meaning). */
export const UserPlus = light(_UserPlus);
export const Users = light(_Users);
export const Video = light(_Video);
export const Wrench = light(_Wrench);
export const X = light(_X);
export const XIcon = X;

// ---------------------------------------------------------------------------
// Custom icons: hand-drawn glyphs that lucide-react does not have.
//
// Every one keeps the contract `light()` enforces for the Lucide set
// (design.md §3.9, DR-53): a 24 x 24 grid, `fill="none"`, stroke
// `currentColor` at 1.25, round caps and joins, all pinned AFTER the prop
// spread so no caller can add a second stroke weight or inject a hex. `size`
// is honoured the way Lucide honours it, and a glyph with no accessible name
// is `aria-hidden`, as Lucide's are. Each stamps `br-icon br-icon-<name>` as
// its identity class, which tests read the way they read `lucide-<name>`.
// ---------------------------------------------------------------------------

const A11Y_PROP = /^(aria-|role$|title$)/;

function isDecorative(props: object): boolean {
  return !Object.keys(props).some((key) => A11Y_PROP.test(key));
}

/** Drops the Lucide-only props an `<svg>` must not receive. */
function svgProps(props: LucideProps) {
  const {
    size = 16,
    absoluteStrokeWidth: _absolute,
    strokeWidth: _stroke,
    color: _color,
    ...rest
  } = props;
  return { size, rest };
}

const PINNED = {
  fill: 'none',
  ...LINE_PROPS,
  strokeLinecap: 'round',
  strokeLinejoin: 'round',
  color: 'currentColor',
} as const;

/** A hand-drawn glyph with the `light()` contract. The body is static
 * geometry, so every instance of a glyph is the same figure. */
function glyph(name: string, body: React.ReactNode): React.FC<LucideProps> {
  const Glyph: React.FC<LucideProps> = (props) => {
    const { size, rest } = svgProps(props);
    const { className, children, ...attrs } = rest;
    return (
      <svg
        xmlns="http://www.w3.org/2000/svg"
        width={size}
        height={size}
        viewBox="0 0 24 24"
        aria-hidden={isDecorative(attrs) ? true : undefined}
        {...attrs}
        className={['br-icon', `br-icon-${name}`, className].filter(Boolean).join(' ')}
        {...PINNED}
      >
        {body}
        {children}
      </svg>
    );
  };
  Glyph.displayName = `glyph(${name})`;
  return Glyph;
}

// Keep the original status names at call sites and Lucide's inner symbols.
const STATUS_FRAME = <rect x="3" y="3" width="18" height="18" rx="2" />;

export const Info = glyph(
  'info',
  <>
    {STATUS_FRAME}
    <path d="M12 16v-4" />
    <path d="M12 8h.01" />
  </>
);

export const AlertCircle = glyph(
  'alert',
  <>
    {STATUS_FRAME}
    <line x1="12" x2="12" y1="8" y2="12" />
    <line x1="12" x2="12.01" y1="16" y2="16" />
  </>
);

/** The privacy axes' "unstated" mark. */
export const CircleHelp = glyph(
  'help',
  <>
    {STATUS_FRAME}
    <path d="M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3" />
    <path d="M12 17h.01" />
  </>
);
export const CircleHelpIcon = CircleHelp;

const DASHED_FRAME = (
  <>
    <path d="M3 7V3h4" />
    <path d="M17 3h4v4" />
    <path d="M21 17v4h-4" />
    <path d="M7 21H3v-4" />
    <path d="M10.5 3h3" />
    <path d="M21 10.5v3" />
    <path d="M13.5 21h-3" />
    <path d="M3 13.5v-3" />
  </>
);
export const CircleDashed = glyph('dashed', DASHED_FRAME);
export const CircleDotDashed = glyph(
  'dot-dashed',
  <>
    {DASHED_FRAME}
    <rect x="11" y="11" width="2" height="2" rx="0.5" />
  </>
);

// ---------------------------------------------------------------------------
// Chat kinds (`chats/chatKind.ts`). A chat a person talks in is the speech
// bubble, alone or with one mark: a Crew task, a chat from another app. What ran
// or lives elsewhere is drawn as the thing itself: an agent, an application, a
// clock, a workflow, a prompt.
//
// Straight edges sit on 0.75 + 1.5n of the 24 grid, so at 16px a stroke fills
// whole pixels on a 1x screen. A `…UnderLock` drawing is the same figure with
// its mark moved clear of the lock, and is only ever drawn under the badge.
// ---------------------------------------------------------------------------

/** Not exported, but a copy lives in `dragGhostWindow.ts`, which has no React. */
const BUBBLE =
  'M2.25 7.5A3.75 3.75 0 0 1 6 3.75h10.5a3.75 3.75 0 0 1 3.75 3.75v6a3.75 3.75 0 0 1-3.75 3.75H7.65a1.5 1.5 0 0 0-.98.37L3.5 20.35a.75.75 0 0 1-1.25-.57Z';

/** A chat (`ENTITY_ICONS.chat`, the plain chat kind). */
export const ChatBubble = glyph('chat', <path d={BUBBLE} />);

/** The bubble with its top right corner open, for the arrow that comes in. */
const OPEN_BUBBLE =
  'M10.5 3.75H6A3.75 3.75 0 0 0 2.25 7.5v12.28a.75.75 0 0 0 1.25.57l3.17-2.73a1.5 1.5 0 0 1 .98-.37h8.85a3.75 3.75 0 0 0 3.75-3.75v-.75';

/** A chat started from another app over ACP: an arrow coming into the bubble. */
export const IncomingChat = glyph(
  'incoming-chat',
  <>
    <path d={OPEN_BUBBLE} />
    <path d="M21.5 2.1 12.9 10.7M12.9 5.1v5.6h5.6" />
  </>
);
const IncomingChatUnderLock = glyph(
  'incoming-chat',
  <>
    <path d={OPEN_BUBBLE} />
    <path d="M21.4 1.6 13.1 9.9M13.1 4.3v5.6h5.6" />
  </>
);

/** A Crew task chat: a person in the bubble. The person is solid, because an
 * outline of one closes up at 16px. */
export const CrewChat = glyph(
  'crew-chat',
  <>
    <path d={BUBBLE} />
    <circle cx="11.25" cy="7.8" r="1.2" fill="currentColor" />
    <path d="M7.9 13.8a3.35 2.9 0 0 1 6.7 0Z" fill="currentColor" />
  </>
);
const CrewChatUnderLock = glyph(
  'crew-chat',
  <>
    <path d={BUBBLE} />
    <circle cx="9" cy="7.8" r="1.2" fill="currentColor" />
    <path d="M5.8 13.8a3.2 2.9 0 0 1 6.4 0Z" fill="currentColor" />
  </>
);

/** A chat branched from another one. `GitBranch` is a repository's branch, and
 * its second line runs under the lock, so the two are separate drawings. */
export const BranchedChat = glyph(
  'branched-chat',
  <>
    <path d="M5.25 2.4v12.45M18.75 8c0 5.4-3.9 9.35-10.7 9.75" />
    <circle cx="18.75" cy="5.1" r="2.7" />
    <circle cx="5.25" cy="17.7" r="2.85" />
  </>
);
const BranchedChatUnderLock = glyph(
  'branched-chat',
  <>
    <path d="M5.25 2.4v12.45M15.6 7.9c-.3 3.3-2.6 5.6-7.5 7.9" />
    <circle cx="15.75" cy="5.1" r="2.7" />
    <circle cx="5.25" cy="17.7" r="2.85" />
  </>
);

/**
 * An agent: a subagent's chat and a delegation row (`ENTITY_ICONS.agent`). A
 * calmer head than Lucide's Bot (no ear stubs). `Bot` stays exported unchanged
 * for Crew.
 */
export const Agent = glyph(
  'agent',
  <>
    <rect x="3.75" y="8.25" width="16.5" height="12" rx="3.5" />
    <path d="M12 8.25V4.5M8.7 12.9v2.25M15.3 12.9v2.25" />
    <circle cx="12" cy="3.6" r="1.2" fill="currentColor" />
  </>
);
const AgentUnderLock = glyph(
  'agent',
  <>
    <rect x="3.75" y="8.25" width="16.5" height="12" rx="3.5" />
    <path d="M12 8.25V4.5M7.5 12.9v2.25M11.7 12.9v2.25" />
    <circle cx="12" cy="3.6" r="1.2" fill="currentColor" />
  </>
);

const WINDOW_FRAME = <rect x="2.25" y="3.75" width="19.5" height="16.5" rx="2.25" />;

/** An application and its chat (`ENTITY_ICONS.application`): a window with a
 * title bar and a side column. Lucide's draws its bar as dots, which smear. */
export const AppWindow = glyph(
  'app-window',
  <>
    {WINDOW_FRAME}
    <path d="M2.25 8.25h19.5M8.25 8.25v12" />
  </>
);

/** A chat held in a terminal. `Terminal` is a shell command and has no frame. */
export const TerminalChat = glyph(
  'terminal-chat',
  <>
    {WINDOW_FRAME}
    <path d="M6.75 8.25 10.5 12l-3.75 3.75M12.75 15.75h4.5" />
  </>
);
const TerminalChatUnderLock = glyph(
  'terminal-chat',
  <>
    {WINDOW_FRAME}
    <path d="M6.75 8.25 10.5 12l-3.75 3.75" />
  </>
);

/** A workflow and a run of one (`ENTITY_ICONS.workflow`): three linked steps.
 * Under the lock the last step gives its place to the lock. */
export const Pipeline = glyph(
  'workflow',
  <>
    <rect x="2.25" y="2.25" width="7.5" height="7.5" rx="1.75" />
    <rect x="14.25" y="2.25" width="7.5" height="7.5" rx="1.75" />
    <rect x="14.25" y="14.25" width="7.5" height="7.5" rx="1.75" />
    <path d="M9.75 6h4.5M18 9.75v4.5" />
  </>
);
const PipelineUnderLock = glyph(
  'workflow',
  <>
    <rect x="2.25" y="2.25" width="7.5" height="7.5" rx="1.75" />
    <rect x="14.25" y="2.25" width="7.5" height="7.5" rx="1.75" />
    <path d="M9.75 6h4.5" />
  </>
);

/**
 * Knowledge: a hub and four satellites on the diagonals. The earlier graph,
 * rebalanced (a smaller hub, larger satellites, shorter spokes) so it reads as
 * a graph at 14px instead of a smudge. It is the one Knowledge mark: the
 * composer's BookOpen and the "no primary base" Target go.
 */
export const KnowledgeGraph = glyph(
  'knowledge',
  <>
    <circle cx="12" cy="12" r="2.75" />
    <circle cx="5.5" cy="5.5" r="2" />
    <circle cx="18.5" cy="5.5" r="2" />
    <circle cx="5.5" cy="18.5" r="2" />
    <circle cx="18.5" cy="18.5" r="2" />
    <path d="M10.06 10.06 6.91 6.91M13.94 10.06l3.15-3.15M10.06 13.94l-3.15 3.15M13.94 13.94l3.15 3.15" />
  </>
);

/**
 * A skill: a tile carrying a bolt, an ability the agent loads when it needs
 * it. Replaces `Layers`, which also meant "By model" in Usage and said nothing
 * about what a skill is. The mention popover's built-in rows, which used the
 * bare bolt, are slash commands and draw `SquareSlash`.
 */
export const Skill = glyph(
  'skill',
  <>
    <rect x="3.5" y="3.5" width="17" height="17" rx="4" />
    <path d="M12.75 7 9 12.5h6L11.25 17" />
  </>
);

/** Biorouter Copilot (desktop control): a display with a pointer on it.
 * `Monitor` stays the Settings App tab and the System theme. */
export const Copilot = glyph(
  'copilot',
  <>
    <rect x="2.5" y="3.5" width="19" height="13" rx="2.5" />
    <path d="M8.5 20.5h7M12 16.5v4" />
    <path d="M10 7.5l5.25 2.2-2.2.85-.85 2.2Z" />
  </>
);

// ---------------------------------------------------------------------------
// The lock badge: privacy as a SHAPE on any chat glyph.
// ---------------------------------------------------------------------------

/**
 * The padlock every private kind wears, bottom right, so "private" is one figure
 * on every surface. It takes the glyph's own ink (`.br-icon-lock-badge` in
 * main.css): privacy is the shape, never a tint.
 *
 * Its body is solid. An outlined lock this small is the same grey as the kind
 * beside it, and a list of private chats then reads as a list of one icon.
 */
const LOCK_BADGE = (
  <g className="br-icon-lock-badge" stroke="currentColor">
    <path d="M15.75 17.25V15a2.25 2.25 0 0 1 4.5 0v2.25" />
    <rect x="14.25" y="17.25" width="7.5" height="4.5" rx="1" fill="currentColor" />
  </g>
);

/**
 * Draws `Base` through a mask that clears the lock's own outline (about 1.25
 * units of air around it) and puts the padlock in the gap. Works for Lucide
 * wrappers and custom glyphs alike, because the base is nested as its own
 * 24 x 24 `<svg>`.
 *
 * ⚠ Build each private glyph ONCE at module scope, never inside a render: a
 * component created per render remounts its subtree every time.
 *
 * ⚠ The mask id comes from `useId`, sanitised: two glyphs on one page must
 * never share an id, or the second would be masked by the first one's mask.
 */
export function withPrivateBadge(
  Base: React.FC<LucideProps> | LucideIcon,
  name: string
): React.FC<LucideProps> {
  const Private: React.FC<LucideProps> = (props) => {
    const maskId = `br-private-${useId().replace(/[^a-zA-Z0-9_-]/g, '')}`;
    const { size, rest } = svgProps(props);
    const { className, children, ...attrs } = rest;
    return (
      <svg
        xmlns="http://www.w3.org/2000/svg"
        width={size}
        height={size}
        viewBox="0 0 24 24"
        aria-hidden={isDecorative(attrs) ? true : undefined}
        {...attrs}
        className={['br-icon', `br-icon-${name}-private`, className].filter(Boolean).join(' ')}
        {...PINNED}
      >
        <defs>
          {/* No stroke: the glyph's own would otherwise widen the cutout and grey its edges. */}
          <mask
            id={maskId}
            maskUnits="userSpaceOnUse"
            x="0"
            y="0"
            width="24"
            height="24"
            stroke="none"
          >
            <rect width="24" height="24" fill="white" />
            <rect x="13.5" y="10.5" width="9" height="8" rx="4" fill="black" />
            <rect x="12" y="15" width="12" height="9" rx="2.5" fill="black" />
          </mask>
        </defs>
        <g mask={`url(#${maskId})`}>
          <Base x={0} y={0} width={24} height={24} aria-hidden />
        </g>
        {LOCK_BADGE}
        {children}
      </svg>
    );
  };
  Private.displayName = `withPrivateBadge(${name})`;
  return Private;
}

export const ChatBubblePrivate = withPrivateBadge(ChatBubble, 'chat');
export const IncomingChatPrivate = withPrivateBadge(IncomingChatUnderLock, 'incoming-chat');
export const CrewChatPrivate = withPrivateBadge(CrewChatUnderLock, 'crew-chat');
export const BranchedChatPrivate = withPrivateBadge(BranchedChatUnderLock, 'branched-chat');
export const AgentPrivate = withPrivateBadge(AgentUnderLock, 'agent');
export const AppWindowPrivate = withPrivateBadge(AppWindow, 'app-window');
/** The hands at nine, not four, where the lock would cover the hour hand. */
export const ClockPrivate = withPrivateBadge(light(_Clock9), 'clock');
export const PipelinePrivate = withPrivateBadge(PipelineUnderLock, 'workflow');
export const TerminalChatPrivate = withPrivateBadge(TerminalChatUnderLock, 'terminal-chat');

// ---------------------------------------------------------------------------
// LucideIcon type re-export — kept for consumers that import the type.
// ---------------------------------------------------------------------------
export type { LucideIcon, LucideProps };
