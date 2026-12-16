//! `biorouter icon check`, through the real binary, on throwaway packages: an `icon.svg`, a skill
//! folder, a `.zip`, a `.brxt` and a workflow. Nothing is fetched and no keychain is read.
//!
//! - an accepted icon prints `good.` and exits 0; a refused one prints `not yet.` with its
//!   sentences and exits 1, and so does a path holding no icon;
//! - `-o` writes a PNG and says where, and a name that is not `.png` is refused before anything
//!   is read;
//! - `--json` prints the result, with the numbers the page receives;
//! - a drawing like a listed icon is noted, and the picture puts the listed icons beside it;
//! - the two skills that teach packaging ship the same guide byte for byte.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// The guide's example: a tube, which the reader accepts.
const GOOD_ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#4b7d36" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">
  <rect x="4.25" y="2" width="7.5" height="3" rx="1"/>
  <path d="M5.5 5v4.75L8 14.25l2.5-4.5V5"/>
  <path d="M11.75 3.5h1c.5 0 .75.25.75.75v3"/>
  <path d="M6.6 11h2.8L8 13.4Z" fill="#3a62a3" stroke="none"/>
</svg>
"##;

/// A file the reader refuses: a script is never drawn.
const REFUSED_ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><script>alert(1)</script></svg>
"##;

const SKILL_MD: &str =
    "---\nname: tube-keeper\ndescription: Keeps a freezer's sample list.\n---\n\nBody.\n";

struct Scratch {
    dir: tempfile::TempDir,
}

impl Scratch {
    fn new() -> Scratch {
        let dir = tempfile::tempdir().unwrap();
        for sub in ["home", "root/config", "root/data", "work"] {
            std::fs::create_dir_all(dir.path().join(sub)).unwrap();
        }
        Scratch { dir }
    }

    fn work(&self) -> PathBuf {
        self.dir.path().join("work")
    }

