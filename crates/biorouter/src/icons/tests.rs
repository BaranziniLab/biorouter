//! The reader's tests.
//!
//! Most of them hold this reader to the website's (`landing/scripts/lib/icon-check.mjs`) on the same
//! files, so the two give one answer:
//!
//! - `icon_cases.json`, beside this file: the shared case table the website's tests read too.
//! - `tests/fixtures/icons/attack.json.gz`: 151 hostile files from the security review, each with
//!   what the review wants and the website's answer.
//! - `tests/fixtures/icons/export.json.gz`: every icon the export wrote (215 listed items and 36 of
//!   Biorouter's own), with the export's report and the website's answer.
//! - `tests/fixtures/icons/archives.json.gz`: the `.zip` and `.brxt` cases and what the website
//!   finds in them.
//!
//! `node crates/biorouter/tests/fixtures/icons/refresh.mjs` writes the three answers again from the
//! website's reader. A change to a rule goes into both readers, then the fixtures are refreshed.
//! It also writes `reader.sha256`, which holds the fixtures to the website's reader as it is now.

use super::read::{tidy, write_path};
use super::*;
use base64::Engine as _;
use serde_json::{json, Value};
use std::io::Read as _;
use std::path::Path;

const CASES: &str = include_str!("icon_cases.json");
const ATTACK: &[u8] = include_bytes!("../../tests/fixtures/icons/attack.json.gz");
const EXPORT: &[u8] = include_bytes!("../../tests/fixtures/icons/export.json.gz");
const ARCHIVES: &[u8] = include_bytes!("../../tests/fixtures/icons/archives.json.gz");
const MATH: &[u8] = include_bytes!("../../tests/fixtures/icons/math.json.gz");
const COSTLY: &[u8] = include_bytes!("../../tests/fixtures/icons/costly.json.gz");
const SHEET: &[u8] = include_bytes!("../../tests/fixtures/icons/sheet.json.gz");

fn gunzip(bytes: &[u8]) -> Value {
    let mut text = String::new();
    flate2::read::GzDecoder::new(bytes)
        .read_to_string(&mut text)
        .expect("a fixture unzips");
    serde_json::from_str(&text).expect("a fixture is JSON")
}

