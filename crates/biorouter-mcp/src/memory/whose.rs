//! The words in a category file that say whether a saved memory is private.
//!
//! They are Biorouter's: [`MemoryServer::remember`](super::MemoryServer::remember) drops any
//! copy a caller sends as a tag, and no chat sees them among the tags.

use std::collections::BTreeSet;

use super::{CallerCapability, PRIVATE_ORIGIN_TAG};
use crate::untrusted_text::is_invisible_formatting;

/// The start of a word beside [`PRIVATE_ORIGIN_TAG`] that names an institution the text is from:
/// its slug, `none`, or `?` when nobody knows. This version writes no such word of its own and
/// asks nothing about it. Text that has one is private, and the word stays with it.
pub(super) const INSTITUTION_TAG: &str = "biorouter:institution=";

/// The word that begins the tag line of a public entry with a private one above it. Without it
/// the entry would be read as the rest of that one: see [`super::category_file`]. An older
/// Biorouter reads it as a plain tag, and its `retrieve_memories` gives only the last of several
/// entries with the same tags. Its search, its prompt and the file have them all.
pub(super) const PUBLIC_ORIGIN_TAG: &str = "biorouter:public-origin";

const NO_INSTITUTION: &str = "none";
const UNKNOWN_INSTITUTION: &str = "?";

/// Whose text a line of a file is, or an entry, by the marks in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Whose {
    Public,
    /// Private, with no word about an institution.
    NotSaid,
    /// Private, with the institutions that its words name.
    Of(BTreeSet<String>),
}

impl Whose {
    /// What the marks in this line say, wherever they stand in it. Each
    /// [`PRIVATE_ORIGIN_TAG`] goes with the institutions behind it.
    pub(super) fn of_line(line: &str) -> Self {
        let line = shown(line);
        let mut marks = line.split(PRIVATE_ORIGIN_TAG);
        let before = marks.next().and_then(institutions_in);
        let before = before.map_or(Self::Public, Self::Of);
        marks.fold(before, |all, mark| {
            all.and(&institutions_in(mark).map_or(Self::NotSaid, Self::Of))
        })
    }

    /// Both together: private when one is, and of everyone either names.
    pub(super) fn and(&self, other: &Self) -> Self {
        match (self, other) {
            (one, Self::Public) | (Self::Public, one) => one.clone(),
            (one, other) if one == other => one.clone(),
            (one, other) => Self::Of(&one.institutions() | &other.institutions()),
        }
    }

    fn institutions(&self) -> BTreeSet<String> {
        match self {
            Self::Public => BTreeSet::new(),
            Self::NotSaid => BTreeSet::from([UNKNOWN_INSTITUTION.to_string()]),
            Self::Of(named) => named.clone(),
        }
    }

    /// The reserved words that say this, for the front of a tag line. None for public text.
    pub(super) fn marks(&self) -> Vec<String> {
        let named: Vec<&str> = match self {
            Self::Public => return Vec::new(),
            Self::NotSaid => Vec::new(),
            Self::Of(named) if named.is_empty() => vec![NO_INSTITUTION],
            Self::Of(named) => named.iter().map(String::as_str).collect(),
        };
        std::iter::once(PRIVATE_ORIGIN_TAG.to_string())
            .chain(named.iter().map(|name| format!("{INSTITUTION_TAG}{name}")))
            .collect()
    }
}

impl From<CallerCapability> for Whose {
    fn from(capability: CallerCapability) -> Self {
        match capability {
            CallerCapability::Public => Self::Public,
            CallerCapability::Private => Self::NotSaid,
        }
    }
}

/// The institutions that these words name. `None`: they name none, not even [`NO_INSTITUTION`].
fn institutions_in(words: &str) -> Option<BTreeSet<String>> {
    let ends = |ch: char| ch.is_whitespace() || ch == '#';
    let mut names = words.split(INSTITUTION_TAG).skip(1).peekable();
    names.peek()?;
    let names = names.map(|name| match name.split(ends).next() {
        None | Some("") => UNKNOWN_INSTITUTION,
        Some(name) => name,
    });
    Some(
        names
            .filter(|name| *name != NO_INSTITUTION)
            .map(String::from)
            .collect(),
    )
}

/// Whether a word of a tag line is one of Biorouter's own.
pub(super) fn is_reserved(word: &str) -> bool {
    let word = shown(word);
    word == PRIVATE_ORIGIN_TAG || word == PUBLIC_ORIGIN_TAG || word.starts_with(INSTITUTION_TAG)
}

/// Those of Biorouter's own words that the text has anywhere.
pub(super) fn reserved_words_in(text: &str) -> Vec<&'static str> {
    let text = shown(text);
    let all = [PRIVATE_ORIGIN_TAG, PUBLIC_ORIGIN_TAG, INSTITUTION_TAG];
    all.into_iter().filter(|word| text.contains(word)).collect()
}

/// Whether some of the text is private by the marks in it.
pub(super) fn has_marks(text: &str) -> bool {
    let text = shown(text);
    text.contains(PRIVATE_ORIGIN_TAG) || text.contains(INSTITUTION_TAG)
}

/// Whether this is a tag line with one of Biorouter's words in the first place, where they are
/// written. The end of another line that was joined with it would stand before them.
pub(super) fn begins_with_marks(line: &str) -> bool {
    let line = shown(line);
    let words = line.trim_start().strip_prefix('#');
    words.is_some_and(|words| words.split_whitespace().next().is_some_and(is_reserved))
}

/// Whether a person sees nothing of this text in an editor.
pub(super) fn is_blank(text: &str) -> bool {
    text.chars().all(shows_nothing)
}

/// White space, a byte order mark, a control character and the like.
fn shows_nothing(ch: char) -> bool {
    ch.is_whitespace() || is_hidden(ch)
}

/// What shows nothing and is no white space. A file saved as UTF-16 without a byte order mark
/// reads as text with a NUL beside each letter.
fn is_hidden(ch: char) -> bool {
    !ch.is_whitespace() && (ch.is_control() || is_invisible_formatting(ch))
}

/// The text as the marks are looked for in it: without what shows nothing, in small letters.
fn shown(text: &str) -> String {
    let shown = text.chars().filter(|ch| !is_hidden(*ch));
    shown.map(|ch| ch.to_ascii_lowercase()).collect()
}

/// The line from its first character on that shows something.
pub(super) fn from_what_shows(line: &str) -> &str {
    line.trim_start_matches(shows_nothing)
}

/// Whether white space stands before the text of this line.
pub(super) fn is_indented(line: &str) -> bool {
    line.trim_start_matches(is_hidden)
        .starts_with(char::is_whitespace)
}

/// The lines of a file, whichever system's line ends it has.
pub(super) fn lines_of(text: &str) -> impl Iterator<Item = &str> {
    text.split('\n')
        .flat_map(|line| line.strip_suffix('\r').unwrap_or(line).split('\r'))
}

/// Split the tags of an entry into the origin they say and the tags a reader sees.
///
/// [`super::category_file::read`] has put the marks there that count for the entry.
pub(super) fn split_origin(tags: &[String]) -> (CallerCapability, Vec<String>) {
    let (marks, own): (Vec<_>, Vec<_>) = tags.iter().cloned().partition(|tag| is_reserved(tag));
    (
        CallerCapability::from_caller_is_private(!marks.is_empty()),
        own,
    )
}
