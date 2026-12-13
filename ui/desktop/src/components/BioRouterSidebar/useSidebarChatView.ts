import { useCallback, useEffect, useMemo, useState } from 'react';

import { noteWindowSettingChanged } from '../../settings/windowSettingChanged';

import {
  parseCollapsedFolders,
  parseSidebarChatView,
  readCollapsedFolders,
  readSidebarChatView,
  SIDEBAR_CHAT_VIEW_STORAGE_KEY,
  SIDEBAR_COLLAPSED_FOLDERS_STORAGE_KEY,
  writeCollapsedFolders,
  writeSidebarChatView,
  type SidebarChatView,
} from './sidebarChatView';

/**
 * Every mounted view of this window, so a write here (a person's choice in one list, or a chat's
 * change applied by `settings/appliers.ts`) moves them all. The `storage` event below carries a
 * write to the other windows, and fires only in the windows that did not write.
 */
const viewListeners = new Set<(view: SidebarChatView) => void>();

/** Store the view and show it in every list of this window. */
export function setSidebarChatView(next: SidebarChatView): void {
  writeSidebarChatView(next);
  for (const listener of viewListeners) listener(next);
  noteWindowSettingChanged();
}

/**
 * The person's sidebar view (Group by, Sort by), remembered per viewer and kept
 * in step across windows: a change in one window arrives in the others through
 * the `storage` event, which fires only in the windows that did not write.
 */
export function useSidebarChatView(): [SidebarChatView, (view: SidebarChatView) => void] {
  const [view, setViewState] = useState<SidebarChatView>(() => readSidebarChatView());

  useEffect(() => {
    viewListeners.add(setViewState);
    return () => {
      viewListeners.delete(setViewState);
    };
  }, []);

  useEffect(() => {
    const onStorage = (event: StorageEvent) => {
      if (event.key !== SIDEBAR_CHAT_VIEW_STORAGE_KEY && event.key !== null) return;
      setViewState(
        event.key === null ? readSidebarChatView() : parseSidebarChatView(event.newValue)
      );
    };
    window.addEventListener('storage', onStorage);
    return () => window.removeEventListener('storage', onStorage);
  }, []);

  const setView = useCallback((next: SidebarChatView) => {
    setViewState(next);
    setSidebarChatView(next);
  }, []);

  return [view, setView];
}

/**
 * The folder groups the person collapsed, remembered the same way. The third
 * member sets a folder's stored state outright: the list decides what a click
 * means from what is DRAWN (a folder that holds the current chat is drawn open
 * whatever is stored), so a toggle of the stored value alone would be a click
 * that changes nothing on screen.
 */
export function useCollapsedFolders(): [
  ReadonlySet<string>,
  (folder: string) => void,
  (folder: string, collapsed: boolean) => void,
] {
  const [folders, setFolders] = useState<string[]>(() => readCollapsedFolders());

  useEffect(() => {
    const onStorage = (event: StorageEvent) => {
      if (event.key !== SIDEBAR_COLLAPSED_FOLDERS_STORAGE_KEY && event.key !== null) return;
      setFolders(
        event.key === null ? readCollapsedFolders() : parseCollapsedFolders(event.newValue)
      );
    };
    window.addEventListener('storage', onStorage);
    return () => window.removeEventListener('storage', onStorage);
  }, []);

  const toggle = useCallback((folder: string) => {
    setFolders((current) => {
      const next = current.includes(folder)
        ? current.filter((entry) => entry !== folder)
        : [...current, folder];
      writeCollapsedFolders(next);
      return next;
    });
  }, []);

  const setCollapsed = useCallback((folder: string, collapsed: boolean) => {
    setFolders((current) => {
      if (current.includes(folder) === collapsed) return current;
      const next = collapsed ? [...current, folder] : current.filter((entry) => entry !== folder);
      writeCollapsedFolders(next);
      return next;
    });
  }, []);

  const collapsed = useMemo(() => new Set(folders), [folders]);
  return [collapsed, toggle, setCollapsed];
}
