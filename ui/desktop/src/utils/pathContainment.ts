import fsSync from 'node:fs';
import os from 'node:os';
import path from 'node:path';

/**
 * Pure containment logic behind the main process's file-access allowlist
 * (`isAllowedFilePath` in main.ts). Split out so it can be unit-tested without
 * importing the Electron main module.
 *
 * Canonicalization matters in BOTH directions. macOS's `/tmp` → `/private/tmp`
 * and `/var` → `/private/var` symlinks defeat naive prefix matching: `/tmp/x`
 * never string-matches a `/private/tmp` root (false DENIAL — observed live as
 * "Access denied: path '/tmp/qa-r1b/hi.txt' is outside allowed directories"
 * for a file the session's own tool call had just written), and a symlink
 * planted inside an allowed root can point outside it (false ADMIT).
 */
export function canonicalizeForContainment(p: string): string {
  try {
    return fsSync.realpathSync(p);
  } catch {
    // Path may not exist yet (e.g. a write target): canonicalize the deepest
    // existing ancestor and re-append the remainder lexically.
    const parent = path.dirname(p);
    if (parent === p) return p;
    return path.join(canonicalizeForContainment(parent), path.basename(p));
  }
}

/** One `fs.realpath` walk, with a synchronous throw (a bad argument) reported as a failure. */
function realpathWalk(p: string): Promise<string> {
  return new Promise((resolve, reject) => {
    try {
      fsSync.realpath(p, (error, resolved) => (error ? reject(error) : resolve(resolved)));
    } catch (error) {
      reject(error);
    }
  });
}

/**
 * {@link canonicalizeForContainment} without blocking the main thread: the same
 * walk and the same fallback, answered by the callback `fs.realpath`, whose
 * `lstat` of each component runs in libuv's thread pool.
 *
 * ⚠ Deliberately NOT `fs.promises.realpath` or `fs.realpath.native`. Those ask
 * the C library's `realpath(3)`, which on macOS also folds each name to its
 * letter case on disk: `/users/ada/x` comes back as `/Users/ada/x`, where
 * `fs.realpathSync` keeps `/users/ada/x` (measured on macOS, December 2026).
 * Containment compares case-sensitively, so the native call would admit
 * spellings the synchronous check refuses; on Windows its counterpart also turns
 * a mapped drive into its network share. Both checks must give one answer, so
 * both walk the path the way `fs.realpathSync` does.
 *
 * `memo` shares canonical forms within one batch of decisions (see
 * {@link createPreviewAllowlist}), including the ancestors a missing path
 * falls back to, so siblings in one missing folder walk it once.
 */
export function canonicalizeForContainmentAsync(
  p: string,
  memo?: Map<string, Promise<string>>
): Promise<string> {
  const known = memo?.get(p);
  if (known) return known;
  const canonical = (async () => {
    try {
      return await realpathWalk(p);
    } catch {
      const parent = path.dirname(p);
      if (parent === p) return p;
      return path.join(await canonicalizeForContainmentAsync(parent, memo), path.basename(p));
    }
  })();
  memo?.set(p, canonical);
  return canonical;
}

// --- Each rule written once ----------------------------------------------------
//
// The allowlist rules below are generators: each yields every path it needs
// canonicalized, in the order it needs them, and is handed back the canonical
// form. `runNow` answers with `fs.realpathSync` (the synchronous exports, used by
// the single-file readers); `runOffThread` answers with the walk above (the
// batched existence check, `createPreviewAllowlist`). So the two can never apply
// different rules, or the same rules in a different order.

/** A rule that needs paths canonicalized: yields a path, receives its canonical form. */
type Canonicalizing<T> = Generator<string, T, string>;

function runNow<T>(steps: Canonicalizing<T>): T {
  let step = steps.next();
  while (!step.done) step = steps.next(canonicalizeForContainment(step.value));
  return step.value;
}

async function runOffThread<T>(
  steps: Canonicalizing<T>,
  memo: Map<string, Promise<string>>
): Promise<T> {
  let step = steps.next();
  while (!step.done) step = steps.next(await canonicalizeForContainmentAsync(step.value, memo));
  return step.value;
}

