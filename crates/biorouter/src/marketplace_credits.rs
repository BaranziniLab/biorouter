//! `credits.json`, the BAAM catalog's provenance and credits, read for the app.
//!
//! The BAAM page publishes one credit line for every skill and extension it
//! lists (the owner's rule of 2026-11-27: every item says where it came from and
//! credits the people who made it). `registry.json` cannot carry it: registry v2
//! is parsed with `deny_unknown_fields` by every daemon since v1.90.0, so a new
//! field would make all of them reject the catalog. The credits travel beside it
//! instead, at `https://biorouter.ucsf.edu/credits.json`, keyed by the same ids,
//! built by `landing/scripts/lib/credits.mjs` from the two BAAM catalogs, and
//! documented in `docs/extensions/provenance.md`.
//!
//! # How it is read
//!
//! Through the registry's own fetcher and refresh rules
//! ([`crate::marketplace`]): every load tries the live file; a valid one is
//! written atomically as the last good copy; otherwise that copy; otherwise the
//! file compiled into this binary, the same bytes the website published when it
//! was built. An invalid live file never replaces the last good copy. So a
//! missing, stale or malformed file is never a blank row: the app always has a
//! valid version 1 document.
//!
//! The reader is TOLERANT where the registry's is strict. The registry decides
//! what may be installed and what is private, so a field it does not know is a
//! reason to stop; credits are text a person reads, so a field it does not know
//! is ignored, an entry it cannot use is dropped, and only a file it cannot use
//! at all is rejected: not JSON, larger than [`MAX_CREDITS_BYTES`], a `version`
//! other than [`CREDITS_VERSION`], no clean `curated_by` line, or no
//! `extensions` and `skills` maps.
//!
//! # What it keeps
//!
//! The curator line once, and per id the `origin` and the `line` (the card and
//! app line, at most 120 characters as the generator writes it). The full record
//! (sources, people, data and services) stays on the BAAM page and in each
//! item's `PROVENANCE.md`. Every value is plain text: the interface renders it as
//! text, never as markup, and builds no link from it.
//!
//! "Provenance" in the privacy code means INSTALL provenance
//! (`privacy::provenance`, `extension-provenance.json`). This module is about
//! authorship and credit, which is why code, routes and the file say `credits`.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::config::paths::Paths;
use crate::marketplace::{
    atomic_write, validate_id, MarketplaceCatalogSource, MarketplaceError, RegistryFetcher,
    ReqwestRegistryFetcher,
};
use crate::utils::is_invisible_formatting;

/// Where the BAAM page publishes the credits, beside `registry.json`.
pub const CREDITS_URL: &str = "https://biorouter.ucsf.edu/credits.json";
/// The one `version` this reader understands (`credits.mjs`, `CREDITS_VERSION`).
pub const CREDITS_VERSION: u64 = 1;
/// The largest file read. The published one is about 0.4 MB.
pub const MAX_CREDITS_BYTES: usize = 4 * 1024 * 1024;
/// The most entries kept in either map; more rejects the file.
const MAX_CREDIT_ENTRIES: usize = 4_096;
/// The longest credit or curator line kept, in bytes. The generator caps a
/// credit line at 120 characters (PV13).
pub const MAX_CREDIT_TEXT_BYTES: usize = 512;
/// The copy shipped in the binary: what the website published when this build
/// was made. `build-registry.mjs` writes it under the same lock as
/// `registry.json`, whose copy sits beside it in [`crate::marketplace`].
const EMBEDDED_CREDITS: &[u8] = include_bytes!("../../../landing/credits.json");

/// How an item relates to the work it uses, decided by the catalog's ordered
/// rule (`docs/extensions/provenance.md`, "The four origins").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum CreditOrigin {
    /// Made by the Baranzini Lab.
    InHouse,
    /// Written by the lab; its design follows named outside work.
    IdeasDerived,
    /// Contains outside text, code or data, changed for Biorouter.
    Adapted,
    /// Outside work kept largely as published, packaged for Biorouter.
    ThirdParty,
}

impl CreditOrigin {
    /// One of the four spellings, or `None` for anything else, the format 1
    /// values `lab` and `native` included (format 1's `adapted` is spelled the
    /// same and is read as adapted).
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "in-house" => Some(Self::InHouse),
            "ideas-derived" => Some(Self::IdeasDerived),
            "adapted" => Some(Self::Adapted),
            "third-party" => Some(Self::ThirdParty),
            _ => None,
        }
    }
}

/// One item's credit, as the interface draws it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MarketplaceCreditLine {
    /// Absent when the file names no origin this reader knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<CreditOrigin>,
    /// The card and app line, word for word as the BAAM page prints it.
    pub line: String,
}

