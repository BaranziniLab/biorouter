/**
 * The onboarding area's strings: first run, joining by invitation, hosting a new workspace, the
 * join states, the connection-problem panes and the empty states outside a channel
 * (ui-redesign-spec, copy deck "Onboarding, join, host and admit" and "Connection problems and
 * sign in").
 *
 * American English, sentence case, typographic apostrophes. A string a test asserts is read from
 * here, so the component and the assertion cannot drift apart. Names arrive already formatted
 * (`personLabel`, `workspaceName`, `connectionServer`); nothing here formats a person or an ID.
 */

/**
 * Full access ("As me on the server", OW-6), said in the same words wherever it is granted or
 * offered, as the command line and the chat cards say them: Crew cannot tell the agent from the
 * person when both run as the account. Ends every full-access warning.
 */
export const FULL_ACCESS_IS_YOU =
  'Crew treats anything running as your account as you, so your agent can also add a computer to your account and post in Crew as you, with no agent mark.';

/**
 * After `FULL_ACCESS_IS_YOU`, only when the account that gets full access hosts `workspace`: the
 * workspace's own files live in that account. Connection settings and the Join and Host dialogs
 * all say it.
 */
export const fullAccessHost = (workspace: string) =>
  `You host ${workspace} from this account, so your agent can also read the workspace’s own files on the server, including channels you’re not in. It can also act as the host of ${workspace}.`;

/**
 * The sentence of every full-access warning that stays in view (privacy constraints 4.1, design.md
 * 9.16): who the agent runs as, where, and that it reaches everything the account can. It is the
 * consent; the rest of the warning (`fullAccessDetails`) folds behind Details under it.
 */
export const fullAccessLead = (user: string, server: string) =>
  `Your agent will run commands as ${user} on ${server}: it can read and change anything your account can.`;

/** What else full access reaches and risks, first in the folded part of the warning. */
export const FULL_ACCESS_REACH =
  'It can also use the network and start programs that keep running after access ends. Other people’s messages and files in channels it reads can try to steer it. Use a private model you trust.';

/**
 * The folded part of every full-access warning, one paragraph each, in the order the warning has
 * always said them: what else the agent reaches (`FULL_ACCESS_REACH`), that Crew takes it for the
 * person (`FULL_ACCESS_IS_YOU`), and, for the account that hosts `hostWorkspace`, the workspace's
 * own files (`fullAccessHost`).
 */
export function fullAccessDetails(hostWorkspace?: string | null): string[] {
  return hostWorkspace
    ? [FULL_ACCESS_REACH, FULL_ACCESS_IS_YOU, fullAccessHost(hostWorkspace)]
    : [FULL_ACCESS_REACH, FULL_ACCESS_IS_YOU];
}

export const welcomeCopy = {
  title: 'Work together in Crew',
  body: 'Chat, share files and run agents with your lab.',
  join: 'Join a workspace',
  host: 'Host a new workspace',
  /** Account ownership: a workspace this account hosts or belongs to, found by signing in. */
  open: 'Open a workspace on a server',
} as const;

/**
 * AO-8: a restart ends what members had running there. `count` is the people connected besides
 * you, as the server counts them, said the way the command line and the chat say it ("1 other
 * person is connected"). `null` is a count the server did not give (a Crew from before account
 * ownership), which may hide people connected now. Whole sentences, so the manual's check
 * (`scripts/check-crew-manual.mjs`) finds them as written.
 */
function othersConnected(count: number | null): string {
  return count === null
    ? 'Other people may be connected. Their running agent commands will stop.'
    : count === 1
      ? '1 other person is connected. Their running agent commands will stop.'
      : `${count} other people are connected. Their running agent commands will stop.`;
}

/**
 * Open a workspace on a server (account ownership, "Desktop"; AO-6, AO-8, AO-9): sign in to a server
 * as the account, see the workspaces there that the account hosts or belongs to, and open one, start
 * one that is stopped, or update the Crew one runs. The host of every workspace offered is named
 * (AO-6's trust rule).
 */
export const openCopy = {
  title: 'Open a workspace on a server',
  /** The dialog's one line; that it needs no invitation is behind its info icon (design.md 9.16). */
  intro: 'Sign in to a server as yourself to see the workspaces you host or belong to there.',
  introMoreLabel: 'invitations',
  introMore: 'You need no invitation or code for those.',
  login: 'Your server login',
  loginPlaceholder: 'you@server.example.edu',
  loginHelper: 'The account you sign in to the server with, as in ssh you@server.',
  loginInvalid: 'Use a login such as you@server.example.edu.',
  advanced: 'Advanced',
  look: 'Look for workspaces',
  looking: 'Looking…',
  lookAgain: 'Look again',
  cancel: 'Cancel',
  close: 'Close',
  /** The list, under the steps. `server` is the dialog's word for the server. */
  foundHeading: (server: string) => `Workspaces on ${server}`,
  /** An empty list says so; how to join another's workspace is behind its info icon. */
  none: (server: string) => `There are no workspaces for you on ${server}.`,
  noneMoreLabel: 'other workspaces',
  noneMore: 'To join someone else’s, ask them to invite you.',
  /** AO-6's trust rule: every workspace offered names its host. */
  hostedBy: (workspace: string, host: string) => `${workspace}, hosted by @${host}`,
  hostedByYou: (workspace: string) => `${workspace}, hosted by you`,
  unnamed: 'A workspace without a name',
  role: {
    host: 'You host it',
    member: 'You’re a member',
    invited: 'You’re invited',
    removed: 'You were removed',
  } as Record<string, string>,
  state: {
    running: 'Running',
    stopped: 'Stopped',
    deleted: 'Deleted',
    storage_failed: 'Stopped saving changes',
    unknown: 'Couldn’t be read',
  } as Record<string, string>,
  version: (version: string) => `Crew ${version}`,
  thisComputer: {
    /** A state, not an action: Open beside it is the action. */
    connected: 'Connected on this computer',
    saved: 'Saved on this computer',
    not_saved: '',
  } as Record<string, string>,
  open: 'Open',
  openLabel: (workspace: string) => `Open ${workspace}`,
  opening: 'Opening…',
  start: 'Start',
  startLabel: (workspace: string) => `Start ${workspace}`,
  update: 'Update Crew',
  updateLabel: (workspace: string) => `Update Crew for ${workspace}`,
  /** Update Crew's question before a restart others may be connected to. */
  othersConnected,
  updateAnyway: 'Update and restart',
  keepRunning: 'Not now',
  /**
   * Under a workspace that runs an older Crew than the one Update Crew restarts it on, as the
   * command line says it ("runs Crew 1.94.1, not 1.95.0"). `installed` is the Crew installed in the
   * account, as the job found it, else the one this computer carries. A program of the same version
   * built from other bytes is said without repeating the version.
   */
  outdated: (running: string | null, installed: string | null) =>
    running && installed && running !== installed
      ? `Runs Crew ${running}, not ${installed}.`
      : running
        ? `Runs Crew ${running}, not the Crew installed in your account.`
        : 'Runs an older Crew.',
  /**
   * Why the last update left a workspace on its older Crew (AO-8's `outdated` reasons). For
   * `running_newer` and `custom_state_dir` Update Crew cannot help, so it is not offered again.
   * `others_connected` is said beside Update Crew, whose own name and info icon say the way on
   * (`restartsOnUpdate`), so it says only the reason (design.md 9.16).
   */
  leftRunning: {
    others_connected: (count: number | null) =>
      count === null
        ? 'It wasn’t restarted, because other people may be connected.'
        : count === 1
          ? 'It wasn’t restarted, because 1 other person is connected.'
          : `It wasn’t restarted, because ${count} other people are connected.`,
    running_newer: (running: string | null) =>
      running
        ? `It runs Crew ${running}, newer than the Crew installed in your account, so it was left running.`
        : 'It runs a newer Crew than the one installed in your account, so it was left running.',
    custom_state_dir: (server: string) =>
      `It keeps its state outside ~/.local/share/biorouter-crew, so Crew can’t restart it. Restart it on ${server} yourself.`,
  },
  /**
   * Behind the info icon beside every row's Update Crew (design.md 9.16): what Update Crew would
   * do, with the caution its question asks (`othersConnected`). `null` is a count the server did
   * not give. The row itself says only its versions (`outdated`), and the question says the
   * caution again when Update Crew is pressed.
   */
  restartsOnUpdate: (count: number | null) =>
    count === 0 ? 'Update Crew restarts it.' : `Update Crew restarts it. ${othersConnected(count)}`,
  /**
   * The Crew in your account is too old to list the workspaces (the job's `workspaces_unlisted`
   * `too_old`, which the daemon decides), beside the button that installs this computer's Crew
   * there, whose name is the way on. That restarts no workspace, and lists the workspaces again.
   */
  tooOld: (version: string | null, server: string) =>
    `${version ? `Crew ${version}` : 'The Crew'} in your account on ${server} is too old to list workspaces.`,
  notInstalled: (server: string) =>
    `Crew isn’t installed in your account on ${server}, so Biorouter can’t look for workspaces there.`,
  install: 'Install Crew',
  /** A removed account cannot open it; AO-2's words. */
  removed: (workspace: string) =>
    `You were removed from ${workspace}. Ask a member to invite you again.`,
  /**
   * Two hosts have a workspace of one name: never pick between them by name (AO-6). The fact stays
   * in view; the advice is behind its info icon (design.md 9.16).
   */
  sameName: (workspace: string) => `Two people host a workspace named ${workspace} here.`,
  sameNameMoreLabel: 'which one to open',
  sameNameMore: 'Check the host before you open one.',
  notesTruncated: 'Some workspaces may not be listed: the server had more than Crew looks through.',
  /** What finished, from the job's outcome. */
  restarted: (workspace: string, version: string | null) =>
    version ? `Restarted ${workspace} on Crew ${version}.` : `Restarted ${workspace}.`,
  started: (workspace: string, version: string | null) =>
    version ? `Started ${workspace} on Crew ${version}.` : `Started ${workspace}.`,
  restartFailed: (workspace: string, message: string) => `${workspace} didn’t restart: ${message}`,
  restartCommand: 'start command',
  /** No invitation line came with it: nothing to open it from. The way on is behind its icon. */
  cantOpen: 'Crew on the server didn’t say how to open this workspace.',
  cantOpenMoreLabel: (workspace: string) => `opening ${workspace}`,
  cantOpenMore: 'Update Crew there, then look again.',
  /** The daemon predates the server target (AO-8). */
  outdatedDaemon:
    'Opening a workspace this way needs a newer Biorouter background service. Quit and reopen Biorouter.',
} as const;

