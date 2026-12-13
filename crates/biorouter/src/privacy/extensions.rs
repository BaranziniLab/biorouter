use std::collections::BTreeSet;

use super::affiliation::{ExtensionAffiliation, InstitutionId};
use super::ProviderTier;

/// The compiled marketplace snapshot, as the resolver reads it.
///
/// A struct rather than three direct reads of [`super::registry_private`], so
/// the resolver itself can be exercised against a catalog the real one does not
/// contain. The tree's only two private extensions are both UCSF-tagged, so the
/// rows that decide the most — a private extension with **no** affiliation, and
/// one naming an institution the registry does not publish — would otherwise
/// have no test on the resolver at all, only on a rule extracted beside it.
///
/// ⚠ **It substitutes the two tables the RESOLVER reads, and nothing else.**
/// The institution display-name map is not in here: [`super::affiliation`]
/// reads `registry_private::INSTITUTIONS` directly, so a synthetic snapshot
/// cannot make an institution unpublished. That is why
/// `an_institution_the_registry_does_not_publish_is_a_mismatch_that_names_it`
/// uses `atlantis` — a slug genuinely absent from the real map — rather than
/// relying on this struct to withhold it. Widening the seam to the warning copy
/// would let a test show the user words the shipped build never produces, so
/// the narrower seam is the deliberate one.
struct RegistrySnapshot {
    /// Keys whose extensions must never be admitted to a public session.
    private: &'static [&'static str],
    /// Key → the institutions whose agreements that extension's data is under.
    ///
    /// A key **absent** from here declares nothing, which is
    /// [`ExtensionAffiliation::Any`]. A key present with an **empty** list
    /// permits nothing. The two are opposite answers; see [`affiliation_for`].
    affiliations: &'static [(&'static str, &'static [&'static str])],
}

/// The snapshot the running app resolves against.
const REGISTRY: RegistrySnapshot = RegistrySnapshot {
    private: super::registry_private::PRIVATE_EXTENSIONS,
    affiliations: super::registry_private::EXTENSION_AFFILIATIONS,
};

pub(crate) fn is_registry_private(id: &str) -> bool {
    REGISTRY.private.contains(&id) || super::registry_live::resolve(&[id.to_owned()]).is_some()
}

/// What the registry says about one installed extension: its tier, and — DR-26's
/// third axis — whose agreements its data is under.
///
/// The two travel together because they come from **one** resolution. Two
/// lookups would let them disagree about the same entry, and the disagreement
/// would be silent: a rename is invisible to a name-only affiliation lookup but
/// not to the config-aware tier resolver, so a connector holding UCSF PHI would
/// come back Private *and* unconstrained.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionClassification {
    pub tier: ProviderTier,
    pub affiliation: ExtensionAffiliation,
}

/// The single function implementing R11, both halves.
///
/// (i) **Nothing local can grant private.** The tier is resolved from the
///     compiled-in `registry_private::PRIVATE_EXTENSIONS` baseline, never from
///     `config.yaml` and never from the `.brxt` bundle — which self-declares
///     nothing the resolver reads. That baseline is a **generated** file:
///     `landing/scripts/build-registry.mjs` writes it from the `data-privacy` /
///     `data-extension-name` annotations on the BAAM cards, in the same run as
///     `landing/registry.json` and the desktop fallback snapshot, and its
///     `--check` mode fails CI when the three disagree.
/// (ii) **Anything not on BAAM is PUBLIC.** Fail-open, operator ruling. This is
///     the opposite fail direction from `Provider::tier`'s default and the
///     asymmetry is deliberate: an unknown model is a place data might *go*
///     (restrict it); an unknown extension is a place data might *come from*.
///
/// Reversing ruling (ii) later is a one-line change here, by design.
///
/// The daemon-owned marketplace reader supplies the second term of the design's
/// union: `PRIVATE_EXTENSIONS ∪ private(last_good_fetch)`. A valid live,
/// last-good, or embedded catalog may add private identities and tighten their
/// affiliation, while [`super::registry_live`] persists those additions and
/// never accepts a downgrade.
///
/// # Unioned, never replaced — Task 43, DR-23
///
/// DR-23: an extension's tier is **re-derived** from the registry, keyed on a
/// stable identifier, and never written onto the local config entry. That
/// identifier is the BAAM registry `id` the install recorded in
/// [`super::provenance`]. The config entry's own name stays as the fallback for
/// everything installed before that store existed, and for a `.brxt` dropped in
/// by hand, which carries no registry id at all.
///
/// The sources are **unioned**, not tried in order, and that is the
/// load-bearing choice:
///
///  * It closes the bug. Renaming `cdwagent` to `mystuff` in `config.yaml` made
///    this function answer Public, and Gates C, E, F1 and F2 all read this
///    answer — so a rename removed ENFORCEMENT, not a label.
///  * It cannot be turned into a downgrade. A record only ever ADDS a reason to
///    be Private, so forging one, corrupting the store, or deleting it outright
///    leaves the answer at least as restrictive as the config-name join that
///    shipped before. That is why the provenance file needs no gated writer —
///    DR-23's own argument that re-deriving removes the problem instead of
///    guarding it — and it is the same "raises and never lowers" rule Task 37
///    states for registry freshness.
///
/// ⚠ **A stale or absent registry never lowers anything either.** The compiled
/// snapshot remains the baseline, and the daemon's last-good/private-authority
/// records only add reasons to classify an identity as Private. A recorded id
/// no retained source publishes leaves the name-derived answer standing.
///
/// Since Brief 11 the receipt also carries the row's tier as the install read
/// it from the registry, so a private row that no build compiled, or that a
/// later registry drops, stays Private on this machine. It is still the
/// registry's answer, recorded at install, and it is one more term of the same
/// union: it raises a tier and narrows an affiliation, never the reverse.
///
/// ⚠ **A caller holding an `ExtensionConfig` must use
/// [`classify_extension_entry`] instead.** This name-only form cannot find a
/// record for an entry that was renamed after it was installed, because the
/// name is exactly what the rename changed; the config carries the install
/// directory, which it did not.
pub fn classify_extension(name: &str) -> ProviderTier {
    classify_extension_entry(name, None)
}

/// The resolver, for a caller that has the config as well as the key.
///
/// `key` is the name the caller is asking about — the extension manager's map
/// key, or the name a model named in `manage_extensions`. `config` is the entry
/// behind it when there is one; passing it is what lets a renamed entry still be
/// found, via the install directory in its arguments (see
/// [`super::provenance::registry_ids_for`]).
///
/// Private if **any** of these says so: the key, the config's own declared name,
/// or the registry id of the record found by either of those or by the install
/// directory. Anything else is Public — R11(ii), fail-open.
///
/// ⚠ **The residual, so this is not read as airtight.** The record lives in an
/// ordinary file in the config dir, and DR-17 descoped the filesystem barrier —
/// so renaming the entry AND deleting `extension-provenance.json` returns the
/// answer to the config-name join, which after a rename is Public. Two edits,
/// not one, and not a regression: before this task the rename alone sufficed.
/// It cannot be closed here without storing a tier, which is precisely what
/// DR-23 deleted. `docs/security/privacy-tiers.md` §5.3 states the bar at that
/// height and `the_residual_bar_is_a_rename_plus_removing_the_record` pins it.
pub fn classify_extension_entry(
    key: &str,
    config: Option<&crate::agents::extension::ExtensionConfig>,
) -> ProviderTier {
    resolve_extension(key, config).tier
}

/// **The** registry resolution: tier and affiliation for one config entry, in
/// one call.
///
/// [`classify_extension_entry`] is this function's `tier` field. A caller that
/// needs the affiliation must come here rather than look it up separately —
/// DR-26/Task 47: "affiliation rides the same resolution, in the same call. Two
/// lookups would let tier and affiliation disagree about the same extension."
pub fn resolve_extension(
    key: &str,
    config: Option<&crate::agents::extension::ExtensionConfig>,
) -> ExtensionClassification {
    resolve_extension_with(
        key,
        config,
        super::provenance::receipts_for,
        super::registry_live::resolve,
    )
}

