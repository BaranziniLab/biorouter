//! The text of a category file: the one way it is read, and the one way it is written.
//!
//! # The rule
//!
//! **Whatever the bytes of the file, and whichever Biorouter saved it last, no text that stood
//! under a private mark is ever read, or written back, as text without it. When the file leaves a
//! doubt, the text counts as private.**
//!
//! [`read`] and [`write`] hold it for everyone: each reader, a save, and the two rewrites (a
//! memory deleted in the person's list, and one removed by its text). Nothing else takes such a
//! file apart or puts one together. What they go by:
//!
//! * A file is lines, whichever system's line ends it has. A line that shows nothing ends an
//!   entry, whatever is in it: an editor may trim it, or fill it.
//! * The marks count wherever they stand in a line, and an entry keeps all that it has. Files
//!   that were joined, or lost a blank line, have marks in the middle.
//! * An entry that does not begin with marks also has those of the entry above it. It may be the
//!   rest of a private memory: an older Biorouter marked only the first paragraph.
//! * So a public entry with a private one above it says that it is public, in the first word of
//!   its tag line ([`PUBLIC_ORIGIN_TAG`]). Anywhere else that word says nothing.
//! * Each paragraph of a private memory has its own mark, so it keeps it wherever a person moves
//!   it, and in an older Biorouter.
//!
//! A file that is not UTF-8 is not read at all, and nothing is added to it. No file is written
//! because it was read.
//!
//! `generated_file_tests` holds all of this over thousands of files.

use std::fs;
use std::io;
use std::path::Path;

use super::inventory::{digest_of, MemoryEntry};
use super::whose::{
    begins_with_marks, from_what_shows, has_marks, is_blank, is_indented, is_reserved, lines_of,
    reserved_words_in, Whose, PUBLIC_ORIGIN_TAG,
};
use super::CallerCapability;

/// The entries of a file, in file order. See [the rule](self).
pub(super) fn read(text: &str) -> Vec<MemoryEntry> {
    let mut entries: Vec<MemoryEntry> = Vec::new();
    let mut above = Whose::Public;
    for lines in paragraphs(text) {
        let marks = lines
            .iter()
            .fold(Whose::Public, |all, line| all.and(&Whose::of_line(line)));
        let first = lines.first().copied().unwrap_or_default();
        let whose = if begins_with_marks(first) {
            marks
        } else {
            above.and(&marks)
        };
        let (tags, body) = match tag_words(first) {
            Some(words) => (words, lines.get(1..).unwrap_or_default()),
            None => (Vec::new(), lines.as_slice()),
        };
        // Marks and nothing else are no entry. They count for the next one.
        if !(tags.is_empty() && body.is_empty()) {
            entries.push(entry(entries.len(), &whose, tags, body.join("\n")));
        }
        above = whose;
    }
    entries
}

/// What the file gets for these entries, behind the `above` that it has: nothing when the whole
/// file is written. See [the rule](self).
pub(super) fn write(above: &str, entries: &[MemoryEntry]) -> String {
    let mut text = String::new();
    // An editor may have saved the file without the blank line that ends an entry.
    if !above.is_empty() && !above.ends_with("\n\n") {
        text.push_str("\n\n");
    }
    let mut below_private = has_marks(above);
    for entry in entries {
        let is_private = entry.tags.iter().any(|tag| is_reserved(tag));
        let says_public = below_private && !is_private;
        text.push_str(&serialized(says_public, &entry.tags, &entry.content));
        below_private |= is_private;
    }
    text
}

/// The entries that a new memory is, for [`write`]. Its tags stand at its first paragraph.
pub(super) fn entries_of(origin: CallerCapability, tags: &[&str], data: &str) -> Vec<MemoryEntry> {
    // The marks are Biorouter's to set. By word, as a reader takes the line apart.
    let words = tags.iter().flat_map(|tag| tag.split_whitespace());
    let mut own: Vec<String> = words
        .filter(|word| reserved_words_in(word).is_empty())
        .map(String::from)
        .collect();
    let whose = Whose::from(origin);
    paragraphs(data)
        .enumerate()
        .map(|(index, lines)| entry(index, &whose, std::mem::take(&mut own), lines.join("\n")))
        .collect()
}