export const joinCopy = {
  title: 'Join a workspace',
  invitation: 'Invitation from your host',
  invitationPlaceholder: 'Paste the whole message your host sent you',
  checking: 'Reading the invitation…',
  /** The invitation box after the daemon read it: the summary below says what it holds. */
  invitationRead: 'Invitation read',
  editInvitation: 'Edit',
  editInvitationLabel: 'Edit the invitation',
  invalid: 'This doesn’t look like a Crew invitation. Ask your host to copy it again.',
  /**
   * `invitation_malformed`: a Crew invitation cut short or changed in the copy (F1). Not wrapping:
   * an invitation wrapped across lines is read whole since W2-BRK-1, so blaming it sent people to
   * fix what was not broken (SC2-N8).
   */
  malformed:
    'This invitation is incomplete or was changed. Paste the whole message again, or ask your host to send it again.',
  /** `invitation_unsupported_version`: written by a newer Crew than this Biorouter reads. */
  newerInvitation:
    'This invitation needs a newer Biorouter. Update Biorouter, then paste it again.',
  /**
   * The invitation is for another account than this computer signs in to the server as (F2): the
   * login would never work, and the right invitation is the person's own.
   */
  loginMismatch: (invitee: string, server: string, configUser: string) =>
    `This invitation is for @${invitee}, but this computer signs in to ${server} as ${configUser}. Ask your host for your own invitation.`,
  hostedBy: 'Hosted by',
  on: 'on',
  fingerprint: 'Fingerprint',
  fingerprintLabel: 'workspace fingerprint',
  /**
   * The quiet disclosure the fingerprint sits behind (Q2-04). It looks like the join code (four
   * groups of four), so it is folded away, has no Copy, and says what it is not.
   */
  fingerprintCheck: 'Check this invitation (optional)',
  /**
   * After "Fingerprint 6682 327B A040 C709.": what it is for, and how the joiner can actually check
   * it. The host reads it from Crew; the joiner cannot see the host's screen (Q2-04). The host is
   * named, never "they" or "theirs" (Q3-36, Q4-45).
   */
  fingerprintHelper: (host: string) =>
    `This isn’t the code you send; that appears after you choose Join. To check the invitation, ask ${host} to read the fingerprint from ${host}’s workspace menu in Crew.`,
  username: (server: string) => `Your username on ${server}`,
  usernameFallback: 'Your username on the server',
  /**
   * The folded privacy line (Q2-36). It says what the choice is FOR — which AI can read the
   * workspace through this connection — because "AI models: …" left a first-day joiner unsure
   * whether it was about their chats, the lab or their agent (Q3-49, Q4-44), and "You'll join as
   * Private" read as an identity. `institution` is already formatted for display.
   */
  privacyLine: (mode: 'private' | 'public', institution: string | null, workspace: string) =>
    mode === 'public'
      ? `Which AI can read ${workspace}: public models allowed for public-safe work`
      : institution
        ? `Which AI can read ${workspace}: private, ${institution}-approved models only`
        : `Which AI can read ${workspace}: private, institution-approved models only`,
  /** The join line while the invitation states no privacy and the person hasn't chosen one. */
  privacyChoose: 'Choose which AI models may work here: Private or Public.',
  change: 'Change',
  /**
   * The joiner's way to change it, inside Advanced (Q4-44): the host's policy decides what the
   * workspace allows, so an accent Change on the direct path to Join invited a click nobody needed.
   */
  privacyChange: (workspace: string) => `Change which AI can read ${workspace}…`,
  /** Folds the open privacy choice back into its one-line summary. */
  privacyDone: 'Done',
  /**
   * Public chosen for a workspace the invitation states is Private (Q2-36). Every clause is what
   * the daemon and broker enforce, not a guess: a Private workspace blocks public models whatever
   * the connection says (`institution::admission`, broker `validate_run`), and still holds the agent
   * to the workspace's institution; public models reach public-safe channels only once both the
   * workspace and the connection are Public; and the connection's privacy is saved on this
   * computer and sent to nobody (the join claim carries no mode). A Public connection does NOT
   * limit what the person reads: Restricted is about models only.
   */
  publicConsequence: (workspace: string, institution: string | null, host: string) =>
    `${workspace} is Private, so nothing changes yet: your agent still uses only private and ${
      institution ? `${institution}-approved` : 'institution-approved'
    } models here. If ${host} makes ${workspace} Public, public models could read its public-safe channels through your agent.`,
  /** Behind the consequence's info icon: the choice stays on this computer. */
  publicConsequenceLabel: 'who sees this choice',
  publicConsequenceUntold: (hostSubject: string) => `${hostSubject} isn’t told what you chose.`,
  privacy: 'Privacy',
  /** The summary's privacy when the invitation doesn't state the workspace's. */
  privacyUnstated: 'The invitation doesn’t say',
  private: 'Private',
  privateHint: 'Only private and institution-approved models',
  public: 'Public',
  publicHint: 'Public models allowed for public-safe work',
  institution: 'Institution',
  institutionPlaceholder: 'For example, ucsf or sdsc',
  institutionHelper: 'Your organization’s short ID. It must match the one your host uses.',
  /** The invitation states no institution, so the joiner can't know it: say whom to ask. */
  institutionUnknown: (host: string, workspace: string) =>
    `Your invitation didn’t include the lab’s institution. Ask ${host} which institution ${workspace} uses.`,
  institutionRequired: 'Private needs an institution. Enter it, or choose Public.',
  institutionInvalid: 'Use the short ID: lowercase letters, numbers, - or _, like ucsf.',
  /** The visible mark beside a field that must be filled in. */
  required: 'Required',
  fieldRequired: 'Fill this in to continue.',
  fieldInvalid: 'Check this value.',
  /** "{workspace} is Private for ucsf. Your connection will be Public." */
  mismatch: (workspace: string, workspaceMode: string, choice: string) =>
    `${workspace} is ${workspaceMode}. Your connection will be ${choice}.`,
  privateFor: (institution: string) => `Private for ${institution}`,
  submit: (workspace: string) => `Join ${workspace}`,
  submitFallback: 'Join workspace',
  connecting: (server: string) => `Connecting to ${server}…`,
  cancel: 'Cancel',
  unnamedWorkspace: 'this workspace',
  /**
   * Advanced holds the SSH settings only; the agent's permissions have their own row (Q2-37). The
   * summary says what is inside in plain words; the port is one of the fields there (Q3-49).
   */
  advancedSummary: 'server connection details',
  /**
   * The agent's permissions on the server, in their own labelled row outside Advanced (Q2-37): a
   * permission to run commands on a lab server is not an SSH setting. Whose agent, and its one
   * state beside it while folded, so the line reads as one sentence — "Your agent on lab-server is
   * off" (Q4-44) — rather than three unfamiliar ideas on one line. The heading is the trigger's
   * name and stays whole when the row opens, so it ends in no colon: the summary that finished it
   * is hidden then.
   */
  agentHeading: (server: string) => `Your agent on ${server}`,
  /**
   * The rest of that sentence while folded (OW-6). As me on the server is the default for a new
   * connection; a folder level without a folder is off, as it always was.
   */
  agentSummary: (access: 'off' | 'folder' | 'full', folder: string, commands: boolean) =>
    access === 'full'
      ? folder
        ? `runs commands as you, starting in ${folder}`
        : 'runs commands as you'
      : access === 'folder' && folder
        ? commands
          ? `can use ${folder} and run commands there`
          : `can use ${folder}`
        : 'is off',
  /** The three access levels (OW-6), the question Connection settings asks too. */
  agentLegend: (server: string) => `What can your agent do on ${server}?`,
  accessOff: 'Off',
  accessFolder: 'In a folder',
  accessFull: 'As me on the server',
  /**
   * What the two working levels allow, behind the legend's info icon (owner, 2026-11-13: the
   * radio labels say the level, the help says what it means). Off needs no gloss: the agent
   * doesn't use the server.
   */
  agentLevelsLabel: 'the access levels',
  agentLevelsHelp: (user: string | null) =>
    `In a folder, your agent reads and writes one folder and can run commands there in a sandbox. As me on the server, it runs commands as ${
      user ?? 'you'
    }, with your files, programs and network.`,
  /** Why As me on the server can't be chosen: the background service predates it. */
  accessFullUnavailable:
    'As me on the server needs a newer Biorouter background service. Quit and reopen Biorouter to choose it.',
  /** The work folder under As me on the server: optional, created by setup when left empty. */
  fullFolderHelper: (server: string) =>
    `Optional. A folder on ${server}, starting with /, where your agent starts. Leave it empty and Biorouter creates one in ~/crew-work.`,
  /**
   * The one warning for As me on the server (privacy constraints 4.1), shown while the level is
   * chosen; no typing. Its consent sentence stays in view (`fullAccessLead`); what else the agent
   * reaches, that what others write can try to steer it, and that Crew takes it for the person
   * fold behind Details under it (`fullWarningDetails`, design.md 9.16).
   */
  fullWarning: (user: string | null, server: string) => fullAccessLead(user ?? 'you', server),
  /** The warning's folded paragraphs, with the host's sentence when `hostWorkspace` is given. */
  fullWarningDetails: fullAccessDetails,
  /** The host's extra sentence: their account also holds the workspace's own files. */
  fullWarningHost: fullAccessHost,
  /** Under Join (decision 5.7): pressing it also sets Crew up when the account lacks it. */
  installsCrew: (server: string) =>
    `If Crew isn’t set up for your account on ${server} yet, Biorouter installs it there for you.`,
  /** Join's button while the member setup runs. */
  settingUp: (server: string) => `Setting up Crew on ${server}…`,
  serverLogin: 'Server login',
  serverLoginHelper: (defaultLogin: string) =>
    `An SSH alias from your SSH config, instead of ${defaultLogin}.`,
  serverLoginInvalid:
    'Use a server login or SSH alias: letters, numbers and _ . / : @ % -, not starting with a dash.',
  port: 'Port',
  portInvalid: 'Use a port from 1 to 65535.',
  identityFile: 'Identity file',
  identityFileHelper: 'Leave empty to use your SSH config.',
  /** The same comma-separated field the Host dialog and Connection settings call Jump hosts (DW-18). */
  jumpHost: 'Jump hosts',
  connectionName: 'Connection name',
  remoteFolder: 'Remote work folder',
  /** Plain words for an absolute path (Q3-49): what it looks like, then what it allows. */
  remoteFolderHelper: (server: string) =>
    `Optional. A folder on ${server}, starting with /. Your agent can read and write files there.`,
  remoteFolderInvalid: 'Start with /: the full path of a folder on the server.',
  remoteExecution: 'Let my agent run commands in this folder',
  /** Why the agent-commands switch is off limits: it needs the folder first. */
  remoteExecutionNeedsFolder: 'Set a remote work folder first.',
  manual: 'Enter workspace details manually',
  manualServerLogin: 'Your server login',
  manualServerLoginPlaceholder: 'e.g. bob@hpc.example.edu',
  socketPath: 'Socket path',
  socketPathInvalid: 'Start with /: the full path Crew printed.',
  workspaceId: 'Workspace ID',
  hostUserId: 'Host user ID',
  hostUserIdInvalid: 'A number, like 1000.',
  workspaceKey: 'Workspace key',
  workspaceKeyHelper: '64 characters, 0–9 and a–f.',
  staleDaemon:
    'This feature needs a newer Biorouter background service. Quit and reopen Biorouter, or enter the workspace details manually under Advanced.',
  /** The invitation names a workspace this computer already has a connection for. */
  existing: (workspace: string) => `You already have ${workspace} on this computer.`,
  /** After `existing`: where its login is changed, since pasting again changes nothing (F1). */
  existingLogin:
    'To sign in with another account, change Your server login in Connection settings.',
  existingLoginLabel: 'signing in with another account',
  connectionSettings: 'Connection settings…',
  openExisting: (connection: string) => `Open ${connection}`,
  /**
   * A saved connection to the workspace that never joined (someone else's invitation saved by
   * mistake, F1): joining replaces it.
   */
  replaceable: (workspace: string) =>
    `This computer has a saved connection to ${workspace} that never joined. Joining replaces it.`,
  replaceSaved: 'Replace the saved connection',
  /** A legacy paste names no server: the login has to come from Advanced. */
  serverMissing: 'This invitation doesn’t name its server. Type your server login here.',
} as const;

