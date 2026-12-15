import fs from 'node:fs/promises';
import path from 'node:path';

export type DirectoryArtifactEntry = {
  name: string;
  path: string;
  relativePath: string;
  parentPath: string;
  isDirectory: boolean;
  size?: number;
};

/**
 * The tree stops here without saying so; the panel's tree says "The first 10,000 files" when it
 * got this many (panel.md 12.3).
 */
export const MAX_DIRECTORY_TREE_ENTRIES = 10_000;
const MAX_DIRECTORY_TREE_DEPTH = 32;

type DirentLike = { name: string; isDirectory(): boolean; isFile(): boolean };

/**
 * What a folder shows, in the tree and in the panel's one-level listing alike: plain files and
 * folders, no name starting with a dot (`.git` among them), no link, socket or device.
 */
export function isListedDirent(entry: DirentLike): boolean {
  return !entry.name.startsWith('.') && (entry.isDirectory() || entry.isFile());
}

/** Folders first, then by name, as the tree and the listing both sort. */
export function compareListedEntries(
  left: { name: string; isDirectory: boolean },
  right: { name: string; isDirectory: boolean }
): number {
  if (left.isDirectory !== right.isDirectory) return left.isDirectory ? -1 : 1;
  return left.name.localeCompare(right.name);
}

export async function readArtifactDirectoryTree(rootPath: string) {
  const entries: DirectoryArtifactEntry[] = [];

  const visit = async (directoryPath: string, parentPath: string, depth: number) => {
    if (entries.length >= MAX_DIRECTORY_TREE_ENTRIES || depth > MAX_DIRECTORY_TREE_DEPTH) return;

    let children;
    try {
      children = await fs.readdir(directoryPath, { withFileTypes: true });
    } catch {
      return;
    }

    children.sort((left, right) =>
      compareListedEntries(
        { name: left.name, isDirectory: left.isDirectory() },
        { name: right.name, isDirectory: right.isDirectory() }
      )
    );

    for (const child of children) {
      if (entries.length >= MAX_DIRECTORY_TREE_ENTRIES) return;
      if (!isListedDirent(child)) continue;

      const relativePath = parentPath ? `${parentPath}/${child.name}` : child.name;
      const entryPath = path.join(directoryPath, child.name);
      const entry: DirectoryArtifactEntry = {
        name: child.name,
        path: entryPath,
        relativePath,
        parentPath,
        isDirectory: child.isDirectory(),
      };
      if (child.isFile()) {
        try {
          entry.size = (await fs.stat(entryPath)).size;
        } catch {
          entry.size = undefined;
        }
      }
      entries.push(entry);

      if (child.isDirectory()) await visit(entryPath, relativePath, depth + 1);
    }
  };

  await visit(rootPath, '', 0);
  return entries;
}
