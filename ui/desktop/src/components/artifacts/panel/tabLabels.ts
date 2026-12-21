/**
 * Two tabs with one file name each add the folder that tells them apart, in muted ink
 * (panel.md 7). Pure.
 */

export interface LabelledTab {
  id: string;
  name: string;
  /** A file or a folder: where it is. */
  path?: string | null;
}

const partsOf = (path: string) => path.split(/[\\/]+/).filter(Boolean);

/** The folder to draw beside each tab's name, by tab id. Only for tabs that need one. */
export function tabFolders(tabs: readonly LabelledTab[]): Map<string, string> {
  const byName = new Map<string, LabelledTab[]>();
  for (const tab of tabs) {
    if (!tab.path) continue;
    const same = byName.get(tab.name) ?? [];
    same.push(tab);
    byName.set(tab.name, same);
  }
  const folders = new Map<string, string>();
  for (const same of byName.values()) {
    const paths = new Set(same.map((tab) => partsOf(tab.path ?? '').join('/')));
    if (paths.size < 2) continue;
    for (const tab of same) {
      const whole = partsOf(tab.path ?? '').join('/');
      const own = partsOf(tab.path ?? '').slice(0, -1);
      const others = [...paths]
        .filter((path) => path !== whole)
        .map((path) => path.split('/').slice(0, -1));
      // The shortest end of its folder that no other tab with the name has.
      let depth = 1;
      const end = () => own.slice(-depth).join('/');
      while (
        depth < own.length &&
        others.some((other) => other.slice(-depth).join('/') === end())
      ) {
        depth += 1;
      }
      folders.set(tab.id, end() || (tab.path?.startsWith('/') ? '/' : '.'));
    }
  }
  return folders;
}
