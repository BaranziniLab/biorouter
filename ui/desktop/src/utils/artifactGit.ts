import { spawn } from 'node:child_process';
import fs from 'node:fs/promises';
import path from 'node:path';

export type GitArtifactStatus = 'untracked' | 'modified' | 'staged' | 'committed' | 'pushed';

export type GitArtifactEntry = {
  name: string;
  path: string;
  relativePath: string;
  parentPath: string;
  isDirectory: boolean;
  status: GitArtifactStatus;
};

const MAX_GIT_OUTPUT_BYTES = 24 * 1024 * 1024;
const statusPriority: Record<GitArtifactStatus, number> = {
  untracked: 5,
  modified: 4,
  staged: 3,
  committed: 2,
  pushed: 1,
};

/**
 * Options every call passes before its command. The folder may be one the person just
 * downloaded, so its own `.git/config` is not trusted to run anything: no file system monitor
 * hook (`core.fsmonitor` names a program `git status` would start), and no lock or index
 * refresh written by a read. ⚠ Not closed: a repository's own filter drivers (`.gitattributes`
 * naming a `filter.<name>.clean` program its config defines) can still run during `status`, as
 * they did before the panel listed folders.
 */
const READ_ONLY_GIT_OPTIONS = ['-c', 'core.fsmonitor=false', '--no-optional-locks'];

async function runGit(rootPath: string, args: string[], timeoutMs?: number) {
  return new Promise<Buffer | null>((resolve) => {
    const child = spawn('git', ['-C', rootPath, ...READ_ONLY_GIT_OPTIONS, ...args], {
      stdio: ['ignore', 'pipe', 'ignore'],
      windowsHide: true,
    });
    const chunks: Buffer[] = [];
    let totalBytes = 0;
    let settled = false;
    const timer =
      timeoutMs === undefined
        ? undefined
        : setTimeout(() => {
            if (settled) return;
            settled = true;
            child.kill();
            resolve(null);
          }, timeoutMs);
    child.once('close', () => {
      if (timer) clearTimeout(timer);
    });

    child.stdout.on('data', (chunk: Buffer) => {
      totalBytes += chunk.length;
      if (totalBytes > MAX_GIT_OUTPUT_BYTES) {
        child.kill();
        return;
      }
      chunks.push(chunk);
    });
    child.on('error', () => {
      if (!settled) {
        settled = true;
        resolve(null);
      }
    });
    child.on('close', (code) => {
      if (settled) return;
      settled = true;
      resolve(code === 0 && totalBytes <= MAX_GIT_OUTPUT_BYTES ? Buffer.concat(chunks) : null);
    });
  });
}

