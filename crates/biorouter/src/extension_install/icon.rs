//! The one sentence a `.brxt` install answer carries about the extension's icon.
//!
//! An extension's icon is the `icon.svg` at the top of its package, beside `manifest.json`, read
//! from the unpacked install folder exactly as the app reads it to draw the extension. Where the
//! package has none, an extension installed from BAAM is drawn with the marketplace's icon for its
//! registry id (`icons::sources`). The answer says nothing when an icon is drawn, and otherwise one
//! fixed sentence: never the reader's own words, which `biorouter icon check` gives the maker.
//! Nothing else repeats it.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::icons::market::MarketIcons;
use crate::icons::sources::{self, ExtensionItem, Inputs};
use crate::icons::{FolderIcon, IconCache, ReadOptions};

/// What the install answer says when the extension shows the plain mark because its package
/// carries no `icon.svg`.
pub const ICON_MISSING_NOTE: &str = "This extension has no icon yet, so it shows a plain one.";

/// What the install answer says when the package's `icon.svg` was there but not used: refused,
/// named almost but not exactly `icon.svg`, or not a plain file.
pub use crate::agents::skill_package::ICON_NOT_USED_NOTE;

/// The sentence for the extension installed at `install_dir` under `extension_name`, from the BAAM
/// release `registry_id` when it came from the marketplace, or `None` when an icon is drawn.
pub fn icon_note(
    install_dir: &Path,
    extension_name: &str,
    registry_id: Option<&str>,
) -> Option<&'static str> {
    icon_note_with(
        install_dir,
        extension_name,
        registry_id,
        crate::agents::skill_package::market_icons_now,
    )
}

/// [`icon_note`] with the marketplace's map given. It is asked for only when the package has no
/// icon of its own.
fn icon_note_with(
    install_dir: &Path,
    extension_name: &str,
    registry_id: Option<&str>,
    market: impl FnOnce() -> Option<Arc<MarketIcons>>,
) -> Option<&'static str> {
    let self_id = format!("extension:{extension_name}");
    let options = ReadOptions::with_own_icons().for_item(&self_id);
    match crate::icons::icon_in_folder(install_dir, &options) {
        FolderIcon::Read(result) if result.is_ok() => None,
        FolderIcon::Missing => {
            let listed =
                registry_id.is_some_and(|id| drawn_from_market(extension_name, id, market()));
            (!listed).then_some(ICON_MISSING_NOTE)
        }
        FolderIcon::Read(_) | FolderIcon::NearName | FolderIcon::NotPlain(_) => {
            Some(ICON_NOT_USED_NOTE)
        }
    }
}

/// Whether the app draws the marketplace's icon for an extension with none of its own. Asked of
/// `icons::sources` itself, so the ids a registry id is listed under (as recorded, as a config key,
/// and renamed) are the app's own.
fn drawn_from_market(key: &str, registry_id: &str, market: Option<Arc<MarketIcons>>) -> bool {
    if market.is_none() {
        return false;
    }
    let inputs = Inputs {
        extensions: vec![ExtensionItem {
            key: key.to_owned(),
            own: false,
            install_dir: None,
            registry_id: Some(registry_id.to_owned()),
        }],
        market,
        ..Inputs::default()
    };
    let deadline = Instant::now() + Duration::from_secs(1);
    sources::collect_with(&inputs, deadline, &IconCache::default())
        .extensions
        .contains_key(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD_ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#4b7d36" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">
  <rect x="4.25" y="2" width="7.5" height="3" rx="1"/>
  <path d="M5.5 5v4.75L8 14.25l2.5-4.5V5"/>
  <path d="M11.75 3.5h1c.5 0 .75.25.75.75v3"/>
  <path d="M6.6 11h2.8L8 13.4Z" fill="#3a62a3" stroke="none"/>
</svg>
"##;

    fn package(icon: Option<(&str, &str)>) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("manifest.json"), "{}").unwrap();
        if let Some((name, body)) = icon {
            std::fs::write(dir.path().join(name), body).unwrap();
        }
        dir
    }

    /// Nothing when the icon is drawn; one fixed sentence when there is none, and another when
    /// the file is there but not used.
    #[test]
    fn the_install_answer_says_one_fixed_sentence_about_the_icon() {
        let good = package(Some(("icon.svg", GOOD_ICON)));
        assert_eq!(icon_note(good.path(), "demo", None), None);

        let none = package(None);
        assert_eq!(
            icon_note(none.path(), "demo", None),
            Some(ICON_MISSING_NOTE)
        );

        let refused = package(Some((
            "icon.svg",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\"><script/></svg>",
        )));
        assert_eq!(
            icon_note(refused.path(), "demo", None),
            Some(ICON_NOT_USED_NOTE)
        );

        let near = package(Some(("ICON.svg", GOOD_ICON)));
        assert_eq!(
            icon_note(near.path(), "demo", None),
            Some(ICON_NOT_USED_NOTE)
        );
    }

    /// A link named `icon.svg` is never followed: it is not used.
    #[cfg(unix)]
    #[test]
    fn a_linked_icon_is_not_used() {
        let target = package(Some(("icon.svg", GOOD_ICON)));
        let linked = package(None);
        std::os::unix::fs::symlink(
            target.path().join("icon.svg"),
            linked.path().join("icon.svg"),
        )
        .unwrap();
        assert_eq!(
            icon_note(linked.path(), "demo", None),
            Some(ICON_NOT_USED_NOTE)
        );
    }

    /// An extension installed from BAAM with no `icon.svg` of its own is drawn with the
    /// marketplace's icon, under any id the app reads the registry id as (here the id a rename in
    /// `config/extension_renames.json` gave it), so its answer says nothing. With no listing, no
    /// registry id, or its own file refused, the answer says so.
    #[test]
    fn a_marketplace_icon_drawn_in_its_place_leaves_no_note() {
        let icon = crate::icons::read_icon(GOOD_ICON.as_bytes(), &ReadOptions::with_own_icons())
            .unwrap()
            .icon;
        let market = |ids: &[&str]| {
            let icons = ids
                .iter()
                .map(|id| (format!("extension:{id}"), icon.clone()))
                .collect();
            Some(Arc::new(MarketIcons { icons, dropped: 0 }))
        };
        // The registry id still names the id before a rename, written in capitals; the market
        // lists the id the extension has now.
        let rename = crate::config::extension_renames::renames()
            .iter()
            .find(|r| r.from.chars().any(|c| c.is_ascii_lowercase()))
            .expect("the rename table holds a rename");
        let old_id = rename.from.to_uppercase();
        let none = package(None);
        let note = |registry_id, listed: &[&str]| {
            icon_note_with(none.path(), "demo", registry_id, || market(listed))
        };
        assert_eq!(note(Some("demo"), &["demo"]), None);
        assert_eq!(
            note(Some(old_id.as_str()), &[rename.to.as_str()]),
            None,
            "listed under its new id"
        );
        assert_eq!(note(Some("demo"), &["other"]), Some(ICON_MISSING_NOTE));
        assert_eq!(note(None, &["demo"]), Some(ICON_MISSING_NOTE));
        assert_eq!(
            icon_note_with(none.path(), "demo", Some("demo"), || None),
            Some(ICON_MISSING_NOTE)
        );

        let near = package(Some(("ICON.svg", GOOD_ICON)));
        assert_eq!(
            icon_note_with(near.path(), "demo", Some("demo"), || market(&["demo"])),
            Some(ICON_NOT_USED_NOTE),
            "the maker's own file was not used"
        );
    }
}
