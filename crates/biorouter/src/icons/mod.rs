//! Package icons: the one reader that turns a maker's `icon.svg` into numbers and colours.
//!
//! Every skill, bundle, extension, workflow and application may carry one file, `icon.svg`, in a
//! fixed place (the contract is `docs/extensions/package-icons.md`, the maker's guide). This module
//! reads it and refuses anything else. Nothing in the file is ever run, fetched or handed to an SVG
//! or XML engine: a small tag reader takes plain ASCII text, every shape becomes an absolute path in
//! `M L C Q A Z`, and only those numbers and two kinds of colour leave [`read_icon`].
//!
//! The reference is the website's copy, `landing/scripts/lib/icon-check.mjs`. Both readers run the
//! same case table, `icon_cases.json` beside this file, so they give one answer (colours may differ
//! by one step of 8 bits). A change to a rule goes into both readers in the same pull request, and
//! the table gains a row for it.
//!
//! - [`read`]: the file's text, its markup, its paths, the whole check, the wire read back
//!   ([`read_wire_icon`]), and finding the file in a folder, a `.zip`, a `.brxt` or a workflow.
//! - [`measure`]: the drawing at 16 px (ink, closed gaps, solid fill) and likeness to Biorouter's
//!   own signs and icons.
//! - [`colour`]: the bands a tile and an accent are held to, and the theme mixes.
//! - [`preview`]: the 16, 36 and 56 px picture, light and dark, as a PNG.
//!
//! Biorouter's own item icons live in `builtin/{skills,extensions}/<id>.svg`, compiled in. They are
//! served like any package's and are references too: a copy of one is refused unless the item is
//! that built-in.

pub mod colour;
pub mod market;
pub mod measure;
pub mod preview;
pub mod read;
pub mod sources;

use include_dir::{include_dir, Dir};
use once_cell::sync::Lazy;
use serde::Serialize;

pub use measure::{outline_of, unlike, Reference};
pub use read::{
    almost_icon_name, find_icons, icon_in_folder, read_icon, read_plain, read_wire_icon,
    CachedIcon, FolderIcon, Found, FoundIcon, IconCache, Plain,
};

/// The name the file has, byte for byte, in every package.
pub const ICON_FILE: &str = "icon.svg";

/// The reader's limits. The numbers are the guide's; the website's copy holds the same.
pub mod limits {
    /// The whole file, in bytes.
    pub const BYTES: usize = 4096;
    /// Shapes in one icon.
    pub const SHAPES: usize = 10;
    /// Path commands after clean up, all shapes together.
    pub const SEGMENTS: usize = 120;
    /// Colours of its own besides the tile's.
    pub const ACCENTS: usize = 2;
    /// Square units each coloured part covers at least.
    pub const ACCENT_AREA: f64 = 1.5;
    /// Every number lies between -NUMBER and NUMBER.
    pub const NUMBER: f64 = 100.0;
    /// Where the middle of a line may go, on the 16 unit grid.
    pub const EDGE: [f64; 2] = [1.5, 14.5];
    /// The longer side of the drawing at least; under `FILL` it is noted as small.
    pub const SPAN: f64 = 10.0;
    pub const FILL: f64 = 11.0;
    /// Square units of ink at 16 px, at least.
    pub const INK: f64 = 12.0;
    /// Square units of solid fill, at most.
    pub const SOLID: f64 = 24.0;
    /// Square pixels, at 16 px, lost in gaps under 1 px wide.
    pub const CLOSED: f64 = 16.0;
    /// Share of the drawing's own box that is ink at 16 px.
    pub const SHARE: f64 = 0.67;
    /// Characters in one mark's path as the page receives it.
    pub const WIRE: usize = 2000;
    /// Problems reported at once.
    pub const PROBLEMS: usize = 3;
}

/// An icon as the page receives it: numbers and hex colours only, never SVG.
///
/// `stroke` is `Some(0)` for the line colour or absent; `fill` is `Some(0)` for the line colour,
/// `Some(1)` or `Some(2)` for an accent, or absent. Accents are never strokes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Icon {
    pub color: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub accents: Vec<String>,
    pub marks: Vec<Mark>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Mark {
    pub d: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stroke: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill: Option<u8>,
}