function safeRelativePath(value: string) {
  const normalized = value.replace(/\\/g, '/').replace(/^\.\//, '');
  if (
    !normalized ||
    normalized.startsWith('/') ||
    normalized === '..' ||
    normalized.startsWith('../')
  ) {
    return null;
  }
  return normalized;
}

export function parseGitArtifactStatus(porcelain: string) {
  const statuses = new Map<string, GitArtifactStatus>();
  const records = porcelain.split('\0');
  for (let index = 0; index < records.length; index += 1) {
    const record = records[index];
    if (record.length < 4) continue;
    const indexStatus = record[0];
    const worktreeStatus = record[1];
    const relativePath = safeRelativePath(record.slice(3));
    if (!relativePath || indexStatus === '!') continue;

    let status: GitArtifactStatus;
    if (indexStatus === '?' && worktreeStatus === '?') status = 'untracked';
    else if (worktreeStatus !== ' ') status = 'modified';
    else if (indexStatus !== ' ') status = 'staged';
    else continue;
    statuses.set(relativePath, status);

    if ('RC'.includes(indexStatus) || 'RC'.includes(worktreeStatus)) index += 1;
  }
  return statuses;
}

export function buildGitArtifactEntries({
  rootPath,
  trackedPaths,
  statuses,
  committedPaths,
}: {
  rootPath: string;
  trackedPaths: string[];
  statuses: Map<string, GitArtifactStatus>;
  committedPaths: Set<string>;
}) {
  const fileStatuses = new Map<string, GitArtifactStatus>();
  for (const candidate of trackedPaths) {
    const relativePath = safeRelativePath(candidate);
    if (!relativePath) continue;
    fileStatuses.set(
      relativePath,
      statuses.get(relativePath) ?? (committedPaths.has(relativePath) ? 'committed' : 'pushed')
    );
  }
  for (const [relativePath, status] of statuses) fileStatuses.set(relativePath, status);

  const directoryStatuses = new Map<string, GitArtifactStatus>();
  for (const [relativePath, status] of fileStatuses) {
    const segments = relativePath.split('/');
    for (let index = 1; index < segments.length; index += 1) {
      const directory = segments.slice(0, index).join('/');
      const current = directoryStatuses.get(directory);
      if (!current || statusPriority[status] > statusPriority[current]) {
        directoryStatuses.set(directory, status);
      }
    }
  }

  const entry = (
    relativePath: string,
    status: GitArtifactStatus,
    isDirectory: boolean
  ): GitArtifactEntry => {
    const segments = relativePath.split('/');
    return {
      name: segments[segments.length - 1] ?? relativePath,
      path: path.join(rootPath, ...segments),
      relativePath,
      parentPath: segments.slice(0, -1).join('/'),
      isDirectory,
      status,
    };
  };

  return [
    ...Array.from(directoryStatuses, ([relativePath, status]) => entry(relativePath, status, true)),
    ...Array.from(fileStatuses, ([relativePath, status]) => entry(relativePath, status, false)),
  ].sort((a, b) => {
    if (a.parentPath !== b.parentPath) return a.parentPath.localeCompare(b.parentPath);
    if (a.isDirectory !== b.isDirectory) return a.isDirectory ? -1 : 1;
    return a.name.localeCompare(b.name);
  });
}

export async function readGitArtifactTree(rootPath: string) {
  try {
    await fs.stat(path.join(rootPath, '.git'));
  } catch {
    return null;
  }

  const [trackedOutput, statusOutput, branchOutput, upstreamOutput] = await Promise.all([
    runGit(rootPath, ['ls-files', '-z', '--cached']),
    runGit(rootPath, ['status', '--porcelain=v1', '-z', '--untracked-files=all']),
    runGit(rootPath, ['branch', '--show-current']),
    runGit(rootPath, ['rev-parse', '--verify', '--quiet', '@{upstream}']),
  ]);
  if (!trackedOutput || !statusOutput || !branchOutput) return null;

  const trackedPaths = trackedOutput.toString('utf8').split('\0').filter(Boolean);
  const statuses = parseGitArtifactStatus(statusOutput.toString('utf8'));
  let committedPaths = new Set<string>();
  if (upstreamOutput) {
    const aheadOutput = await runGit(rootPath, [
      'diff',
      '--name-only',
      '-z',
      '@{upstream}...HEAD',
      '--',
    ]);
    committedPaths = new Set(
      (aheadOutput?.toString('utf8').split('\0').filter(Boolean) ?? []).flatMap((candidate) => {
        const relativePath = safeRelativePath(candidate);
        return relativePath ? [relativePath] : [];
      })
    );
  } else {
    committedPaths = new Set(trackedPaths.filter((candidate) => !statuses.has(candidate)));
  }

  return {
    branch: branchOutput.toString('utf8').trim() || 'detached HEAD',
    entries: buildGitArtifactEntries({ rootPath, trackedPaths, statuses, committedPaths }),
  };
}

// ── One folder's status, for the panel's listing (context.md 6) ─────────────────────────────

/** A listed folder's colours stay this long before git is asked again (context.md 5). */
export const GIT_FOLDER_STATUS_TTL_MS = 2000;
/** A git that has not answered by then answers nothing, and the listing shows no colours. */
const GIT_FOLDER_STATUS_TIMEOUT_MS = 10_000;
const GIT_FOLDER_STATUS_CACHE_LIMIT = 64;
const MAX_REPOSITORY_SEARCH_DEPTH = 64;

export type GitFolderStatus = {
  branch: string;
  /** By the name of each child of the folder that git has something to say about. */
  statuses: Map<string, GitArtifactStatus>;
  /** Set when the whole folder is untracked: every child is, though git names none of them. */
  all?: GitArtifactStatus;
};

async function pathExists(candidate: string): Promise<boolean> {
  try {
    await fs.stat(candidate);
    return true;
  } catch {
    return false;
  }
}

/**
 * The repository a folder is in: the nearest folder at or above it holding `.git` (a folder, or a
 * file in a worktree). Never a filesystem root, and never `stopAt` (the home folder) or anything
 * above it, so a repository of the whole home folder is not walked for every listing in it.
 */
export async function findGitRepositoryRoot(
  folderPath: string,
  stopAt?: string,
  exists: (candidate: string) => Promise<boolean> = pathExists
): Promise<string | null> {
  let current = path.resolve(folderPath);
  const stop = stopAt ? path.resolve(stopAt) : undefined;
  for (let depth = 0; depth < MAX_REPOSITORY_SEARCH_DEPTH; depth += 1) {
    if (current === stop) return null;
    const parent = path.dirname(current);
    if (parent === current) return null;
    if (await exists(path.join(current, '.git'))) return current;
    current = parent;
  }
  return null;
}

/**
 * The status of each child of one folder, and the branch, from the same map
 * `buildGitArtifactEntries` builds for the tree, but asked only about this folder (a literal
 * pathspec), and with untracked folders reported once rather than walked.
 */
async function readGitFolderStatusNow(
  folderPath: string,
  stopAt?: string
): Promise<GitFolderStatus | null> {
  const repositoryRoot = await findGitRepositoryRoot(folderPath, stopAt);
  if (!repositoryRoot) return null;
  const relative = path
    .relative(repositoryRoot, path.resolve(folderPath))
    .split(path.sep)
    .join('/');
  const scope = relative === '' ? '.' : relative;
  const git = (args: string[]) =>
    runGit(repositoryRoot, ['--literal-pathspecs', ...args], GIT_FOLDER_STATUS_TIMEOUT_MS);

  const [trackedOutput, statusOutput, branchOutput, upstreamOutput] = await Promise.all([
    git(['ls-files', '-z', '--cached', '--', scope]),
    git(['status', '--porcelain=v1', '-z', '--untracked-files=normal', '--', scope]),
    git(['branch', '--show-current']),
    git(['rev-parse', '--verify', '--quiet', '@{upstream}']),
  ]);
  if (!trackedOutput || !statusOutput || !branchOutput) return null;

  const trackedPaths = trackedOutput.toString('utf8').split('\0').filter(Boolean);
  // `normal` reports an untracked folder once, as `dir/`: the folder's own row.
  const statuses = new Map<string, GitArtifactStatus>();
  for (const [key, status] of parseGitArtifactStatus(statusOutput.toString('utf8'))) {
    statuses.set(key.replace(/\/+$/, ''), status);
  }
  let committedPaths: Set<string>;
  if (upstreamOutput) {
    const aheadOutput = await git([
      'diff',
      '--no-ext-diff',
      '--name-only',
      '-z',
      '@{upstream}...HEAD',
      '--',
      scope,
    ]);
    committedPaths = new Set(
      (aheadOutput?.toString('utf8').split('\0').filter(Boolean) ?? []).flatMap((candidate) => {
        const relativePath = safeRelativePath(candidate);
        return relativePath ? [relativePath] : [];
      })
    );
  } else {
    committedPaths = new Set(trackedPaths.filter((candidate) => !statuses.has(candidate)));
  }

  const children = new Map<string, GitArtifactStatus>();
  for (const entry of buildGitArtifactEntries({
    rootPath: repositoryRoot,
    trackedPaths,
    statuses,
    committedPaths,
  })) {
    if (entry.parentPath !== relative || !entry.name) continue;
    const current = children.get(entry.name);
    if (!current || statusPriority[entry.status] > statusPriority[current]) {
      children.set(entry.name, entry.status);
    }
  }
  const branch = branchOutput.toString('utf8').trim() || 'detached HEAD';
  // A folder git reports as untracked (`dir/`), or one inside such a folder.
  for (const [key, status] of statuses) {
    if (status === 'untracked' && (relative === key || relative.startsWith(`${key}/`))) {
      return { branch, statuses: children, all: 'untracked' };
    }
  }
  return { branch, statuses: children };
}

const folderStatusCache = new Map<string, { at: number; value: Promise<GitFolderStatus | null> }>();

/**
 * {@link readGitFolderStatusNow}, kept for {@link GIT_FOLDER_STATUS_TTL_MS} per folder, so a burst
 * of listings (the watcher, the tree expanding) asks git once. A request while one runs shares it.
 */
export function readGitFolderStatus(
  folderPath: string,
  options: { stopAt?: string; now?: number } = {}
): Promise<GitFolderStatus | null> {
  const key = path.resolve(folderPath);
  const now = options.now ?? Date.now();
  const cached = folderStatusCache.get(key);
  if (cached && now - cached.at < GIT_FOLDER_STATUS_TTL_MS) return cached.value;
  const value = readGitFolderStatusNow(key, options.stopAt).catch(() => null);
  folderStatusCache.delete(key);
  folderStatusCache.set(key, { at: now, value });
  while (folderStatusCache.size > GIT_FOLDER_STATUS_CACHE_LIMIT) {
    const oldest = folderStatusCache.keys().next().value;
    if (oldest === undefined) break;
    folderStatusCache.delete(oldest);
  }
  return value;
}

/** Tests only: forget every kept answer. */
export function clearGitFolderStatusCache(): void {
  folderStatusCache.clear();
}