function* pathContained(candidate: string, roots: string[]): Canonicalizing<boolean> {
  const canonical = yield candidate;
  for (const root of roots) {
    const canonicalRoot = yield root;
    if (canonical.startsWith(canonicalRoot + path.sep) || canonical === canonicalRoot) return true;
  }
  return false;
}

/** True iff `candidate` (already path.resolve'd) lives under one of `roots`. */
export function isPathContained(candidate: string, roots: string[]): boolean {
  return runNow(pathContained(candidate, roots));
}

// --- Directive 2: sensitive-path denial + mode-aware preview scope ----------
//
// In Fully-Automatic mode the backend lets the agent create files anywhere, so
// the preview panel must be able to READ what it created anywhere — otherwise a
// file outside home/tmp shows "Access denied" for a file the session itself
// wrote. `isFilePathAllowedForPreview` widens the allowlist to the whole
// filesystem ONLY in Auto mode (`fullyAutomatic: true`, read from the config
// file in the MAIN process — never from a renderer IPC message). Regardless of
// mode, the small set of extremely-sensitive locations below stays denied for
// preview, mirroring the backend `security::sensitive_ops` list.

/** Absolute, `/`-separated, lowercased prefixes whose contents are sensitive.
 *  Deliberately excludes `/var` and `/tmp`: OS temp trees live there and must
 *  stay previewable (see `isTempPreviewPath`). Both the plain and macOS
 *  symlink-resolved forms of `/etc` are listed. */
const SENSITIVE_ABSOLUTE_PREFIXES = [
  '/system',
  '/usr',
  '/bin',
  '/sbin',
  '/etc',
  '/private/etc',
  '/library', // the SYSTEM /Library — a user's ~/Library is handled per-subpath
  '/boot',
  '/lib',
  '/lib64',
];

function* comparisonPath(p: string): Canonicalizing<string> {
  const canonical = yield p;
  return canonical.toLowerCase().split(path.sep).join('/');
}

function* windowsSensitivePrefixes(): Canonicalizing<string[]> {
  if (process.platform !== 'win32') return [];

  const systemDrive = process.env.SystemDrive || path.parse(process.cwd()).root.slice(0, 2) || 'C:';
  const roots = [
    process.env.SystemRoot,
    process.env.windir,
    process.env.ProgramFiles,
    process.env['ProgramFiles(x86)'],
    process.env.ProgramData,
    `${systemDrive}\\Windows`,
    `${systemDrive}\\Program Files`,
    `${systemDrive}\\Program Files (x86)`,
    `${systemDrive}\\ProgramData`,
  ];
  const prefixes: string[] = [];
  for (const root of roots.filter((root): root is string => !!root)) {
    prefixes.push(yield* comparisonPath(root));
  }
  return [...new Set(prefixes)];
}

/** Credential / persistence directories under $HOME, `/`-separated + lowercased
 *  relative to the canonical home dir. Mirrors the backend list. */
const SENSITIVE_HOME_SUBPATHS = [
  '.ssh',
  '.gnupg',
  '.aws',
  '.config/gcloud',
  '.kube',
  '.docker',
  'library/keychains',
  'library/launchagents',
  'library/application support/google/chrome',
  'library/application support/chromium',
  'library/application support/bravesoftware',
  'library/application support/firefox',
  'library/application support/microsoft edge',
  '.config/google-chrome',
  '.config/chromium',
  '.config/bravesoftware',
  '.mozilla',
];

/** True for an OS temp tree (`/tmp`, `$TMPDIR`, `/var/folders/**`), which is
 *  ordinary scratch space and must never be treated as sensitive. */
function* isTempPreviewPath(canonicalLower: string): Canonicalizing<boolean> {
  const tempRoots = [yield* comparisonPath('/tmp'), yield* comparisonPath(os.tmpdir())];
  if (tempRoots.some((r) => canonicalLower === r || canonicalLower.startsWith(r + '/'))) {
    return true;
  }
  return (
    canonicalLower.startsWith('/var/folders/') || canonicalLower.startsWith('/private/var/folders/')
  );
}