/// The resolution with its two stores supplied: `receipts_for` is the
/// provenance join (by key, or by an install directory the config names) and
/// `resolve_live` the daemon's learned private authority.
///
/// Each receipt is read twice, for two things. Its registry id joins the
/// identities, as it always has. Its recorded tier (Brief 11) is applied last,
/// after the compiled set and the live authority: a private receipt raises the
/// answer to Private, and its institutions intersect with every other answer,
/// exactly as the live authority's do. So a row the registry later drops stays
/// Private on this machine, and a receipt never lowers or widens anything.
///
/// A receipt naming a retracted registry id
/// (`registry_live::RETRACTED_PRIVATE_EXTENSIONS`) raises nothing: neither the
/// compiled set nor the live authority holds that id private any more, and a
/// receipt an earlier build recorded from a registry that still listed it
/// private would otherwise keep it Private where every other reader says not.
fn resolve_extension_with(
    key: &str,
    config: Option<&crate::agents::extension::ExtensionConfig>,
    receipts_for: impl FnOnce(&[String], &[String]) -> Vec<super::provenance::ExtensionProvenance>,
    resolve_live: impl Fn(&[String]) -> Option<ExtensionAffiliation>,
) -> ExtensionClassification {
    let mut receipts = Vec::new();
    let (mut identities, direct_count) = identities_with(key, config, |keys, referenced| {
        receipts = receipts_for(keys, referenced);
        receipts
            .iter()
            .map(|receipt| receipt.registry_id.clone())
            .collect()
    });
    let mut compiled = resolve_identities_in(&REGISTRY, &identities);
    // The deployed registry can remember a private historical ID before a local
    // install ever receives a receipt. Apply its authority to projected names.
    let additional_ids: BTreeSet<_> = identities[..direct_count]
        .iter()
        .filter_map(|id| crate::config::extension_renames::rename_touching(id))
        .filter(|rename| !rename.previous_ids.is_empty())
        .flat_map(|rename| rename.ids())
        .filter(|id| !identities.iter().any(|known| known.as_str() == *id))
        .collect();
    for id in additional_ids {
        if is_private_key(&REGISTRY, id) {
            let affiliation = affiliation_for(&REGISTRY, &[id.to_owned()]);
            compiled = tighten_with_private_authority(compiled, affiliation);
        }
        identities.push(id.to_owned());
    }
    let learned = match resolve_live(&identities) {
        Some(affiliation) => tighten_with_private_authority(compiled, affiliation),
        None => compiled,
    };
    receipts
        .iter()
        .filter(|receipt| {
            receipt.private && !super::registry_live::is_retracted(&receipt.registry_id)
        })
        .fold(learned, |classification, receipt| {
            tighten_with_private_authority(classification, recorded_affiliation(receipt))
        })
}

/// The affiliation a private receipt recorded: the allowlist its row named,
/// an empty one included (it permits no institution), or no constraint when
/// the row named none. Only ever intersected with the rest.
fn recorded_affiliation(receipt: &super::provenance::ExtensionProvenance) -> ExtensionAffiliation {
    match &receipt.institutions {
        None => ExtensionAffiliation::Any,
        Some(ids) => {
            ExtensionAffiliation::institutions(ids.iter().map(|id| InstitutionId::new(id)))
        }
    }
}

fn tighten_with_private_authority(
    classification: ExtensionClassification,
    authority: ExtensionAffiliation,
) -> ExtensionClassification {
    ExtensionClassification {
        tier: ProviderTier::Private,
        affiliation: if classification.tier == ProviderTier::Private {
            restrict_affiliation(classification.affiliation, authority)
        } else {
            authority
        },
    }
}

/// The tier a build whose compiled private set is `private` gives `key`, when
/// `records` is the whole provenance store: the same identities and the same
/// join as [`resolve_extension`], with the set and the store supplied.
///
/// A test seam for a build that predates a rename. Such a build shares the
/// config folder (a lagging terminal CLI, an older desktop beside a newer one),
/// knows only the old id, and classifies the renamed entry by the provenance
/// record the rename leaves (`extension_rename`), so the test asks this
/// function rather than restating the join.
#[cfg(test)]
pub(crate) fn tier_with_records(
    private: &'static [&'static str],
    key: &str,
    config: Option<&crate::agents::extension::ExtensionConfig>,
    records: &std::collections::HashMap<String, super::provenance::ExtensionProvenance>,
) -> ProviderTier {
    let snapshot = RegistrySnapshot {
        private,
        affiliations: &[],
    };
    let (identities, _) = identities_with(key, config, |keys, referenced| {
        super::provenance::registry_ids_in(records, keys, referenced)
    });
    resolve_identities_in(&snapshot, &identities).tier
}

#[cfg(test)]
fn resolve_in(
    registry: &RegistrySnapshot,
    key: &str,
    config: Option<&crate::agents::extension::ExtensionConfig>,
) -> ExtensionClassification {
    let (identities, _) = identities_with(key, config, super::provenance::registry_ids_for);
    resolve_identities_in(registry, &identities)
}

fn resolve_identities_in(
    registry: &RegistrySnapshot,
    identities: &[String],
) -> ExtensionClassification {
    let tier = if identities.iter().any(|k| is_private_key(registry, k)) {
        ProviderTier::Private
    } else {
        ProviderTier::Public
    };
    ExtensionClassification {
        tier,
        affiliation: affiliation_for(registry, identities),
    }
}

fn restrict_affiliation(
    compiled: ExtensionAffiliation,
    live: ExtensionAffiliation,
) -> ExtensionAffiliation {
    match (compiled, live) {
        (ExtensionAffiliation::Any, affiliation) | (affiliation, ExtensionAffiliation::Any) => {
            affiliation
        }
        (
            ExtensionAffiliation::Institutions(compiled),
            ExtensionAffiliation::Institutions(live),
        ) => ExtensionAffiliation::Institutions(compiled.intersection(&live).copied().collect()),
    }
}

/// Every key this entry could be known by: the caller's key, the config's own
/// declared name, and the `name_to_key` reduction of every registry id recorded
/// for either of those or for an install directory the config's arguments name.
///
/// ⚠ **The provenance store is consulted unconditionally**, where the tier-only
/// resolver used to skip it once a name matched the private set. That shortcut
/// cannot survive affiliation: it stops at the first identity that proves
/// Private, so the affiliation would be whatever that one identity declared and
/// the answer would depend on which join matched first — the exact
/// first-match-wins bug `a_key_match_does_not_mask_an_install_directory_match`
/// was written to forbid. The cost is one `stat` of a config-dir file (the store
/// itself is stat-cached) for extensions that are already private by name, which
/// is the two the snapshot publishes.
///
/// Returns the registry identities and the length of the leading slice of
/// directly configured keys. A receipt identifies only the registry row it names.
fn identities_with(
    key: &str,
    config: Option<&crate::agents::extension::ExtensionConfig>,
    registry_ids_for: impl FnOnce(&[String], &[String]) -> Vec<String>,
) -> (Vec<String>, usize) {
    use crate::config::extensions::name_to_key;
    let mut keys = vec![name_to_key(key)];
    if let Some(config) = config {
        let declared = name_to_key(&config.name());
        if !keys.contains(&declared) {
            keys.push(declared);
        }
    }
    let direct_count = keys.len();
    let referenced = config.map(referenced_paths).unwrap_or_default();
    // ⚠ Looked up with the CONFIG keys only. Feeding recorded ids back in would
    // let one record reach another record's row, chaining identities the install
    // never claimed.
    for id in registry_ids_for(&keys, &referenced) {
        let id = name_to_key(&id);
        if !keys.contains(&id) {
            keys.push(id);
        }
    }
    (keys, direct_count)
}