    /// Writes `files` under the work folder and returns the path of the first.
    fn write(&self, files: &[(&str, &str)]) -> PathBuf {
        for (path, body) in files {
            let full = self.work().join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, body).unwrap();
        }
        self.work().join(files[0].0)
    }

    /// A zip archive under the work folder holding `files`.
    fn zip(&self, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let path = self.work().join(name);
        let mut writer = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let options =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (entry, body) in files {
            writer.start_file(*entry, options).unwrap();
            writer.write_all(body.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
        path
    }

    fn run(&self, args: &[&std::ffi::OsStr]) -> Output {
        let home = self.dir.path().join("home");
        let mut command = Command::new(env!("CARGO_BIN_EXE_biorouter"));
        command
            .args(args)
            .env_clear()
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("APPDATA", home.join("AppData/Roaming"))
            .env("LOCALAPPDATA", home.join("AppData/Local"))
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_DATA_HOME", home.join(".local/share"))
            .env("XDG_STATE_HOME", home.join(".local/state"))
            .env("BIOROUTER_PATH_ROOT", self.dir.path().join("root"))
            .env("BIOROUTER_DISABLE_KEYRING", "1")
            .env("BIOROUTER_CLASSIC", "1")
            .env("DO_NOT_TRACK", "1")
            .current_dir(self.work())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for key in ["PATH", "SystemRoot", "WINDIR", "TMP", "TEMP", "TMPDIR"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        command.output().unwrap()
    }

    fn check(&self, args: &[&Path]) -> Output {
        let mut all: Vec<&std::ffi::OsStr> = vec!["icon".as_ref(), "check".as_ref()];
        all.extend(args.iter().map(|p| p.as_os_str()));
        self.run(&all)
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn said(output: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn an_accepted_icon_is_good_and_a_refused_one_is_not_yet() {
    let scratch = Scratch::new();
    let good = scratch.write(&[("good/icon.svg", GOOD_ICON)]);
    let output = scratch.check(&[&good]);
    assert_eq!(output.status.code(), Some(0), "{}", said(&output));
    assert!(stdout(&output).contains(": good."), "{}", said(&output));

    let refused = scratch.write(&[("refused/icon.svg", REFUSED_ICON)]);
    let output = scratch.check(&[&refused]);
    assert_eq!(output.status.code(), Some(1), "{}", said(&output));
    let text = stdout(&output);
    assert!(text.contains(": not yet."), "{text}");
    let problems: Vec<&str> = text
        .lines()
        .skip_while(|line| !line.ends_with(": not yet."))
        .skip(1)
        .filter(|line| line.starts_with("  "))
        .collect();
    assert!(!problems.is_empty(), "a refusal says why: {text}");
    assert!(
        !text.contains("alert(1)"),
        "the file is never quoted: {text}"
    );

    // Both at once: one refused icon refuses the run.
    let output = scratch.check(&[&good, &refused]);
    assert_eq!(output.status.code(), Some(1), "{}", said(&output));
}

#[test]
fn a_folder_a_zip_a_brxt_and_a_workflow_are_read_as_the_app_reads_them() {
    let scratch = Scratch::new();
    scratch.write(&[
        ("tube-keeper/SKILL.md", SKILL_MD),
        ("tube-keeper/icon.svg", GOOD_ICON),
    ]);
    let output = scratch.check(&[&scratch.work().join("tube-keeper")]);
    assert_eq!(output.status.code(), Some(0), "{}", said(&output));
    assert!(stdout(&output).contains("good."), "{}", said(&output));

    let zip = scratch.zip(
        "tube-keeper.zip",
        &[
            ("tube-keeper/SKILL.md", SKILL_MD),
            ("tube-keeper/icon.svg", GOOD_ICON),
        ],
    );
    let output = scratch.check(&[&zip]);
    assert_eq!(output.status.code(), Some(0), "{}", said(&output));

    let brxt = scratch.zip(
        "tubes.brxt",
        &[("manifest.json", "{}"), ("icon.svg", REFUSED_ICON)],
    );
    let output = scratch.check(&[&brxt]);
    assert_eq!(output.status.code(), Some(1), "{}", said(&output));
    assert!(stdout(&output).contains("not yet."), "{}", said(&output));

    let indented: String = GOOD_ICON
        .lines()
        .map(|line| format!("  {line}\n"))
        .collect();
    let workflow = format!("title: Tubes\ndescription: Keeps tubes.\nicon: |\n{indented}");
    let yaml = scratch.write(&[("tubes.yaml", workflow.as_str())]);
    let output = scratch.check(&[&yaml]);
    assert_eq!(output.status.code(), Some(0), "{}", said(&output));

    // A folder with no icon says so and exits 1, so a checklist step cannot pass on nothing.
    let bare = scratch.write(&[("bare/SKILL.md", SKILL_MD)]);
    let output = scratch.check(&[bare.parent().unwrap()]);
    assert_eq!(output.status.code(), Some(1), "{}", said(&output));
}

#[test]
fn the_picture_is_a_png_and_its_name_must_say_so() {
    let scratch = Scratch::new();
    let icon = scratch.write(&[("tube/icon.svg", GOOD_ICON)]);
    let picture = scratch.dir.path().join("preview.png");
    let output = scratch.run(&[
        "icon".as_ref(),
        "check".as_ref(),
        icon.as_os_str(),
        "-o".as_ref(),
        picture.as_os_str(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", said(&output));
    let bytes = std::fs::read(&picture).expect("the picture was written");
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    assert!(
        stdout(&output).contains(&format!("Picture: {}", picture.display())),
        "{}",
        said(&output)
    );

    let jpeg = scratch.dir.path().join("preview.jpg");
    let output = scratch.run(&[
        "icon".as_ref(),
        "check".as_ref(),
        icon.as_os_str(),
        "-o".as_ref(),
        jpeg.as_os_str(),
    ]);
    assert_eq!(output.status.code(), Some(2), "{}", said(&output));
    assert!(!jpeg.exists());

    // A picture written inside the folder being checked would travel with the package.
    let folder = icon.parent().unwrap();
    let inside = folder.join("preview.png");
    let output = scratch.run(&[
        "icon".as_ref(),
        "check".as_ref(),
        folder.as_os_str(),
        "-o".as_ref(),
        inside.as_os_str(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", said(&output));
    assert!(stdout(&output).contains("Keep it out"), "{}", said(&output));
}

#[test]
fn json_carries_the_numbers_the_page_receives() {
    let scratch = Scratch::new();
    let icon = scratch.write(&[("tube/icon.svg", GOOD_ICON)]);
    let output = scratch.run(&[
        "icon".as_ref(),
        "check".as_ref(),
        icon.as_os_str(),
        "--json".as_ref(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", said(&output));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["good"], true);
    let first = &report["icons"][0];
    assert_eq!(first["good"], true);
    assert!(first["icon"]["color"]
        .as_str()
        .is_some_and(|c| c.starts_with('#')));
    assert_eq!(first["icon"]["marks"].as_array().map(Vec::len), Some(4));

    let refused = scratch.write(&[("bad/icon.svg", REFUSED_ICON)]);
    let output = scratch.run(&[
        "icon".as_ref(),
        "check".as_ref(),
        refused.as_os_str(),
        "--json".as_ref(),
    ]);
    assert_eq!(output.status.code(), Some(1), "{}", said(&output));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["good"], false);
    assert!(report["icons"][0]["problems"]
        .as_array()
        .is_some_and(|p| !p.is_empty()));
}

/// One listed icon drawn only in lines, as SVG text, with the reader's verdict that it passes.
fn a_listed_line_drawing() -> (String, String) {
    let market = biorouter::icons::market::MarketIcons::embedded().expect("the map reads");
    let options = biorouter::icons::ReadOptions::with_own_icons();
    for (key, icon) in &market.icons {
        if icon.marks.iter().any(|mark| mark.fill.is_some()) || !icon.accents.is_empty() {
            continue;
        }
        let paths: String = icon
            .marks
            .iter()
            .map(|mark| format!("  <path d=\"{}\"/>\n", mark.d))
            .collect();
        let svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\" color=\"{}\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.25\" stroke-linecap=\"round\" stroke-linejoin=\"round\">\n{paths}</svg>\n",
            icon.color
        );
        if biorouter::icons::read_icon(svg.as_bytes(), &options).is_ok() {
            let id = key.split_once(':').unwrap().1.to_string();
            return (id, svg);
        }
    }
    panic!("no listed icon is drawn only in lines");
}

#[test]
fn a_copy_of_a_listed_icon_is_noted_and_shown_beside_its_neighbours() {
    let scratch = Scratch::new();
    let (id, svg) = a_listed_line_drawing();
    let icon = scratch.write(&[("twin-check/icon.svg", svg.as_str())]);
    let picture = scratch.dir.path().join("twin.png");
    let output = scratch.run(&[
        "icon".as_ref(),
        "check".as_ref(),
        icon.as_os_str(),
        "-o".as_ref(),
        picture.as_os_str(),
    ]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "a twin is a note: {}",
        said(&output)
    );
    let text = stdout(&output);
    assert!(
        text.contains(&format!("It looks a lot like the icon of {id}.")),
        "{text}"
    );
    assert!(
        text.contains("the three listed icons closest to it"),
        "{text}"
    );

    // The same file in a folder named for the listed item is the item itself: no twin.
    let own = scratch.write(&[(&format!("{id}/icon.svg"), svg.as_str())]);
    let output = scratch.check(&[own.parent().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "{}", said(&output));
    assert!(
        !stdout(&output).contains(&format!("the icon of {id}.")),
        "{}",
        said(&output)
    );
}

fn builtin_skills() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../biorouter/src/agents/builtin_skills")
}

/// Both skills that teach packaging ship the same guide, and each points to it and to the check.
#[test]
fn the_two_packaging_skills_ship_the_same_icon_guide() {
    let skills = builtin_skills();
    let one = std::fs::read(skills.join("develop-biorouter-skill/references/icon.md")).unwrap();
    let two = std::fs::read(skills.join("develop-biorouter-extension/references/icon.md")).unwrap();
    assert!(one == two, "the two references/icon.md differ");
    let guide = String::from_utf8(one).unwrap();
    assert!(guide.contains("biorouter icon check"));
    // A bundle's members installed one by one are top-level skills: they never take the
    // bundle's top `icon.svg`, so the maker is told to give such a skill its own.
    assert!(
        guide.contains("A skill installed on its own, outside its bundle"),
        "the guide says a skill installed alone does not wear its bundle's icon"
    );

    for skill in ["develop-biorouter-skill", "develop-biorouter-extension"] {
        let text = std::fs::read_to_string(skills.join(skill).join("SKILL.md")).unwrap();
        assert!(text.contains("references/icon.md"), "{skill}");
        assert!(
            text.contains("[ ] icon.svg drawn") && text.contains("biorouter icon check"),
            "{skill}: the checklist has the icon step"
        );
    }
    for skill in ["about-biorouter", "develop-biorouter"] {
        let text = std::fs::read_to_string(skills.join(skill).join("SKILL.md")).unwrap();
        assert!(
            text.contains("icon.svg") && text.contains("references/icon.md"),
            "{skill}: one sentence points to the guide"
        );
    }
}

/// `biorouter skill install` says once when the skill it installed shows the plain icon, and
/// says nothing about icons when the package carries a good one.
#[test]
fn a_skill_install_says_when_the_skill_shows_a_plain_icon() {
    let scratch = Scratch::new();
    let install =
        |zip: &Path| scratch.run(&["skill".as_ref(), "install".as_ref(), zip.as_os_str()]);
    let bare = scratch.zip("bare.zip", &[("SKILL.md", SKILL_MD)]);
    let output = install(&bare);
    assert_eq!(output.status.code(), Some(0), "{}", said(&output));
    assert_eq!(
        stdout(&output)
            .matches("This skill has no icon yet, so it shows a plain one.")
            .count(),
        1,
        "{}",
        said(&output)
    );

    let drawn_skill = SKILL_MD.replace("tube-keeper", "tube-drawer");
    let drawn = scratch.zip(
        "drawn.zip",
        &[("SKILL.md", drawn_skill.as_str()), ("icon.svg", GOOD_ICON)],
    );
    let output = install(&drawn);
    assert_eq!(output.status.code(), Some(0), "{}", said(&output));
    for sentence in ["no icon yet", "icon was not used"] {
        assert!(!stdout(&output).contains(sentence), "{}", said(&output));
    }
}
