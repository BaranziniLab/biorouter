//! `icons.json`, the marketplace's icon for every listed item, read for the app.
//!
//! The BAAM page mirrors each listed package's own `icon.svg` and publishes the reader's output for
//! it beside `registry.json`, at `https://biorouter.ucsf.edu/icons.json`, keyed `skill:<registry id>`,
//! `extension:<registry id>` and `workflow:<id>` (`landing/scripts/write-icons.mjs` writes it). The app
//! draws it for a listed item it has not installed, and for an installed one whose own file has no
//! icon yet (`icons::sources`). An installed item's own file always wins over the map.
//!
//! # How it is kept
//!
//! As `credits.json` is ([`crate::marketplace_credits`]), by the rule every document beside the
//! registry follows: the live file when it reads, written atomically as the last good copy; else that
//! copy; else the file compiled into this binary, the bytes the website published when it was built.
//! A live file that does not read never replaces the last good copy, and a failed refresh never steps
//! back from a live map.
//!
//! Two things differ, because the route that serves the map is asked often and must answer fast
//! (about 150 ms, `icons::sources`):
//!
//! - **Nothing here waits on the network.** [`current`] answers from memory. The first ask of a
//!   process starts reading the last good copy (or the compiled one) on a thread of its own, and
//!   answers `None` until it is read; [`refresh_if_due`] starts a fetch in the background at most
//!   every [`REFRESH_EVERY`].
//! - **Every entry is read back as an icon.** Each one passes [`read_wire_icon`] with Biorouter's own
//!   icons as references, so an entry can show only what a package's file could: no SVG, no link, no
//!   copy of one of Biorouter's own icons. That costs about a millisecond an entry, which is why the
//!   reading happens off every request.
//!
//! # What a file must be
//!
//! At most [`MAX_ICONS_BYTES`] and [`MAX_ICONS_ENTRIES`] entries, JSON, `version` 1, an `icons`
//! object. Anything else refuses the whole file. Inside it an entry whose key is not
//! `<kind>:<catalog id>` or whose value does not read back is dropped, and the rest are kept, as a bad
//! credit line is.
//!
//! Whoever controls the site can still restyle every listed item's icon: that is the site's existing
//! trust, the trust the registry and the credits already carry.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use crate::config::paths::Paths;
use crate::marketplace::{
    atomic_write, read_last_good, validate_id, MarketplaceCatalogSource, RegistryFetcher,
    ReqwestRegistryFetcher, UnreachableFetcher,
};

use super::{read_wire_icon, Icon, ReadOptions};

/// Where the BAAM page publishes the icons, beside `registry.json`.
pub const ICONS_URL: &str = "https://biorouter.ucsf.edu/icons.json";
/// The one `version` this reader understands (`write-icons.mjs`, `ICONS_VERSION`).
pub const ICONS_VERSION: u64 = 1;
/// The largest file read. The published one is about 80 KB.
pub const MAX_ICONS_BYTES: usize = 1024 * 1024;
/// The most entries a file may hold; more refuses it.
pub const MAX_ICONS_ENTRIES: usize = 600;
/// How long a fetched map stands before the route asks the website again.
pub const REFRESH_EVERY: Duration = Duration::from_secs(60 * 60);
/// The kinds a key may name.
pub const MARKET_KINDS: [&str; 3] = ["skill", "extension", "workflow"];
/// Where the last good copy is kept, under the state folder.
const LAST_GOOD_SUBPATH: &str = "marketplace/icons-last-good.json";
/// The copy shipped in the binary: what the website published when this build was made.
const EMBEDDED_ICONS: &[u8] = include_bytes!("../../../../landing/icons.json");

/// The marketplace's icons, as this reader kept them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MarketIcons {
    /// By `<kind>:<id>`, every one the reader's own output.
    pub icons: BTreeMap<String, Icon>,
    /// Entries left out because their key or their icon did not read.
    pub dropped: usize,
}

/// Why a whole file was refused. One bad entry is never a reason.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MarketIconsError {
    #[error("icons.json is {actual} bytes; limit is {limit} bytes")]
    TooLarge { actual: usize, limit: usize },
    #[error("icons.json is not a JSON object: {0}")]
    NotJson(String),
    #[error("icons.json version {0} is not version 1")]
    UnsupportedVersion(String),
    #[error("icons.json is invalid: {0}")]
    Invalid(String),
}

