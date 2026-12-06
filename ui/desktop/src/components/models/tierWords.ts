import type { ModelRow } from '../../api';
import { institutionLabel, joinAnd } from '../privacy/providerAffiliation';
import { tierCopy } from './copy';

/**
 * A row's tier and institution in a few words: "Public", "Private · UCSF", "Private · On this
 * machine" or "Private".
 *
 * Decision 10 as reversed makes every action that sends a saved key show the provider, its tier
 * and institution, and the address first. A catalog tab and its institution heading say that for
 * the rows under them; Check all's list, the decision model rows and the inline confirm stand
 * apart from any tab, so they say it with these words.
 *
 * "On this machine" only for a PRIVATE local row: a cloud tag served through a loopback Ollama is
 * local and Public, and Ollama forwards it to ollama.com, so it reads Public with no place.
 */
export function tierWords(row: Pick<ModelRow, 'tier' | 'local' | 'institutions'>): string {
  if (row.tier !== 'private') return tierCopy.public;
  const named = joinAnd((row.institutions ?? []).map(institutionLabel));
  if (named) return `${tierCopy.private} · ${named}`;
  if (row.local) return `${tierCopy.private} · ${tierCopy.onThisMachine}`;
  return tierCopy.private;
}
