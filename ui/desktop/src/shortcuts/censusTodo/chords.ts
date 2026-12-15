/**
 * Files that still spell or answer a chord themselves, by what `census.test.ts` found in them.
 *
 * Remove a file's line in the commit that moves it to `registry.ts`, `match.ts` and `format.ts`.
 * The census fails on a line whose file is clean. If two branches meet here, keep both removals.
 * When the lists are empty this folder goes.
 */
export const CHORDS_TODO = {
  /** A `keydown` listener that does not ask `match.ts`. */
  listener: [
    'App.tsx',
    'components/BioRouterSidebar/RecentChats.tsx',
    'components/ProgressiveMessageList.tsx',
    'components/artifacts/ArtifactViewer.tsx',
    'components/knowledge/KnowledgeView.tsx',
    'components/ui/sidebar.tsx',
    'contexts/ChatGroupsContext.tsx',
  ],
  /** An `aria-keyshortcuts` that does not come from `format.ts`. */
  aria: [
    'components/BioRouterSidebar/ShellRail.tsx',
    'components/Layout/TitlebarControls.tsx',
    'components/artifacts/panel/PanelHeaderButton.tsx',
    'components/artifacts/panel/PanelTabStrip.tsx',
  ],
  /** A chord written out in a string. */
  text: [
    'components/BioRouterSidebar/ShellRail.tsx',
    'components/BioRouterSidebar/copy.ts',
    'components/Layout/TitlebarControls.tsx',
    'components/artifacts/panel/PanelHeaderButton.tsx',
    'components/artifacts/panel/PanelTabStrip.tsx',
    'main.ts',
    'utils/nativeContextMenu.ts',
  ],
  /** A key handler that reads `window.electron.platform`. */
  platform: [
    'App.tsx',
    'components/BioRouterSidebar/RecentChats.tsx',
    'components/ProgressiveMessageList.tsx',
  ],
  /** An `accelerator` or a `globalShortcut.register` given a string. */
  accelerator: ['main.ts', 'utils/nativeContextMenu.ts'],
} as const;