export const joinStateCopy = {
  checking: 'Checking your invitation…',
  invited: (person: string, workspace: string) => `${person} invited you to ${workspace}.`,
  /** The invitation adds this computer to the person's existing account. */
  invitedDevice: (person: string, workspace: string) =>
    `${person} invited this computer to your account in ${workspace}.`,
  sendCode: (first: string) => `Send ${first} this code:`,
  /**
   * The code's name wherever it is named rather than pointed at ("Copy your code"): one noun for
   * one code (Q3-47). The card's sentence keeps "this code", beside it.
   */
  codeLabel: 'your code',
  waiting: (first: string) => `Waiting for ${first} to let you in…`,
  /**
   * Under the wait (Q4-46): the wait is on a person and can take hours, and nothing here needs the
   * app open. The host enters the code whenever they get to it and the broker records it; this
   * computer's code comes from its saved key, so it stays the same; and the join finishes by
   * itself the next time this connection is connected (the join probe finds the approval and
   * claims it). A reopened app starts with the connection offline, so the one step is Connect.
   */
  closeNote: (first: string, workspace: string) =>
    `You can close Biorouter: ${first} can still let you in with the same code. Next time, open Crew and connect to ${workspace}.`,
  closeNoteLabel: 'waiting to be let in',
  /** The join status's `expires_at`, as "Sat 1:41 AM" (Q4-36). */
  expires: (when: string) => `This invitation expires ${when}.`,
  /** The same once that time has passed, before the next poll says `expired`. */
  expiredNow: 'This invitation has expired.',
  approved: (workspace: string) => `Joining ${workspace}…`,
  approvedDevice: (workspace: string) => `Adding this computer to ${workspace}…`,
  mismatchCode: (first: string) =>
    `The code ${first} entered doesn’t match this computer. Send it again:`,
  notInvitedTitle: (workspace: string) => `You’re not in ${workspace} yet`,
  notInvitedBody: (person: string, username: string | null) =>
    username
      ? `Ask ${person} to invite @${username}. This page updates by itself.`
      : `Ask ${person} to invite you. This page updates by itself.`,
  /**
   * A member whose computer was removed reads as not invited too: the workspace answers a new key
   * the same way either way (F3). So the card names the invitation that works for them, and the
   * host's plain invitation, which the workspace refuses for a member, is not the only ask.
   */
  notInvitedBefore: (workspace: string, person: string, username: string | null) =>
    `If you were in ${workspace} before, ask ${person} to use Add another computer for ${username ? `@${username}` : 'you'}.`,
  notInvitedMessage: (first: string | null, username: string | null, workspace: string) =>
    `${first ? `Hi ${first}, please` : 'Please'} invite ${username ? `@${username}` : 'me'} to ${workspace} in Crew. If I’m already a member there, please use Add another computer for ${username ? `@${username}` : 'me'} instead.`,
  notInvitedMessageLabel: 'message to your host',
  /** The disclosure the prepared message sits behind. */
  notInvitedMessageToggle: 'Message to send your host',
  notInvitedBeforeLabel: 'joining again',
  /**
   * A member the workspace no longer admits (Q3-50): this computer was a member this session, or
   * the daemon recorded that its membership ended. Removed, not "not yet" invited, so there is no
   * invitation request to send.
   */
  removedTitle: (workspace: string) => `You’re no longer in ${workspace}`,
  removedBody: (workspace: string, person: string) =>
    `This computer or your account was removed from ${workspace}. If you didn’t expect that, ask ${person}.`,
  /**
   * The workspace removed this account (account ownership AO-2, join state `removed`): AO-2's
   * sentence, exactly.
   */
  removedAccount: (workspace: string) =>
    `You were removed from ${workspace}. Ask a member to invite you again.`,
  /**
   * The account may join with no code (AO-9, join state `ready`): signing in to the server as the
   * account is the proof. Joins at once when the person opened or joined the workspace; otherwise
   * it waits for Join.
   */
  readyTitle: (workspace: string) => `You can join ${workspace}`,
  readyBody: (user: string | null, server: string) =>
    user
      ? `You sign in to ${server} as ${user}, so this computer can join without a code.`
      : `You sign in to ${server} with an account the workspace knows, so this computer can join without a code.`,
  readyAction: (workspace: string) => `Join ${workspace}`,
  readyJoining: (workspace: string) => `Joining ${workspace}…`,
  theServer: 'the server',
  /**
   * On a server whose workspaces belong to accounts (AO-9), a member's new computer joins by
   * signing in, so a person the card calls not invited is not a member at all: one ask.
   */
  notInvitedAccountMessage: (first: string | null, username: string | null, workspace: string) =>
    `${first ? `Hi ${first}, please` : 'Please'} invite ${username ? `@${username}` : 'me'} to ${workspace} in Crew.`,
  expired: (person: string) => `This invitation expired. Ask ${person} to invite you again.`,
  yourHost: 'your host',
  /** "your host" at the start of a sentence. */
  yourHostSubject: 'Your host',
  theWorkspace: 'the workspace',
  /** The legacy token path, collapsed: it is needed only when the host says so. */
  other: 'Having trouble joining?',
  /**
   * The first thing "Having trouble joining?" says while the code is out (Q4-43): waiting is the
   * normal state, not trouble. True to the mechanism: the host lets the person in by entering the
   * code they were sent (`letInCopy.helper`), not by seeing it.
   */
  troubleWaiting: (host: string) =>
    `${host} hasn’t let you in yet. That’s normal: ${host} lets you in by entering your code in Crew.`,
  /**
   * The condition first, so the join request never reads as a second thing to send after the code
   * (Q2-35), and named for what it introduces (Q4-43): "send this instead:" led into a link.
   */
  otherBody: (host: string) => `If ${host} asks for a join request:`,
  /** The token path, behind its own quiet link (Q4-43): only a host who sent one makes it needed. */
  tokenInstead: (host: string) => `${host} sent me a token instead`,
  pollFailed: 'Crew couldn’t check your invitation. It tries again by itself.',
  claimFailed: 'Joining didn’t finish.',
  retry: 'Try again',
  /** The join route answered `crew_not_connected`: Crew is reconnecting once by itself. */
  reconnecting: (workspace: string) => `Reconnecting to ${workspace}…`,
  /** That reconnect didn't help: the person reconnects (and signs in, if the server asks). */
  notConnected: (workspace: string) =>
    `Crew isn’t connected to ${workspace}, so it can’t check your invitation.`,
  reconnect: 'Reconnect',
  hostPendingTitle: (workspace: string) => `Finish creating ${workspace}`,
  hostPendingBody: 'Crew is running on the server. Create the workspace to become its first admin.',
  hostPendingAction: 'Finish creating…',
} as const;