/// What the reader measured on a drawing it accepted.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Measured {
    /// Square pixels at 16 px lost in gaps under 1 px wide.
    pub closed: f64,
    /// Square units of ink at 16 px.
    pub black: f64,
    /// Square units of solid fill.
    pub solid: f64,
    /// Share of the drawing's own box that is ink.
    pub share: f64,
    /// The longer side of the drawing.
    pub span: f64,
    pub shapes: usize,
    /// Path commands, all shapes together.
    pub points: usize,
    pub contrast: Contrast,
    /// `[x0, y0, x1, y1]`.
    pub bounds: [f64; 4],
}

/// The lowest contrast of the line, and of each accent, over the six theme tiles.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Contrast {
    pub line: f64,
    pub accents: Vec<f64>,
}

/// An accepted icon.
#[derive(Debug, Clone, PartialEq)]
pub struct Read {
    /// What travels to the page.
    pub icon: Icon,
    /// Sentences for the maker: a colour drawn differently, a drawing a little small.
    pub notes: Vec<String>,
    /// The file in its clean form: reading it again gives the same icon.
    pub clean: String,
    pub measured: Measured,
}

/// A refused icon: at most three problems, then "Fix these first". No sentence quotes the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub problems: Vec<String>,
    pub notes: Vec<String>,
}

/// What to compare a drawing against besides the signs every reader refuses.
#[derive(Clone, Copy, Default)]
pub struct ReadOptions<'a> {
    /// Biorouter's own item icons: a copy of one is refused.
    pub own: &'a [Reference],
    /// The item being read, as `skill:<id>` or `extension:<id>`, so its own compiled icon is not
    /// refused as a copy.
    pub self_id: Option<&'a str>,
    /// Listed icons: a near twin is a note, not a refusal.
    pub listed: &'a [Reference],
}

impl ReadOptions<'static> {
    /// How a package's icon is read: Biorouter's own icons are references.
    pub fn with_own_icons() -> Self {
        ReadOptions {
            own: own_references(),
            self_id: None,
            listed: &[],
        }
    }
}

impl<'a> ReadOptions<'a> {
    /// The same options for one item, so its own compiled icon is not its copy.
    pub fn for_item(self, self_id: &'a str) -> ReadOptions<'a> {
        ReadOptions {
            self_id: Some(self_id),
            ..self
        }
    }
}

/// The page's own gate on a mark's path: `^[MLCQAZ0-9 .\-]{1,2000}$`.
pub fn is_wire_path(d: &str) -> bool {
    !d.is_empty()
        && d.len() <= limits::WIRE
        && d.bytes().all(|b| {
            matches!(
                b,
                b'M' | b'L' | b'C' | b'Q' | b'A' | b'Z' | b'0'..=b'9' | b' ' | b'.' | b'-'
            )
        })
}

/// The page's own gate on a colour: `^#[0-9a-f]{6}$`.
pub fn is_wire_color(c: &str) -> bool {
    let b = c.as_bytes();
    b.len() == 7
        && b[0] == b'#'
        && b[1..]
            .iter()
            .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

// ---------------------------------------------------------------------------------------------
// Biorouter's own item icons, compiled in.
// ---------------------------------------------------------------------------------------------

/// Which list a built-in icon belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinKind {
    Skill,
    Extension,
}

impl BuiltinKind {
    /// The prefix of the item's id as the reader names it (`skill:<id>`, `extension:<id>`).
    pub fn prefix(self) -> &'static str {
        match self {
            BuiltinKind::Skill => "skill",
            BuiltinKind::Extension => "extension",
        }
    }
}

/// Biorouter's own skill and bundle icons, one `<id>.svg` each, beside the folder's `names.json`.
///
/// The folder is the list: an icon's id is its file name, so nothing here names an item. Each
/// file's text is compiled in with `include_bytes!`, so an edit to an icon rebuilds this crate,
/// but a new file in the folder is not seen by an incremental build until something in this crate
/// changes (`the_compiled_list_is_every_file_in_the_builtin_folder` says so when it happens).
static BUILTIN_SKILL_FOLDER: Dir<'static> =
    include_dir!("$CARGO_MANIFEST_DIR/src/icons/builtin/skills");
/// Biorouter's own extension icons, one `<config key>.svg` each, read as [`BUILTIN_SKILL_FOLDER`].
static BUILTIN_EXTENSION_FOLDER: Dir<'static> =
    include_dir!("$CARGO_MANIFEST_DIR/src/icons/builtin/extensions");