/// A row's file: `svg` as UTF-8 text (as the website's reader takes a string), `text` with each
/// byte as the character of the same number (how `refresh.mjs` writes plain ASCII), or
/// `base64`/`bytes`.
fn bytes_of(row: &Value) -> Vec<u8> {
    if let Some(text) = row.get("svg").and_then(Value::as_str) {
        return text.as_bytes().to_vec();
    }
    if let Some(text) = row.get("text").and_then(Value::as_str) {
        return text.chars().map(|c| c as u32 as u8).collect();
    }
    for key in ["base64", "bytes"] {
        if let Some(b64) = row.get(key).and_then(Value::as_str) {
            return base64::engine::general_purpose::STANDARD
                .decode(b64)
                .expect("base64 in a fixture");
        }
    }
    panic!("a row with no file: {row}");
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Whether an icon is the website's, every color and mark exactly. The math is Node's, so the
/// colors agree to the bit (the wire form still allows one step, for a reader elsewhere).
fn same_icon(got: &Icon, want: &Value) -> Result<(), String> {
    let wire = serde_json::to_value(got).expect("an icon serializes");
    if &wire != want {
        return Err(format!("icon {wire} against {want}"));
    }
    Ok(())
}

/// The Rust answer against the website's: the verdict, every sentence, and on an accepted file the
/// icon and every measure.
fn same_answer(got: &Result<Read, Refused>, want: &Value) -> Result<(), String> {
    let ok = want["ok"].as_bool().unwrap_or(false);
    let (problems, notes) = match got {
        Ok(read) => (Vec::new(), read.notes.clone()),
        Err(refused) => (refused.problems.clone(), refused.notes.clone()),
    };
    if got.is_ok() != ok
        || problems != strings(want.get("problems"))
        || notes != strings(want.get("notes"))
    {
        return Err(format!(
            "got {} {problems:?} {notes:?}, the website's reader {} {} {}",
            if got.is_ok() { "accepted" } else { "refused" },
            if ok { "accepted" } else { "refused" },
            want["problems"],
            want["notes"],
        ));
    }
    let Ok(read) = got else { return Ok(()) };
    same_icon(&read.icon, &want["icon"])?;
    // Every measure to the last bit: the math is Node's (see `measure::js`).
    let m = &want["measured"];
    let n = |v: &Value| {
        v.as_str()
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(f64::NAN)
    };
    let measured = &read.measured;
    let mut pairs = vec![
        ("closed", measured.closed, n(&m["closed"])),
        ("black", measured.black, n(&m["black"])),
        ("solid", measured.solid, n(&m["solid"])),
        ("share", measured.share, n(&m["share"])),
        ("span", measured.span, n(&m["span"])),
        (
            "shapes",
            measured.shapes as f64,
            m["shapes"].as_f64().unwrap_or(f64::NAN),
        ),
        (
            "points",
            measured.points as f64,
            m["points"].as_f64().unwrap_or(f64::NAN),
        ),
        (
            "line contrast",
            measured.contrast.line,
            n(&m["contrast"]["line"]),
        ),
    ];
    let bounds = m["bounds"].as_array().cloned().unwrap_or_default();
    let accents = m["contrast"]["accents"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if bounds.len() != 4 || accents.len() != measured.contrast.accents.len() {
        return Err(format!("bounds {bounds:?}, accent contrast {accents:?}"));
    }
    for (i, b) in bounds.iter().enumerate() {
        pairs.push(("bounds", measured.bounds[i], n(b)));
    }
    for (i, a) in accents.iter().enumerate() {
        pairs.push(("accent contrast", measured.contrast.accents[i], n(a)));
    }
    for (key, a, b) in pairs {
        if a.to_bits() != b.to_bits() {
            return Err(format!("{key} {a:?} against {b:?}"));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// The shared table.
// ---------------------------------------------------------------------------------------------

#[test]
fn the_shared_case_table_gives_the_websites_answers() {
    let cases: Vec<Value> = serde_json::from_str(CASES).expect("icon_cases.json is JSON");
    assert!(cases.len() >= 69, "the table has {} rows", cases.len());
    let mut wrong = Vec::new();
    let (mut good, mut bad) = (0, 0);
    for row in &cases {
        let name = row["name"].as_str().unwrap_or("?");
        let got = read_icon(&bytes_of(row), &ReadOptions::default());
        if row["ok"].as_bool() == Some(true) {
            good += 1;
            match &got {
                Ok(read) => {
                    if let Err(why) = same_icon(&read.icon, &row["icon"]) {
                        wrong.push(format!("{name}: {why}"));
                    }
                    // A clean file is stable: reading it again gives the same drawing.
                    match read_icon(read.clean.as_bytes(), &ReadOptions::default()) {
                        Ok(again) if again.icon == read.icon => {}
                        _ => wrong.push(format!(
                            "{name}: the clean form does not read back the same"
                        )),
                    }
                    // What the page receives reads back as itself.
                    match read_wire_icon(&row["icon"], &ReadOptions::default()) {
                        Ok(back) if same_icon(&back.icon, &row["icon"]).is_ok() => {}
                        Ok(_) => wrong.push(format!("{name}: the wire icon reads back as another")),
                        Err(refused) => wrong.push(format!(
                            "{name}: the wire icon is refused: {:?}",
                            refused.problems
                        )),
                    }
                }
                Err(refused) => {
                    wrong.push(format!("{name}: wanted good, got {:?}", refused.problems))
                }
            }
        } else {
            bad += 1;
            let problem = row["problem"].as_str().unwrap_or("");
            match &got {
                Ok(_) => wrong.push(format!("{name}: wanted \"{problem}\", got good")),
                Err(refused) if refused.problems.iter().any(|p| p.contains(problem)) => {}
                Err(refused) => wrong.push(format!(
                    "{name}: wanted \"{problem}\", got {:?}",
                    refused.problems
                )),
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} cases wrong:\n{}",
        wrong.len(),
        cases.len(),
        wrong.join("\n")
    );
    assert!(good > 0 && bad > 0, "the table holds good and bad rows");
}

/// British forms the reader never writes: the product's copy is American
/// (`ui/desktop/src/test/uiCopySpelling.test.ts`). Whole words, in any case.
const BRITISH: &[&str] = &[
    "colour",
    "colours",
    "coloured",
    "colouring",
    "colourful",
    "neighbour",
    "neighbours",
    "neighbouring",
    "grey",
    "greyed",
    "centre",
    "centres",
    "centred",
    "behaviour",
    "favour",
    "favourite",
    "honour",
    "labour",
    "licence",
    "defence",
    "fibre",
    "catalogue",
    "dialogue",
    "judgement",
    "programme",
    "artefact",
    "ageing",
    "cancelled",
    "labelled",
    "modelled",
    "travelled",
    "analyse",
    "analysed",
    "normalise",
    "normalised",
    "organise",
    "recognise",
    "recognised",
    "summarise",
];

fn british_words(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_ascii_alphabetic())
        .filter(|w| BRITISH.contains(&w.to_ascii_lowercase().as_str()))
        .collect()
}

/// Both readers check a file against this table, so its sentences are the ones a maker reads.
#[test]
fn the_case_table_and_both_readers_use_american_spelling() {
    fn all_strings(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::String(s) => out.push(s.clone()),
            Value::Array(items) => items.iter().for_each(|v| all_strings(v, out)),
            Value::Object(map) => {
                // `bytes` is base64, not words.
                for (key, v) in map.iter().filter(|(key, _)| key.as_str() != "bytes") {
                    out.push(key.clone());
                    all_strings(v, out);
                }
            }
            _ => {}
        }
    }
    let cases: Value = serde_json::from_str(CASES).expect("icon_cases.json is JSON");
    let mut table = Vec::new();
    all_strings(&cases, &mut table);
    let mut found: Vec<String> = table
        .iter()
        .flat_map(|s| {
            british_words(s)
                .into_iter()
                .map(move |w| format!("icon_cases.json: {w} in {s:?}"))
        })
        .collect();
    // The readers' sentences and comments. `colour::` is this reader's module, a name, not a word.
    let readers = [
        ("read.rs", include_str!("read.rs").replace("colour::", "")),
        (
            "icon-check.mjs",
            include_str!("../../../../landing/scripts/lib/icon-check.mjs").to_string(),
        ),
    ];
    for (file, text) in &readers {
        for (i, line) in text.lines().enumerate() {
            for w in british_words(line) {
                found.push(format!("{file}:{}: {w}", i + 1));
            }
        }
    }
    assert!(
        found.is_empty(),
        "British spelling in the reader's sentences:\n{}",
        found.join("\n")
    );
}

// ---------------------------------------------------------------------------------------------
// The hostile files.
// ---------------------------------------------------------------------------------------------

#[test]
fn the_hostile_files_get_the_websites_answers() {
    let rows = gunzip(ATTACK);
    let rows = rows.as_array().expect("a list");
    assert_eq!(rows.len(), 151);
    let mut wrong = Vec::new();
    let (mut refused, mut accepted) = (0, 0);
    for row in rows {
        let name = row["name"].as_str().unwrap_or("?");
        let got = read_icon(&bytes_of(row), &ReadOptions::default());
        if let Err(why) = same_answer(&got, &row["answer"]) {
            wrong.push(format!("{name}: {why}"));
        }
        // What the review wants, where it is firm. A starred refusal is the review's wish, which the
        // shared rules may answer either way (a robot drawn in a ring is accepted by both readers).
        match row["want"].as_str() {
            Some("refuse") if got.is_ok() => {
                wrong.push(format!("{name}: the review wants it refused"))
            }
            Some("accept") if got.is_err() => {
                wrong.push(format!("{name}: the review wants it accepted"))
            }
            _ => {}
        }
        if got.is_ok() {
            accepted += 1;
        } else {
            refused += 1;
        }
        // No sentence repeats what the file wrote: the file's own words never reach a person.
        if let Err(no) = &got {
            for problem in &no.problems {
                assert!(
                    problem.is_ascii() && problem.len() < 300,
                    "{name}: {problem}"
                );
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} files differ:\n{}",
        wrong.len(),
        rows.len(),
        wrong.join("\n")
    );
    assert_eq!((refused, accepted), (138, 13));
}

// ---------------------------------------------------------------------------------------------
// The exported icons.
// ---------------------------------------------------------------------------------------------

#[test]
fn every_exported_icon_gets_the_exports_verdict() {
    let rows = gunzip(EXPORT);
    let rows = rows.as_array().expect("a list");
    assert_eq!(rows.len(), 251);
    let listed = rows
        .iter()
        .filter(|r| matches!(r["kind"].as_str(), Some("skill" | "extension")))
        .count();
    assert_eq!(
        listed, 215,
        "the 187 skills and 28 extensions the marketplace lists"
    );
    let own = own_references();
    let mut wrong = Vec::new();
    for row in rows {
        let label = format!(
            "{}:{}",
            row["kind"].as_str().unwrap_or("?"),
            row["id"].as_str().unwrap_or("?")
        );
        let options = ReadOptions {
            own,
            self_id: row["self"].as_str(),
            listed: &[],
        };
        let got = read_icon(&bytes_of(row), &options);
        if let Err(why) = same_answer(&got, &row["answer"]) {
            wrong.push(format!("{label}: {why}"));
        }
        // The export's own report says the same.
        let report = &row["report"];
        let sentences = match &got {
            Ok(read) => (Vec::new(), read.notes.clone()),
            Err(no) => (no.problems.clone(), no.notes.clone()),
        };
        if Some(got.is_ok()) != report["ok"].as_bool()
            || sentences.0 != strings(report.get("problems"))
            || sentences.1 != strings(report.get("notes"))
        {
            wrong.push(format!(
                "{label}: not what the export's report says ({sentences:?})"
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} icons differ:\n{}",
        wrong.len(),
        rows.len(),
        wrong.join("\n")
    );
}

// ---------------------------------------------------------------------------------------------
// Archives and files on disk.
// ---------------------------------------------------------------------------------------------

#[test]
fn archives_give_the_websites_findings() {
    let rows = gunzip(ARCHIVES);
    let rows = rows.as_array().expect("a list");
    assert_eq!(rows.len(), 12);
    let dir = tempfile::tempdir().expect("a temporary folder");
    let mut wrong = Vec::new();
    for row in rows {
        let name = row["name"].as_str().expect("a name");
        let path = dir.path().join(name);
        std::fs::write(&path, bytes_of(row)).expect("the archive is written");
        let found = find_icons(&path);
        if found.notes != strings(row.get("notes")) {
            wrong.push(format!(
                "{name}: notes {:?} against {}",
                found.notes, row["notes"]
            ));
        }
        let want = row["found"].as_array().cloned().unwrap_or_default();
        if found.found.len() != want.len() {
            wrong.push(format!(
                "{name}: found {} icons, the website {}",
                found.found.len(),
                want.len()
            ));
            continue;
        }
        for (got, want) in found.found.iter().zip(&want) {
            if Some(got.label.as_str()) != want["label"].as_str() {
                wrong.push(format!(
                    "{name}: label {} against {}",
                    got.label, want["label"]
                ));
            }
            match (&got.source, want.get("why").and_then(Value::as_str)) {
                (Err(why), Some(wanted)) if why == wanted => {}
                (Ok(bytes), None) => {
                    if Some(bytes.len() as u64) != want["length"].as_u64() {
                        wrong.push(format!(
                            "{name}: {} bytes against {}",
                            bytes.len(),
                            want["length"]
                        ));
                    }
                    let read = read_icon(bytes, &ReadOptions::default());
                    if let Err(why) = same_answer(&read, &want["answer"]) {
                        wrong.push(format!("{name}: {why}"));
                    }
                }
                (got, _) => wrong.push(format!("{name}: {got:?} against {want}")),
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

const GOOD: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#2a7d75" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">
  <path d="M5 2.5h6v3l3 7.5a1 1 0 0 1-1 1.5H3a1 1 0 0 1-1-1.5l3-7.5z"/>
  <path d="M4 10h8"/>
</svg>
"##;

#[test]
fn a_good_file_reads_and_its_clean_form_is_stable() {
    let read = read_icon(GOOD.as_bytes(), &ReadOptions::with_own_icons()).expect("the flask reads");
    assert_eq!(read.icon.marks.len(), 2);
    assert!(read.icon.marks.iter().all(|m| is_wire_path(&m.d)));
    assert!(is_wire_color(&read.icon.color));
    let again = read_icon(read.clean.as_bytes(), &ReadOptions::with_own_icons())
        .expect("the clean form reads");
    assert_eq!(again.icon, read.icon);
    assert_eq!(again.clean, read.clean);
    // The page's form never carries SVG: one plain absolute path a mark.
    let wire = serde_json::to_value(&read.icon).expect("serializes");
    assert!(
        wire.get("accents").is_none(),
        "no accents key when there are none"
    );
    assert_eq!(
        read_wire_icon(&wire, &ReadOptions::with_own_icons())
            .expect("reads back")
            .icon,
        read.icon
    );
}

#[cfg(unix)]
#[test]
fn a_file_is_read_only_when_it_is_plain_and_its_own() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().expect("a temporary folder");
    let at = |name: &str| dir.path().join(name);
    std::fs::write(at("ok.svg"), GOOD).expect("written");
    symlink("/etc/passwd", at("link-passwd.svg")).expect("a link");
    symlink("/dev/zero", at("link-zero.svg")).expect("a link");
    symlink("/dev/urandom", at("link-urandom.svg")).expect("a link");
    symlink("/nonexistent", at("dangling.svg")).expect("a link");
    let fifo =
        std::ffi::CString::new(at("fifo.svg").as_os_str().as_encoded_bytes()).expect("a path");
    // SAFETY: a valid C string, and mkfifo only creates a file.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o644) }, 0, "a fifo");
    std::fs::write(at("shared.svg"), GOOD).expect("written");
    std::fs::hard_link(at("shared.svg"), at("hard.svg")).expect("a hard link");
    let big = std::fs::File::create(at("big.svg")).expect("created");
    big.set_len(50 * 1024 * 1024).expect("a 50 MB file");
    std::fs::create_dir_all(at("skill/sub")).expect("folders");
    symlink("../ok.svg", at("skill/icon.svg")).expect("a link");
    symlink("../../ok.svg", at("skill/sub/icon.svg")).expect("a link");

    let link = "is a link. Put the icon itself there, not a link to it.";
    for name in [
        "link-passwd.svg",
        "link-zero.svg",
        "link-urandom.svg",
        "dangling.svg",
    ] {
        assert_eq!(read_plain(&at(name), 4097).err(), Some(link), "{name}");
    }
    // A FIFO is never waited on.
    assert_eq!(
        read_plain(&at("fifo.svg"), 4097).err(),
        Some("is not a plain file.")
    );
    assert_eq!(
        read_plain(&at("skill"), 4097).err(),
        Some("is not a plain file.")
    );
    assert_eq!(
        read_plain(&at("hard.svg"), 4097).err(),
        Some("is linked from somewhere else. Put a copy of its own there.")
    );
    assert_eq!(
        read_plain(&at("nothing-here.svg"), 4097).err(),
        Some("cannot be opened.")
    );
    // Never more than the limit is read, whatever the file's size.
    let big = read_plain(&at("big.svg"), 4097).expect("a plain file");
    assert_eq!(big.bytes.len(), 4097);
    assert_eq!(big.len, 50 * 1024 * 1024);
    let refused = read_icon(&big.bytes, &ReadOptions::default()).expect_err("too big");
    assert!(refused.problems[0].starts_with("The file is over 4 KB."));
    assert!(read_icon(
        &read_plain(&at("ok.svg"), 4097).expect("plain").bytes,
        &ReadOptions::default()
    )
    .is_ok());

    // find_icons says the same, and walks a folder.
    let found = find_icons(&at("skill"));
    let labels: Vec<_> = found
        .found
        .iter()
        .map(|f| {
            (
                f.label.as_str(),
                f.source.as_ref().err().map(String::as_str),
            )
        })
        .collect();
    assert_eq!(
        labels,
        [
            (
                "skill/icon.svg",
                Some("skill/icon.svg is a link. Put the icon itself there, not a link to it.")
            ),
            (
                "skill/sub/icon.svg",
                Some("skill/sub/icon.svg is a link. Put the icon itself there, not a link to it.")
            ),
        ]
    );
    // A folder's icon is the same answer, and the cache never reads through a link either.
    assert!(
        matches!(icon_in_folder(&at("skill"), &ReadOptions::default()), FolderIcon::NotPlain(why) if why == format!("icon.svg {link}"))
    );
    assert!(matches!(
        IconCache::default().icon_in_folder(&at("skill"), None),
        FolderIcon::NotPlain(_)
    ));
}

#[test]
fn a_folder_finds_its_icon_and_notes_a_near_name() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let skill = dir.path().join("demo");
    std::fs::create_dir(&skill).expect("a folder");
    std::fs::write(skill.join("SKILL.md"), "---\nname: demo\n---\n").expect("written");
    // No icon yet: the plain mark.
    assert!(matches!(
        icon_in_folder(&skill, &ReadOptions::default()),
        FolderIcon::Missing
    ));
    assert_eq!(
        find_icons(&skill).notes,
        ["demo: has no icon.svg yet, so it shows a plain one."]
    );
    // A near name is a note, never a fallback: the file is not read. A file in a folder is named
    // as this computer writes a path (`demo\Icon.svg` on Windows), as the website's copy names it;
    // an entry in an archive keeps the archive's `/`.
    std::fs::write(skill.join("Icon.svg"), GOOD).expect("written");
    assert!(matches!(
        icon_in_folder(&skill, &ReadOptions::default()),
        FolderIcon::NearName
    ));
    let found = find_icons(&skill);
    assert!(found.found.is_empty());
    let near = format!(
        "demo{}Icon.svg: rename it icon.svg, exactly.",
        std::path::MAIN_SEPARATOR
    );
    assert!(found.notes.contains(&near), "{:?}", found.notes);
    std::fs::remove_file(skill.join("Icon.svg")).expect("removed");
    std::fs::write(skill.join("icon.svg"), GOOD).expect("written");
    let read = icon_in_folder(&skill, &ReadOptions::default());
    assert!(read.icon().is_some(), "{read:?}");
}

#[test]
fn a_near_name_is_one_a_person_meant_as_icon_svg() {
    for name in [
        "ICON.svg",
        "Icon.SVG",
        "icon.svg ",
        "icon.svg.",
        "icon.svg::$DATA",
        "\u{131}con.svg",
        "\u{ff49}con.svg",
        "icon.svg\u{3000}",
    ] {
        assert!(almost_icon_name(name), "{name:?}");
    }
    for name in [
        "icon.svg",
        "icon.png",
        "icons.svg",
        "my-icon.svg",
        "icon",
        "logo.svg",
    ] {
        assert!(!almost_icon_name(name), "{name:?}");
    }
}

#[test]
fn a_workflow_carries_its_icon_in_a_block() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let yaml = dir.path().join("flow.yaml");
    let block: String = GOOD.lines().map(|l| format!("  {l}\n")).collect();
    std::fs::write(&yaml, format!("name: flow\nicon: |\n{block}steps: []\n")).expect("written");
    let found = find_icons(&yaml);
    assert_eq!(found.found.len(), 1);
    let bytes = found.found[0].source.as_ref().expect("the block");
    assert_eq!(
        read_icon(bytes, &ReadOptions::default())
            .expect("reads")
            .icon,
        read_icon(GOOD.as_bytes(), &ReadOptions::default())
            .expect("reads")
            .icon
    );
    std::fs::write(&yaml, "name: flow\nicon: <svg/>\n").expect("written");
    let found = find_icons(&yaml);
    assert_eq!(
        found.found[0].source.as_ref().err().map(String::as_str),
        Some("flow.yaml: Write the icon as a block: icon: | with the SVG lines indented below it.")
    );
    std::fs::write(&yaml, "name: flow\n").expect("written");
    assert_eq!(
        find_icons(&yaml).notes,
        ["flow.yaml: has no icon yet, so it shows a plain one."]
    );
}

#[test]
fn the_cache_reads_a_file_once_and_a_changed_file_again() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    std::fs::write(dir.path().join("icon.svg"), GOOD).expect("written");
    let cache = IconCache::default();
    let first = cache.icon_in_folder(dir.path(), None);
    let second = cache.icon_in_folder(dir.path(), None);
    match (&first, &second) {
        (FolderIcon::Read(a), FolderIcon::Read(b)) => {
            assert!(Arc::ptr_eq(a, b), "the second read is the cached one")
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(cache.len(), 1);
    // Another item reading the same file is its own entry: `self` changes the answer.
    let _ = cache.icon_in_folder(dir.path(), Some("skill:demo"));
    assert_eq!(cache.len(), 2);
    // A changed file is a new key, even with the same size and modification time: the content hash
    // is in it.
    let path = dir.path().join("icon.svg");
    let when = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .expect("a modification time");
    std::fs::write(&path, GOOD.replace("#2a7d75", "#2a7d76")).expect("written");
    std::fs::File::options()
        .write(true)
        .open(&path)
        .and_then(|f| f.set_modified(when))
        .expect("the old modification time");
    assert_eq!(
        std::fs::metadata(&path).and_then(|m| m.modified()).ok(),
        Some(when)
    );
    let third = cache.icon_in_folder(dir.path(), None);
    assert_eq!(cache.len(), 3);
    match (&first, &third) {
        (FolderIcon::Read(a), FolderIcon::Read(b)) => assert!(!Arc::ptr_eq(a, b)),
        other => panic!("{other:?}"),
    }
}

use std::sync::Arc;

// ---------------------------------------------------------------------------------------------
// The wire form.
// ---------------------------------------------------------------------------------------------

const ACCENTED: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#2a7d75" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">
  <path d="M4.75 3h6.5l2 3.5-5.25 7-5.25-7z"/>
  <circle cx="8" cy="7" r="1.5" fill="#ad7208" stroke="none"/>
</svg>
"##;

#[test]
fn the_wire_form_is_refused_unless_it_is_exactly_the_readers_output() {
    let read =
        read_icon(ACCENTED.as_bytes(), &ReadOptions::default()).expect("the accented icon reads");
    let icon = serde_json::to_value(&read.icon).expect("serializes");
    assert_eq!(icon["accents"].as_array().map(Vec::len), Some(1));
    let back = read_wire_icon(&icon, &ReadOptions::default()).expect("its own output reads back");
    assert_eq!(back.icon, read.icon);
    let first = icon["marks"][0].clone();
    let with = |key: &str, value: Value| {
        let mut v = icon.clone();
        v[key] = value;
        v
    };
    let mark = |patch: Value| {
        let mut m = first.clone();
        for (k, v) in patch.as_object().expect("an object") {
            m[k] = v.clone();
        }
        m
    };
    let d = first["d"].as_str().expect("a path").to_string();
    let refusals: Vec<(&str, Value, &str)> = vec![
        (
            "a color in capitals",
            with("color", json!(read.icon.color.to_uppercase())),
            "An icon color is a lower case hex color.",
        ),
        (
            "a short color",
            with("color", json!("#abc")),
            "An icon color is a lower case hex color.",
        ),
        (
            "a named color",
            with("color", json!("red")),
            "An icon color is a lower case hex color.",
        ),
        (
            "three accents",
            with("accents", json!(["#ad7208", "#ad7208", "#ad7208"])),
            "Accents are up to two lower case hex colors.",
        ),
        (
            "an accent in capitals",
            with("accents", json!(["#AD7208"])),
            "Accents are up to two lower case hex colors.",
        ),
        (
            "accents not a list",
            with("accents", json!(null)),
            "Accents are up to two lower case hex colors.",
        ),
        (
            "no marks",
            with("marks", json!([])),
            "An icon has 1 to 10 marks.",
        ),
        (
            "eleven marks",
            with("marks", json!(vec![first.clone(); 11])),
            "An icon has 1 to 10 marks.",
        ),
        (
            "a relative path",
            with(
                "marks",
                json!([mark(json!({"d": d.replacen('L', "l", 1)}))]),
            ),
            "A mark is a plain absolute path.",
        ),
        (
            "a number in exponent form",
            with("marks", json!([mark(json!({"d": "M2 2L1e1 2"}))])),
            "A mark is a plain absolute path.",
        ),
        (
            "markup in a path",
            with("marks", json!([mark(json!({"d": "M2 2\"/><script>"}))])),
            "A mark is a plain absolute path.",
        ),
        (
            "a path past 2,000 characters",
            with(
                "marks",
                json!([{"stroke": 0, "d": format!("M2 2{}", "L3 3".repeat(600))}]),
            ),
            "A mark is a plain absolute path.",
        ),
        (
            "a stroke in an accent",
            with("marks", json!([mark(json!({"stroke": 1}))])),
            "A mark is stroked in the line color or not at all.",
        ),
        (
            "a fill with no such accent",
            with("marks", json!([mark(json!({"fill": 2}))])),
            "A mark is filled with the line color or an accent.",
        ),
        (
            "a fill of one and a half",
            with("marks", json!([mark(json!({"fill": 1.5}))])),
            "A mark is filled with the line color or an accent.",
        ),
        (
            "a mark with neither stroke nor fill",
            with("marks", json!([{"d": d}])),
            "A mark has a stroke or a fill.",
        ),
        (
            "an unknown key in a mark",
            with("marks", json!([mark(json!({"href": "x"}))])),
            "A mark holds d, stroke and fill only.",
        ),
        (
            "an empty list as a mark",
            with("marks", json!([[]])),
            "A mark is a plain absolute path.",
        ),
        (
            "a list as a mark",
            with("marks", json!([[1]])),
            "A mark holds d, stroke and fill only.",
        ),
        (
            "a mark that is null",
            with("marks", json!([null])),
            "A mark holds d, stroke and fill only.",
        ),
        (
            "an unknown key in the icon",
            with("title", json!("x")),
            "An icon holds color, accents and marks only.",
        ),
        ("an array", json!([icon.clone()]), "An icon is an object."),
        ("a string", json!(icon.to_string()), "An icon is an object."),
        ("null", Value::Null, "An icon is an object."),
        (
            "a path written another way",
            with(
                "marks",
                json!([
                    mark(json!({"d": d.replacen("M4.75 3", "M4.750 3", 1)})),
                    icon["marks"][1].clone()
                ]),
            ),
            "The icon is not in the form Biorouter writes.",
        ),
        (
            "a color outside the band",
            with("color", json!("#ff0000")),
            "The icon is not in the form Biorouter writes.",
        ),
    ];
    for (name, value, problem) in refusals {
        match read_wire_icon(&value, &ReadOptions::default()) {
            Ok(_) => panic!("{name}: accepted"),
            Err(no) => assert_eq!(no.problems, [problem], "{name}"),
        }
    }
    // A wire icon is held to the file's rules too: a drawing past the edge.
    let off = with("marks", json!([{"d": "M0 0L16 16", "stroke": 0}]));
    let no = read_wire_icon(&off, &ReadOptions::default()).expect_err("past the edge");
    assert!(
        no.problems[0].starts_with("The drawing runs from 0 to 16."),
        "{:?}",
        no.problems
    );
}

// ---------------------------------------------------------------------------------------------
// Biorouter's own icons.
// ---------------------------------------------------------------------------------------------

#[test]
fn every_one_of_biorouters_own_icons_reads_as_itself() {
    let files = builtin_files().count();
    assert_eq!(files, 33, "14 skills and 19 extensions");
    assert_eq!(
        own_references().len(),
        files,
        "every built-in is a reference"
    );
    assert_eq!(
        builtin_icons().len(),
        files,
        "every built-in reads as itself with every reference"
    );
    for (kind, id, text) in builtin_files() {
        let self_id = format!("{}:{id}", kind.prefix());
        let read = read_icon(
            text.as_bytes(),
            &ReadOptions::with_own_icons().for_item(&self_id),
        );
        assert!(read.is_ok(), "{self_id}: {:?}", read.err());
        // And as anything else it is a copy, refused by name.
        let other = read_icon(text.as_bytes(), &ReadOptions::with_own_icons()).expect_err("a copy");
        assert!(
            other
                .problems
                .iter()
                .any(|p| p.contains("one of Biorouter's own")),
            "{self_id}: {:?}",
            other.problems
        );
    }
    assert_eq!(builtin_name(BuiltinKind::Skill, "update-soul"), "Soul");
    assert_eq!(
        builtin_name(BuiltinKind::Extension, "computercontroller"),
        "Biorouter Copilot"
    );
    assert_eq!(
        builtin_name(BuiltinKind::Extension, "no_such_thing"),
        "no such thing"
    );
    assert!(builtin_icon(BuiltinKind::Extension, "developer").is_some());
    assert!(builtin_icon(BuiltinKind::Extension, "no_such_thing").is_none());
}

#[test]
fn the_compiled_list_is_every_file_in_the_builtin_folder() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/icons/builtin");
    for (kind, folder_name) in [
        (BuiltinKind::Skill, "skills"),
        (BuiltinKind::Extension, "extensions"),
    ] {
        // In the order of the file names, as the website's reader lists the folder: a reference that
        // comes first names the sentence when a drawing looks like two.
        let mut files: Vec<String> = std::fs::read_dir(folder.join(folder_name))
            .expect("the folder")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".svg"))
            .collect();
        files.sort();
        let on_disk: Vec<String> = files
            .iter()
            .filter_map(|n| n.strip_suffix(".svg").map(str::to_string))
            .collect();
        let compiled: Vec<String> = builtin_files()
            .filter(|(k, _, _)| *k == kind)
            .map(|(_, id, _)| id.to_string())
            .collect();
        assert_eq!(
            compiled, on_disk,
            "{folder_name}: the compiled folder is older than the one on disk; build again after \
             touching src/icons/mod.rs"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Numbers.
// ---------------------------------------------------------------------------------------------

#[test]
fn numbers_are_written_as_the_website_writes_them() {
    for (v, text) in [
        (0.5, ".5"),
        (-0.5, "-.5"),
        (-0.0, "0"),
        (f64::NAN, "0"),
        (12.0, "12"),
        (1.23456, "1.235"),
        (-1.2345, "-1.234"),
        (0.0004, "0"),
        (-0.0004, "0"),
        (99.9999, "100"),
        (2.675, "2.675"),
    ] {
        assert_eq!(tidy(v), text, "{v}");
    }
    use super::read::Cmd;
    assert_eq!(
        write_path(&[
            Cmd::M(1.0, 2.5),
            Cmd::A([1.0, 1.0, 0.0, 0.0, 1.0, 3.0, 4.0]),
            Cmd::Z
        ]),
        "M1 2.5A1 1 0 0 1 3 4Z"
    );
    // V8's hypot, which sums with a compensation term.
    assert_eq!(measure::js_hypot(&[3.0, 4.0]), 5.0);
    assert_eq!(measure::js_hypot(&[0.1, 0.2, 0.3]), 0.37416573867739417);
    assert_eq!(measure::js_hypot(&[]), 0.0);
    assert!(measure::js_hypot(&[f64::NAN, 1.0]).is_nan());
    assert_eq!(measure::js_hypot(&[f64::NAN, f64::INFINITY]), f64::INFINITY);
}

#[test]
fn the_math_is_nodes_to_the_last_bit() {
    use super::measure::js;
    let table = gunzip(MATH);
    let mut seed = table["seed"].as_u64().expect("a seed");
    let mut rand = move || {
        seed = (seed * 48271) % 2147483647;
        seed as f64 / 2147483647.0
    };
    let n = table["n"].as_u64().expect("a count") as usize;
    let want = |key: &str, i: usize| {
        f64::from_bits(u64::from_str_radix(table[key][i].as_str().expect("hex"), 16).expect("hex"))
    };
    let mut wrong = Vec::new();
    let mut check = |what: &str, got: f64, want: f64| {
        if got.to_bits() != want.to_bits() {
            wrong.push(format!("{what}: {got:e} against Node's {want:e}"));
        }
    };
    for i in 0..n {
        let x = (rand() * 2.0 - 1.0) * 3.3 * std::f64::consts::PI;
        check(&format!("sin({x:e})"), js::sin(x), want("sin", i));
        check(&format!("cos({x:e})"), js::cos(x), want("cos", i));
    }
    for i in 0..n {
        let y = (rand() * 2.0 - 1.0) * 20.0;
        let x = (rand() * 2.0 - 1.0) * 20.0;
        check(
            &format!("atan2({y:e}, {x:e})"),
            js::atan2(y, x),
            want("atan2", i),
        );
    }
    for i in 0..n {
        let y = rand() * 2.0 - 1.0;
        let x = rand() * 2.0 - 1.0;
        check(
            &format!("an arc through ({x:e}, {y:e})"),
            js::atan2(-y, -x) - js::atan2(y, x),
            want("opposite", i),
        );
    }
    for i in 0..n {
        let x = (rand() * 2.0 - 1.0) * 1.2;
        check(&format!("cbrt({x:e})"), js::cbrt(x), want("cbrt", i));
    }
    assert!(
        wrong.is_empty(),
        "{} answers differ from Node's:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    // The edges.
    assert_eq!(js::sin(0.0), 0.0);
    assert_eq!(js::cos(0.0), 1.0);
    assert!(js::sin(f64::INFINITY).is_nan() && js::cos(f64::NAN).is_nan());
    assert_eq!(js::atan2(0.0, -1.0), std::f64::consts::PI);
    assert_eq!(js::atan2(-0.0, -1.0), -std::f64::consts::PI);
    assert_eq!(js::atan2(1.0, 0.0), std::f64::consts::FRAC_PI_2);
    assert_eq!(
        js::atan2(f64::INFINITY, f64::NEG_INFINITY),
        3.0 * std::f64::consts::FRAC_PI_4
    );
    assert!(js::atan2(f64::NAN, 1.0).is_nan());
    assert_eq!(js::cbrt(-27.0), -3.0);
    assert_eq!(js::cbrt(0.0).to_bits(), 0.0f64.to_bits());
    assert_eq!(js::cbrt(-0.0).to_bits(), (-0.0f64).to_bits());
    let tiny = f64::MIN_POSITIVE / 4.0;
    assert!(
        (js::cbrt(tiny) / tiny.cbrt() - 1.0).abs() < 1e-15,
        "a subnormal"
    );
}

// ---------------------------------------------------------------------------------------------
// Cost.
// ---------------------------------------------------------------------------------------------

/// What a unit of the reader's work costs at most in an optimised build, and what a read costs before
/// any. Measured on an Apple M4 Max on 2026-12-16 (`cargo build --release` of this module): the best
/// of five thread CPU times for every file in the fixtures, read with Biorouter's own icons, lies
/// under this line; the mean was 0.96 ns a unit.
const RELEASE_NS_PER_UNIT: f64 = 1.5;
const RELEASE_NS_FIXED: f64 = 15_000.0;

/// Every file the tests know, read with Biorouter's own icons as the daemon reads a package's.
fn every_costed_file() -> Vec<(String, bool, Vec<u8>)> {
    let mut files = Vec::new();
    for row in gunzip(EXPORT).as_array().expect("a list") {
        let item = matches!(row["kind"].as_str(), Some("skill" | "extension"));
        files.push((
            format!("export {}", row["id"].as_str().unwrap_or("?")),
            item,
            bytes_of(row),
        ));
    }
    for (set, table) in [("attack", ATTACK), ("costly", COSTLY)] {
        for row in gunzip(table).as_array().expect("a list") {
            files.push((
                format!("{set} {}", row["name"].as_str().unwrap_or("?")),
                false,
                bytes_of(row),
            ));
        }
    }
    files
}

/// The work a read does, counted, so the bound holds the same on a loaded machine.
fn units_of(bytes: &[u8]) -> u64 {
    let options = ReadOptions {
        own: own_references(),
        self_id: None,
        listed: &[],
    };
    measure::take_work();
    let _ = read_icon(bytes, &options);
    measure::take_work()
}

#[test]
fn the_costly_files_get_the_websites_answers() {
    let rows = gunzip(COSTLY);
    let rows = rows.as_array().expect("a list");
    assert_eq!(rows.len(), 3);
    for row in rows {
        let got = read_icon(
            &bytes_of(row),
            &ReadOptions {
                own: own_references(),
                self_id: None,
                listed: &[],
            },
        );
        if let Err(why) = same_answer(&got, &row["answer"]) {
            panic!("{}: {why}", row["name"]);
        }
    }
}

/// The contract's bound: under 2 ms an icon over the exported items' icons, and under 25 ms for any
/// file, in an optimised build. Each file's counted work is turned into time at the measured ceiling,
/// so the answer does not move with the machine's load; `the_work_count_follows_the_clock` holds the
/// count to the time.
#[test]
fn the_reader_stays_inside_its_cost_bound() {
    let ms = |units: u64| (units as f64 * RELEASE_NS_PER_UNIT + RELEASE_NS_FIXED) / 1e6;
    let (mut items, mut total) = (0usize, 0.0);
    let mut worst = (0.0, String::new());
    for (name, item, bytes) in every_costed_file() {
        let cost = ms(units_of(&bytes));
        if item {
            items += 1;
            total += cost;
        }
        if cost > worst.0 {
            worst = (cost, name);
        }
    }
    assert_eq!(items, 215, "the exported items' icons");
    let mean = total / items as f64;
    assert!(
        mean < 2.0,
        "{mean:.3} ms an icon over the exported items, more than 2 ms"
    );
    assert!(
        worst.0 < 25.0,
        "{} takes {:.3} ms, more than 25 ms",
        worst.1,
        worst.0
    );
}

/// The count is honest: no read takes much longer than its count says. Thread CPU time leaves out the
/// time the thread waits, a file is timed again only when it looks slow, and the ceiling is three
/// times the measured one (sixty times in an unoptimised build, which runs about twenty times slower).
#[cfg(unix)]
#[test]
fn the_work_count_follows_the_clock() {
    fn cpu_ns() -> f64 {
        let mut now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `now` is a valid timespec this call writes.
        let status = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut now) };
        assert_eq!(status, 0, "the thread's clock");
        now.tv_sec as f64 * 1e9 + now.tv_nsec as f64
    }
    let slower = if cfg!(debug_assertions) { 60.0 } else { 3.0 };
    let options = ReadOptions {
        own: own_references(),
        self_id: None,
        listed: &[],
    };
    let mut late = Vec::new();
    for (name, _, bytes) in every_costed_file() {
        let allowed = (units_of(&bytes) as f64 * RELEASE_NS_PER_UNIT + RELEASE_NS_FIXED) * slower;
        let mut best = f64::INFINITY;
        for _ in 0..5 {
            let start = cpu_ns();
            let _ = read_icon(&bytes, &options);
            best = best.min(cpu_ns() - start);
            if best <= allowed {
                break;
            }
        }
        if best > allowed {
            late.push(format!(
                "{name}: {:.3} ms against {:.3} ms",
                best / 1e6,
                allowed / 1e6
            ));
        }
    }
    assert!(
        late.is_empty(),
        "reads take longer than their work count says:\n{}",
        late.join("\n")
    );
}

// ---------------------------------------------------------------------------------------------
// The picture.
// ---------------------------------------------------------------------------------------------

/// The pixels of a PNG this module wrote: 8 bit RGB, no filter.
fn decode(png: &[u8]) -> (usize, usize, Vec<u8>) {
    assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    let table = {
        let mut t = [0u32; 256];
        for (n, slot) in t.iter_mut().enumerate() {
            let mut c = n as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            *slot = c;
        }
        t
    };
    let mut at = 8;
    let (mut width, mut height, mut data) = (0, 0, Vec::new());
    while at < png.len() {
        let len = u32::from_be_bytes(png[at..at + 4].try_into().expect("four bytes")) as usize;
        let body = &png[at + 4..at + 8 + len];
        let sum = u32::from_be_bytes(
            png[at + 8 + len..at + 12 + len]
                .try_into()
                .expect("four bytes"),
        );
        assert_eq!(preview::crc(&table, body), sum, "chunk {:?}", &body[..4]);
        match &body[..4] {
            b"IHDR" => {
                width = u32::from_be_bytes(body[4..8].try_into().expect("four bytes")) as usize;
                height = u32::from_be_bytes(body[8..12].try_into().expect("four bytes")) as usize;
                assert_eq!(&body[12..17], &[8, 2, 0, 0, 0]);
            }
            b"IDAT" => data.extend_from_slice(&body[4..]),
            _ => {}
        }
        at += 12 + len;
    }
    let mut rows = Vec::new();
    flate2::read::ZlibDecoder::new(&data[..])
        .read_to_end(&mut rows)
        .expect("the pixels inflate");
    assert_eq!(rows.len(), (width * 3 + 1) * height);
    let pixels = rows
        .chunks(width * 3 + 1)
        .flat_map(|row| row[1..].to_vec())
        .collect();
    (width, height, pixels)
}

#[test]
fn the_picture_is_the_websites_to_the_pixel() {
    use sha2::{Digest, Sha256};
    let table = gunzip(SHEET);
    let read = |text: &Value| {
        read_icon(
            text.as_str().expect("a file").as_bytes(),
            &ReadOptions::default(),
        )
        .expect("a preview's icon reads")
        .icon
    };
    let icons: Vec<(Icon, Vec<Icon>)> = table["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| {
            (
                read(&row["icon"]),
                row["near"]
                    .as_array()
                    .expect("near")
                    .iter()
                    .map(read)
                    .collect(),
            )
        })
        .collect();
    let rows: Vec<preview::SheetRow<'_>> = icons
        .iter()
        .map(|(icon, near)| preview::SheetRow {
            icon,
            near: near.iter().collect(),
        })
        .collect();
    let (width, height, pixels) = decode(&preview::sheet(&rows, 3));
    assert_eq!(
        (width as u64, height as u64),
        (
            table["width"].as_u64().expect("a width"),
            table["height"].as_u64().expect("a height")
        )
    );
    let digest: String = Sha256::digest(&pixels)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        digest,
        table["sha256"].as_str().expect("a hash"),
        "the picture differs from the website's"
    );
}

/// The website's reader is the one the fixtures above were answered by. Every other test here reads
/// only those frozen answers, so a change to `icon-check.mjs` alone passed them all while the two
/// readers drifted apart. `refresh.mjs` writes the reader's hash beside its answers, and this test
/// compares it with the reader in the tree. `landing/scripts/lib/icon-check.mjs` is in RUST_READS
/// (`scripts/ci/website-only.sh`), so a pull request that changes only it still runs this.
#[test]
fn the_fixtures_were_written_by_the_websites_reader_as_it_is() {
    use sha2::{Digest, Sha256};
    const READER: &[u8] = include_bytes!("../../../../landing/scripts/lib/icon-check.mjs");
    const WRITTEN_FROM: &str = include_str!("../../tests/fixtures/icons/reader.sha256");
    let now: String = Sha256::digest(READER)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        WRITTEN_FROM.split_whitespace().next(),
        Some(now.as_str()),
        "landing/scripts/lib/icon-check.mjs changed since the fixtures in tests/fixtures/icons were \
         written. Make the same change in this reader, then run \
         node crates/biorouter/tests/fixtures/icons/refresh.mjs and keep what it writes."
    );
}

#[test]
fn the_picture_shows_each_size_light_above_dark() {
    let read = read_icon(ACCENTED.as_bytes(), &ReadOptions::default()).expect("reads");
    let near = read_icon(GOOD.as_bytes(), &ReadOptions::default()).expect("reads");
    let rows = [preview::SheetRow {
        icon: &read.icon,
        near: vec![&near.icon],
    }];
    let png = preview::sheet(&rows, 3);
    let (width, height, pixels) = decode(&png);
    assert_eq!((width, height), ((196 + 52) * 3, 160 * 3));
    let pixel = |x: f64, y: f64| {
        let (px, py) = ((x * 3.0) as usize, (y * 3.0) as usize);
        let at = (py * width + px) * 3;
        format!(
            "#{:02x}{:02x}{:02x}",
            pixels[at],
            pixels[at + 1],
            pixels[at + 2]
        )
    };
    let light = colour::tile_for(&read.icon.color, &read.icon.accents, 0, colour::Mode::Light);
    let dark = colour::tile_for(&read.icon.color, &read.icon.accents, 0, colour::Mode::Dark);
    // The ground, then the 36 px tile at its edge, light above and dark below.
    assert_eq!(pixel(1.0, 1.0), "#ffffff");
    assert_eq!(pixel(58.0, 40.0), light.tile);
    assert_eq!(pixel(1.0, 81.0), "#1b1b19");
    assert_eq!(pixel(58.0, 120.0), dark.tile);
    // The accent's dot in the 56 px tile: the circle at (8, 7) on the grid, 28 px across.
    assert_eq!(
        pixel(112.0 + 14.0 + 8.0 * 1.75, 40.0 - 14.0 + 7.0 * 1.75),
        light.accents[0]
    );
    assert_eq!(
        pixel(112.0 + 14.0 + 8.0 * 1.75, 120.0 - 14.0 + 7.0 * 1.75),
        dark.accents[0]
    );
    // The near icon sits to the right, on a tile of its own color.
    let beside = colour::tile_for(&near.icon.color, &near.icon.accents, 0, colour::Mode::Light);
    assert_eq!(pixel(198.0, 40.0), beside.tile);
    if let Some(folder) = std::env::var_os("BIOROUTER_ICON_PREVIEW_DIR") {
        // The tests can leave the picture where a person can look at it.
        let all: Vec<&BuiltinIcon> = builtin_icons().iter().collect();
        let rows: Vec<preview::SheetRow<'_>> = all
            .chunks(4)
            .map(|chunk| preview::SheetRow {
                icon: &chunk[0].icon,
                near: chunk[1..].iter().map(|b| &b.icon).collect(),
            })
            .collect();
        std::fs::write(
            Path::new(&folder).join("builtin.png"),
            preview::sheet(&rows, 3),
        )
        .expect("written");
        std::fs::write(Path::new(&folder).join("accented.png"), &png).expect("written");
    }
}