export const legacyJoinCopy = {
  title: 'Join with an invitation token',
  sendRequest: 'Send this join request to your host:',
  requestLabel: 'join request',
  /**
   * Under "Having trouble joining?", the device key stays folded behind these (Q2-35), after "If
   * Alice asks for a join request:", which already names whom it is for (Q4-43).
   */
  showJoinRequest: 'Show the join request',
  hideRequest: 'Hide the join request',
  /** The accessible name of the token field (pinned). */
  tokenName: 'Enrollment invitation',
  tokenPlaceholder: 'Token from an older invitation',
  submit: 'Join workspace',
  /**
   * The same button under "Having trouble joining?", where the person already pressed Join: it
   * names the other way in, not the join again (Q3-48).
   */
  submitToken: 'Join with a token',
  submitting: 'Joining…',
  /** The body of the join request, which a host pastes into the older invitation form. */
  request: (workspace: string, username: string | null, key: string) =>
    [
      `Crew join request for ${workspace}`,
      ...(username ? [`Username: ${username}`] : []),
      `Device key: ${key}`,
    ].join('\n'),
} as const;

export const nameSuggestionCopy = {
  prompt: (name: string, workspace: string) => `Use “${name}” as your name in ${workspace}?`,
  use: 'Use',
  edit: 'Edit…',
  dismiss: 'Dismiss',
} as const;

