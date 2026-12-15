/**
 * Files in `ACTION_MENUS` whose items do not name their `action` yet, so they show no letter.
 *
 * Remove a file's line in the commit that gives every one of its items an action. If two branches
 * meet here, keep both removals. When the list is empty this folder goes, and `action` becomes
 * required in `RowActionItem`.
 */
export const MENUS_TODO: readonly string[] = [
  'components/BioRouterSidebar/RecentChats.tsx',
  'components/artifacts/ArtifactViewer.tsx',
  'components/artifacts/WebPagePreview.tsx',
  'components/artifacts/panel/PanelTabStrip.tsx',
];