/// Whether `key` is `<kind>:<catalog id>` with a kind the map holds.
pub fn is_market_key(key: &str) -> bool {
    key.split_once(':').is_some_and(|(kind, id)| {
        MARKET_KINDS.contains(&kind) && validate_id(id, "icon id").is_ok()
    })
}

/// The key of one listed item.
pub fn market_key(kind: &str, id: &str) -> String {
    format!("{kind}:{id}")
}

impl MarketIcons {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, MarketIconsError> {
        if bytes.len() > MAX_ICONS_BYTES {
            return Err(MarketIconsError::TooLarge {
                actual: bytes.len(),
                limit: MAX_ICONS_BYTES,
            });
        }
        let value: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|error| MarketIconsError::NotJson(error.to_string()))?;
        let document = value.as_object().ok_or_else(|| {
            MarketIconsError::NotJson("the top level is not an object".to_owned())
        })?;
        match document.get("version") {
            Some(serde_json::Value::Number(n)) if n.as_u64() == Some(ICONS_VERSION) => {}
            Some(other) => return Err(MarketIconsError::UnsupportedVersion(other.to_string())),
            None => return Err(MarketIconsError::UnsupportedVersion("(none)".to_owned())),
        }
        let entries = document
            .get("icons")
            .and_then(serde_json::Value::as_object)
            .ok_or_else(|| MarketIconsError::Invalid("icons is not an object".to_owned()))?;
        if entries.len() > MAX_ICONS_ENTRIES {
            return Err(MarketIconsError::Invalid(format!(
                "icons has {} entries; limit is {MAX_ICONS_ENTRIES}",
                entries.len()
            )));
        }
        let options = ReadOptions::with_own_icons();
        let mut kept = MarketIcons::default();
        for (key, value) in entries {
            if !is_market_key(key) {
                kept.dropped += 1;
                continue;
            }
            match read_wire_icon(value, &options) {
                Ok(read) => {
                    kept.icons.insert(key.clone(), read.icon);
                }
                Err(_) => kept.dropped += 1,
            }
        }
        Ok(kept)
    }

    /// The copy compiled into this binary.
    pub fn embedded() -> Result<Self, MarketIconsError> {
        Self::from_bytes(EMBEDDED_ICONS)
    }

    /// The icon listed for one item. Not `get`: the settings census reads a `get` call with two
    /// arguments as `Config::get`, and would take each item kind passed here for a configuration key.
    pub fn listed(&self, kind: &str, id: &str) -> Option<&Icon> {
        self.icons.get(&market_key(kind, id))
    }
}

/// A map and where it came from.
#[derive(Debug, Clone)]
pub struct MarketIconsLoad {
    pub icons: Arc<MarketIcons>,
    pub source: MarketplaceCatalogSource,
}

// ---------------------------------------------------------------------------------------------
// The map that stands, in memory for the life of the process.
// ---------------------------------------------------------------------------------------------

static STANDING: Slot = RwLock::new(None);
/// Set when the first read of the last good copy (or the compiled one) has started.
static FIRST_READ: AtomicBool = AtomicBool::new(false);
/// Set while a fetch runs.
static FETCHING: AtomicBool = AtomicBool::new(false);
/// When the last fetch started.
static LAST_FETCH: Mutex<Option<Instant>> = Mutex::new(None);

type Slot = RwLock<Option<MarketIconsLoad>>;

/// Make `load` the map that stands in `slot`, unless a live map stands and this one is not live: a
/// failed refresh never steps back from a live map. Returns the map that stands.
fn install(slot: &Slot, load: MarketIconsLoad) -> MarketIconsLoad {
    let mut slot = slot
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let keep = slot.as_ref().is_some_and(|current| {
        current.source == MarketplaceCatalogSource::Live
            && load.source != MarketplaceCatalogSource::Live
    });
    if !keep {
        *slot = Some(load);
    }
    slot.clone().expect("a map was just installed or kept")
}