export const hostCopy = {
  title: 'Host a new workspace',
  steps: ['Name', 'Start', 'Create'] as const,
  stepOf: (step: number, total: number, name: string) => `Step ${step} of ${total} · ${name}`,
  stepsLabel: 'Steps',
  // Step 1
  nameHeading: 'Name your workspace',
  workspaceName: 'Workspace name',
  workspaceNamePlaceholder: 'e.g. lab',
  workspaceNameHelper: 'Lowercase letters, numbers and dashes.',
  workspaceNameInvalid: 'Use at least one letter or number.',
  preview: (slug: string) => `Your workspace: ${slug}`,
  serverLogin: 'Your server login',
  serverLoginPlaceholder: 'e.g. alice@hpc.example.edu',
  /** The host is the one whose institution everyone else must match. */
  institutionHelper: 'Your organization’s short ID. People who join as Private use the same one.',
  continue: 'Continue',
  preparing: 'Preparing…',
  /** Advanced holds the SSH settings only; the agent row states its own (Q2-37, Q3-49). */
  advancedSummary: joinCopy.advancedSummary,
  jumpHosts: 'Jump hosts',
  // Step 2
  startHeading: (server: string) => `Start Crew on ${server}`,
  /**
   * Above the start commands, which both ways run exactly (D-HOST): the manual path's one
   * instruction, what to run, where, and what to do with the result (owner, 2026-11-13: one line,
   * where it used to take a line above the commands and another below them).
   */
  runThis: (server: string, user: string | null) =>
    user
      ? `Run these commands in a terminal signed in to ${server} as ${user}, then paste what they printed.`
      : `Run these commands in a terminal signed in to ${server}, then paste what they printed.`,
  commandLabel: 'start command',
  /**
   * "Set up and start Crew" (OW-9): the daemon installs Crew in the host's account when it isn't
   * there, signs in through the Sign in window when the server asks, and runs exactly the commands
   * "Run it yourself in a terminal" shows (U1: the step leads with this, not with the commands).
   * A background service before automatic setup runs only the commands (D-HOST).
   */
  setUpAndStart: 'Set up and start Crew',
  setUpAndStartHint: (server: string, user: string | null) =>
    `Biorouter signs in to ${server}${
      user ? ` as ${user}` : ''
    } with your SSH settings, installs Crew if needed and starts the workspace. A Sign in window opens if the server asks for a password or a code.`,
  /** The same button on a background service before automatic setup: it can't sign in or install. */
  startForMeHint: (server: string, user: string | null) =>
    `Biorouter signs in to ${server}${
      user ? ` as ${user}` : ''
    } with your SSH settings and runs the start commands for you. If the server asks for a password or a code, run them yourself instead.`,
  startRunning: (server: string) => `Starting Crew on ${server}…`,
  startReading: 'Reading what Crew printed…',
  stop: 'Stop',
  /** The accessible name of the box that shows the commands' output as it arrives. */
  startOutput: 'What the server printed',
  startStarting:
    'Crew was still starting. Wait a few seconds, then choose Set up and start Crew again.',
  startUnreadable:
    'Biorouter couldn’t find what Crew prints in the output. Run the commands yourself to see what the server says.',
  startCommandChanged:
    'Biorouter stopped because the commands it was about to run weren’t the ones shown here. Run them yourself instead.',
  startFailed:
    'Starting Crew didn’t finish. Run the commands yourself to see what the server says.',
  startStaleDaemon:
    'Starting Crew for you needs a newer Biorouter background service. Quit and reopen Biorouter, or run the commands yourself.',
  /** The manual path, folded (D-HOST): the same commands, in the person's own terminal. */
  runYourself: 'Run it yourself in a terminal',
  openTerminal: 'Open a terminal here',
  hideTerminal: 'Hide terminal',
  pasted: 'Paste what it printed',
  pastedPlaceholder: 'Everything the commands printed',
  notSignedIn: 'Not signed in to the server in a terminal yet? Sign in first:',
  sshCommandLabel: 'sign-in command',
  /** Behind the info icon beside `notSignedIn`: what to do when the terminal asks about the server. */
  confirmServerLabel: 'confirming the server',
  confirmServer:
    'If your terminal asks you to confirm the server, compare the fingerprint with the one from your IT team. Type yes only if they match.',
  /**
   * Folded under the start commands (Q4-37): named for the situation the host is in, not for a
   * program they have never heard of. It holds the manual install of the broker this build
   * carries (`setupCopy.manual*`), for when automatic setup can't reach the server.
   */
  notInstalled: (server: string) => `Crew isn’t on ${server} yet?`,
  installLabel: 'install commands',
  /**
   * The one line under the workspace name, where the name is chosen: a privacy exposure, so it
   * stays visible (design.md 9.16).
   */
  consequence: 'Anyone who can sign in to this server can see the workspace name.',
  bad: 'That isn’t what Crew prints. Copy everything after the command ran and paste again.',
  /** The paste, checked inline before Continue. */
  checkingPaste: 'Checking what you pasted…',
  found: (workspace: string, server: string) => `Found ${workspace} on ${server}`,
  theServer: 'the server',
  pasteStarting:
    'Crew was still starting when this was printed. Wait a few seconds, run the last command again and paste what it prints.',
  pasteCutOff:
    'The paste stops partway through what Crew printed. Copy the whole line, from { to }, and paste again.',
  pasteNotInstalled: (server: string) =>
    `Crew isn’t installed on ${server} yet. Open “Crew isn’t on ${server} yet?” below.`,
  pasteServerError: (detail: string) => `Crew on the server said: ${detail}`,
  /** A paste the daemon read, but whose preview lacks the details a new workspace pins. */
  detailsMissing:
    'Biorouter read the workspace but not every detail it needs. Enter the rest from what the commands printed.',
  staleDaemon:
    'This feature needs a newer Biorouter background service. Quit and reopen Biorouter, or enter the workspace details below.',
  reading: 'Reading…',
  back: 'Back',
  // Step 3
  createHeading: (workspace: string, server: string) => `${workspace} on ${server}`,
  /**
   * Account ownership: the host is the server account, not this computer, so any computer that
   * signs in to the server as the host opens the workspace as its host. The first sentence stays
   * in view; what it means later is behind its info icon (design.md 9.16).
   */
  createBody: (workspace: string) => `Creating ${workspace} makes your server account its host.`,
  createBodyMoreLabel: 'the host account',
  createBodyMore: 'Any computer that signs in as you can open it as host later.',
  /**
   * Under `createBody` when Name chose Private and an institution (G4): Create also writes that
   * institution as the workspace's own label with `policy.set`, as `biorouter crew host` does, so
   * what the label does and that it can't be undone are said before the person commits, in the
   * label step's words. `id` is the institution as it reads (`institutionLabel`: "UCSF", Q4-47).
   */
  createLabel: (workspace: string, id: string) =>
    `Creating ${workspace} also marks it as a ${id} workspace. This can’t be undone.`,
  /** Behind `createLabel`'s info icon: what the mark does, and for whom. */
  createLabelHelp: (workspace: string, id: string) =>
    `The mark is for everyone who works in ${workspace}: agents there can then use only models approved for ${id}.`,
  createLabelInfo: 'the institution mark',
  /**
   * Once the connection is saved and the daemon's name for its server differs from the one this
   * dialog has been using (Q4-34): the dialog keeps its word, and this says how the two relate —
   * the words Connection settings uses. Every surface after the dialog uses `label`.
   */
  serverAlias: (label: string) => `Your SSH settings call this server ${label}.`,
  serverAliasLabel: 'the server’s name',
  /**
   * The host's own fingerprint: what a joiner may ask them to read out (Q2-04). The joiner's Join
   * dialog tells them to ask, and the workspace menu shows it after this dialog closes.
   */
  fingerprintHelper:
    'People you invite may ask you to read this to check their invitation. Your workspace menu shows it too.',
  create: 'Create workspace',
  creating: 'Creating…',
  signingIn: 'Waiting for you to sign in…',
  signInEnded: 'Sign-in didn’t finish. Choose Create workspace to try again.',
  /**
   * After bootstrap, the settings Create makes for a workspace it made (G4, OW-1, OW-8). Each
   * failing leaves a working workspace, so it is said, with where the same setting is made later.
   */
  markFailed: (workspace: string, id: string) =>
    `${workspace} was created, but Biorouter couldn’t mark it as a ${id} workspace, so agents can’t work there yet. You can do it from Get ${workspace} ready, or from Privacy… in the workspace menu.`,
  governanceFailed: (workspace: string) =>
    `${workspace} was created, but Biorouter couldn’t let everyone in it manage teams and channels. You can do it in Workspace settings.`,
  contextFailed: (workspace: string) =>
    `${workspace} was created, but Biorouter couldn’t save its description of the server. You can draft it again in Workspace settings.`,
  // Label step (Q3-45), for a Private workspace Create did not mark (G4): a resumed setup, or a
  // Public choice on a connection that names an institution. Only what the broker and daemon
  // enforce: an institution-labelled Private
  // workspace admits an agent only on a model approved for that institution
  // (`enforce_institution_policy`, `institution::admission`), an unlabelled one admits no agent at
  // all ("unlabelled private workspaces allow human collaboration only"), and `policy.set` refuses
  // to change or clear the label once set. The composer's institution note shares these words.
  // `id` is the institution as it reads (`institutionLabel`: "UCSF", Q4-47); the label written is
  // still the canonical ID.
  labelTitle: (workspace: string, id: string) => `Mark ${workspace} as a ${id} workspace?`,
  /**
   * Why it asks again (Q4-47). The Host dialog's Institution is saved on this computer's connection
   * (`institution_id` on the saved connection: which models this computer's agent may use there);
   * this writes the workspace's own label with `policy.set`, which every member's agent is held to.
   * It opens after the Host dialog has closed, so it never names that dialog's steps (F9).
   */
  labelWhy: (workspace: string, institution: string) =>
    `You set ${institution} as this computer’s institution when you created ${workspace}. Marking ${workspace} sets it for the workspace itself, for everyone who works there.`,
  /** The name of `labelWhy`'s info icon, which sits after `labelEffect`. */
  labelWhyLabel: 'why this is asked',
  /**
   * Workspace-free, for the composer's note, whose title names the workspace: that it can't be
   * undone stays in view, and what the mark does is its info tip (owner, 2026-11-13). The
   * confirmation Set institution opens says both again at the decision.
   */
  labelUndone: 'This can’t be undone.',
  labelBodyEffect: 'Agents working here can then use only models approved for that institution.',
  labelBodyLabel: 'the institution mark',
  labelEffect: (workspace: string, id: string) =>
    `Agents working in ${workspace} can then use only models approved for ${id}. This can’t be undone.`,
  /** Under the choice: what Not now leaves open, and where to finish it later. */
  labelLaterHelper: (workspace: string) =>
    `Until then, people can chat and share files in ${workspace}, but agents can’t work there. You can do this later from Get ${workspace} ready, or from Privacy… in the workspace menu.`,
  labelSet: (id: string) => `Mark as ${id}`,
  labelLater: 'Not now',
  done: 'Done',
} as const;