/** `p` resolved and lowercased with `/` separators, but NOT canonicalized: the
 *  spelling the caller used, so a home named through a link still matches. */
function spelledPath(p: string): string {
  return path.resolve(p).toLowerCase().split(path.sep).join('/');
}

/** Whether `candidate` (in comparison form) lies in one of the credential and
 *  persistence folders below `home` (in the same form). */
function isSensitiveHomeSubpath(candidate: string, home: string): boolean {
  if (!home || home === '/' || !(candidate === home || candidate.startsWith(home + '/'))) {
    return false;
  }
  const rel = candidate === home ? '' : candidate.slice(home.length + 1);
  return SENSITIVE_HOME_SUBPATHS.some((sub) => rel === sub || rel.startsWith(sub + '/'));
}

/**
 * Whether previewing `candidate` would expose an extremely-sensitive location
 * (system directory, SSH keys, keychains, launchd, cloud creds, browser
 * credential stores). Denied in EVERY mode. Symlink-aware: the canonical path
 * is checked as well as the spelling, so a symlink cannot dodge the check.
 *
 * ⚠ The home-folder deny runs BEFORE the temp-tree exemption, and is asked of
 * the canonical home and of HOME as given. The exemption used to come first,
 * so with HOME under `/tmp`, `$TMPDIR` or `/var/folders` (a test profile, a
 * container, a CI runner) every `~/.ssh`, `~/.aws` and `~/Library/Keychains`
 * path was "temp scratch" and previewable in every mode (AG-F6). A credential
 * folder is one wherever the home happens to live.
 */
export function isSensitivePreviewPath(candidate: string): boolean {
  return runNow(sensitivePreviewPath(candidate));
}

function* sensitivePreviewPath(candidate: string): Canonicalizing<boolean> {
  const spelled = spelledPath(candidate);
  const homeGiven = os.homedir();
  // Spelled inside a credential folder of the home as given: denied before
  // anything touches the disk. Only an earlier exit, never a new rule: the same
  // comparison is one of the four in the loop below.
  if (homeGiven && isSensitiveHomeSubpath(spelled, spelledPath(homeGiven))) return true;

  const canonical = yield* comparisonPath(candidate);
  if (homeGiven) {
    const homes = [yield* comparisonPath(homeGiven), spelledPath(homeGiven)];
    for (const home of homes) {
      if (isSensitiveHomeSubpath(canonical, home) || isSensitiveHomeSubpath(spelled, home)) {
        return true;
      }
    }
  }

  if (yield* isTempPreviewPath(canonical)) return false;

  for (const prefix of [...SENSITIVE_ABSOLUTE_PREFIXES, ...(yield* windowsSensitivePrefixes())]) {
    if (canonical === prefix || canonical.startsWith(prefix + '/')) return true;
  }
  return false;
}

/** `\\host\share\…`, `//host/…`, `\\?\…` or `\\.\…`: two leading separators of either kind. */
const WINDOWS_NETWORK_OR_DEVICE_PATH = /^[\\/]{2}/;

/**
 * Whether reading `candidate` would open a connection to a network host the
 * person never put in scope. Windows only, and decided from the spelling alone,
 * because the question exists to be asked BEFORE the filesystem is touched.
 *
 * On Windows a path with two leading separators is a UNC or device path, and the
 * `realpath` and `lstat` every preview read starts with open an SMB connection
 * to the host it names, which may also try to sign in to it. The renderer asks
 * for previews of paths a model wrote (an image in a reply, a file a reply
 * names), so without this a model could make the app reach a host of its choice
 * with no click (OP-P0-09 review, round 1). A path on a share that is itself one
 * of `roots` (the folder the person pointed the chat at, or a home on a share)
 * stays readable. Elsewhere two leading slashes name the root, and nothing is
 * refused.
 */
