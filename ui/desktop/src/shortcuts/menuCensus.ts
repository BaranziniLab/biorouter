import type { MenuAction } from './menuKeys';

/**
 * Every menu in the app, so none is forgotten and no two items of one menu share a letter.
 *
 * `census.test.ts` walks `src` and fails on a file that uses a menu and is in none of the three
 * lists below. `menuKeys.test.ts` reads `ACTION_MENUS` and fails on two items with one letter.
 *
 * To add a menu: add it here with the actions it can show, all of them at once. To add an item:
 * use an action that has a letter already, or add one to `menuKeys.ts` with a letter no item of
 * the same menu has.
 *
 * Paths are relative to `src`.
 */

export interface ActionMenu {
  /** What a person would call it. */
  menu: string;
  /** Where its items are written. */
  files: readonly string[];
  /** Every action it can show. An item with no key (`action={null}`) is not here. */
  actions: readonly MenuAction[];
}

export const ACTION_MENUS: readonly ActionMenu[] = [
  // Chats
  {
    menu: 'Chat row, in the column and in History',
    files: [
      'components/chats/ChatRowContextMenu.tsx',
      'components/sessions/SessionListView.tsx',
      'components/BioRouterSidebar/RecentChats.tsx',
    ],
    actions: [
      'rename',
      'open-tab',
      'open-window',
      'diverge',
      'export',
      'copy-id',
      'publicity',
      'delete',
    ],
  },
  {
    menu: 'Chat tab',
    files: ['components/chats/ChatRowContextMenu.tsx'],
    actions: [
      'rename',
      'open-window',
      'diverge',
      'export',
      'copy-id',
      'publicity',
      'close-tab',
      'close-others',
      'delete',
    ],
  },
  {
    menu: 'Chat name in the page header',
    files: ['components/SessionNamePill.tsx'],
    actions: ['rename', 'diverge'],
  },
  { menu: 'Message', files: ['components/MessageDivergeLink.tsx'], actions: ['diverge'] },
  {
    menu: 'Figure in an answer',
    files: ['components/artifacts/ArtifactActions.tsx'],
    actions: ['ask', 'copy', 'open', 'details', 'save'],
  },
  {
    menu: 'Folder header in the column',
    files: ['components/BioRouterSidebar/RecentChats.tsx'],
    actions: ['copy-path'],
  },
  {
    menu: 'Selected text',
    files: [
      'components/TranscriptSelectionMenu.tsx',
      'components/QuotedTextSelection.tsx',
      'a2ui/viewInteraction.tsx',
    ],
    actions: ['ask', 'copy', 'add-to-dictionary'],
  },
  {
    menu: 'Add list of the composer',
    files: ['components/composer/ComposerPlusMenu.tsx'],
    actions: ['attach', 'quote-file', 'mention', 'commands', 'monitors'],
  },

  // Workflows, skills, extensions, applications
  {
    menu: 'Workflow row',
    files: ['components/workflows/WorkflowsView.tsx', 'components/library/LibraryRow.tsx'],
    actions: [
      'run',
      'open-window',
      'edit',
      'slash-command',
      'schedule',
      'copy-link',
      'copy',
      'export',
      'details',
      'delete',
    ],
  },
  {
    menu: 'Workflows, Add',
    files: ['components/workflows/WorkflowsView.tsx', 'components/library/LibraryPage.tsx'],
    actions: ['new', 'import', 'browse'],
  },
  {
    menu: 'Workflows, More',
    files: ['components/library/LibraryPage.tsx'],
    actions: ['refresh'],
  },
  {
    menu: 'Skill row',
    files: [
      'components/skills/SkillsView.tsx',
      'components/skills/SkillItem.tsx',
      'components/skills/SkillUpdateControls.tsx',
      'components/library/LibraryRow.tsx',
      'components/library/LibraryCard.tsx',
    ],
    actions: [
      'toggle',
      'update',
      'open',
      'copy',
      'check-updates',
      'auto-updates',
      'delete-saved',
      'replace',
      'provenance',
      'details',
      'delete',
    ],
  },
  {
    menu: 'Skills, Add',
    files: ['components/skills/SkillsView.tsx', 'components/library/LibraryPage.tsx'],
    actions: ['browse', 'install-source', 'new', 'install-many'],
  },
  {
    menu: 'Skills, More',
    files: ['components/skills/SkillsView.tsx', 'components/library/LibraryPage.tsx'],
    actions: ['check-updates', 'history', 'refresh-marketplace'],
  },
  {
    menu: 'Extension row',
    files: [
      'components/settings/extensions/subcomponents/ExtensionItem.tsx',
      'components/extensions/extensionLibrary.tsx',
      'components/library/LibraryRow.tsx',
    ],
    actions: ['toggle', 'update', 'configure', 'open', 'details', 'delete'],
  },
  {
    menu: 'Extensions, Add',
    files: [
      'components/extensions/AddExtensionMenu.tsx',
      'components/extensions/ExtensionsView.tsx',
      'components/library/LibraryPage.tsx',
    ],
    actions: ['browse', 'install-source', 'new'],
  },
  {
    menu: 'Extensions, More',
    files: ['components/extensions/ExtensionsView.tsx', 'components/library/LibraryPage.tsx'],
    actions: ['check-updates', 'refresh-marketplace'],
  },
  {
    menu: 'Application',
    files: ['components/applications/ApplicationsView.tsx'],
    actions: ['open', 'export', 'delete'],
  },
  {
    menu: 'Schedule',
    files: ['components/schedule/SchedulesView.tsx', 'components/schedule/ScheduleDetailView.tsx'],
    actions: ['details', 'edit', 'run', 'delete'],
  },

  // Models
  {
    menu: 'Provider row',
    files: ['components/settings/providers/ProviderCatalog.tsx'],
    actions: ['add-account', 'rename', 'sign-in-out', 'delete'],
  },
  {
    menu: 'Local model',
    files: ['components/settings/models/LocalModelInventory.tsx'],
    actions: ['details', 'download-again', 'warm-up', 'delete'],
  },
  {
    menu: 'Speech model',
    files: ['components/settings/models/SpeechModelSection.tsx'],
    actions: ['use', 'update', 'delete'],
  },
  {
    menu: 'Decision model',
    files: ['components/models/DecisionModelsSection.tsx'],
    actions: ['download-again', 'delete'],
  },
  {
    menu: 'Models, More',
    files: ['components/models/ModelsView.tsx'],
    actions: ['add-provider', 'open'],
  },
  {
    menu: 'Model menu of the message box',
    files: ['components/settings/models/bottom_bar/ModelsBottomBar.tsx'],
    actions: ['change-model'],
  },

  // The side panel
  {
    menu: 'Side panel, website',
    files: ['components/artifacts/panel/PanelBar.tsx', 'components/artifacts/web/useWebPage.tsx'],
    actions: [
      'open',
      'copy-link',
      'find',
      'bookmark',
      'bookmarks',
      'downloads',
      'import',
      'select-area',
      'hide-from-agent',
    ],
  },
  {
    menu: 'Side panel, file or folder',
    files: [
      'components/artifacts/panel/PanelBar.tsx',
      'components/artifacts/viewers/viewerBar.tsx',
      'components/artifacts/viewers/ImageFile.tsx',
    ],
    actions: ['open', 'reveal', 'copy-path', 'copy', 'ask', 'select-area', 'hide-from-agent'],
  },
  {
    menu: 'Side panel, application',
    files: ['components/artifacts/panel/PanelBar.tsx', 'components/artifacts/web/useWebPage.tsx'],
    actions: ['open', 'dictate', 'private-terms', 'select-area', 'hide-from-agent'],
  },
  {
    menu: 'Side panel, artifact',
    files: ['components/artifacts/panel/PanelBar.tsx'],
    actions: ['open', 'copy', 'select-area', 'hide-from-agent'],
  },
  {
    menu: 'Side panel, decision history',
    files: ['components/decisions/DecisionHistory.tsx', 'components/artifacts/panel/PanelBar.tsx'],
    actions: ['refresh', 'select-area', 'hide-from-agent'],
  },
  {
    menu: 'Side panel tab, right-click',
    files: ['components/artifacts/panel/PanelTabStrip.tsx'],
    actions: ['hide-from-agent', 'close-tab'],
  },
  {
    menu: 'Selected area or picture, right-click',
    files: [
      'components/artifacts/panel/useAreaSelection.tsx',
      'components/artifacts/viewers/ImageFile.tsx',
    ],
    actions: ['ask', 'copy'],
  },
  {
    menu: 'Microphone, right-click',
    files: ['components/dictation/CrewDictationButton.tsx'],
    actions: ['private-terms'],
  },

  // Knowledge and the dictionary
  {
    menu: 'Knowledge base',
    files: [
      'components/knowledge/KnowledgeView.tsx',
      'components/knowledge/KBSelector/KBManagerDialog.tsx',
    ],
    actions: ['export', 'history', 'open', 'rename', 'copy-id', 'delete'],
  },
  {
    menu: 'Knowledge change log',
    files: ['components/knowledge/changelog/ChangeLogDrawer.tsx'],
    actions: ['restore'],
  },
  {
    menu: 'Knowledge tier',
    files: ['components/knowledge/KbTierControl.tsx'],
    actions: ['publicity'],
  },
  {
    menu: 'Dictionary row',
    files: ['components/dictionary/DictionaryRow.tsx'],
    actions: ['edit', 'copy', 'open', 'publicity', 'delete'],
  },
  {
    menu: 'Dictionary, Add',
    files: ['components/dictionary/DictionaryView.tsx'],
    actions: ['new', 'paste', 'import'],
  },
  {
    menu: 'Dictionary, More',
    files: ['components/dictionary/DictionaryView.tsx'],
    actions: ['delete'],
  },
  {
    menu: 'Dictation history row',
    files: ['components/dictionary/history/HistoryRow.tsx'],
    actions: ['copy', 'add-to-dictionary', 'open', 'publicity', 'delete'],
  },
  {
    menu: 'Dictation history, More',
    files: ['components/dictionary/DictionaryView.tsx'],
    actions: ['delete'],
  },

  // Decision monitors
  {
    menu: 'Monitor',
    files: ['components/decisions/MonitorsDialog.tsx'],
    actions: ['edit', 'delete'],
  },
  {
    menu: 'Phase gate',
    files: ['components/decisions/PhaseGateDialog.tsx'],
    actions: ['try-again', 'edit', 'history', 'delete'],
  },

  // Crew
  {
    menu: 'Crew channel header',
    files: ['components/crew/channel/ChannelMenu.tsx', 'components/crew/timeline/TimelineCopy.tsx'],
    actions: [
      'details',
      'members',
      'files',
      'agent-access',
      'add-people',
      'mark-read',
      'refresh',
      'copy',
      'rename',
      'transfer',
      'archive',
      'delete',
      'support',
    ],
  },
  {
    menu: 'Crew channel row',
    files: ['components/crew/sidebar/ChannelRow.tsx'],
    actions: ['mark-read', 'copy', 'copy-id'],
  },
  {
    menu: 'Crew team',
    files: ['components/crew/sidebar/TeamSection.tsx'],
    actions: ['members', 'new', 'add-people', 'rename', 'browse', 'delete', 'support'],
  },
  {
    menu: 'Crew workspace',
    files: ['components/crew/sidebar/WorkspaceMenu.tsx'],
    actions: [
      'ws-settings',
      'add-people',
      'members',
      'privacy',
      'agent-access',
      'new',
      'browse',
      'reconnect',
      'sign-in-out',
      'disconnect',
      'connection',
      'add-workspace',
      'copy',
    ],
  },
  {
    menu: 'Crew workspace, Add a workspace',
    files: ['components/crew/sidebar/WorkspaceMenu.tsx'],
    actions: ['join', 'open', 'host'],
  },
  {
    menu: 'Crew, you',
    files: ['components/crew/sidebar/YouMenu.tsx'],
    actions: ['edit', 'keys', 'copy'],
  },
  {
    menu: 'Crew member',
    files: ['components/crew/pane/MembersTab.tsx'],
    actions: ['copy', 'transfer', 'delete', 'support'],
  },
  {
    menu: 'Crew member, in Workspace settings',
    files: ['components/crew/dialogs/WorkspaceSettingsDialog.tsx'],
    actions: ['copy', 'delete', 'support'],
  },
  {
    menu: 'Crew file',
    files: [
      'components/crew/files/AttachmentCard.tsx',
      'components/crew/files/TransferRow.tsx',
      'components/crew/timeline/TimelineCopy.tsx',
    ],
    actions: ['save', 'pause-resume', 'delete', 'support'],
  },
  {
    menu: 'Crew message',
    files: ['components/crew/timeline/MessageRow.tsx', 'components/crew/timeline/TimelineCopy.tsx'],
    actions: ['copy', 'support'],
  },
  {
    menu: 'Crew task',
    files: [
      'components/crew/timeline/TaskStatusRow.tsx',
      'components/crew/timeline/TimelineCopy.tsx',
    ],
    actions: ['show-in-place', 'copy', 'support'],
  },
  {
    menu: 'Crew, Copy for support',
    files: [
      'components/crew/channel/ChannelMenu.tsx',
      'components/crew/sidebar/TeamSection.tsx',
      'components/crew/pane/MembersTab.tsx',
      'components/crew/dialogs/WorkspaceSettingsDialog.tsx',
      'components/crew/files/AttachmentCard.tsx',
      'components/crew/timeline/MessageRow.tsx',
      'components/crew/timeline/TaskStatusRow.tsx',
    ],
    actions: ['copy-id', 'copy'],
  },
  {
    menu: 'Crew message box, attach',
    files: ['components/crew/composer/AttachMenu.tsx'],
    actions: ['upload', 'share-path'],
  },
];