export const checklistCopy = {
  title: (workspace: string) => `Get ${workspace} ready`,
  /**
   * The server-account name, offered to the host before Invite (Q3-51), so the first invitation
   * names them. Offered, never applied: Use and Edit… are the answers.
   */
  name: (name: string) => `Your name: Use “${name}”?`,
  nameSet: (name: string) => `Your name: ${name}`,
  /**
   * Under the title when the daemon's name for the server differs from its address (Q4-34): the
   * host typed the address, and every surface from here on says the alias.
   */
  serverAlias: (workspace: string, address: string, label: string) =>
    `${workspace} is on ${address}, which your SSH settings call ${label}.`,
  useName: nameSuggestionCopy.use,
  editName: nameSuggestionCopy.edit,
  institution: 'Confirm the institution',
  /** `institution` as it reads (`institutionLabel`: "UCSF"), like the Mark dialog it opens (Q4-47). */
  setInstitution: (institution: string) => `Set institution to ${institution}…`,
  institutionMissing: 'Add your institution in Connection settings first.',
  connectionSettings: 'Connection settings…',
  institutionPublic: 'Not needed while the workspace allows Public.',
  team: 'Create a team',
  createTeam: 'Create team',
  invite: 'Invite people',
  invitePeople: 'Invite people…',
  /** The compact nudge a channel keeps while the host is still alone in the workspace. */
  aloneTitle: (workspace: string) => `No one else has joined ${workspace} yet.`,
  invitePeopleTo: (workspace: string) => `Invite people to ${workspace}…`,
  done: 'Done',
  hide: 'Hide',
  label: 'Setup checklist',
} as const;

export const trustCopy = {
  unknownTitle: (host: string) => `Can’t verify ${host} yet`,
  unknownBody: 'Crew only connects to servers you’ve already verified.',
  /**
   * Over an unknown key's fingerprint, whether the refusal printed it or the daemon read it
   * itself (`POST /crew/host-keys/read`, or the chat's own scan): either way this computer read
   * it, so it is never called the one the server offered.
   */
  offered: 'Fingerprint this computer read from the server',
  offeredLabel: 'server fingerprint',
  howToVerify: 'How do I verify it?',
  steps: (host: string) =>
    [
      `Get ${host}’s fingerprint from your IT team or your institution’s directory. Check jump hosts too.`,
      'Compare it using your usual SSH setup, then add the full key to your known hosts file. A fingerprint alone isn’t enough.',
      'Come back and choose Try again.',
    ] as const,
  tryAgain: 'Try again',
  changedTitle: (host: string) => `${host}’s identity changed`,
  changedBody: 'Don’t connect until your IT team confirms this change.',
  changedWhyLabel: 'the old key',
  changedWhy: 'Crew won’t connect while the old key is in your known hosts file.',
  previous: 'Fingerprint Crew knew',
  newKey: 'Fingerprint the server offered now',
  copyForIt: 'Copy details for IT',
  workspaceTitle: 'This isn’t the workspace you joined',
  workspaceBody: (host: string) =>
    `The server answered with a different workspace key. Don’t continue until ${host} confirms what changed.`,
  copyDetails: 'Copy details',
  yourHost: 'your host',
  connectionSettings: 'Connection settings…',
  copied: 'Copied',
  copyFailed: 'Copy failed',
  detailsFallbackLabel: 'details',
  /**
   * The first lines of "Copy details for IT"; OpenSSH's own words follow. `address` is the saved
   * login's server when `host` is the person's own alias for it, which IT would not know.
   */
  detailsHeader: (host: string, problem: string, address: string | null = null) => [
    `Server: ${host}`,
    ...(address ? [`Address: ${address}`] : []),
    `Problem: ${problem}`,
  ],
  changedProblem: 'The server’s host key changed since Crew last connected.',
  workspaceProblem: 'The server answered with a different workspace key than the one saved.',
} as const;

