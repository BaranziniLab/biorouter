// The skills repository's cross-kind baseline entries, which the app mirror leaves out.
//
// biorouter-skills marks a `baseline_violations` entry `cross_kind` (a true value) when
// the failure it accepts lies between its catalog and this repository's catalogs
// (landing/catalog/jobs.json and extensions.json), read at the app commit its
// catalog workflow pins (APP_CATALOG_SHA). Its own check applies such an entry
// only when it is given those app catalogs, and its baseline tool never prunes
// one, because only that pinned app commit decides whether the entry still fails.
//
// check-catalog.mjs judges the same cross-kind rules against this repository's
// own catalogs as they are now, so an upstream entry can describe a state of the
// app that is already gone. A G1 `owner:` entry, for example, goes stale here the
// moment jobs.json names the owner, before the skills repository can move its pin
// and delete the entry. Copied into the mirror, it would either fail the check
// as stale or keep accepting a failure the app has already fixed.
//
// So the mirror leaves every cross-kind entry out, and this repository's check
// accepts no cross-kind failure: it must pass on the app's own catalogs. Entries
// without `cross_kind` are mirrored as they are. The mirror comparison projects
// upstream the same way, so an upstream cross-kind entry neither fails the
// comparison nor reaches the check.

/**
 * catalog.json text without its cross-kind baseline entries. Text that has none
 * is returned unchanged, byte for byte; otherwise it is parsed and written again
 * in the catalog's two-space format, as withoutHeld does.
 */
export function withoutCrossKindBaseline(catalogText) {
  const doc = JSON.parse(catalogText);
  const entries = doc?.baseline_violations;
  if (!Array.isArray(entries) || !entries.some((entry) => entry?.cross_kind)) return catalogText;
  doc.baseline_violations = entries.filter((entry) => !entry?.cross_kind);
  return `${JSON.stringify(doc, null, 2)}\n`;
}
