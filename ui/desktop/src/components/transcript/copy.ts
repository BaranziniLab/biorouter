/**
 * The chat transcript's strings: messages, their actions, markdown code blocks
 * and tables, the activity line, turn errors and the subagent line.
 *
 * Tests import these rather than retyping them (Crew's `copy.ts` pattern). Copy
 * rules (implementation spec, section 1): sentence case, "chat" never
 * "conversation", "Biorouter", the "…" ellipsis, no dashes as punctuation, and
 * no trailing period on a label. Help text that moved into an InfoTip is at most
 * two full sentences.
 */
export const transcriptCopy = {
  /** Message actions: the floating cluster on a message (Crew's row actions). */
  message: {
    edit: 'Edit',
    /** An Edit button's accessible name: the action and the start of the message. */
    editNamed: (text: string) =>
      `Edit message: ${text.length > 50 ? `${text.substring(0, 50)}…` : text}`,
    copy: 'Copy',
    /**
     * The message Copy's name at rest. A code block in the same answer has its
     * own "Copy", so the message's says what it copies; its tooltip says "Copy".
     */
    copyMessage: 'Copy message',
    copied: 'Copied',
    copyFailed: 'Copy failed',
    copyFailedHelp:
      'Biorouter could not write to the clipboard. Select the message and copy it with your keyboard.',
    more: 'More actions',
    divergeFromHere: 'Diverge from here',
    diverging: 'Diverging…',
    /** The time label, with the edit folded into it. */
    edited: (time: string) => (time ? `Edited · ${time}` : 'Edited'),
    showMore: 'Show more',
    showLess: 'Show less',
    sendAgain: 'Send again',
    sendAgainLabel: 'Send this message again',
  },

  /** The chat title pill, where no tab strip shows the title. */
  title: {
    actions: 'Chat title actions',
    rename: 'Rename',
    renameField: 'Chat title',
    diverge: 'Diverge',
    diverging: 'Diverging…',
  },

  /** Editing a sent message: one composer-recipe card inside the column. */
  edit: {
    textbox: 'Edit message content',
    placeholder: 'Edit message…',
    cancel: 'Cancel',
    cancelLabel: 'Cancel editing',
    save: 'Save',
    saveHelp: 'Updates this message and continues the chat from here.',
    saveAsNew: 'Save as new chat',
    saveAsNewHelp: 'Starts a new chat from the edited message. This chat stays as it is.',
    empty: 'Message cannot be empty',
  },

  /** A steer the turn ended without reading (D4), as a state word plus help. */
  steer: {
    notDelivered: 'Not delivered',
    notDeliveredHelp: 'Delivery is unconfirmed. Check the chat before sending it again.',
    notAnswered: 'Not answered',
    notAnsweredHelp: 'The turn ended before the agent read this message.',
  },

  /** Fenced code blocks, tables and task lists in markdown. */
  code: {
    /** The language label when a fence names none. */
    plain: 'text',
    copy: 'Copy',
    copyTip: 'Copy code',
    copied: 'Copied',
    copyFailed: 'Copy failed',
    copyFailedTip: 'Could not copy. Select the code and copy it with your keyboard.',
    run: 'Run',
    runTip: 'Run in the terminal below',
    sent: 'Sent',
    sentTip: 'Sent to the terminal below',
    terminalClosed: 'Terminal closed',
    terminalClosedTip: 'The terminal below has exited, so nothing was sent.',
    region: 'Scrollable code',
    tableRegion: 'Scrollable table',
    previewInPanel: (title: string) => `Preview ${title} in the side panel`,
    imageUnavailable: 'Image unavailable',
    imageUnavailableNamed: (alt: string) => `Image unavailable: ${alt}`,
    loadingImage: 'Loading image',
    loadingImageNamed: (alt: string) => `Loading image: ${alt}`,
    /**
     * A remote image waiting for a click (OP-P0-09). The host is the one thing
     * shown, because it is the one thing the address cannot fake; the full
     * address is in the tooltip.
     */
    loadImageFrom: (host: string) => `Load image from ${host}`,
    /** The button's name when the markdown gives the image alt text. */
    loadImageFromNamed: (host: string, alt: string) => `Load image from ${host}: ${alt}`,
    /** A remote image inside a link: the link is what a click opens. */
    imageFrom: (host: string) => `Image from ${host}`,
    imageFromNamed: (host: string, alt: string) => `${alt} · image from ${host}`,
    /** A markdown task list item's spoken state (`- [x]`, `- [ ]`). */
    taskDone: 'Done',
    taskOpen: 'Not done',
  },

  /** Inline images in messages. */
  image: {
    loading: 'Loading…',
    expand: 'Expand image',
    collapse: 'Collapse image',
    invalidPath: (path: string) => `Invalid image path: ${path}`,
    unavailable: (label: string) => `Unable to load image: ${label}`,
  },

  /** The trailing activity line and the loading line. */
  activity: {
    thinking: 'Thinking',
    thought: 'Thought',
    compacting: 'Compacting the chat',
    waitingForAnswer: 'Waiting for your answer',
    runningOne: 'Running the tool',
    settingWatch: 'Setting a watch on the job',
    runningMany: (count: number) => `Running ${count} tools`,
    steering: 'Steering the current turn',
    steeringAfter: (tool: string) => `Your message will be added when ${tool} finishes`,
    loadingMessages: 'Loading messages…',
    loadingChat: 'Loading chat…',
    working: 'Working…',
    waiting: 'Waiting…',
    compactingShort: 'Compacting…',
    restarting: 'Restarting…',
    thinkingShort: 'Thinking…',
  },

  /** Turn errors and the stopped line. */
  turn: {
    retry: 'Retry',
    details: 'Details',
  },

  /** The subagent line at the top of a delegated subagent's chat. */
  subagent: {
    of: 'Subagent of',
    /** The parent link's words when the parent's row holds no name or cannot be read. */
    parentFallback: 'another chat',
    stop: 'Stop',
    stopLabel: 'Stop subagent',
  },

  /**
   * The row a delegated subagent's result draws in its parent's chat: how it
   * ended, then its title ("Subagent finished: Read every trial report").
   */
  subagentResult: {
    outcome: {
      completed: 'Subagent finished',
      blocked: 'Subagent stopped to ask',
      incomplete: 'Subagent stopped early',
      error: 'Subagent failed',
    },
    /** A result that could not be read still ended. */
    ended: 'Subagent finished',
    /** The one row of a run of finished subagents. */
    finishedMany: (count: number) => `${count} subagents finished`,
    label: (outcome: string, title: string | null) => (title ? `${outcome}: ${title}` : outcome),
    summary: 'Summary',
    shortened: "Shortened here. The whole answer is in the subagent's chat.",
    error: 'Error',
    question: 'Question',
    files: 'Files changed',
    monitor: 'Stopped by a monitor',
    monitorLine: (name: string, question: string) =>
      name && question ? `${name}: ${question}` : name || question,
    decisions: 'Decision models',
    tokens: 'Tokens',
    tokenLine: (total: string, input: string, output: string) =>
      `${total} in all, ${input} in, ${output} out`,
    intervened: "You wrote in this subagent's chat while it ran.",
    result: 'Result',
  },

  /** A workflow chat's starter prompts. */
  workflow: {
    label: 'Workflow',
  },
} as const;