export const notSetUpCopy = {
  title: (server: string) => `Crew isn’t set up for your account on ${server}`,
  /** Setup is the way on (OW-9): it goes in the person's own account, with no administrator. */
  body: 'Biorouter can install it in your own account, in ~/.local/bin, with no administrator.',
  setUp: 'Set up Crew for my account',
  setUpHint: (server: string, user: string | null) =>
    `Biorouter signs in to ${server}${
      user ? ` as ${user}` : ''
    } with your SSH settings and installs Crew in your account. A Sign in window opens if the server asks for a password or a code.`,
  /** The older ways on, folded: a message for the host, and the manual install. */
  askHost: 'Ask your host instead',
  message: (hostFirst: string | null, username: string | null, server: string) =>
    `${hostFirst ? `Hi ${hostFirst}, Crew` : 'Crew'} isn’t set up for my account${
      username ? ` (@${username})` : ''
    } on ${server} yet. Could you or IT install biorouter-crew in ~/.local/bin for me?`,
  messageLabel: 'message to your host',
  installYourself: 'Install it yourself',
  installLabel: 'install commands',
  /** Connect again without setting anything up, for an install someone else just made. */
  tryAgain: 'Try again',
} as const;

/**
 * Automatic setup (OW-9): the plain steps of a setup job, the sentence for each refusal code the
 * daemon's setup answers (`crew_setup_*`, `crew_install_*`, `crew_host_*`), and the manual install
 * "Run it yourself" offers. `server` is already the dialog's word for the server.
 */
export const setupCopy = {
  /** The accessible name of the list of steps. */
  stepsLabel: 'Setup steps',
  stages: {
    checking: 'Checking server',
    'signing-in': 'Signing in',
    installing: 'Installing Crew in your account',
    finding: 'Looking for workspaces',
    updating: 'Updating running workspaces',
    starting: 'Starting workspace',
    connecting: 'Connecting',
    ready: 'Ready',
  },
  /** Beside "Installing Crew in your account" once done. */
  reused: (version: string) => `Crew ${version} was already installed.`,
  installed: (version: string) => `Installed Crew ${version}.`,
  /** An install that replaced a program (`setup_summary_lines` in the CLI says the same). */
  updated: (from: string, to: string) => `Updated Crew from ${from} to ${to}.`,
  replaced: (version: string) => `Replaced Crew ${version} with this computer’s copy of it.`,
  replacedProgram: (version: string) => `Replaced the Crew program with Crew ${version}.`,
  stop: 'Stop',
  /** A Sign in window the person closed before signing in ends the job. */
  signInEnded: 'Sign-in didn’t finish, so setup stopped. Try again when you’re ready to sign in.',
  /** The daemon predates automatic setup. */
  outdated:
    'Setting Crew up needs a newer Biorouter background service. Quit and reopen Biorouter, or install it yourself.',
  failed: 'Setup didn’t finish.',
  tryAgain: 'Try again',
  /** `crew_install_incompatible`: a refusal a person can answer from here. */
  replace: 'Replace the installed Crew',
  /**
   * `crew_host_storage_unsafe` (L3): the other one. The daemon's sentence names the folders and the
   * command; the button runs that command on exactly those folders, then the setup goes on.
   */
  fixStorage: 'Fix it for me',
  fixStorageHint:
    'Fix it for me takes write access for other people off exactly those folders (chmod go-w), then carries on setting up.',
  /**
   * `crew_host_name_in_use` (AO-9): the account already hosts a workspace of that name there.
   * The daemon's sentence says so; this opens it.
   */
  openExisting: 'Open it on this computer',
  /**
   * The workspaces the job found (AO-8), under its steps, in the Host and Join dialogs.
   * `server` is the dialog's word for the server.
   */
  foundLabel: (server: string) => `Your workspaces on ${server}`,
  /** The server program could not list them; the job went on. */
  workspacesNote: (note: string) => `Crew couldn’t list the workspaces on the server: ${note}`,
  /** The daemon's bounded detail of a stopped job: what the server or OpenSSH said. */
  output: 'Show details',
  outputLabel: 'What the server said',
  error: (code: string, server: string): string | null => {
    switch (code) {
      case 'crew_setup_busy':
        return 'Biorouter is already setting Crew up on two servers. Wait for one to finish, then try again.';
      case 'crew_setup_not_found':
        return 'Biorouter lost track of this setup, for example because it restarted. Try again.';
      case 'crew_setup_cancelled':
        return 'Setup stopped. Crew may be partly set up; trying again finishes it.';
      case 'crew_setup_timed_out':
        return `${server} took too long to answer, so setup stopped. Try again.`;
      case 'crew_setup_sign_in_expired':
        return 'Setup waited 10 minutes for you to sign in, then stopped. Try again when you’re ready to sign in.';
      case 'crew_setup_not_waiting_for_sign_in':
        return 'This setup isn’t waiting for you to sign in any more.';
      case 'crew_setup_artifact_changed':
        return 'Crew’s server program in this Biorouter changed during setup. Try again.';
      case 'crew_setup_server_unreadable':
        return `Biorouter couldn’t read what ${server} answered, so it changed nothing. Try again; if it happens again, install Crew yourself below.`;
      case 'crew_setup_start_failed':
        return `Crew is installed in your account, but it didn’t start the workspace on ${server}. Run the commands yourself to see what the server says.`;
      case 'crew_install_artifact_unavailable':
        return 'This Biorouter doesn’t include Crew’s server program, so it can’t install it. Update Biorouter, or ask your host or IT to install Crew.';
      case 'crew_install_unsupported_platform':
        return `Crew can’t run on ${server}: it needs Linux on an x86-64 processor.`;
      case 'crew_install_checksum_mismatch':
        return `The copy of Crew that reached ${server} didn’t match the one Biorouter sent, so it wasn’t installed. Try again, and tell IT if it happens again.`;
      case 'crew_install_checksum_tool_missing':
        return `${server} has no tool to check the program (sha256sum, shasum or openssl), so Crew wasn’t installed. Ask IT to add one.`;
      case 'crew_install_permission_denied':
        return `Your account on ${server} can’t write to ~/.local/bin, so Crew wasn’t installed.`;
      case 'crew_install_unexpected_target':
        return `~/.local/bin/biorouter-crew on ${server} isn’t a file your account owns, so Biorouter left it alone. Remove it, or ask IT, then try again.`;
      case 'crew_install_dependency_missing':
        return `Crew can’t run on ${server}: the server’s system libraries are too old or missing. Ask IT.`;
      case 'crew_install_no_space':
        return `There isn’t enough free space in your home folder on ${server} to install Crew.`;
      case 'crew_install_transfer_incomplete':
        return `The connection to ${server} ended before all of Crew arrived, so nothing was installed. Try again.`;
      case 'crew_install_busy':
        return `Another Biorouter is installing Crew in your account on ${server} right now. Wait a minute, then try again.`;
      case 'crew_install_outcome_unknown':
        return `Biorouter can’t tell whether Crew finished installing on ${server}. Try again to check.`;
      case 'crew_install_incompatible':
        return `The Crew already in your account on ${server} doesn’t work with this Biorouter. Replace it to continue; the old copy is kept beside it.`;
      case 'crew_host_storage_unsupported':
        return `Your home folder on ${server} is on network storage, where Crew can’t keep a workspace. Host from an account whose home is on a local disk.`;
      case 'crew_host_pidfd_unavailable':
        return `The Linux on ${server} is too old to host a workspace. You can still join workspaces hosted elsewhere.`;
      case 'crew_host_machine_id_unavailable':
        return `${server} has no readable machine ID (/etc/machine-id), which hosting a workspace needs. Ask IT.`;
      case 'crew_host_home_unsafe':
        return `Other people on ${server} can change your home folder, so Crew won’t host a workspace there. Run chmod go-w ~ on the server, then try again.`;
      default:
        return null;
    }
  },
  // The manual install ("Run it yourself", "Install it yourself").
  saveBroker: 'Save Crew’s server program…',
  saving: 'Saving…',
  saved: (path: string) => `Saved to ${path}.`,
  saveFailed: 'Biorouter couldn’t save the program. Try again, or choose another folder.',
  manualIntro: (server: string) =>
    `Save the program, copy it to ${server}, check it and install it in your account:`,
  manualVersion: (version: string, sha256: string) =>
    `Crew ${version} for Linux x86-64, SHA-256 ${sha256}.`,
  /** This build carries no broker (a development build without one staged). */
  artifactUnavailable:
    'This Biorouter doesn’t include Crew’s server program. Ask your host or IT to install biorouter-crew in ~/.local/bin.',
  needsDesktop: 'Saving the program needs the Biorouter desktop app.',
} as const;