/// Leaves these entries in the file and no other. The caller holds the store's lock.
///
/// Without any the file goes: its name would stay in the index of the global categories, in the
/// prompt of every later chat, with nothing behind it.
pub(super) fn rewrite(path: &Path, entries: &[MemoryEntry]) -> io::Result<()> {
    if entries.is_empty() {
        return fs::remove_file(path);
    }
    super::replace_category_file(path, &write("", entries))
}

/// The runs of lines that show something.
fn paragraphs(text: &str) -> impl Iterator<Item = Vec<&str>> {
    let mut lines = lines_of(text).peekable();
    std::iter::from_fn(move || {
        while lines.next_if(|line| is_blank(line)).is_some() {}
        let paragraph: Vec<&str> =
            std::iter::from_fn(|| lines.next_if(|line| !is_blank(line))).collect();
        (!paragraph.is_empty()).then_some(paragraph)
    })
}

/// The words of a tag line but Biorouter's own. `None` for a line of text. An indented line is
/// one, unless it has marks.
fn tag_words(first: &str) -> Option<Vec<String>> {
    if is_indented(first) && !has_marks(first) && !begins_with_marks(first) {
        return None;
    }
    let words = from_what_shows(first).strip_prefix('#')?;
    let words = words.split_whitespace();
    let own = words.filter(|word| !is_reserved(word) && !is_blank(word));
    Some(own.map(String::from).collect())
}

fn entry(index: usize, whose: &Whose, own: Vec<String>, content: String) -> MemoryEntry {
    let tags: Vec<String> = whose.marks().into_iter().chain(own).collect();
    MemoryEntry {
        index,
        digest: digest_of(&serialized(false, &tags, &content)),
        tags,
        content,
    }
}

