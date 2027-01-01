/**
 * The chat composer's strings: the card, its `+` menu, Send and Stop, the
 * attachments row, the banners, the queue and the mention menu.
 *
 * One place, so the tests import what the interface says instead of restating
 * it (Crew's `copy.ts` pattern). Sentence case, the noun is "chat", the
 * ellipsis is "…", and nothing here is punctuated with a dash.
 */

export const COMPOSER_COPY = {
  /** Home, a new tab and an empty chat. `Hub.startFailure.test.tsx` reads it. */
  placeholderEmpty: 'Ask Biorouter anything…',
  /** A chat that already has messages. */
  placeholderFollowUp: 'Ask a follow-up',
  /** While a question is open: the field is the answer that is not in the list. */
  placeholderAnswer: 'Or type your answer',
  /** The field's accessible name; the placeholder changes with the chat, the name does not. */
  inputLabel: 'Message',

  send: {
    label: 'Send message',
    tooltip: 'Send',
    waitingForImages: 'Waiting for images to save…',
    processingFiles: 'Processing dropped files…',
    restarting: 'Restarting chat…',
    starting: 'Starting chat…',
    loading: 'Loading chat…',
    /** The steer chord, named only while a turn is running. */
    steerHint: (chord: string) => `${chord} adds it to the running turn`,
  },

  stop: {
    label: 'Stop response',
    labelAcknowledged: 'Stopping response',
    tooltip: 'Stop',
    tooltipAcknowledged: 'Stopping…',
  },

  plus: {
    /** The `+` button's name and tooltip: one line, the counts on a second. */
    label: 'Add files and tools',
    /** The first segment of the `+` popover: attach, mention, commands. */
    addSegment: 'Add',
    /** The add list's accessible name. */
    addListLabel: 'Add to message',
    /** The popover's segmented control. */
    segmentsLabel: 'Add or switch tools',
    attachFile: 'Attach files…',
    quoteFile: 'Quote from a file…',
    mention: 'Mention',
    mentionHint: '@',
    commands: 'Commands',
    commandsHint: '/',
    decisionMonitors: 'Decision models and monitors…',
  },

  attachments: {
    saving: 'Saving image…',
    removeImage: 'Remove image',
    removeFile: 'Remove file',
    retryLabel: 'Retry saving image',
    imageAlt: (name: string) => `Attached image ${name}`,
    pastedImageAlt: 'Pasted image',
  },

  vision: {
    banner: "This model can't read images",
    help: 'Switch to a model that reads images, or remove the images to send.',
    action: 'Switch model',
  },

  queue: {
    header: 'Queued',
    paused: 'Paused',
    expand: (count: number) => `${count} message${count === 1 ? '' : 's'} queued. Expand queue.`,
    collapse: 'Collapse queue',
    clear: 'Clear queue',
    addNowLabel: 'Add this message to the current turn',
    addNowTooltip: 'Add to the running turn without stopping',
    stopAndSendLabel: 'Stop the current turn and send this message as a new turn',
    stopAndSendTooltip: 'Stop the running turn, then send this',
    remove: 'Remove from queue',
    edit: 'Edit',
    save: 'Save',
    cancel: 'Cancel',
    cannotSendWhileEditing: 'Finish editing first',
    dragToReorder: 'Drag to reorder',
    attachments: (count: number) => `${count} attachment${count === 1 ? '' : 's'}`,
    fallbackLabel: 'Queued message',
  },

  mention: {
    /** The menu's accessible names: `@` lists mentions, `/` lists commands. */
    mentionsLabel: 'Mentions',
    commandsLabel: 'Commands',
    searching: 'Searching…',
    noMatch: (query: string) => `Nothing matches "${query}"`,
    /** An `@` with nothing typed after it, in a folder with nothing to list. */
    emptyFolder: 'No files in this folder',
  },

  /**
   * The one-line descriptions of the commands the client adds to the `/` list.
   * A menu description says what the command does, with no period and no
   * instruction to press a key.
   */
  commands: {
    knowledge: 'Use the Knowledge capability',
    crew: 'Connect this chat to a Crew channel',
    /** `/crew` in a chat with no session yet: Enter can only say to send a message first. */
    crewBeforeFirstMessage: 'Connect this chat to a Crew channel after your first message',
    /** The Crew capability's `/ext:` row, when a query reaches it without the `/crew` command. */
    crewExtension: 'Crew tools (advanced)',
    diverge: 'Continue in a new chat with the full history',
  },

  /**
   * The slash commands drawn as a chip (`utils/composerCommand.ts` keys its
   * registry on these): what the chip reads as, what it says on hover, and the
   * textarea's placeholder while the chip is there and the prose is empty.
   */
  chipCommands: {
    bug: {
      label: 'Report a bug',
      title: '/bug: Biorouter investigates this chat and drafts an issue for you to approve',
      placeholder: 'Describe what went wrong (optional)',
    },
    multiplex: {
      label: 'Multiplex',
      title: '/multiplex: Biorouter splits the task among subagents that work in stages',
      placeholder: 'Describe the task',
    },
  },
  /** A command chip's words for a screen reader, before its label. */
  chipCommandSpoken: (token: string) => `Command ${token}: `,
  /** A command chip's remove control. Removing it keeps the prose. */
  removeChipCommand: (token: string) => `Remove command ${token}`,

  /** Why a pasted or dropped image did not attach; each sits behind the chip's help. */
  imageErrors: {
    undecodable: 'Image preview could not be decoded.',
    unreadable: 'Failed to read image file.',
    saveFailed: 'Failed to save image via Electron.',
  },

  /** The button above the card when the last answer stopped or ended without words. It sends its name. */
  continueAnswer: 'Continue',
  /** Beside a question whose answer did not reach the agent, before the reason. It is still there. */
  answerNotSent: 'Biorouter did not get the answer.',
  /** The same, when the background service restarted while the question waited. */
  answerNotSentRestarted:
    'Biorouter did not get the answer because its background service restarted.',
  /** The same, when the background service could not be reached at all. */
  answerNotSentUnreachable:
    'Biorouter did not get the answer because it could not reach its background service.',

  /** Warnings the composer raises when something is kept or refused. */
  toasts: {
    /** An answer that came after the wait had ended. Its words are in the composer. */
    agentWentOn: { title: 'The agent went on', message: 'Send this as a message.' },
    queued: {
      title: 'Message still queued',
      busy: 'Biorouter could not send it while the chat was busy. It is still in the queue, ready to send.',
      notStopped:
        'Biorouter could not confirm that the current turn stopped. Your message is still in the queue.',
    },
    region: {
      title: 'Region not attached',
      tooMany: (max: number) => `A message can contain at most ${max} images.`,
      unreadable: 'The selected region could not be read.',
    },
    crewDraftKept: {
      title: 'Draft kept',
      message:
        'Remove the attached files, images, and reference chips before using /crew, or open Crew from the sidebar. Nothing was sent.',
    },
    crewStartFirst: {
      title: 'Start the chat first',
      message:
        'Send this chat a message, then type /crew to connect it to a Crew channel. To just open Crew, use the sidebar.',
    },
    divergeStartFirst: {
      title: 'Start the chat first',
      message: '/diverge continues a chat in a new one. Send a message before using it.',
    },
  },
} as const;
