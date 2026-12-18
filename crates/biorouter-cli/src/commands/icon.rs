//! `biorouter icon check`: the maker's check of a package icon.
//!
//! It takes an `icon.svg`, a skill or bundle folder, a `.zip`, a `.brxt` or a workflow YAML, finds
//! every icon it holds with the one reader (`biorouter::icons`), and prints `good.` or `not yet.`
//! for each, then one sentence per note or problem. It exits 1 when an icon is refused or a path
//! holds none. With `-o picture.png` it also writes the icons at 16, 36 and 56 px, light above
//! dark, so the agent's side panel (which opens a shell call's `-o` target) and the person see
//! them without a step.
//!
//! Nothing in a file is run or fetched, and no sentence quotes the file: the reader's sentences
//! name only what Biorouter knows.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::Result;
use biorouter::icons::{self, preview, Icon, ReadOptions, Reference};
use serde::Serialize;

/// What `biorouter icon check` was asked.
#[derive(Debug, Clone)]
pub struct CheckArgs {
    pub paths: Vec<PathBuf>,
    /// Where to write the picture, a `.png` file.
    pub output: Option<PathBuf>,
    pub json: bool,
}

/// One icon the paths held, read.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Checked {
    /// The file as the person reads it: its path, or its place inside a folder or an archive.
    pub label: String,
    pub good: bool,
    /// What the page receives, when the icon was accepted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<Icon>,
    /// Why it was refused: at most three sentences, then "Fix these first".
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
    /// Sentences for the maker on an accepted icon: a colour drawn differently, a near twin.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// The listed icons closest to it, nearest first, for the picture.
    #[serde(skip)]
    pub near: Vec<Icon>,
}

/// Everything one run found.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// Every icon was accepted and every path held one.
    pub good: bool,
    /// Sentences about the paths themselves: an icon missing, a name almost `icon.svg`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    pub icons: Vec<Checked>,
    /// Where the picture was written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
}

/// One listed icon: its catalog id (`plate-reader`) and the icon the marketplace shows for it.
pub struct ListedIcon {
    pub id: String,
    pub icon: Icon,
    outline: Vec<[f64; 2]>,
}

impl ListedIcon {
    pub fn new(id: String, icon: Icon) -> ListedIcon {
        let outline = icons::outline_of(&icon);
        ListedIcon { id, icon, outline }
    }

    /// The reference a drawing is compared against, named by the listed id.
    fn reference(&self) -> Reference {
        Reference::from_icon(self.id.clone(), &self.icon, None)
    }
}

/// How many listed icons the picture puts beside each drawing.
const NEAR_SHOWN: usize = 3;

/// The icons the marketplace lists, as this build carries them: a near twin is noted against
/// them, and the picture shows the closest beside each drawing. Read from the copy compiled into
/// the binary, so a check never touches the network. Empty when that copy does not read.
pub fn listed_icons() -> Vec<ListedIcon> {
    let Ok(market) = icons::market::MarketIcons::embedded() else {
        return Vec::new();
    };
    market
        .icons
        .into_iter()
        .filter_map(|(key, icon)| {
            let (_, id) = key.split_once(':')?;
            Some(ListedIcon::new(id.to_string(), icon))
        })
        .collect()
}

/// The name the item at `path` is most likely listed under: its folder's name, or the file's name
/// without its extension (`my-skill.zip`, `myextension.brxt`), or for an `icon.svg` the folder it
/// sits in. A listed icon under that name is the item itself, so it is neither a twin nor shown
/// beside it.
fn own_name(path: &Path) -> Option<String> {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let named = if absolute.file_name().is_some_and(|n| n == icons::ICON_FILE) {
        absolute.parent()?.to_path_buf()
    } else {
        absolute
    };
    let name = if named.is_dir() {
        named.file_name()?.to_string_lossy().into_owned()
    } else {
        named.file_stem()?.to_string_lossy().into_owned()
    };
    Some(name.to_ascii_lowercase())
}

/// Reads every icon `paths` hold, as the app would read them, comparing each against `listed`.
pub fn check(paths: &[PathBuf], listed: &[ListedIcon]) -> Report {
    let mut report = Report {
        good: true,
        notes: Vec::new(),
        icons: Vec::new(),
        picture: None,
    };
    for path in paths {
        let own = own_name(path);
        let others: Vec<&ListedIcon> = listed
            .iter()
            .filter(|l| own.as_deref() != Some(l.id.as_str()))
            .collect();
        let references: Vec<Reference> = others.iter().map(|l| l.reference()).collect();
        let options = ReadOptions {
            listed: &references,
            ..ReadOptions::with_own_icons()
        };
        let found = icons::find_icons(path);
        report.notes.extend(found.notes);
        if found.found.is_empty() {
            report.good = false;
        }
        for item in found.found {
            let checked = match item.source {
                Ok(bytes) => match icons::read_icon(&bytes, &options) {
                    Ok(read) => Checked {
                        label: item.label,
                        good: true,
                        near: nearest(&read.icon, &others),
                        icon: Some(read.icon),
                        problems: Vec::new(),
                        notes: read.notes,
                    },
                    Err(refused) => Checked {
                        label: item.label,
                        good: false,
                        icon: None,
                        problems: refused.problems,
                        notes: Vec::new(),
                        near: Vec::new(),
                    },
                },
                Err(why) => Checked {
                    label: item.label,
                    good: false,
                    icon: None,
                    problems: vec![why],
                    notes: Vec::new(),
                    near: Vec::new(),
                },
            };
            report.good &= checked.good;
            report.icons.push(checked);
        }
    }
    report
}