/** Menus and lists whose items are data, so typing finds one and there are no letters. The value
 * says what the list holds. */
export const VALUE_LISTS: Readonly<Record<string, string>> = {
  'components/BioRouterSidebar/ShellRail.tsx': 'pages, in a short window',
  'components/BioRouterSidebar/SidebarViewMenu.tsx': 'how the chats are grouped and sorted',
  'components/artifacts/DocumentPreview.tsx': 'the sheets of a workbook',
  'components/artifacts/panel/PanelTabStrip.tsx': 'the tabs that do not fit',
  'components/bottom_menu/BottomMenuReasoningEffort.tsx': 'levels of effort',
  'components/chatGroups/ChatTabStrip.tsx': 'the tabs that do not fit',
  'components/crew/access/AgentsSection.tsx': 'agents to choose from',
  'components/crew/sidebar/AttentionSections.tsx': 'the teams a channel can join',
  'components/decisions/DecisionHistory.tsx': 'filters',
  'components/knowledge/graph/GraphFacetStrip.tsx': 'filters',
  'components/settings/SettingSelect.tsx': 'the values of a setting',
};

/** Files that draw a menu or hand one on, and name no item of their own. */
export const MENU_PLUMBING: readonly string[] = [
  'components/Layout/PageHeader.tsx',
  'components/artifacts/panel/panelControls.tsx',
  'components/chatGroups/ChatTabButton.tsx',
  'components/crew/files/FilesTab.tsx',
  'components/crew/files/GlyphButton.tsx',
  'components/crew/sidebar/WorkspaceSwitcher.tsx',
  'components/crew/sidebar/YouRow.tsx',
  'components/library/types.ts',
  'components/settings/memory/MemorySection.tsx',
  'components/settings/providers/subcomponents/ProviderCard.tsx',
  'components/settings/providers/subcomponents/ProviderRowMenu.tsx',
  'components/ui/context-menu.tsx',
  'components/ui/dropdown-menu.tsx',
  'components/ui/row-actions.tsx',
];
