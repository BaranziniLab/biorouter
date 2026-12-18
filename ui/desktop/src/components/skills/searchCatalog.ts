/**
 * Free-text search over the INSTALLED skill catalog — the matcher behind
 * the Skills page and the composer's skill picker.
 *
 * It is not a matcher. The rules all live in `baam/search.ts`, the port of
 * `crates/biorouter/src/catalog_search.rs`, and this file says only what text of
 * an installed row is searched and what a match there is worth. Both surfaces
 * used to carry their own copy of a whole-phrase `includes(query)` test — QA
 * finding F5's third and fourth copies, after the Rust catalog search (PR #266)
 * and the Browse modals (PR #255). Measured on this tree against the rows the
 * two pickers render, before the change: `R scripting ggplot visualization`
 * listed **0 of 3** rows on both surfaces while `ggplot` alone listed 1, and
 * `R` listed **2 of 2** — `markdown-render`, which holds the letter twice and
 * means nothing by it, and `r-scripting`.
 *
 * ⚠ **`baam/search.ts` stays where it is, and this file does not copy it.** The
 * matcher is shared by import; only the name of its directory is now narrower
 * than its callers. Moving it would rewrite four BAAM files for a rename, and
 * the header that has to stay accurate — the one warning that a rule change is
 * a change to three files, `landing/marketplace-search.js` included — is that
 * file's, not this one's.
 *
 * # The three decisions this file had to make
 *
 * **1. A bundle row has no counterpart in Rust.** `skills__searchSkills` ranks
 * individual skills (`search_fields` in `agents/skills_extension.rs`): the
 * skill's own name at {@link Weight.Name}, its description at
 * {@link Weight.Prose}, the bundle it ships in at {@link Weight.Label}. No row
 * stands for a whole package there, so a member's name is the `Name` field of a
 * different entry. In these two pickers the package IS a row and its members
 * open inside it, so member names have to be searchable somewhere, or a package
 * is unfindable by what it contains. {@link matchCatalog} then says which of its
 * members the query found, so the row opens on those and on nothing else.
 *
 * They are searched at {@link Weight.Label}, which is a TypeScript-only rule and
 * is argued rather than ported: on a bundle row a member's name is not what the
 * row is called, it is one of the labels saying what the row contains — the same
 * role a tag plays on a marketplace card. The weight is load-bearing, and
 * `searchCatalog.test.ts` pins it with the scores measured on this tree: for the
 * query `ggplot`, a skill of its own by that name scores 39 and a package merely
 * containing a member called `ggplot` scores 36, so the skill itself ranks
 * first. At `Name` both score 39 and the tie falls to catalog order — which puts
 * every bundle above every single skill, so the package would always win.
 *
 * **2. `SkillsView` groups by provenance and would throw the ranking away.** It
 * renders Biorouter / per-extension / other-agent / project headings, so under a
 * query a Biorouter skill matching one word would sit above a project skill
 * matching all of them. It now does what `BrowseSkillsModal` does — one ranked
 * "Matches (n)" list under a query, the headings when browsing — and reads
 * `isBrowseQuery` from the same module to decide which. The composer's list is
 * flat, so the ranking reaches it directly.
 *
 * **3. The Settings list is typed into, so the word under the cursor is not a
 * finished word (V3-23).** The shared matcher holds a term under three
 * characters to whole words, which is right for a model that sends complete
 * words and for a Browse modal, and wrong for a filter: typing `gg` on the way to
 * `ggplot` listed nothing and read as a broken list, while `ggp` found it. So
 * `SkillsView` passes `{ typeahead: true }`, and the LAST word, while nothing
 * follows it, also matches the start of a word in a skill's name or in a
 * package's member names, ranked below the whole word. `r-scripting` still
 * precedes `ralph` for `r`. Descriptions are still read by whole words, so a
 * one-letter query does not wake up every sentence that has a word starting with
 * it, and `gg ` (a space after it) or `gg plot` hold `gg` to whole words again,
 * because the person has finished it. This is a TypeScript-only rule, argued
 * like decision 1 and not ported: there is no Rust or website counterpart to
 * keep it in step with, and the Browse modals do not ask for it.
 *
 * ⚠ **The composer's picker does not pass it, on purpose.** Its "Enable all"
 * button writes every row the filter left on screen, so a filter that widens
 * while a word is half typed is a bulk write over rows the person has not named
 * yet. The picker keeps the whole-word floor; opting it in is a decision about
 * that button, not about the filter.
 */