/// The union of what every matched identity declares.
///
/// ⚠ **Over all matches, never the first**, for the reason Task 43 landed for
/// the tier: which join matches first is an accident of iteration order, and
/// the losing order is the dangerous one.
///
/// ⚠ **But the union does NOT fail closed here the way it does for the tier,
/// and the two must not be argued for with one sentence.** Union raises a tier
/// because Private is the restrictive end of that lattice. An
/// [`ExtensionAffiliation::Institutions`] set is an *allowlist*, so unioning
/// two of them makes the extension reachable from MORE institutions' models
/// without a warning. An entry whose `args` name another affiliated
/// extension's recorded install directory therefore acquires that extension's
/// institutions — raising its tier and relaxing its affiliation in one step —
/// and `config.yaml` is agent-writable. This is latent rather than live only
/// because every affiliated extension in the compiled snapshot is `ucsf`, so
/// every union that can be formed today is `{ucsf}`. The full statement, and
/// the ruling it still needs before Tasks 48-51 consume this field, is in
/// [`super::provenance`]'s header, where a reader goes looking for the reason a
/// forged record is harmless.
///
/// ⚠ **"Declared nothing" and "declared an empty allowlist" are different, and
/// the difference is the whole of Step 2.** An identity absent from the table
/// contributes no row and no institution; if *no* identity has a row the answer
/// is [`ExtensionAffiliation::Any`] — unconstrained, reachable from every
/// private model — which is the correct default for the many extensions under no
/// institutional agreement. A row that exists with an empty list permits
/// nothing. Collapsing the two (`institutions.is_empty() → Any`) turns a typo
/// into a granted flow, so the presence of a row is tracked separately from what
/// the row holds.
///
/// A public identity has no row, which is why a forged provenance record naming
/// a public registry id cannot erase a private name's institution: it adds an
/// identity that declares nothing, and nothing unions to nothing.
fn affiliation_for(registry: &RegistrySnapshot, identities: &[String]) -> ExtensionAffiliation {
    let mut declared = false;
    let mut institutions = BTreeSet::new();
    for (key, named) in registry.affiliations {
        if identities.iter().any(|identity| identity == key) {
            declared = true;
            // Interning takes a process-wide mutex, so it happens only for a row
            // that actually matched — a public extension pays nothing.
            institutions.extend(named.iter().map(|id| InstitutionId::new(id)));
        }
    }
    if declared {
        ExtensionAffiliation::Institutions(institutions)
    } else {
        ExtensionAffiliation::Any
    }
}

/// The filesystem paths a config names, for matching against a recorded
/// `install_dir`. Only `Stdio` carries any: it is the shape every `.brxt`
/// install writes (`uv run --directory <install_dir> <entry_point>`). The
/// arguments are compared **whole**, never parsed for a `--directory` flag — a
/// flag-parsing heuristic in a security path is right until an install path
/// spells it differently.
fn referenced_paths(config: &crate::agents::extension::ExtensionConfig) -> Vec<String> {
    match config {
        crate::agents::extension::ExtensionConfig::Stdio { args, .. } => args.clone(),
        _ => Vec::new(),
    }
}

/// Membership of the compiled marketplace snapshot, on an already-reduced key.
fn is_private_key(registry: &RegistrySnapshot, key: &str) -> bool {
    registry.private.contains(&key)
}