/// The `.svg` files of one compiled folder as (kind, id, text), in byte order of their file names
/// (the order the website's copy reads them in, which decides which reference a drawing is named
/// after).
fn folder_icons(
    kind: BuiltinKind,
    folder: &'static Dir<'static>,
) -> Vec<(BuiltinKind, &'static str, &'static str)> {
    let mut files: Vec<(&'static str, &'static str, &'static str)> = folder
        .files()
        .filter_map(|file| {
            let name = file.path().file_name()?.to_str()?;
            let id = name.strip_suffix(".svg")?;
            Some((name, id, file.contents_utf8()?))
        })
        .collect();
    files.sort_unstable_by_key(|(name, _, _)| *name);
    files
        .into_iter()
        .map(|(_, id, text)| (kind, id, text))
        .collect()
}

/// Every compiled icon, skills first.
pub(crate) fn builtin_files(
) -> impl Iterator<Item = &'static (BuiltinKind, &'static str, &'static str)> {
    static FILES: Lazy<Vec<(BuiltinKind, &'static str, &'static str)>> = Lazy::new(|| {
        let mut files = folder_icons(BuiltinKind::Skill, &BUILTIN_SKILL_FOLDER);
        files.extend(folder_icons(
            BuiltinKind::Extension,
            &BUILTIN_EXTENSION_FOLDER,
        ));
        files
    });
    FILES.iter()
}

const SKILL_NAMES: &str = include_str!("builtin/skills/names.json");
const EXTENSION_NAMES: &str = include_str!("builtin/extensions/names.json");

/// The name a person reads for a built-in item, from its folder's `names.json`; the id with its
/// dashes and underscores as spaces when the file has none.
pub fn builtin_name(kind: BuiltinKind, id: &str) -> String {
    static NAMES: Lazy<[serde_json::Map<String, serde_json::Value>; 2]> = Lazy::new(|| {
        let parse = |text: &str| match serde_json::from_str::<serde_json::Value>(text) {
            Ok(serde_json::Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        };
        [parse(SKILL_NAMES), parse(EXTENSION_NAMES)]
    });
    let names = &NAMES[match kind {
        BuiltinKind::Skill => 0,
        BuiltinKind::Extension => 1,
    }];
    names
        .get(id)
        .and_then(|v| v.get(0))
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| id.replace(['-', '_'], " "))
}

/// One of Biorouter's own item icons, read as itself.
#[derive(Debug, Clone)]
pub struct BuiltinIcon {
    pub kind: BuiltinKind,
    pub id: &'static str,
    pub name: String,
    pub icon: Icon,
}

/// Biorouter's own item icons as references: a drawing that copies one is refused unless it is
/// that item. Each is read with no references, as the website's copy reads them.
pub fn own_references() -> &'static [Reference] {
    static OWN: Lazy<Vec<Reference>> = Lazy::new(|| {
        builtin_files()
            .filter_map(|(kind, id, text)| {
                let read = read_icon(text.as_bytes(), &ReadOptions::default()).ok()?;
                Some(Reference::from_icon(
                    format!("the icon of {}", builtin_name(*kind, id)),
                    &read.icon,
                    Some(format!("{}:{}", kind.prefix(), id)),
                ))
            })
            .collect()
    });
    &OWN
}

/// Biorouter's own item icons, each read as itself with every reference. One that fails is left
/// out (a test holds that none does), so the plain mark stands in.
pub fn builtin_icons() -> &'static [BuiltinIcon] {
    static ICONS: Lazy<Vec<BuiltinIcon>> = Lazy::new(|| {
        builtin_files()
            .filter_map(|(kind, id, text)| {
                let self_id = format!("{}:{}", kind.prefix(), id);
                let read = read_icon(
                    text.as_bytes(),
                    &ReadOptions::with_own_icons().for_item(&self_id),
                )
                .ok()?;
                Some(BuiltinIcon {
                    kind: *kind,
                    id,
                    name: builtin_name(*kind, id),
                    icon: read.icon,
                })
            })
            .collect()
    });
    &ICONS
}

/// The compiled icon of one built-in item.
pub fn builtin_icon(kind: BuiltinKind, id: &str) -> Option<&'static Icon> {
    builtin_icons()
        .iter()
        .find(|b| b.kind == kind && b.id == id)
        .map(|b| &b.icon)
}

#[cfg(test)]
mod tests;