/// The [`NEAR_SHOWN`] listed icons whose outlines are closest to `icon`'s, nearest first.
fn nearest(icon: &Icon, listed: &[&ListedIcon]) -> Vec<Icon> {
    let outline = icons::outline_of(icon);
    let mut near: Vec<(f64, &ListedIcon)> = listed
        .iter()
        .map(|l| (icons::unlike(&outline, &l.outline), *l))
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
    near.into_iter()
        .take(NEAR_SHOWN)
        .map(|(_, l)| l.icon.clone())
        .collect()
}

/// The picture of every accepted icon in `report`, each beside the listed icons closest to it, or
/// `None` when no icon was accepted.
pub fn picture(report: &Report) -> Option<Vec<u8>> {
    let rows: Vec<preview::SheetRow<'_>> = report
        .icons
        .iter()
        .filter_map(|checked| {
            Some(preview::SheetRow {
                icon: checked.icon.as_ref()?,
                near: checked.near.iter().collect(),
            })
        })
        .collect();
    (!rows.is_empty()).then(|| preview::sheet(&rows, 3))
}

/// Why `output` cannot take the picture, in one sentence, or `None` when it can.
pub fn output_refusal(output: &Path, paths: &[PathBuf]) -> Option<String> {
    let name = output
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if !name.ends_with(".png") {
        return Some("Write the picture to a file whose name ends in .png.".to_string());
    }
    if paths.iter().any(|p| p == output) {
        return Some(
            "Write the picture to a new file, not to one that is being checked.".to_string(),
        );
    }
    None
}

/// Whether `output` sits inside one of the folders being checked, so it would travel with the
/// package.
fn inside_a_package(output: &Path, paths: &[PathBuf]) -> bool {
    let absolute = |p: &Path| {
        std::path::absolute(p)
            .map(|p| p.components().collect::<PathBuf>())
            .unwrap_or_else(|_| p.to_path_buf())
    };
    let output = absolute(output);
    paths
        .iter()
        .filter(|p| p.is_dir())
        .any(|folder| output.starts_with(absolute(folder)))
}

/// The lines a person reads for `report`.
pub fn text_lines(report: &Report) -> Vec<String> {
    let mut lines: Vec<String> = report.notes.clone();
    for checked in &report.icons {
        if checked.good {
            lines.push(format!("{}: good.", checked.label));
            lines.extend(checked.notes.iter().map(|n| format!("  {n}")));
        } else {
            lines.push(format!("{}: not yet.", checked.label));
            lines.extend(checked.problems.iter().map(|p| format!("  {p}")));
        }
    }
    lines
}

/// `biorouter icon check`.
pub fn handle_check(args: CheckArgs) -> Result<()> {
    if let Some(why) = args
        .output
        .as_deref()
        .and_then(|output| output_refusal(output, &args.paths))
    {
        eprintln!("{why}");
        std::process::exit(2);
    }
    let listed = listed_icons();
    let mut report = check(&args.paths, &listed);
    let mut after: Vec<String> = Vec::new();
    if let Some(output) = args.output.as_deref() {
        let beside = report.icons.iter().any(|checked| !checked.near.is_empty());
        match picture(&report) {
            Some(png) => {
                std::fs::write(output, png).map_err(|error| {
                    anyhow::anyhow!(
                        "Could not write the picture to {}: {error}",
                        output.display()
                    )
                })?;
                report.picture = Some(output.display().to_string());
                after.push(if !beside {
                    format!("Picture: {}", output.display())
                } else {
                    format!(
                        "Picture: {} (to the right of each icon, the three listed icons closest to it)",
                        output.display()
                    )
                });
                if inside_a_package(output, &args.paths) {
                    after.push(
                        "The picture is inside the package. Keep it out when you share the package."
                            .to_string(),
                    );
                }
            }
            None => after.push("No picture was written, because no icon passed yet.".to_string()),
        }
    }
    if args.json {
        super::print_line(serde_json::to_string(&report)?);
    } else {
        for line in text_lines(&report).into_iter().chain(after) {
            super::print_line(line);
        }
    }
    if !report.good {
        let _ = std::io::stdout().flush();
        std::process::exit(1);
    }
    Ok(())
}