import {
  rankEntries,
  SKILL_NOISE,
  Weight,
  type RankOptions,
  type SearchField,
  type SearchResult,
} from '../baam/search';
import { isBrowseQuery } from '../baam/search';
import type {
  SkillCatalogBundleEntry,
  SkillCatalogEntry,
  SkillCatalogSkillEntry,
} from './useSkillCatalog';

export { isBrowseQuery };

/**
 * What one installed row is searched over.
 *
 * For a single skill these are exactly the Rust fields, so a user typing here
 * and a model calling `skills__searchSkills` read the same text: the name, the
 * description, and the bundle when the row is a member of one. (`slug` is
 * searched on neither side, and was not searched by the filter this replaces.)
 *
 * For a bundle row, see the note on this file about member names.
 */
export function catalogSearchFields(entry: SkillCatalogEntry): SearchField[] {
  if (entry.kind === 'single') {
    return [
      [entry.skill.name, Weight.Name],
      [entry.skill.description, Weight.Prose],
      // Total over the absent case rather than conditional: a picker row is a
      // standalone skill today, but the field is the Rust one and stays.
      [entry.skill.bundle ?? undefined, Weight.Label],
    ];
  }
  return [
    ...bundleFields(entry),
    ...entry.bundle.skills.map((member): SearchField => [member, Weight.Label]),
    ...(entry.members ?? []).map(({ skill }): SearchField => [skill.description, Weight.Prose]),
  ];
}

/** What a bundle row says about itself, apart from what it holds. */
function bundleFields({ bundle }: SkillCatalogBundleEntry): SearchField[] {
  return [
    [bundle.displayName, Weight.Name],
    [bundle.name, Weight.Name],
    ...(bundle.description ? [[bundle.description, Weight.Prose] as SearchField] : []),
  ];
}

/**
 * Rank installed catalog rows against what the user typed, best first. An empty
 * query returns every row in catalog order, which is what both surfaces showed
 * before a character was typed. `options.typeahead` is decision 3 above.
 */
export function rankCatalogEntries(
  entries: readonly SkillCatalogEntry[],
  query: string,
  options: RankOptions = {}
): SearchResult<SkillCatalogEntry> {
  return rankEntries(query, SKILL_NOISE, entries, catalogSearchFields, options);
}

/** A row a query found, and for a bundle found by what it holds, the members to show. */
export interface CatalogMatch {
  entry: SkillCatalogEntry;
  members?: SkillCatalogSkillEntry[];
}

/**
 * The rows of {@link rankCatalogEntries}, each bundle with the members that match better than its
 * own words do. A bundle found by its own name has none and stays one closed row.
 */
export function matchCatalog(
  entries: readonly SkillCatalogEntry[],
  query: string,
  options: RankOptions = {}
): CatalogMatch[] {
  const { hits } = rankCatalogEntries(entries, query, options);
  if (isBrowseQuery(query)) return hits.map(({ entry }) => ({ entry }));
  return hits.map(({ entry }) => {
    if (entry.kind === 'single' || !entry.members) return { entry };
    const own = rankEntries(query, SKILL_NOISE, [entry], bundleFields, options).hits[0];
    const members = rankEntries(query, SKILL_NOISE, entry.members, catalogSearchFields, options)
      .hits.filter((hit) => hit.score > (own?.score ?? 0))
      .map((hit) => hit.entry);
    return members.length ? { entry, members } : { entry };
  });
}