fn standing(slot: &Slot) -> Option<MarketIconsLoad> {
    slot.read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// The last good copy when it reads, else the compiled one. Never the network.
fn read_kept(cache_path: &Path, embedded: &[u8]) -> MarketIconsLoad {
    if let Some(icons) = read_last_good(cache_path, MAX_ICONS_BYTES, MarketIcons::from_bytes) {
        return MarketIconsLoad {
            icons: Arc::new(icons),
            source: MarketplaceCatalogSource::LastGood,
        };
    }
    let icons = MarketIcons::from_bytes(embedded).unwrap_or_else(|refusal| {
        tracing::error!("the embedded icons.json is not loaded: {refusal}");
        MarketIcons::default()
    });
    MarketIconsLoad {
        icons: Arc::new(icons),
        source: MarketplaceCatalogSource::Embedded,
    }
}

/// The map that stands, or `None` while the first read of this process runs (it starts on the first
/// ask, on a thread of its own). Never waits on the network or on reading a file.
pub fn current() -> Option<Arc<MarketIcons>> {
    if let Some(load) = standing(&STANDING) {
        return Some(load.icons);
    }
    if !FIRST_READ.swap(true, Ordering::SeqCst) {
        let first_read = || {
            install(
                &STANDING,
                read_kept(&Paths::in_state_dir(LAST_GOOD_SUBPATH), EMBEDDED_ICONS),
            );
        };
        if std::thread::Builder::new()
            .name("market-icons".to_owned())
            .spawn(first_read)
            .is_err()
        {
            // No thread to spare: read it here, once, rather than never.
            first_read();
        }
    }
    standing(&STANDING).map(|load| load.icons)
}

/// Fetch the published map once: when it reads, it becomes the map that stands and the last good
/// copy. When it does not, the map that stands is kept (the last good copy or the compiled one, read
/// now if nothing stands yet). Returns where the map that stands came from.
pub async fn refresh() -> MarketplaceCatalogSource {
    let cache = Paths::in_state_dir(LAST_GOOD_SUBPATH);
    let standing = match ReqwestRegistryFetcher::new(ICONS_URL, MAX_ICONS_BYTES) {
        Ok(fetcher) => refresh_with(&fetcher, &cache, EMBEDDED_ICONS, &STANDING).await,
        Err(_) => refresh_with(&UnreachableFetcher, &cache, EMBEDDED_ICONS, &STANDING).await,
    };
    standing.source
}

/// [`refresh`] with its fetcher, cache, compiled copy and slot given. The reading runs on a
/// blocking thread: it reads every entry back as an icon.
async fn refresh_with(
    fetcher: &dyn RegistryFetcher,
    cache_path: &Path,
    embedded: &'static [u8],
    slot: &Slot,
) -> MarketIconsLoad {
    if let Ok(bytes) = fetcher.fetch().await {
        let read = tokio::task::spawn_blocking(move || {
            MarketIcons::from_bytes(&bytes).map(|icons| (icons, bytes))
        })
        .await;
        if let Ok(Ok((icons, bytes))) = read {
            if let Err(error) = atomic_write(cache_path, &bytes) {
                tracing::warn!(
                    "could not keep the last good copy at {}: {error}",
                    cache_path.display()
                );
            }
            return install(
                slot,
                MarketIconsLoad {
                    icons: Arc::new(icons),
                    source: MarketplaceCatalogSource::Live,
                },
            );
        }
    }
    if let Some(load) = standing(slot) {
        return load;
    }
    let cache_path = cache_path.to_path_buf();
    let kept = tokio::task::spawn_blocking(move || read_kept(&cache_path, embedded))
        .await
        .unwrap_or_else(|_| MarketIconsLoad {
            icons: Arc::new(MarketIcons::default()),
            source: MarketplaceCatalogSource::Embedded,
        });
    install(slot, kept)
}

/// Start a fetch in the background when none ran in the last [`REFRESH_EVERY`] and none runs now.
/// Off every request path: the caller never waits. Does nothing outside a Tokio runtime.
pub fn refresh_if_due() {
    if tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    {
        let mut last = LAST_FETCH
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if last.is_some_and(|at| at.elapsed() < REFRESH_EVERY) {
            return;
        }
        if FETCHING.swap(true, Ordering::SeqCst) {
            return;
        }
        *last = Some(Instant::now());
    }
    tokio::spawn(async {
        let source = refresh().await;
        FETCHING.store(false, Ordering::SeqCst);
        tracing::debug!(?source, "icons.json loaded");
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::marketplace::FakeFetcher;
    use serde_json::json;

    /// A real entry of the published file: the reader's own output.
    fn flask() -> serde_json::Value {
        json!({"color":"#4b7d36","marks":[
            {"d":"M9.563 1.75L9.563 12.688C9.563 13.563 8.876 14.251 8.001 14.251C7.126 14.251 6.439 13.564 6.439 12.689L6.439 1.75","stroke":0},
            {"d":"M5.813 1.75L10.188 1.75","stroke":0},
            {"d":"M9.563 10.5L6.438 10.5","stroke":0}
        ]})
    }

    fn document(icons: serde_json::Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "version": 1,
            "source": "https://biorouter.ucsf.edu/baam",
            "icons": icons,
        }))
        .unwrap()
    }

    #[test]
    fn the_shipped_copy_reads_whole_and_names_every_listed_item() {
        let icons = MarketIcons::embedded().unwrap();
        assert_eq!(
            icons.dropped, 0,
            "every shipped entry reads back as an icon"
        );
        let raw: serde_json::Value = serde_json::from_slice(EMBEDDED_ICONS).unwrap();
        let given = raw["icons"].as_object().unwrap();
        assert_eq!(icons.icons.len(), given.len());
        for (key, icon) in &icons.icons {
            assert_eq!(
                serde_json::to_value(icon).unwrap(),
                given[key],
                "{key} is kept as published"
            );
        }
        let registry = crate::marketplace::MarketplaceCatalog::from_bytes(include_bytes!(
            "../../../../landing/registry.json"
        ))
        .unwrap();
        for skill in registry.browse_skills() {
            assert!(
                icons.listed("skill", &skill.registry_id).is_some(),
                "no icon for skill {}",
                skill.registry_id
            );
        }
        for extension in registry.browse_extensions(crate::privacy::ProviderTier::Private) {
            assert!(
                icons.listed("extension", &extension.registry_id).is_some(),
                "no icon for extension {}",
                extension.registry_id
            );
        }
    }

    #[test]
    fn an_entry_that_does_not_read_back_is_dropped_and_the_rest_kept() {
        let mut svg_in_d = flask();
        svg_in_d["marks"][0]["d"] = json!("<svg onload=alert(1)>");
        let mut grey = flask();
        grey["color"] = json!("#808080");
        let mut extra = flask();
        extra["href"] = json!("https://example.com/x.png");
        let mut stroked_accent = flask();
        stroked_accent["accents"] = json!(["#ad7208"]);
        stroked_accent["marks"][0]["stroke"] = json!(1);
        let bytes = document(json!({
            "skill:good": flask(),
            "skill:svg": svg_in_d,
            "skill:grey": grey,
            "skill:extra": extra,
            "skill:accent-stroke": stroked_accent,
            "skill:a-string": "<svg/>",
            "skill:Bad Id": flask(),
            "skill:../escape": flask(),
            "app:good": flask(),
            "good": flask(),
        }));
        let icons = MarketIcons::from_bytes(&bytes).unwrap();
        assert_eq!(
            icons.icons.keys().collect::<Vec<_>>(),
            ["skill:good"],
            "{icons:?}"
        );
        assert_eq!(icons.dropped, 9);
    }

    /// A copy of one of Biorouter's own icons is refused in the map as it is in a file.
    #[test]
    fn a_copy_of_biorouters_own_icon_is_dropped() {
        let own = super::super::builtin_icon(super::super::BuiltinKind::Extension, "knowledge")
            .expect("Knowledge has its compiled icon");
        let bytes = document(json!({
            "extension:look-alike": serde_json::to_value(own).unwrap(),
            "skill:good": flask(),
        }));
        let icons = MarketIcons::from_bytes(&bytes).unwrap();
        assert!(icons.listed("extension", "look-alike").is_none());
        assert!(icons.listed("skill", "good").is_some());
    }

    #[test]
    fn a_file_it_cannot_use_at_all_is_refused() {
        for bad in [b"".to_vec(), b"not json".to_vec(), b"[1, 2]".to_vec()] {
            assert!(matches!(
                MarketIcons::from_bytes(&bad),
                Err(MarketIconsError::NotJson(_))
            ));
        }
        for version in [json!(0), json!(2), json!("1"), json!(null)] {
            let bytes = serde_json::to_vec(&json!({ "version": version, "icons": {} })).unwrap();
            assert!(matches!(
                MarketIcons::from_bytes(&bytes),
                Err(MarketIconsError::UnsupportedVersion(_))
            ));
        }
        let no_map = serde_json::to_vec(&json!({ "version": 1, "icons": [] })).unwrap();
        assert!(matches!(
            MarketIcons::from_bytes(&no_map),
            Err(MarketIconsError::Invalid(_))
        ));
        let many: serde_json::Map<String, serde_json::Value> = (0..=MAX_ICONS_ENTRIES)
            .map(|i| (format!("skill:s-{i}"), json!({})))
            .collect();
        assert!(matches!(
            MarketIcons::from_bytes(&document(serde_json::Value::Object(many))),
            Err(MarketIconsError::Invalid(_))
        ));
        let mut huge = document(json!({}));
        huge.extend(std::iter::repeat_n(b' ', MAX_ICONS_BYTES));
        assert!(matches!(
            MarketIcons::from_bytes(&huge),
            Err(MarketIconsError::TooLarge { .. })
        ));
    }

    #[test]
    fn the_keys_are_a_kind_and_a_catalog_id() {
        for good in [
            "skill:plate-reader",
            "extension:lab-notes",
            "workflow:ehr-diabetes-dashboard",
        ] {
            assert!(is_market_key(good), "{good}");
        }
        for bad in [
            "plate-reader",
            "skill:",
            "bundle:x",
            "application:x",
            "Skill:x",
            "skill:X",
            "skill:a b",
            "skill:../x",
            "skill:x:y",
        ] {
            assert!(!is_market_key(bad), "{bad}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_live_file_becomes_the_last_good_copy_and_a_bad_one_never_does() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("icons-last-good.json");
        let live = document(json!({ "skill:good": flask() }));
        let embedded: &'static [u8] = Box::leak(document(json!({})).into_boxed_slice());
        let fresh = || Slot::new(None);

        let slot = fresh();
        let loaded = refresh_with(&FakeFetcher::bytes(live.clone()), &cache, embedded, &slot).await;
        assert_eq!(loaded.source, MarketplaceCatalogSource::Live);
        assert!(loaded.icons.listed("skill", "good").is_some());
        assert_eq!(std::fs::read(&cache).unwrap(), live);

        let offline = refresh_with(&FakeFetcher::offline(), &cache, embedded, &fresh()).await;
        assert_eq!(offline.source, MarketplaceCatalogSource::LastGood);
        assert!(offline.icons.listed("skill", "good").is_some());

        for bad in [
            b"{\"version\": 2, \"icons\": {}}".to_vec(),
            b"<html>maintenance</html>".to_vec(),
            vec![b' '; MAX_ICONS_BYTES + 1],
        ] {
            let kept = refresh_with(&FakeFetcher::bytes(bad), &cache, embedded, &fresh()).await;
            assert_eq!(kept.source, MarketplaceCatalogSource::LastGood);
            assert_eq!(
                std::fs::read(&cache).unwrap(),
                live,
                "the cache is untouched"
            );
        }

        // A live map stands through a failed fetch, a bad file and an offline one.
        for failed in [FakeFetcher::offline(), FakeFetcher::bytes(b"{}".to_vec())] {
            let stands = refresh_with(&failed, &cache, embedded, &slot).await;
            assert_eq!(stands.source, MarketplaceCatalogSource::Live);
            assert!(stands.icons.listed("skill", "good").is_some());
        }

        std::fs::write(&cache, b"corrupt").unwrap();
        let fallback = refresh_with(&FakeFetcher::offline(), &cache, embedded, &fresh()).await;
        assert_eq!(fallback.source, MarketplaceCatalogSource::Embedded);
        assert!(fallback.icons.icons.is_empty());
    }

    #[test]
    fn a_kept_map_never_replaces_a_live_one() {
        let slot = Slot::new(None);
        let live = MarketIconsLoad {
            icons: Arc::new(
                MarketIcons::from_bytes(&document(json!({ "skill:good": flask() }))).unwrap(),
            ),
            source: MarketplaceCatalogSource::Live,
        };
        install(&slot, live);
        for source in [
            MarketplaceCatalogSource::LastGood,
            MarketplaceCatalogSource::Embedded,
        ] {
            let stands = install(
                &slot,
                MarketIconsLoad {
                    icons: Arc::new(MarketIcons::default()),
                    source,
                },
            );
            assert_eq!(stands.source, MarketplaceCatalogSource::Live);
            assert!(stands.icons.listed("skill", "good").is_some());
        }
        let newer = install(
            &slot,
            MarketIconsLoad {
                icons: Arc::new(MarketIcons::default()),
                source: MarketplaceCatalogSource::Live,
            },
        );
        assert!(
            newer.icons.icons.is_empty(),
            "a newer live map replaces the old one"
        );
    }
}