export const emptyCopy = {
  connecting: (server: string) => `Connecting to ${server}…`,
  offlineTitle: (workspace: string) => `${workspace} is offline`,
  offlineBody: 'Connect to see your channels.',
  offlineAction: (workspace: string) => `Connect to ${workspace}`,
  /**
   * Under Connect after a connect of this connection failed (Q4-07): a repeat click that fails the
   * same way still visibly did something. `time` carries seconds for exactly that reason.
   */
  triedAgain: (time: string, reason: string) => `Tried again at ${time}. ${reason}.`,
  /** The failure's reason, by kind, as a clause (no final period). */
  failureReason: (kind: string, server: string) => {
    switch (kind) {
      case 'unreachable':
        return `Couldn’t reach ${server}`;
      case 'auth_required':
        return `${server} asked you to sign in`;
      case 'host_key_unknown':
      case 'host_key_changed':
      case 'workspace_identity_mismatch':
        return `Crew couldn’t verify ${server}`;
      case 'bridge_missing':
      case 'handoff_failed':
        return `Crew isn’t running for you on ${server}`;
      case 'ssh_key_refused':
        return `${server} refused this computer’s SSH key`;
      case 'broker_not_running':
        return `Crew isn’t running on ${server}`;
      default:
        return 'It didn’t connect';
    }
  },
  /**
   * Biorouter keeps connecting a workspace by itself for as long as the person wants it. Never said
   * for a sign-in or host-key failure, which waits for the person (Q4-06). For a server that cannot
   * be reached it names the VPN: this computer's own network is often fine then.
   */
  keepsTrying: 'Crew keeps trying by itself. If your institution needs a VPN, check that it is on.',
  keepsTryingAnyway: 'Crew keeps trying by itself.',
  cantReachTitle: (server: string) => `Can’t reach ${server}`,
  cantConnectTitle: (server: string) => `Can’t connect to ${server}`,
  /**
   * The server left two sign-ins unanswered while nobody was asked for anything here. It may be
   * asking on the person's phone, so Biorouter does not ask a third time by itself.
   */
  waitsForApprovalBody: (server: string) =>
    `${server} did not finish the last sign-in. It may be waiting for your approval, so Crew waits for you to connect.`,
  /**
   * An unknown or changed key, or another workspace, that Biorouter met while it connected by
   * itself. Whose key it is, a jump host's perhaps, and the fingerprints come with the person's own
   * Connect, which shows the trust screen.
   */
  unverifiedTitle: (server: string) => `Can’t verify the connection to ${server}`,
  unverifiedBody: 'An identity check failed, so Crew waits for you. Connect to see what it found.',
  /**
   * The workspace server is not running (R-7): stopped, killed, or the server restarted. The host
   * gets the line that starts it, from the manual's "After the server restarts"; a member is told
   * whom to ask. `host` names the workspace's host, or is null.
   */
  brokerStoppedTitle: (server: string) => `Crew isn’t running on ${server}`,
  brokerStoppedHost: 'Start it on the server with this line, then connect:',
  brokerStoppedMember: (host: string | null) =>
    `The workspace server isn’t running. Once ${host ?? 'your host'} starts Crew, this computer connects by itself within a few minutes, or you can connect now.`,
  /**
   * Biorouter is connecting the workspace again by itself: one state for the first tries, instead
   * of "offline" under a bar that said "Reconnecting" (RES2-N5). `time` is when it began.
   */
  redialTitle: (workspace: string) => `Reconnecting to ${workspace}`,
  redialBody: (time: string) =>
    `Crew has been reconnecting by itself since ${time}. Nothing reaches the workspace until it connects. You can connect now instead.`,
  redialAction: 'Connect now',
  /** When this computer cannot tell whether its person hosts the workspace. */
  brokerStoppedUnknown: (workspace: string) =>
    `If you host ${workspace}, start it on the server with this line, then connect. Otherwise, ask your host to start Crew.`,
  brokerStartLabel: 'start command',
  /**
   * Under the line: its last part is the workspace's folder, named by the workspace's first name,
   * which a rename does not change.
   */
  brokerStartFolder: 'The last part is the workspace’s folder in ~/.local/share/biorouter-crew.',
  /**
   * The server refused this computer's key (F5): not a password matter, a login one. Titled for
   * that and naming the server, as the connection bar does (SC2-N9): under "chen-lab is offline",
   * "It refused this computer's SSH key" said neither what failed nor what "it" was.
   */
  /**
   * The host deleted the workspace (OW-5, L6), said from the saved record so it still holds once
   * the deleted workspace's server has exited: no Connect, and no start line for a server that is
   * gone on purpose. The title is the connection bar's own sentence (`workspaceDeleted`).
   */
  deletedBody:
    'There’s nothing left on the server to connect to. Remove it from this computer to take it off your list.',
  keyRefusedTitle: (server: string) => `Can’t sign in to ${server}`,
  keyRefusedBody: (server: string, user: string | null) =>
    `${server} refused this computer’s SSH key${user ? ` for ${user}` : ''}. Check Your server login in Connection settings.`,
  connectionSettings: 'Connection settings…',
  signInTitle: (host: string) => `Sign in to ${host}`,
  signInBody: 'The server needs your password or a verification code.',
  /** Where Crew does not know that: the terminal and the manual say the same sentence. */
  refusedEarlierBody: 'The server refused a sign-in earlier, so Crew waits for you.',
  signInAction: 'Sign in',
  memberTitle: (workspace: string) => `You’re in ${workspace}`,
  memberBody: (host: string) => `Ask ${host} to add you to a team.`,
  memberAction: 'Create a team',
  invitedTitle: (team: string) => `You’re invited to ${team}`,
  invitedBody: (person: string) => `${person} invited you.`,
  invitedBodyUnknown: 'You have an invitation to this team.',
  invitedAction: (team: string) => `Join ${team}`,
  aTeam: 'a team',
  yourHost: 'your host',
  noChannelTitle: (team: string) => `No open channels in ${team}`,
  noChannelBody: 'Create one to start talking.',
  noChannelAction: 'Create channel',
} as const;