/// The credits of every BAAM item, as this reader kept them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketplaceCredits {
    /// "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF."
    pub curated_by: String,
    /// By registry id.
    pub extensions: BTreeMap<String, MarketplaceCreditLine>,
    /// By registry id.
    pub skills: BTreeMap<String, MarketplaceCreditLine>,
}

/// Why a whole file was refused. One bad entry is never a reason; see the
/// module header.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CreditsError {
    #[error("credits.json is {actual} bytes; limit is {limit} bytes")]
    TooLarge { actual: usize, limit: usize },
    #[error("credits.json is not a JSON object: {0}")]
    NotJson(String),
    #[error("credits.json version {0} is not version 1")]
    UnsupportedVersion(String),
    #[error("credits.json is invalid: {0}")]
    Invalid(String),
}

/// A line of text safe to show as one line: trimmed, non-empty, at most
/// [`MAX_CREDIT_TEXT_BYTES`], and holding no character a reader cannot see: no
/// control character and nothing [`is_invisible_formatting`] names (the bidi
/// marks, which would let a value reorder the text around it, the zero-width
/// run, the word joiners, the byte-order mark and the tag block). That set is
/// the workspace's one definition, never a list kept here. `None` otherwise: a
/// credit is shown as written or not at all. The interface's `cleanCreditText`
/// keeps the same rule with the renderer's own one definition.
pub fn clean_credit_text(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > MAX_CREDIT_TEXT_BYTES
        || value
            .chars()
            .any(|c| c.is_control() || is_invisible_formatting(c))
    {
        return None;
    }
    Some(value.to_string())
}

impl MarketplaceCredits {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, CreditsError> {
        if bytes.len() > MAX_CREDITS_BYTES {
            return Err(CreditsError::TooLarge {
                actual: bytes.len(),
                limit: MAX_CREDITS_BYTES,
            });
        }
        let value: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|error| CreditsError::NotJson(error.to_string()))?;
        let document = value
            .as_object()
            .ok_or_else(|| CreditsError::NotJson("the top level is not an object".to_owned()))?;
        match document.get("version") {
            Some(serde_json::Value::Number(n)) if n.as_u64() == Some(CREDITS_VERSION) => {}
            Some(other) => return Err(CreditsError::UnsupportedVersion(other.to_string())),
            None => return Err(CreditsError::UnsupportedVersion("(none)".to_owned())),
        }
        let curated_by = document
            .get("curated_by")
            .and_then(serde_json::Value::as_str)
            .and_then(clean_credit_text)
            .ok_or_else(|| CreditsError::Invalid("no curated_by line".to_owned()))?;
        Ok(Self {
            curated_by,
            extensions: entries(document.get("extensions"), "extensions")?,
            skills: entries(document.get("skills"), "skills")?,
        })
    }

    /// The copy compiled into this binary.
    pub fn embedded() -> Result<Self, CreditsError> {
        Self::from_bytes(EMBEDDED_CREDITS)
    }
}

fn entries(
    value: Option<&serde_json::Value>,
    field: &str,
) -> Result<BTreeMap<String, MarketplaceCreditLine>, CreditsError> {
    let map = value
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| CreditsError::Invalid(format!("{field} is not an object")))?;
    if map.len() > MAX_CREDIT_ENTRIES {
        return Err(CreditsError::Invalid(format!(
            "{field} has {} entries; limit is {MAX_CREDIT_ENTRIES}",
            map.len()
        )));
    }
    Ok(map
        .iter()
        .filter_map(|(id, entry)| {
            validate_id(id, field).ok()?;
            let entry = entry.as_object()?;
            let line = entry
                .get("line")
                .and_then(serde_json::Value::as_str)
                .and_then(clean_credit_text)?;
            let origin = entry
                .get("origin")
                .and_then(serde_json::Value::as_str)
                .and_then(CreditOrigin::parse);
            Some((id.clone(), MarketplaceCreditLine { origin, line }))
        })
        .collect())
}

/// The credits the app shows, and where they came from.
#[derive(Debug)]
pub struct MarketplaceCreditsLoad {
    pub credits: MarketplaceCredits,
    pub source: MarketplaceCatalogSource,
}

/// The live credits, else the last good copy, else the embedded one.
pub async fn load_marketplace_credits() -> Result<MarketplaceCreditsLoad, CreditsError> {
    let cache = Paths::in_state_dir("marketplace/credits-last-good.json");
    match ReqwestRegistryFetcher::new(CREDITS_URL, MAX_CREDITS_BYTES) {
        Ok(fetcher) => load_credits_with(&fetcher, &cache, EMBEDDED_CREDITS).await,
        // No HTTP client at all: still never a blank view.
        Err(_) => load_credits_with(&Unreachable, &cache, EMBEDDED_CREDITS).await,
    }
}