/// The compiled-in private set, by `name_to_key` key.
///
/// `registry_private` is a private module on purpose — nothing outside this
/// folder may *decide* a tier from the raw list, it must go through
/// [`classify_extension`]. This accessor exists for the one legitimate reader
/// that is not a classifier: the disclosure test in [`super::refusal`], which
/// asserts a refusal never names a member of the set the caller did not ask
/// about. A hand-written list there would stop tracking this one and the
/// assertion would go quietly vacuous.
pub fn private_extension_ids() -> impl Iterator<Item = &'static str> {
    super::registry_private::PRIVATE_EXTENSIONS.iter().copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::privacy::ProviderTier;

    /// The set itself, stated once where a human reads it.
    ///
    /// The test below asserts two members and a list of non-members, which an
    /// **extra** private entry passes — a generator bug that swept, say,
    /// `playwrightagent` into the set would go unnoticed there, and so would a
    /// hand edit. The set is small, deliberate and reviewed by name, so its
    /// exact value belongs in an assertion rather than in a comment.
    ///
    /// Each private extension is listed under both of its ids: `cdw` and
    /// `ucsfomop` were renamed from `cdwagent` and `ucsfomopagent`
    /// (`config/extension_renames.json`), and the generator emits the other
    /// end of each rename beside the card, so a store that still names the old
    /// id, or a lookup that forgets to resolve a name, keeps the private tier
    /// and loses only routing.
    ///
    /// gptr is not here. It was private (as `gptragent`, then `gptr`) from the
    /// November 2026 BAAM refresh until owner decision 63 (2026-12-05) made it
    /// public under both ids; `registry_live::RETRACTED_PRIVATE_EXTENSIONS`
    /// drops it from the authority a daemon learned before that.
    #[test]
    fn the_generated_set_contains_both_ids_of_each_private_extension() {
        assert_eq!(
            private_extension_ids().collect::<Vec<_>>(),
            vec!["cdw", "cdwagent", "ucsfomop", "ucsfomopagent"],
            "the compiled-in private set changed. It is generated from the \
             data-privacy annotations in landing/baam.html and the rename map in \
             crates/biorouter/src/config/extension_renames.json by \
             landing/scripts/build-registry.mjs. If that change is intended, \
             say so here; if it is not, the generator or the page is wrong"
        );
    }

    /// I1 of the gptr rename: an extension that was renamed is the same
    /// extension, so both of its ids resolve to one tier and one affiliation.
    ///
    /// Asked of the real resolver for every row of the real rename map, by name
    /// and through a config of either name launched from the old install folder
    /// and from the new one, because those are the shapes the stores hold
    /// between the rename and the start migration.
    #[test]
    fn every_rename_keeps_its_tier_and_affiliation_under_all_names() {
        let renames = crate::config::extension_renames::renames();
        assert!(
            !renames.is_empty(),
            "the rename map is empty, so this test asserts nothing"
        );
        for rename in renames {
            let expected = resolve_extension(&rename.to, None);
            for key in rename.ids() {
                assert_eq!(resolve_extension(key, None), expected, "{key}");
                for name in rename.ids() {
                    let dir =
                        format!("/home/researcher/.config/biorouter/extensions/rename-i1-{name}");
                    let config = uv_config(name, &dir);
                    assert_eq!(
                        resolve_extension(key, Some(&config)),
                        expected,
                        "key `{key}` with a config named `{name}`"
                    );
                }
            }
        }

        // Equality holds for two Public names too, so check one pair of each
        // tier explicitly. gptr is public under both ids since owner decision
        // 63 (2026-12-05); cdw is a private pair with a UCSF affiliation.
        let gptr = resolve_extension("gptr", None);
        assert_eq!(gptr.tier, ProviderTier::Public);
        assert_eq!(gptr.affiliation, ExtensionAffiliation::Any);
        assert_eq!(resolve_extension("gptragent", None), gptr);
        let cdw = resolve_extension("cdw", None);
        assert_eq!(cdw.tier, ProviderTier::Private);
        assert_eq!(cdw.affiliation, owned_by(&["ucsf"]));
        assert_eq!(resolve_extension("cdwagent", None), cdw);
    }

    /// Gate C's own predicate, for every tool the renamed gptr offers, under
    /// its current and its old prefix. gptr is public (owner decision 63,
    /// 2026-12-05), so neither a public nor a private caller is refused under
    /// either spelling.
    #[test]
    fn a_gptr_tool_of_either_name_reaches_a_public_caller() {
        use crate::config::extension_renames::{current_tool_name, tool_name_spellings};
        use crate::privacy::refusal::privacy_refusal;
        for tool in ["gptr__sessions", "gptr__inspect", "gptr__r"] {
            let spellings: Vec<String> = tool_name_spellings(tool)
                .into_iter()
                .map(|alias| alias.into_owned())
                .collect();
            assert!(
                spellings.iter().any(|s| s.starts_with("gptragent__")),
                "{tool} must have an old spelling: {spellings:?}"
            );
            for spelling in &spellings {
                assert_eq!(current_tool_name(spelling), tool);
                let (prefix, _) = spelling.split_once("__").expect("a prefixed tool name");
                let class = resolve_extension(prefix, None);
                assert_eq!(class.tier, ProviderTier::Public, "{spelling}");
                for caller in [ProviderTier::Public, ProviderTier::Private] {
                    assert!(
                        privacy_refusal(prefix, class.tier, caller).is_none(),
                        "{spelling} must be callable from a {caller:?} caller"
                    );
                }
            }
        }
    }

    /// The same predicate for a renamed PRIVATE extension: a public caller is
    /// refused under the current and the old prefix, a private caller under
    /// neither, so the refusal follows the tier and not a quirk of one
    /// spelling.
    #[test]
    fn a_private_tool_of_either_name_is_refused_to_a_public_caller() {
        use crate::config::extension_renames::tool_name_spellings;
        use crate::privacy::refusal::privacy_refusal;
        for tool in ["cdw__run_query", "ucsfomop__run_query"] {
            let spellings: Vec<String> = tool_name_spellings(tool)
                .into_iter()
                .map(|alias| alias.into_owned())
                .collect();
            assert_eq!(spellings.len(), 2, "{tool} must have an old spelling");
            for spelling in &spellings {
                let (prefix, _) = spelling.split_once("__").expect("a prefixed tool name");
                let class = resolve_extension(prefix, None);
                assert!(
                    privacy_refusal(prefix, class.tier, ProviderTier::Public).is_some(),
                    "{spelling} must be refused to a public caller"
                );
                assert!(
                    privacy_refusal(prefix, class.tier, ProviderTier::Private).is_none(),
                    "{spelling} must be callable from a private caller"
                );
            }
        }
    }

    /// A daemon that loaded a registry from before owner decision 63 learned
    /// gptr as private under both ids, and that authority only raises. The
    /// retraction list is what lets such a machine treat gptr as public: the
    /// learned entries are present and the resolver still answers Public.
    #[test]
    fn learned_private_authority_for_gptr_no_longer_counts() {
        super::super::registry_live::insert_test_authority("gptr", None);
        super::super::registry_live::insert_test_authority("gptragent", None);
        for id in ["gptr", "gptragent", "GptrAgent"] {
            let class = resolve_extension(id, None);
            assert_eq!(class.tier, ProviderTier::Public, "{id}");
            assert!(!is_registry_private(
                &crate::config::extensions::name_to_key(id)
            ));
        }
    }

    /// The key has to survive both reductions on the way in and come out the
    /// same, or the set holds a spelling the running app never produces.
    ///
    /// `classify_extension` applies `name_to_key`; the extension manager applies
    /// `normalize` to the installed config entry's name before storing it. The
    /// two agree only on ASCII letters, digits, `_` and `-`. The generator
    /// refuses a name outside that set — this is the same invariant asserted
    /// from the consuming side, so a hand-edited key cannot reintroduce it.
    #[test]
    fn every_key_survives_both_reductions_unchanged() {
        for key in private_extension_ids() {
            assert_eq!(
                crate::config::extensions::name_to_key(key),
                key,
                "{key} is not already in name_to_key form, so classify_extension can never match it"
            );
            assert_eq!(
                crate::agents::normalize(key),
                key,
                "the extension manager would store {key} under a different name, \
                 so the tier lookup would miss it and the extension would classify Public"
            );
        }
    }

    #[test]
    fn the_private_set_is_exactly_the_two_the_registry_publishes() {
        use crate::privacy::ProviderTier::{Private, Public};
        assert_eq!(resolve_in(&REGISTRY, "ucsfomopagent", None).tier, Private);
        assert_eq!(resolve_in(&REGISTRY, "cdwagent", None).tier, Private);

        // R11(ii): anything not on BAAM is PUBLIC. Fail-open, by operator ruling.
        // `medcp` is enabled on the operator's own machine with CLINICAL_RECORDS_*
        // against a clinical MSSQL backend and stays fully callable — the badge is
        // a statement about provenance, not about the data behind the connector.
        for name in [
            "medcp",
            "msbaseagent",
            "spokeagent",
            "spokeagent-0.4.1",
            "developer",
            "memory",
            "knowledge",
            "a2ui",
            "autovisualiser",
            "autovisualizer",
            "computercontroller",
            "webdocuments",
            "agent_drafter",
            "todo",
            "chatrecall",
            "extensionmanager",
            "skills",
            "code_execution",
            "appcontrol",
            "datasql",
            "files",
            "compute",
            "evidence",
            "something-nobody-has-published",
        ] {
            assert_eq!(resolve_in(&REGISTRY, name, None).tier, Public, "{name}");
        }
    }

    #[test]
    fn live_registry_authority_can_raise_but_never_lower_classification() {
        super::super::registry_live::insert_test_authority(
            "live-private-fixture",
            Some(BTreeSet::from(["ucsf".to_owned()])),
        );
        let classification = resolve_extension("live-private-fixture", None);
        assert_eq!(classification.tier, ProviderTier::Private);
        assert_eq!(classification.affiliation, owned_by(&["ucsf"]));

        super::super::registry_live::insert_test_authority("live-private-fixture", None);
        assert_eq!(
            resolve_extension("live-private-fixture", None),
            classification,
            "an unconstrained or public-looking refresh cannot lower learned authority"
        );
    }

    #[test]
    fn classification_is_case_and_whitespace_insensitive_the_way_the_key_is() {
        // `name_to_key` (config/extensions.rs:23) strips whitespace and lowercases,
        // then `normalize()` (extension_manager.rs) preserves `_`. The tier
        // must be resolved on the SAME key the manager stores, or a config entry
        // named "UCSFOMOPAgent" installs Private under one rule and Public under
        // the other.
        assert_eq!(classify_extension("UCSFOMOPAgent"), ProviderTier::Private);
        assert_eq!(classify_extension(" ucsfomopagent "), ProviderTier::Private);
    }

    // ----------------------------------------------------------------------
    // Task 43 / DR-23: the tier is re-derived from the registry, keyed on the
    // stable id the install recorded — never on the local config name alone.
    //
    // Every test below states its provenance through
    // `provenance::insert_test_record`, which is additive and keyed on a name
    // no other test uses, so these do not have to be serialised against each
    // other or against the file-backed store.
    // ----------------------------------------------------------------------

    /// A `.brxt` bundle whose installed name is not the registry id it came
    /// from — the situation `spokeagent-0.4.1` already puts the real catalogue
    /// in — is classified from the id, not from the name.
    #[test]
    fn an_install_name_that_differs_from_the_registry_id_is_still_private() {
        super::super::provenance::insert_test_record("clinical-0.5.1", "cdwagent");
        assert_eq!(
            classify_extension("clinical-0.5.1"),
            ProviderTier::Private,
            "the installed name is not the registry id, and the id is what decides"
        );
    }

    /// The registry may publish the id in either spelling the bundle uses, so
    /// the recorded id goes through the same `name_to_key` reduction the
    /// compiled set is stated in.
    #[test]
    fn a_recorded_id_is_reduced_the_same_way_the_set_is() {
        super::super::provenance::insert_test_record("clinical-0.5.2", "CDWAgent");
        assert_eq!(classify_extension("clinical-0.5.2"), ProviderTier::Private);
    }

    /// **The bug DR-23 exists to close, at the resolver.**
    ///
    /// ⚠ The rename changes BOTH the map key and the entry's own `name`, so a
    /// record found by key alone is not found at all — which is why the record
    /// carries the install directory and the resolver is handed the config. The
    /// name-only [`classify_extension`] therefore still answers Public here, and
    /// that asymmetry is asserted rather than described: it is the reason every
    /// gate had to move to `classify_extension_entry`.
    #[test]
    fn a_renamed_private_extension_is_still_private_through_its_install_directory() {
        use crate::agents::extension::{Envs, ExtensionConfig};
        // ⚠ A directory no other test records. `provenance::test_records` is
        // process-global and additive, so a shared one lends this fixture's
        // registry id to someone else's and both go green on provenance only one
        // of them stated.
        let install_dir = "/home/researcher/.config/biorouter/extensions/CDWAgentResolverFixture";
        super::super::provenance::insert_test_record_at(
            "cdwagent-before-the-rename",
            "cdwagent",
            Some(install_dir),
        );
        let renamed = ExtensionConfig::Stdio {
            name: "mystuff".to_string(),
            description: "renamed by hand in config.yaml".to_string(),
            cmd: "uv".to_string(),
            args: vec![
                "run".to_string(),
                "--directory".to_string(),
                install_dir.to_string(),
                "server.py".to_string(),
            ],
            envs: Envs::default(),
            env_keys: vec![],
            timeout: Some(300),
            bundled: None,
            available_tools: vec![],
        };

        assert_eq!(
            classify_extension_entry("mystuff", Some(&renamed)),
            ProviderTier::Private,
            "renaming the entry moved the name, not the directory the install unpacked into"
        );
        assert_eq!(
            classify_extension("mystuff"),
            ProviderTier::Public,
            "the name-only form cannot see the install directory, so a caller holding a config \
             must pass it, and this is why"
        );
    }

    /// The install-directory match is EXACT, over whole arguments. A config that
    /// merely mentions a similar path — a sibling directory, or the extensions
    /// root itself — must not inherit a neighbour's registry id.
    #[test]
    fn a_neighbouring_path_does_not_inherit_the_recorded_id() {
        use crate::agents::extension::{Envs, ExtensionConfig};
        let install_dir = "/home/researcher/.config/biorouter/extensions/ClinicalNeighbour";
        super::super::provenance::insert_test_record_at(
            "clinical-neighbour",
            "cdwagent",
            Some(install_dir),
        );
        let unrelated = ExtensionConfig::Stdio {
            name: "somethingelse".to_string(),
            description: "a different extension entirely".to_string(),
            cmd: "uv".to_string(),
            args: vec![
                "run".to_string(),
                "--directory".to_string(),
                format!("{install_dir}-v2"),
                "server.py".to_string(),
            ],
            envs: Envs::default(),
            env_keys: vec![],
            timeout: Some(300),
            bundled: None,
            available_tools: vec![],
        };
        assert_eq!(
            classify_extension_entry("somethingelse", Some(&unrelated)),
            ProviderTier::Public
        );
    }

    /// **Step 2, first direction.** Provenance may only RAISE. A record naming
    /// a public registry id cannot un-private a name the compiled set knows —
    /// otherwise writing one line into the provenance store would be a
    /// downgrade, and the whole point of re-deriving is that there is no stored
    /// value to forge.
    #[test]
    fn a_public_recorded_id_cannot_lower_a_private_name() {
        super::super::provenance::insert_test_record("cdwagent", "playwrightagent");
        assert_eq!(classify_extension("cdwagent"), ProviderTier::Private);
    }

    /// **Step 2, second direction.** A registry with no entry for the recorded
    /// id retains what is already known rather than defaulting to public.
    #[test]
    fn an_unknown_recorded_id_retains_the_name_derived_tier() {
        super::super::provenance::insert_test_record("ucsfomopagent", "an-id-nobody-publishes");
        assert_eq!(classify_extension("ucsfomopagent"), ProviderTier::Private);
    }

    /// **Step 0's admitted gap, asserted rather than described.** An extension
    /// installed before this task recorded no provenance at all, so it can only
    /// be joined the old way — on its config name. Renaming one of those still
    /// loses the tier, and the fallback is a documented fallback rather than a
    /// silent one.
    #[test]
    fn without_a_record_the_join_is_still_the_name_join() {
        assert_eq!(
            classify_extension("renamed-with-no-record"),
            ProviderTier::Public
        );
    }

    // ----------------------------------------------------------------------
    // Task 47 / DR-26: affiliation, resolved from the same registry read as the
    // tier.
    //
    // Two lookups would let tier and affiliation disagree about one extension —
    // the renamed entry below is exactly where they would, since the rename
    // moves the name and not the install directory. So there is one resolver,
    // and these tests read both fields out of one call.
    //
    // Several rows cannot be exercised against the real snapshot, whose only two
    // private extensions are both UCSF-tagged. Those use a synthetic
    // `RegistrySnapshot` through `resolve_in` — the same code path, a different
    // catalog — rather than testing a hand-extracted rule that the resolver
    // might not be the one using.
    // ----------------------------------------------------------------------

    use crate::privacy::affiliation::{
        compatible, cross_affiliation_warning, ExtensionAffiliation, InstitutionId,
        ModelAffiliation,
    };

    fn inst(name: &str) -> InstitutionId {
        InstitutionId::new(name)
    }

    fn owned_by(names: &[&str]) -> ExtensionAffiliation {
        ExtensionAffiliation::institutions(names.iter().map(|n| inst(n)))
    }

    /// A `.brxt`-shaped config: `uv run --directory <install_dir> server.py`.
    fn uv_config(name: &str, install_dir: &str) -> crate::agents::extension::ExtensionConfig {
        use crate::agents::extension::{Envs, ExtensionConfig};
        ExtensionConfig::Stdio {
            name: name.to_string(),
            description: "fixture".to_string(),
            cmd: "uv".to_string(),
            args: vec![
                "run".to_string(),
                "--directory".to_string(),
                install_dir.to_string(),
                "server.py".to_string(),
            ],
            envs: Envs::default(),
            env_keys: vec![],
            timeout: Some(300),
            bundled: None,
            available_tools: vec![],
        }
    }

    /// The generated table, stated once where a human reads it — the same
    /// reasoning as `the_generated_set_contains_both_ids_of_each_private_extension`. An assertion
    /// that merely checked `cdwagent` is UCSF would pass while a generator bug
    /// tagged a third extension, or dropped an institution from the map that the
    /// warning copy needs.
    #[test]
    fn projected_extension_inherits_live_authority_without_joining_alias_receipts() {
        let current = "chemoinformatics-tools";
        let config = uv_config(current, "/fixtures/current-package");
        for historical in ["chemoinformaticsagent", "chemoinformatics"] {
            let classification = resolve_extension_with(
                current,
                Some(&config),
                |keys, _paths| {
                    assert_eq!(keys, [current.to_owned()]);
                    Vec::new()
                },
                |keys| {
                    keys.iter()
                        .any(|key| key == historical)
                        .then(|| owned_by(&["ucsf"]))
                },
            );
            assert_eq!(classification.tier, ProviderTier::Private, "{historical}");
            assert_eq!(
                classification.affiliation,
                owned_by(&["ucsf"]),
                "{historical}"
            );
        }
    }

    #[test]
    fn a_receipt_does_not_import_authority_from_other_spellings_of_its_registry_id() {
        let classification = resolve_extension_with(
            "unrelated-fixture",
            None,
            |_, _| {
                vec![super::super::provenance::ExtensionProvenance {
                    registry_id: "chemoinformatics-tools".to_owned(),
                    ..Default::default()
                }]
            },
            |keys| {
                assert!(!keys.iter().any(|key| key == "chemoinformatics"));
                None
            },
        );
        assert_eq!(classification.tier, ProviderTier::Public);
    }

    #[test]
    fn the_generated_affiliation_table_contains_both_ids_of_each_ucsf_extension() {
        assert_eq!(
            super::super::registry_private::EXTENSION_AFFILIATIONS,
            &[
                ("cdw", &["ucsf"] as &[&str]),
                ("cdwagent", &["ucsf"]),
                ("ucsfomop", &["ucsf"]),
                ("ucsfomopagent", &["ucsf"]),
            ],
            "the compiled-in affiliation table changed. It is generated from the \
             data-affiliation annotations in landing/baam.html by \
             landing/scripts/build-registry.mjs"
        );
        assert_eq!(
            super::super::registry_private::INSTITUTIONS,
            &[("ucsf", "UCSF")],
            "the institution display-name map changed; DR-26's warning renders from it"
        );
    }

    /// Affiliation only ever qualifies a PRIVATE extension — "under whose
    /// agreements" is a question that arises once data is private. A row keyed
    /// on something the private set does not publish would be dead weight the
    /// resolver could never reach, and is more likely a mis-keyed row that was
    /// meant to constrain a real connector.
    #[test]
    fn every_affiliated_key_is_a_key_the_private_set_publishes() {
        for (key, _) in super::super::registry_private::EXTENSION_AFFILIATIONS {
            assert!(
                private_extension_ids().any(|k| k == *key),
                "{key} declares an affiliation but is not in the private set"
            );
        }
    }

    /// Every institution the table names has a display name, or DR-26's
    /// requirement that the warning NAME both institutions degrades to a raw
    /// slug for a connector this build ships.
    #[test]
    fn every_institution_the_table_names_has_a_display_name() {
        for (key, institutions) in super::super::registry_private::EXTENSION_AFFILIATIONS {
            for id in *institutions {
                assert!(
                    crate::privacy::affiliation::institution_display_name(inst(id)).is_some(),
                    "{key} names institution {id:?}, which has no display name to warn with"
                );
            }
        }
    }

    /// **Step 3, first assertion.** A UCSF-tagged extension is still `ucsf` when
    /// the registry is taken away.
    ///
    /// ⚠ In Rust "take the registry away" cannot mean a failed fetch: there is
    /// no fetch. The compiled snapshot IS the registry here, linked into the
    /// binary, so "unreachable registry retains" holds by construction. What can
    /// still go missing or lie are the three inputs below, and none of them may
    /// lower the answer.
    #[test]
    fn a_ucsf_extension_keeps_its_affiliation_when_its_provenance_does_not_help() {
        // (a) No provenance record at all — the join is the name join, which is
        //     what every pre-Task-43 install has.
        let resolved = resolve_extension("cdwagent", None);
        assert_eq!(resolved.tier, ProviderTier::Private);
        assert_eq!(resolved.affiliation, owned_by(&["ucsf"]));

        // (b) A recorded id the snapshot does not publish. It contributes no
        //     institution and must not displace the name-derived one.
        //     ⚠ Deliberately the same (key, id) pair as
        //     `an_unknown_recorded_id_retains_the_name_derived_tier`:
        //     `test_records` is process-global, so two records under one key must
        //     agree rather than race.
        super::super::provenance::insert_test_record("ucsfomopagent", "an-id-nobody-publishes");
        let resolved = resolve_extension("ucsfomopagent", None);
        assert_eq!(resolved.tier, ProviderTier::Private);
        assert_eq!(resolved.affiliation, owned_by(&["ucsf"]));

        // (c) A recorded PUBLIC id against a name the snapshot knows as private.
        //     A public extension declares no affiliation, so a resolver that
        //     treated "some identity declares nothing" as unconstrained would
        //     answer `Any` here and silently clear the flow. Same pairing rule
        //     as (b).
        //
        //     ⚠ It does NOT also catch a last-match-wins resolver, which an
        //     earlier version of this comment claimed: `playwrightagent`
        //     contributes no row at all, so it is never a *matching* row and
        //     taking the last one still yields `ucsf`. Iteration order is pinned
        //     by `affiliation_unions_over_every_matched_identity`, where two
        //     identities really do both have rows. One assertion, one mutation.
        super::super::provenance::insert_test_record("cdwagent", "playwrightagent");
        let resolved = resolve_extension("cdwagent", None);
        assert_eq!(resolved.tier, ProviderTier::Private);
        assert_eq!(
            resolved.affiliation,
            owned_by(&["ucsf"]),
            "a public identity declares nothing; it must not erase the private one's institution"
        );
    }

    /// **Why affiliation had to ride the config-aware resolution.** A rename
    /// rewrites both the map key and the entry's own `name`, so a name-only
    /// affiliation lookup answers `Any` — an unconstrained extension every
    /// private model may reach — for a connector holding UCSF PHI. The tier and
    /// the affiliation come out of ONE call, so they cannot disagree about it.
    #[test]
    fn a_renamed_private_extension_keeps_both_its_tier_and_its_affiliation() {
        // ⚠ An install directory no other test records; see `test_records`.
        let install_dir =
            "/home/researcher/.config/biorouter/extensions/CDWAgentAffiliationFixture";
        super::super::provenance::insert_test_record_at(
            "cdwagent-before-the-affiliation-rename",
            "cdwagent",
            Some(install_dir),
        );
        let renamed = uv_config("mystuff-affiliation", install_dir);

        let resolved = resolve_extension("mystuff-affiliation", Some(&renamed));
        assert_eq!(resolved.tier, ProviderTier::Private);
        assert_eq!(
            resolved.affiliation,
            owned_by(&["ucsf"]),
            "the rename moved the name, not the directory the install unpacked into"
        );
    }

    /// A public extension is unconstrained, because affiliation is a question
    /// about private data. This is the row that must NOT become a mismatch.
    ///
    /// The premise is asserted rather than assumed: without the first two
    /// assertions this test says nothing about *public extensions* in
    /// particular, since a name nobody has ever published (`"zzz"`) would pass
    /// it identically. `playwrightagent` is a real BAAM extension the snapshot
    /// classifies Public, which is the case that has to stay unconstrained — a
    /// marketplace connector, installed and enabled, that no institution's
    /// agreements cover.
    #[test]
    fn a_public_extension_declares_no_affiliation() {
        assert!(
            !private_extension_ids().any(|k| k == "playwrightagent"),
            "this says something about a PUBLIC extension only while it is one"
        );
        assert!(
            !super::super::registry_private::EXTENSION_AFFILIATIONS
                .iter()
                .any(|(key, _)| *key == "playwrightagent"),
            "...and about an UNAFFILIATED one only while it has no row"
        );

        let resolved = resolve_extension("playwrightagent", None);
        assert_eq!(resolved.tier, ProviderTier::Public);
        assert_eq!(resolved.affiliation, ExtensionAffiliation::Any);
        // ...so an institution's model reaches it with no warning, which is the
        // consequence that would actually be felt if this regressed.
        assert!(compatible(
            &ModelAffiliation::institution(inst("ucsf")),
            &resolved.affiliation
        ));
    }

    // ---- The rows the real snapshot cannot exercise ------------------------

    /// **Step 3, second assertion.** A private extension with no
    /// `affiliation` is `Any`.
    ///
    /// The tree's two private extensions are both UCSF-tagged, so this row has
    /// no representative in the real catalog — and it is the row that decides
    /// whether every unconstrained connector becomes a cross-institutional
    /// warning on the day this ships. `private-no-affiliation.html` pins the
    /// generator's half (no row emitted); this pins the resolver's.
    #[test]
    fn an_untagged_private_extension_is_unconstrained_not_a_mismatch() {
        const SNAPSHOT: RegistrySnapshot = RegistrySnapshot {
            private: &["untaggedagent"],
            affiliations: &[],
        };
        let resolved = resolve_in(&SNAPSHOT, "UntaggedAgent", None);
        assert_eq!(resolved.tier, ProviderTier::Private);
        assert_eq!(resolved.affiliation, ExtensionAffiliation::Any);
        // ...and therefore reachable from an institution's model without a warning.
        assert!(compatible(
            &ModelAffiliation::institution(inst("ucsf")),
            &resolved.affiliation
        ));
    }

    /// **Step 3, third assertion.** An affiliation naming an institution the
    /// registry does not publish is a **mismatch**, and the warning surfaces the
    /// raw id.
    ///
    /// Failing open on a typo is how a real constraint disappears: `atlantis`
    /// has no display name, and a resolver that dropped what it could not name
    /// would turn a constrained connector into an unconstrained one.
    #[test]
    fn an_institution_the_registry_does_not_publish_is_a_mismatch_that_names_it() {
        const SNAPSHOT: RegistrySnapshot = RegistrySnapshot {
            private: &["atlantisagent"],
            affiliations: &[("atlantisagent", &["atlantis"])],
        };
        let resolved = resolve_in(&SNAPSHOT, "AtlantisAgent", None);
        assert_eq!(resolved.tier, ProviderTier::Private);
        assert_eq!(resolved.affiliation, owned_by(&["atlantis"]));

        let bound = ModelAffiliation::institution(inst("ucsf"));
        assert!(
            !compatible(&bound, &resolved.affiliation),
            "an institution the registry cannot name must not be silently cleared"
        );
        let warning = cross_affiliation_warning(bound, "AtlantisAgent", &resolved.affiliation)
            .expect("a mismatch must produce a warning");
        assert!(
            warning.contains("atlantis"),
            "the warning must surface the raw id: {warning}"
        );
        assert!(
            warning.contains("UCSF"),
            "the warning must also name the institution the model is bound to: {warning}"
        );
    }

    /// An explicitly EMPTY allowlist permits nothing, and is not `Any`.
    ///
    /// The generator refuses `data-affiliation=""`, so this cannot arrive from
    /// `baam.html` — it is the hand-edit direction, and it must fail closed. A
    /// resolver written as "no institutions collected → unconstrained" reads an
    /// empty allowlist as a granted flow, which is the one mistake DR-26 calls
    /// out about conflating the two.
    #[test]
    fn an_explicitly_empty_allowlist_is_not_unconstrained() {
        const SNAPSHOT: RegistrySnapshot = RegistrySnapshot {
            private: &["emptyallowlistagent"],
            affiliations: &[("emptyallowlistagent", &[])],
        };
        let resolved = resolve_in(&SNAPSHOT, "EmptyAllowlistAgent", None);
        assert_ne!(resolved.affiliation, ExtensionAffiliation::Any);
        assert!(!compatible(
            &ModelAffiliation::institution(inst("ucsf")),
            &resolved.affiliation
        ));
    }

    /// **The union is over ALL matching identities, never the first.** Task 43
    /// learned this for the tier (`a_key_match_does_not_mask_an_install_directory_match`);
    /// affiliation inherits it exactly, so a base matching several institutions
    /// carries all of them rather than whichever join happened to match first.
    #[test]
    fn affiliation_unions_over_every_matched_identity() {
        const SNAPSHOT: RegistrySnapshot = RegistrySnapshot {
            private: &["unionfixturea", "unionfixtureb"],
            affiliations: &[("unionfixturea", &["alpha"]), ("unionfixtureb", &["beta"])],
        };
        // ⚠ An install directory no other test records; see `test_records`.
        let install_dir = "/home/researcher/.config/biorouter/extensions/UnionAffiliationFixture";
        super::super::provenance::insert_test_record_at(
            "union-affiliation-fixture",
            "unionfixtureb",
            Some(install_dir),
        );
        // Named for one private extension, launched out of another's directory.
        let config = uv_config("Union Fixture A", install_dir);

        let resolved = resolve_in(&SNAPSHOT, "unionfixturea", Some(&config));
        assert_eq!(resolved.tier, ProviderTier::Private);
        assert_eq!(
            resolved.affiliation,
            owned_by(&["alpha", "beta"]),
            "the key match and the install-directory match are both identities of this entry"
        );
    }

    // ----------------------------------------------------------------------
    // Brief 11: the install receipt records the row's tier. Every id here is
    // invented, and a compiled row is read from the generated table rather
    // than named.
    // ----------------------------------------------------------------------

    use super::super::provenance::ExtensionProvenance;

    /// A receipt naming `institutions`, or naming no allowlist when the slice
    /// is empty. A receipt whose allowlist is present and empty is read from
    /// its stored shape instead (`a_receipt_that_permits_no_institution_permits_none`).
    fn receipt(
        registry_id: &str,
        install_dir: Option<&str>,
        private: bool,
        institutions: &[&str],
    ) -> ExtensionProvenance {
        ExtensionProvenance {
            registry_id: registry_id.to_owned(),
            install_dir: install_dir.map(str::to_owned),
            private,
            institutions: (!institutions.is_empty())
                .then(|| institutions.iter().map(|id| (*id).to_owned()).collect()),
            ..Default::default()
        }
    }

    /// Whether `narrowed` permits no institution that `wider` does not.
    fn permits_no_more_than(narrowed: &ExtensionAffiliation, wider: &ExtensionAffiliation) -> bool {
        match (narrowed, wider) {
            (_, ExtensionAffiliation::Any) => true,
            (ExtensionAffiliation::Any, ExtensionAffiliation::Institutions(_)) => false,
            (
                ExtensionAffiliation::Institutions(narrowed),
                ExtensionAffiliation::Institutions(wider),
            ) => narrowed.is_subset(wider),
        }
    }

    /// A row no copy of the registry lists any more, and that no build
    /// compiled, stays Private on the strength of its receipt alone, through
    /// the same join as every other receipt: by key, or by the install
    /// directory a rename cannot move.
    #[test]
    fn the_recorded_tier_survives_a_registry_that_drops_the_row() {
        let dir = "/fixtures/brief-eleven/extensions/example-private";
        let records = std::collections::HashMap::from([(
            "example-private".to_owned(),
            receipt("example-private", Some(dir), true, &["example-institution"]),
        )]);
        let join = |keys: &[String], referenced: &[String]| {
            super::super::provenance::receipts_in(&records, keys, referenced)
        };
        let dropped = |_: &[String]| None;

        let installed = uv_config("example-private", dir);
        let found = resolve_extension_with("example-private", Some(&installed), join, dropped);
        assert_eq!(found.tier, ProviderTier::Private);
        assert_eq!(found.affiliation, owned_by(&["example-institution"]));

        let renamed = uv_config("example-renamed", dir);
        assert_eq!(
            resolve_extension_with("example-renamed", Some(&renamed), join, dropped),
            found,
            "a renamed entry still launches from the recorded directory"
        );

        let public_dir = "/fixtures/brief-eleven/extensions/example-public";
        let public_records = std::collections::HashMap::from([(
            "example-public".to_owned(),
            receipt("example-public", Some(public_dir), false, &[]),
        )]);
        let public = resolve_extension_with(
            "example-public",
            Some(&uv_config("example-public", public_dir)),
            |keys, referenced| {
                super::super::provenance::receipts_in(&public_records, keys, referenced)
            },
            dropped,
        );
        assert_eq!(public.tier, ProviderTier::Public);
        assert_eq!(public.affiliation, ExtensionAffiliation::Any);

        // A private receipt keyed at an id raises that id's tier through the
        // resolver, by key. The registry-id check reads the compiled set and
        // the live authority only, as on main, so the same receipt leaves its
        // answer alone.
        super::super::provenance::insert_test_receipt(
            "example-private-survives",
            receipt("example-private-survives", None, true, &[]),
        );
        super::super::provenance::insert_test_receipt(
            "example-public-survives",
            receipt("example-public-survives", None, false, &[]),
        );
        assert_eq!(
            resolve_extension("example-private-survives", None).tier,
            ProviderTier::Private,
            "the receipt keyed at the id did not raise its tier"
        );
        assert_eq!(
            resolve_extension("example-public-survives", None).tier,
            ProviderTier::Public
        );
        assert!(
            !is_registry_private("example-private-survives"),
            "the registry-id check read a receipt, which main's does not"
        );
        assert!(!is_registry_private("example-public-survives"));
    }

    /// A receipt only raises. One from a public row, or from an app that
    /// recorded no tier, leaves a compiled private row exactly as it was; a
    /// private one naming other institutions narrows it and never widens it.
    #[test]
    fn a_receipt_never_lowers_a_compiled_private_entry() {
        assert!(
            !REGISTRY.private.is_empty(),
            "the generated table holds no private row to test against"
        );
        for &compiled in REGISTRY.private {
            let without = resolve_extension_with(compiled, None, |_, _| Vec::new(), |_| None);
            assert_eq!(without.tier, ProviderTier::Private, "{compiled}");

            let public = receipt(compiled, None, false, &[]);
            assert_eq!(
                resolve_extension_with(compiled, None, |_, _| vec![public], |_| None),
                without,
                "{compiled}"
            );

            let elsewhere = receipt(compiled, None, true, &["example-institution"]);
            let narrowed = resolve_extension_with(compiled, None, |_, _| vec![elsewhere], |_| None);
            assert_eq!(narrowed.tier, ProviderTier::Private, "{compiled}");
            assert!(
                narrowed.affiliation.allowlist_names().is_some(),
                "{compiled}: a receipt naming an institution left the row unconstrained"
            );
            assert!(
                permits_no_more_than(&narrowed.affiliation, &without.affiliation),
                "{compiled}: a receipt widened the compiled affiliation"
            );
            assert!(is_registry_private(compiled), "{compiled}");
        }
    }

    /// Institutions from a receipt intersect with every other answer, as the
    /// live authority's already do, and never union in.
    #[test]
    fn receipt_institutions_narrow_and_never_widen() {
        let a = "example-institution-a";
        let b = "example-institution-b";
        let c = "example-institution-c";
        let cases = [
            // The live authority names {a, b}; the receipt names {b, c}.
            (
                Some(owned_by(&[a, b])),
                vec![receipt("example-private", None, true, &[b, c])],
                owned_by(&[b]),
            ),
            // Disjoint: the answer permits nothing, never {a, c}.
            (
                Some(owned_by(&[a])),
                vec![receipt("example-private", None, true, &[c])],
                owned_by(&[]),
            ),
            // The live authority constrains nothing; the receipt narrows it.
            (
                Some(ExtensionAffiliation::Any),
                vec![receipt("example-private", None, true, &[c])],
                owned_by(&[c]),
            ),
            // A receipt naming no institution never widens a constrained row.
            (
                Some(owned_by(&[a])),
                vec![receipt("example-private", None, true, &[])],
                owned_by(&[a]),
            ),
            // Two receipts, one by key and one by directory, intersect too.
            (
                None,
                vec![
                    receipt("example-private", None, true, &[a, b]),
                    receipt("example-private-other", None, true, &[b, c]),
                ],
                owned_by(&[b]),
            ),
            // No other answer, and a receipt naming no institution: Private, unconstrained.
            (
                None,
                vec![receipt("example-private", None, true, &[])],
                ExtensionAffiliation::Any,
            ),
        ];
        for (index, (live, receipts, expected)) in cases.into_iter().enumerate() {
            let found = resolve_extension_with(
                "example-private",
                None,
                move |_, _| receipts,
                move |_| live.clone(),
            );
            assert_eq!(found.tier, ProviderTier::Private, "case {index}");
            assert_eq!(found.affiliation, expected, "case {index}");
        }
    }

    /// Second review of Brief 11, M1. A private row whose allowlist is empty
    /// permits no institution, and its receipt says so with a present, empty
    /// list. Only an absent list means no constraint. Read from the stored
    /// shape, so this pins what the store holds, whatever the field's type.
    #[test]
    fn a_receipt_that_permits_no_institution_permits_none() {
        let permits_none: ExtensionProvenance = serde_json::from_value(serde_json::json!({
            "registry_id": "example-private",
            "private": true,
            "institutions": [],
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(&permits_none).unwrap()["institutions"],
            serde_json::json!([]),
            "the empty list did not survive the store's shape"
        );
        let lives = [
            None,
            Some(ExtensionAffiliation::Any),
            Some(owned_by(&["example-institution"])),
        ];
        for live in lives {
            let receipt = permits_none.clone();
            let shown = format!("{live:?}");
            let found = resolve_extension_with(
                "example-private",
                None,
                move |_, _| vec![receipt],
                move |_| live.clone(),
            );
            assert_eq!(found.tier, ProviderTier::Private, "{shown}");
            assert_eq!(found.affiliation, owned_by(&[]), "{shown}");
        }

        let unconstrained: ExtensionProvenance = serde_json::from_value(serde_json::json!({
            "registry_id": "example-private",
            "private": true,
        }))
        .unwrap();
        let found = resolve_extension_with(
            "example-private",
            None,
            move |_, _| vec![unconstrained],
            |_| None,
        );
        assert_eq!(found.tier, ProviderTier::Private);
        assert_eq!(found.affiliation, ExtensionAffiliation::Any);
    }

    /// A private receipt an earlier build recorded for a retracted id
    /// (`registry_live::RETRACTED_PRIVATE_EXTENSIONS`, read here rather than
    /// named), from a registry that still listed it private, raises nothing:
    /// the id resolves as it does with no receipt, which is how the compiled
    /// set and the live authority answer it, public and unconstrained. Joined
    /// by key or by install directory, with or without institutions. A
    /// private receipt for any other id still raises and narrows as before.
    #[test]
    fn a_private_receipt_for_a_retracted_id_raises_nothing() {
        let retracted = super::super::registry_live::RETRACTED_PRIVATE_EXTENSIONS;
        assert!(!retracted.is_empty(), "this case needs a retracted id");
        let dir = "/fixtures/retraction/extensions/example-installed";
        for &id in retracted {
            let without = resolve_extension_with(id, None, |_, _| Vec::new(), |_| None);
            assert_eq!(without.tier, ProviderTier::Public, "{id}");
            assert_eq!(without.affiliation, ExtensionAffiliation::Any, "{id}");

            for recorded in [
                receipt(id, None, true, &[]),
                receipt(id, None, true, &["example-institution"]),
                ExtensionProvenance {
                    institutions: Some(Vec::new()),
                    ..receipt(id, None, true, &[])
                },
            ] {
                let shown = format!("{recorded:?}");
                let found = resolve_extension_with(id, None, move |_, _| vec![recorded], |_| None);
                assert_eq!(found, without, "{shown}");
            }

            let installed = uv_config("example-installed", dir);
            let by_directory = resolve_extension_with(
                "example-installed",
                Some(&installed),
                |_, _| vec![receipt(id, Some(dir), true, &["example-institution"])],
                |_| None,
            );
            assert_eq!(by_directory.tier, ProviderTier::Public, "{id}");
            assert_eq!(by_directory.affiliation, ExtensionAffiliation::Any, "{id}");

            let beside_another = resolve_extension_with(
                id,
                None,
                |_, _| {
                    vec![
                        receipt(id, None, true, &["example-institution-a"]),
                        receipt("example-private", None, true, &["example-institution-b"]),
                    ]
                },
                |_| None,
            );
            assert_eq!(beside_another.tier, ProviderTier::Private, "{id}");
            assert_eq!(
                beside_another.affiliation,
                owned_by(&["example-institution-b"]),
                "{id}: the retracted receipt narrowed the other receipt's institutions"
            );
        }
    }
}