export function reachesUnchosenNetworkHost(
  candidate: string,
  roots: string[],
  platform: typeof process.platform = process.platform
): boolean {
  if (platform !== 'win32' || !WINDOWS_NETWORK_OR_DEVICE_PATH.test(candidate)) return false;
  // `path.win32` is lexical, so this reads no disk and asks no host. It folds
  // `..` without climbing above the share.
  const key = (p: string) => path.win32.resolve(p).replace(/\\+$/, '').toLowerCase();
  const target = key(candidate);
  return !roots.some((root) => {
    if (!WINDOWS_NETWORK_OR_DEVICE_PATH.test(root)) return false;
    const base = key(root);
    return target === base || target.startsWith(`${base}\\`);
  });
}

type PreviewAllowlistOptions = { fullyAutomatic: boolean; platform?: typeof process.platform };

/**
 * The preview allowlist decision, factoring in the permission mode.
 *   - A Windows network path outside `roots` is denied in EVERY mode, before
 *     anything touches the filesystem (`reachesUnchosenNetworkHost`).
 *   - A sensitive path (above) is denied in EVERY mode.
 *   - In Fully-Automatic mode any other path is admitted (parity with the
 *     backend, which lets the agent write anywhere).
 *   - Otherwise the path must be contained by one of `roots` (home / temp / …).
 */
export function isFilePathAllowedForPreview(
  candidate: string,
  roots: string[],
  opts: PreviewAllowlistOptions
): boolean {
  return runNow(filePathAllowedForPreview(candidate, roots, opts));
}

function* filePathAllowedForPreview(
  candidate: string,
  roots: string[],
  opts: PreviewAllowlistOptions
): Canonicalizing<boolean> {
  if (reachesUnchosenNetworkHost(candidate, roots, opts.platform)) return false;
  if (yield* sensitivePreviewPath(candidate)) return false;
  if (opts.fullyAutomatic) return true;
  return yield* pathContained(candidate, roots);
}

/**
 * {@link isFilePathAllowedForPreview} for a batch of candidates checked against
 * ONE set of roots and ONE mode, without blocking the main thread.
 *
 * The same rules in the same order (the generators above), differing only in
 * cost:
 *   - every canonicalization is {@link canonicalizeForContainmentAsync}, so the
 *     disk is read in libuv's thread pool, never on the main thread;
 *   - each path is canonicalized at most once per batch. The synchronous check
 *     canonicalized the home folder, `/tmp`, the OS temp folder and each root
 *     again for every candidate, about 11 walks a path, which made the 512-path
 *     existence check of a transcript cost 35 ms (all present) to 120 ms (all
 *     missing) of main-thread time on a warm local disk.
 *
 * Nothing is remembered between batches: a new batch canonicalizes everything
 * again, so a folder created or relinked since the last one is seen.
 */
export function createPreviewAllowlist(
  roots: string[],
  opts: PreviewAllowlistOptions
): (candidate: string) => Promise<boolean> {
  const memo = new Map<string, Promise<string>>();
  return (candidate) => runOffThread(filePathAllowedForPreview(candidate, roots, opts), memo);
}

/**
 * The preview allowlist's ROOTS, as a pure function of its inputs.
 *
 * Split out of `main.ts`'s `allowedFileRoots` so the set can be asserted at all:
 * nothing can import `main.ts` under vitest, and a test that hand-builds a roots
 * array proves only that `isPathContained` works — it cannot catch a root that
 * was never added, which is precisely the defect this exists to prevent.
 */
export function previewFileRoots(opts: {
  /** The folder the user pointed THIS chat at, when there is one. */
  sessionWorkingDir?: string;
  home: string;
  userData: string;
  appTemp: string;
  systemTemp: string;
  platform: typeof process.platform;
  pathRootOverride?: string;
}): string[] {
  return [
    // ⚠ First, and load-bearing. Without it a working directory outside the
    // home tree made every file the agent had just written unpreviewable: the
    // panel refused a file the session itself created, while the session kept
    // writing there. Choosing the folder is the act that puts it in scope.
    ...(opts.sessionWorkingDir ? [opts.sessionWorkingDir] : []),
    opts.home,
    opts.userData,
    opts.appTemp,
    opts.systemTemp,
    ...(opts.platform !== 'win32' ? ['/tmp'] : []),
    ...(opts.pathRootOverride ? [opts.pathRootOverride] : []),
  ];
}