struct Unreachable;

#[async_trait::async_trait]
impl RegistryFetcher for Unreachable {
    async fn fetch(&self) -> Result<Vec<u8>, MarketplaceError> {
        Err(MarketplaceError::Fetch("no HTTP client".to_owned()))
    }
}

async fn load_credits_with(
    fetcher: &dyn RegistryFetcher,
    cache_path: &Path,
    embedded: &[u8],
) -> Result<MarketplaceCreditsLoad, CreditsError> {
    if let Ok(bytes) = fetcher.fetch().await {
        if let Ok(credits) = MarketplaceCredits::from_bytes(&bytes) {
            if let Err(error) = atomic_write(cache_path, &bytes) {
                tracing::warn!("could not keep the last good credits.json: {error}");
            }
            return Ok(MarketplaceCreditsLoad {
                credits,
                source: MarketplaceCatalogSource::Live,
            });
        }
    }
    if let Ok(bytes) = std::fs::read(cache_path) {
        if let Ok(credits) = MarketplaceCredits::from_bytes(&bytes) {
            return Ok(MarketplaceCreditsLoad {
                credits,
                source: MarketplaceCatalogSource::LastGood,
            });
        }
    }
    Ok(MarketplaceCreditsLoad {
        credits: MarketplaceCredits::from_bytes(embedded)?,
        source: MarketplaceCatalogSource::Embedded,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::marketplace::{FakeFetcher, MarketplaceCatalog};
    use serde_json::json;

    const CURATED: &str = "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.";
    const MADE: &str = "Made by the Baranzini Lab (Wanjun Gu, UCSF).";

    fn document(extra: serde_json::Value) -> serde_json::Value {
        let mut doc = json!({
            "version": 1,
            "source": "https://biorouter.ucsf.edu/baam",
            "curated_by": CURATED,
            "made_by_lab": MADE,
            "skills_commit": "e4031bf06ab1f47ad556ed3c16228803b0ad675c",
            "extensions": {
                "cdwagent": {
                    "status": "active",
                    "origin": "in-house",
                    "line": MADE,
                    "summary": "Original work of the Baranzini Lab.",
                    "sources": [],
                    "people": [{ "name": "Wanjun Gu" }]
                }
            },
            "skills": {
                "phi-deidentification": {
                    "status": "active",
                    "origin": "adapted",
                    "line": "Adapted from medsci-skills by Aperivue (MIT)."
                }
            }
        });
        if let (Some(doc), Some(extra)) = (doc.as_object_mut(), extra.as_object()) {
            for (k, v) in extra {
                doc.insert(k.clone(), v.clone());
            }
        }
        doc
    }

    fn bytes(value: &serde_json::Value) -> Vec<u8> {
        serde_json::to_vec(value).unwrap()
    }

    #[test]
    fn a_version_1_file_is_read_to_its_lines() {
        let credits = MarketplaceCredits::from_bytes(&bytes(&document(json!({})))).unwrap();
        assert_eq!(credits.curated_by, CURATED);
        assert_eq!(
            credits.extensions["cdwagent"],
            MarketplaceCreditLine {
                origin: Some(CreditOrigin::InHouse),
                line: MADE.to_owned()
            }
        );
        assert_eq!(
            credits.skills["phi-deidentification"].line,
            "Adapted from medsci-skills by Aperivue (MIT)."
        );
    }

    #[test]
    fn malformed_files_are_refused() {
        for bad in [
            b"".to_vec(),
            b"not json".to_vec(),
            b"[1, 2]".to_vec(),
            b"{\"version\": 1".to_vec(),
        ] {
            assert!(
                matches!(
                    MarketplaceCredits::from_bytes(&bad),
                    Err(CreditsError::NotJson(_))
                ),
                "{:?}",
                String::from_utf8_lossy(&bad)
            );
        }
        for missing in ["extensions", "skills", "curated_by"] {
            let mut doc = document(json!({}));
            doc.as_object_mut().unwrap().remove(missing);
            assert!(
                matches!(
                    MarketplaceCredits::from_bytes(&bytes(&doc)),
                    Err(CreditsError::Invalid(_))
                ),
                "{missing}"
            );
        }
        let not_maps = document(json!({ "skills": [] }));
        assert!(matches!(
            MarketplaceCredits::from_bytes(&bytes(&not_maps)),
            Err(CreditsError::Invalid(_))
        ));
        let bad_curator = document(json!({ "curated_by": "line one\nline two" }));
        assert!(matches!(
            MarketplaceCredits::from_bytes(&bytes(&bad_curator)),
            Err(CreditsError::Invalid(_))
        ));
    }

    #[test]
    fn any_version_but_1_is_refused() {
        for version in [json!(0), json!(2), json!("1"), json!(1.5), json!(null)] {
            let doc = document(json!({ "version": version }));
            assert!(
                matches!(
                    MarketplaceCredits::from_bytes(&bytes(&doc)),
                    Err(CreditsError::UnsupportedVersion(_))
                ),
                "{version}"
            );
        }
        let mut doc = document(json!({}));
        doc.as_object_mut().unwrap().remove("version");
        assert!(matches!(
            MarketplaceCredits::from_bytes(&bytes(&doc)),
            Err(CreditsError::UnsupportedVersion(_))
        ));
    }

    #[test]
    fn an_oversized_file_is_refused_before_it_is_parsed() {
        let mut huge = bytes(&document(json!({})));
        huge.extend(std::iter::repeat_n(b' ', MAX_CREDITS_BYTES));
        assert!(matches!(
            MarketplaceCredits::from_bytes(&huge),
            Err(CreditsError::TooLarge { .. })
        ));
        let many: serde_json::Map<String, serde_json::Value> = (0..=MAX_CREDIT_ENTRIES)
            .map(|i| (format!("skill-{i}"), json!({ "line": MADE })))
            .collect();
        let doc = document(json!({ "skills": many }));
        assert!(matches!(
            MarketplaceCredits::from_bytes(&bytes(&doc)),
            Err(CreditsError::Invalid(_))
        ));
    }

    #[test]
    fn unknown_fields_are_ignored_at_every_level() {
        let doc = document(json!({
            "a_future_field": { "anything": [1, 2, 3] },
            "skills": {
                "phi-deidentification": {
                    "origin": "adapted",
                    "line": "Adapted from medsci-skills by Aperivue (MIT).",
                    "a_future_entry_field": true,
                    "sources": [{ "name": "x", "unknown": 1 }]
                }
            }
        }));
        let credits = MarketplaceCredits::from_bytes(&bytes(&doc)).unwrap();
        assert_eq!(credits.skills.len(), 1);
    }

    #[test]
    fn a_bad_entry_is_dropped_and_the_rest_are_kept() {
        let doc = document(json!({
            "skills": {
                "good": { "origin": "third-party", "line": "From bioSkills by GPTomics (MIT), packaged for Biorouter by the Baranzini Lab." },
                "no-line": { "origin": "adapted" },
                "empty-line": { "line": "   " },
                "number-line": { "line": 7 },
                "two-lines": { "line": "one\ntwo" },
                "bidi": { "line": "Made by \u{202E}the lab" },
                "long": { "line": "x".repeat(MAX_CREDIT_TEXT_BYTES + 1) },
                "Bad Id": { "line": MADE },
                "../escape": { "line": MADE },
                "not-an-object": "Made by",
                "odd-origin": { "origin": "native", "line": MADE }
            }
        }));
        let credits = MarketplaceCredits::from_bytes(&bytes(&doc)).unwrap();
        let ids: Vec<&str> = credits.skills.keys().map(String::as_str).collect();
        assert_eq!(ids, ["good", "odd-origin"]);
        assert_eq!(credits.skills["odd-origin"].origin, None);
        assert_eq!(
            credits.skills["good"].origin,
            Some(CreditOrigin::ThirdParty)
        );
    }

    /// The workspace's one hidden-character rule (`is_invisible_formatting`, with every
    /// control character), not a narrower list: a zero-width run, a word joiner, a byte-order
    /// mark or a tag character would otherwise reach a credit line or the curator line unseen.
    #[test]
    fn a_line_holding_any_invisible_character_is_refused() {
        for hidden in [
            '\u{200B}',
            '\u{200C}',
            '\u{200D}',
            '\u{2060}',
            '\u{2064}',
            '\u{FEFF}',
            '\u{E0001}',
            '\u{E0041}',
            '\u{E007F}',
            '\u{202E}',
            '\u{2066}',
            '\u{0007}',
        ] {
            let line = format!("Made by{hidden} the lab.");
            assert_eq!(clean_credit_text(&line), None, "U+{:04X}", hidden as u32);
        }
        assert_eq!(
            clean_credit_text("  Made by the lab.  ").as_deref(),
            Some("Made by the lab.")
        );

        let doc = document(json!({
            "skills": {
                "ok": { "line": MADE },
                "zero-width": { "line": "Made\u{200B} by the lab." },
                "tag": { "line": "Made by the lab.\u{E0041}" }
            }
        }));
        let credits = MarketplaceCredits::from_bytes(&bytes(&doc)).unwrap();
        assert_eq!(credits.skills.keys().collect::<Vec<_>>(), ["ok"]);
        let curator = document(json!({ "curated_by": CURATED.replace(" by", " \u{FEFF}by") }));
        assert!(matches!(
            MarketplaceCredits::from_bytes(&bytes(&curator)),
            Err(CreditsError::Invalid(_))
        ));
    }

    #[test]
    fn markup_in_a_line_is_kept_as_text_for_the_interface_to_escape() {
        let line = "<img src=x onerror=alert(1)> & <script>";
        let doc = document(json!({ "skills": { "x": { "line": line } } }));
        let credits = MarketplaceCredits::from_bytes(&bytes(&doc)).unwrap();
        assert_eq!(credits.skills["x"].line, line);
    }

    #[test]
    fn the_shipped_copy_is_valid_and_credits_every_registry_id() {
        let credits = MarketplaceCredits::embedded().unwrap();
        assert_eq!(credits.curated_by, CURATED);
        let registry =
            MarketplaceCatalog::from_bytes(include_bytes!("../../../landing/registry.json"))
                .unwrap();
        for skill in registry.browse_skills() {
            assert!(
                credits.skills.contains_key(&skill.registry_id),
                "no credit for skill {}",
                skill.registry_id
            );
        }
        for extension in registry.browse_extensions(crate::privacy::ProviderTier::Private) {
            assert!(
                credits.extensions.contains_key(&extension.registry_id),
                "no credit for extension {}",
                extension.registry_id
            );
        }
    }

    #[test]
    fn the_origin_spellings_are_the_four_and_nothing_else() {
        assert_eq!(CreditOrigin::parse("in-house"), Some(CreditOrigin::InHouse));
        assert_eq!(
            CreditOrigin::parse("ideas-derived"),
            Some(CreditOrigin::IdeasDerived)
        );
        assert_eq!(CreditOrigin::parse("adapted"), Some(CreditOrigin::Adapted));
        assert_eq!(
            CreditOrigin::parse("third-party"),
            Some(CreditOrigin::ThirdParty)
        );
        for other in ["lab", "native", "In-house", "", "third party"] {
            assert_eq!(CreditOrigin::parse(other), None, "{other}");
        }
        assert_eq!(
            serde_json::to_value(CreditOrigin::IdeasDerived).unwrap(),
            json!("ideas-derived")
        );
    }

    #[tokio::test]
    async fn live_offline_and_malformed_loads_keep_the_last_good_copy() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("credits-last-good.json");
        let embedded = bytes(&document(json!({ "skills": {} })));
        let live = bytes(&document(json!({})));

        let loaded = load_credits_with(&FakeFetcher::bytes(live.clone()), &cache, &embedded)
            .await
            .unwrap();
        assert_eq!(loaded.source, MarketplaceCatalogSource::Live);
        assert_eq!(std::fs::read(&cache).unwrap(), live);

        let offline = load_credits_with(&FakeFetcher::offline(), &cache, &embedded)
            .await
            .unwrap();
        assert_eq!(offline.source, MarketplaceCatalogSource::LastGood);
        assert_eq!(offline.credits.skills.len(), 1);

        for bad in [
            b"{\"version\": 2}".to_vec(),
            b"<html>maintenance</html>".to_vec(),
            vec![b' '; MAX_CREDITS_BYTES + 1],
        ] {
            let kept = load_credits_with(&FakeFetcher::bytes(bad), &cache, &embedded)
                .await
                .unwrap();
            assert_eq!(kept.source, MarketplaceCatalogSource::LastGood);
            assert_eq!(
                std::fs::read(&cache).unwrap(),
                live,
                "the cache is untouched"
            );
        }

        std::fs::write(&cache, b"corrupt").unwrap();
        let fallback = load_credits_with(&FakeFetcher::offline(), &cache, &embedded)
            .await
            .unwrap();
        assert_eq!(fallback.source, MarketplaceCatalogSource::Embedded);
        assert!(fallback.credits.skills.is_empty());
    }

    #[tokio::test]
    async fn a_missing_cache_falls_back_to_the_embedded_copy() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = load_credits_with(
            &FakeFetcher::offline(),
            &dir.path().join("absent.json"),
            EMBEDDED_CREDITS,
        )
        .await
        .unwrap();
        assert_eq!(loaded.source, MarketplaceCatalogSource::Embedded);
        assert!(!loaded.credits.skills.is_empty());
    }
}