/// One entry in the file's format: a tag line when it has tags or its text would be read as one,
/// the text, a blank line.
fn serialized(says_public: bool, tags: &[String], content: &str) -> String {
    let public = says_public.then_some(PUBLIC_ORIGIN_TAG);
    let words = public.into_iter().chain(tags.iter().map(String::as_str));
    let words: String = words.map(|word| format!(" {word}")).collect();
    let first = content.split('\n').next().unwrap_or_default();
    if words.is_empty() && tag_words(first).is_none() {
        format!("{content}\n\n")
    } else {
        format!("#{words}\n{content}\n\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARK: &str = super::super::PRIVATE_ORIGIN_TAG;
    /// The marks of a later Biorouter, which names an institution.
    const UCSF: &str = "biorouter:private-origin biorouter:institution=ucsf";

    /// Each entry as its tag words and its text, as the file has them.
    fn entries(file: &str) -> Vec<String> {
        let said = |entry: MemoryEntry| format!("{}|{}", entry.tags.join(" "), entry.content);
        read(file).into_iter().map(said).collect()
    }

    fn private(text: &str) -> String {
        format!("{MARK}|{text}")
    }

    /// The end of a line or of the file, a line of spaces and a hidden character are not what
    /// tells whether the text is private.
    #[test]
    fn a_private_memory_stays_private_whatever_an_editor_did_to_its_file() {
        let file = format!("mine\n\n# {MARK} tag\none\n\n# {MARK}\ntwo\n\n");
        let expected = [
            "|mine".to_string(),
            format!("{MARK} tag|one"),
            private("two"),
        ];
        for edited in [
            file.clone(),
            file.replace('\n', "\r\n"),
            file.replace('\n', "\r"),
            file.replace("\n\n", "\n \t\n"),
            file.replace("\n\n", "\r\n\u{feff}\n"),
            file.trim_end().to_string(),
            format!("\u{feff}{file}"),
            file.replace('#', "\u{200b} #"),
            file.replace("origin\n", "origin \u{feff}\n"),
        ] {
            let read = entries(&edited).join("\n").replace('\u{feff}', "");
            assert_eq!(read, expected.join("\n"), "{edited:?}");
        }
    }

    /// Two files that were joined, a blank line that is gone, and one between the mark and its
    /// text.
    #[test]
    fn a_mark_counts_wherever_it_stands() {
        for file in [
            format!("mine\n# {MARK}\none"),
            format!("mine# {MARK}\none"),
            format!("mine {MARK}\none"),
        ] {
            let read = entries(&file);
            assert_eq!(read.len(), 1, "{file:?}");
            assert!(read[0].starts_with(&private("mine")), "{read:?}");
        }
        assert_eq!(entries(&format!("# {MARK}\n\none\n\n")), [private("one")]);
    }

    /// The rest of a memory that an older Biorouter saved, or one that somebody typed there.
    #[test]
    fn text_that_does_not_say_what_it_is_goes_with_the_text_above_it() {
        let read = entries(&format!("mine\n\n# {MARK}\none\n\ntwo\n\n# tag\nthree\n\n"));
        let three = format!("{MARK} tag|three");
        assert_eq!(
            read,
            ["|mine".to_string(), private("one"), private("two"), three]
        );
    }

    /// A word that says that text is public is Biorouter's, and only where Biorouter writes it.
    #[test]
    fn public_text_below_private_text_says_that_it_is() {
        let file = format!("# {MARK}\none\n\n# {PUBLIC_ORIGIN_TAG} tag\ntwo\n\nthree\n\n");
        assert_eq!(
            entries(&file),
            [private("one"), "tag|two".into(), "|three".into()]
        );
        for elsewhere in [
            format!("# {MARK}\none\n\ntwo {PUBLIC_ORIGIN_TAG}\n\n"),
            format!("# {MARK}\none\n\ntwo\n# {PUBLIC_ORIGIN_TAG}\n\n"),
            format!("# {MARK}\none\n\n# tag {PUBLIC_ORIGIN_TAG}\ntwo\n\n"),
            format!("# {MARK}\none\n# {PUBLIC_ORIGIN_TAG}\ntwo\n\n"),
        ] {
            for entry in entries(&elsewhere) {
                assert!(entry.starts_with(MARK), "{elsewhere:?}: {entry:?}");
            }
        }
    }

    /// The words of a later Biorouter stay as they are. Private text that names nobody is not
    /// said to be an institution's when the two stand in one entry.
    #[test]
    fn a_word_about_an_institution_is_private_and_stays_with_its_text() {
        let file = format!("# {UCSF} tag\none\n\n# {UCSF}\ntwo\n\n");
        let both = [format!("{UCSF} tag|one"), format!("{UCSF}|two")];
        assert_eq!(entries(&file), both);
        assert_eq!(write("", &read(&file)), file);
        assert_eq!(
            entries("# biorouter:institution=ucsf\none"),
            [both[1].replace("two", "one")]
        );
        let nobodys = format!("{MARK} biorouter:institution=none");
        assert_eq!(
            entries(&format!("# {nobodys}\none")),
            [format!("{nobodys}|one")]
        );
        assert_eq!(
            entries(&format!("# {nobodys} biorouter:institution=ucsf\none")),
            [format!("{UCSF}|one")]
        );

        let joined = entries(&format!("# {MARK}\none\n# {UCSF}\ntwo"));
        let marks = format!("{MARK} biorouter:institution=? biorouter:institution=ucsf");
        assert_eq!(joined, [format!("{marks}|one\n# {UCSF}\ntwo")]);
    }

    #[test]
    fn a_mark_that_cannot_be_read_is_of_unknown_origin() {
        for word in [
            "biorouter:institution=",
            "biorouter:institution=?",
            "biorouter:institution=#",
        ] {
            let read = entries(&format!("# {MARK} {word}\none\n\n"));
            assert_eq!(read, [format!("{MARK} biorouter:institution=?|one")]);
        }
    }

    /// Another tag line may have been joined to the word.
    #[test]
    fn the_name_of_an_institution_ends_before_a_hash() {
        for joined in [
            format!("# {UCSF}# tag\none"),
            format!("# {UCSF}#\ttag\none"),
        ] {
            assert_eq!(entries(&joined), [format!("{UCSF} tag|one")], "{joined:?}");
        }
    }

    /// A save below it has to say that it is public, and no caller sets the word.
    #[test]
    fn a_word_about_an_institution_is_a_mark_on_its_own() {
        let word = "biorouter:institution=ucsf";
        let above = format!("# {word}\none\n\n");
        let tags = ["tag", word, &format!("a-{word}")];
        let saved = entries_of(CallerCapability::Public, &tags, "two\n\nthree");
        let file = format!("{above}{}", write(&above, &saved));
        let expected = [
            format!("{UCSF}|one"),
            "tag|two".to_string(),
            "|three".to_string(),
        ];
        assert_eq!(entries(&file), expected, "{file:?}");
    }

    /// A note may begin with an indented line of code. It is not a tag line, and it stays as it
    /// is when another note goes. A tag line that somebody indented has a mark.
    #[test]
    fn an_indented_line_without_marks_is_text() {
        let note = "  # install the tool\n  make install\n\n\t# and run it\n\n";
        let file = format!("one\n\n{note}");
        let expected = [
            "|one",
            "|  # install the tool\n  make install",
            "|\t# and run it",
        ];
        assert_eq!(entries(&file), expected);
        let mut left = read(&file);
        left.remove(0);
        assert_eq!(write("", &left), note);
        let saved = entries_of(CallerCapability::Public, &[], note);
        assert_eq!(write("", &saved), note);
        assert_eq!(entries("\u{feff}  # install"), ["|\u{feff}  # install"]);

        let indented = format!("  # tag {MARK}\none\n\n\t# {PUBLIC_ORIGIN_TAG} tag\ntwo\n\n");
        let expected = [format!("{MARK} tag|one"), "tag|two".to_string()];
        assert_eq!(entries(&indented), expected);
    }

    /// What the memory guide says to do in the file. A rewrite has put the private mark into the
    /// tag line of each note below a private one, and the word for public text does not undo it.
    #[test]
    fn a_person_makes_a_note_public_by_taking_its_private_marks_out() {
        let older = format!("# {UCSF}\none\n\n# style\ntwo\n\nthree\n\n");
        let file = write("", &read(&older));
        assert_eq!(
            file,
            format!("# {UCSF}\none\n\n# {UCSF} style\ntwo\n\n# {UCSF}\nthree\n\n")
        );
        let edited = |with: &str| {
            let (one, notes) = file.split_once("\n\n").unwrap();
            entries(&format!("{one}\n\n{}", notes.replace(UCSF, with)))
        };
        for added in [
            format!("{PUBLIC_ORIGIN_TAG} {UCSF}"),
            format!("{PUBLIC_ORIGIN_TAG}\n# {UCSF}"),
            format!("{PUBLIC_ORIGIN_TAG} {MARK}"),
            format!("{PUBLIC_ORIGIN_TAG} biorouter:institution=ucsf"),
        ] {
            for entry in edited(&added) {
                assert!(entry.starts_with(MARK), "{added:?}: {entry:?}");
            }
        }
        let expected = [
            format!("{UCSF}|one"),
            "style|two".to_string(),
            "|three".to_string(),
        ];
        assert_eq!(edited(PUBLIC_ORIGIN_TAG), expected);
    }

    /// What is written is read again as it was, and a file without private text is as a person
    /// would write it.
    #[test]
    fn what_is_written_is_what_is_read() {
        let (public, private) = (CallerCapability::Public, CallerCapability::Private);
        let saved = |above: &str, origin: CallerCapability, tags: &[&str], text: &str| {
            format!("{above}{}", write(above, &entries_of(origin, tags, text)))
        };
        let file = saved("", public, &["a", "b"], "\none\r\n \r\n# two\n");
        assert_eq!(file, "# a b\none\n\n#\n# two\n\n");
        assert_eq!(entries(&file), ["a b|one", "|# two"]);
        let file = saved("mine", private, &["tag", PUBLIC_ORIGIN_TAG], "one\n\ntwo");
        assert_eq!(
            file,
            format!("mine\n\n# {MARK} tag\none\n\n# {MARK}\ntwo\n\n")
        );
        let file = saved(&file, public, &[], "three");
        assert!(file.ends_with(&format!("two\n\n# {PUBLIC_ORIGIN_TAG}\nthree\n\n")));
        assert_eq!(write("", &read(&file)), file);

        // The word goes with the last private text above it.
        let mut left = read(&file);
        left.retain(|entry| !entry.tags.iter().any(|tag| is_reserved(tag)));
        assert_eq!(write("", &left), "mine\n\nthree\n\n");
    }
}
