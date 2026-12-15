import { normalizeFolder, tildePath } from '../../../utils/folderPath';
import { folderContains } from '../files/treeFit';

/** How a place is written where it is only read (panel.md 9). Pure. */

/** An address without its scheme, `www.`, query and fragment. */
export function addressParts(url: string): { host: string; path: string } {
  try {
    const { protocol, host, pathname } = new URL(url);
    if (protocol !== 'http:' && protocol !== 'https:') return { host: url, path: '' };
    return {
      host: host.replace(/^www\./, ''),
      path: pathname === '/' ? '' : readable(pathname.replace(/\/$/, '')),
    };
  } catch {
    return { host: url, path: '' };
  }
}

function readable(path: string): string {
  try {
    return decodeURI(path);
  } catch {
    return path;
  }
}

export function shortAddress(url: string): string {
  const { host, path } = addressParts(url);
  return `${host}${path}`;
}

/**
 * A path as its names: from the working folder's own name down when it is inside it, else from `~`,
 * else from the root, whose `/` is drawn with the first name.
 */
export function pathParts(
  path: string,
  workingDir?: string | null,
  home?: string | null
): string[] {
  const whole = normalizeFolder(path);
  const root = normalizeFolder(workingDir);
  let shown = tildePath(whole, home);
  if (root && folderContains(root, whole)) {
    const above = root.replace(/[^\\/]+$/, '');
    if (above !== root) shown = whole.slice(above.length);
  }
  const names = shown.split(/[\\/]+/).filter(Boolean);
  if (/^\//.test(shown)) names.unshift(names.length ? `/${names.shift()}` : '/');
  if (/^\\\\/.test(shown) && names.length) names[0] = `\\\\${names[0]}`;
  return names;
}
