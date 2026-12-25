//! The rule of [`super::category_file`] over files nobody thought of.
//!
//! Each case saves, deletes and lets something else change the file: another line end, an editor
//! that trims, a byte order mark, files that were joined, an older Biorouter or a later one. Each
//! word is there once, so one that turns up tells whose memory it is from. What no step may bring
//! about is in [`Case::check`]. The seeds are fixed: a case that fails says its number and what
//! was done.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use rmcp::handler::server::router::tool::ToolRouter;

use super::whose::{split_origin, INSTITUTION_TAG, PUBLIC_ORIGIN_TAG};
use super::{
    CallerCapability, EntryDeletion, GlobalMemoryConsent, MemoryEntry, MemoryScope, MemoryServer,
    RetrievedMemories, PRIVATE_ORIGIN_TAG,
};

const CASES: u64 = 4_000;
const THREADS: u64 = 4;
const CATEGORIES: [&str; 2] = ["notes", "other"];

/// What an editor may leave in a line that shows nothing, or at the end of one.
const HIDDEN: [&str; 10] = [
    "",
    " ",
    "   ",
    "\t",
    "\u{feff}",
    "\u{200b}",
    "\u{a0}",
    " \u{2060} ",
    "\u{c}",
    "\u{200e}\t",
];
const LINE_ENDS: [&str; 3] = ["\n", "\r\n", "\r"];

/// Whose memory a word is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Whose {
    Public,
    Private,
    /// Private, and marked with this institution by a later Biorouter.
    At(&'static str),
}

impl Whose {
    fn marks(self) -> Vec<String> {
        match self {
            Self::Public => vec![],
            Self::Private => vec![PRIVATE_ORIGIN_TAG.to_string()],
            Self::At(institution) => vec![
                PRIVATE_ORIGIN_TAG.to_string(),
                format!("{INSTITUTION_TAG}{institution}"),
            ],
        }
    }

    /// Whether these tags still say so. Private text of nobody named that got together with an
    /// institution's is not the institution's alone.
    fn is_kept_in(self, tags: &[String]) -> bool {
        let has = |mark: &str| tags.iter().any(|tag| tag == mark);
        let names_one = tags.iter().any(|tag| tag.starts_with(INSTITUTION_TAG));
        self.marks().iter().all(|mark| has(mark))
            && (self != Self::Private || !names_one || has(&format!("{INSTITUTION_TAG}?")))
    }
}

/// SplitMix64: the same numbers on every computer and in every version.
struct Dice(u64);

impl Dice {
    fn number(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, end: usize) -> usize {
        usize::try_from(self.number() % end as u64).unwrap()
    }

    /// True once in `n` times.
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn of<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())]
    }
}

/// The text of `lines` with these line ends. No blank line is lost: `\r` and a `\n` behind it
/// would be one line end.
fn joined(lines: &[String], mut end: impl FnMut() -> &'static str) -> String {
    let mut text = String::new();
    for (index, line) in lines.iter().enumerate() {
        text.push_str(line);
        if index + 1 < lines.len() {
            let before = line.is_empty() && text.ends_with('\r');
            text.push_str(if before { "\r" } else { end() });
        }
    }
    text
}

fn lines_of(text: &str) -> Vec<String> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    text.split('\n').map(String::from).collect()
}

fn shows_nothing(line: &str) -> bool {
    line.chars().all(|ch| !ch.is_ascii_graphic())
}

/// What is left of an answer for the search of words: a file in UTF-16 has a NUL beside each
/// letter.
fn shown(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_control()).collect()
}

fn shown_entry(entry: &MemoryEntry) -> String {
    shown(&format!("{} {}", entry.tags.join(" "), entry.content))
}

struct Case {
    dice: Dice,
    server: MemoryServer,
    local: PathBuf,
    /// Each word that is in the store, and whose it is.
    words: BTreeMap<String, Whose>,
    next: usize,
    /// Nothing has joined two memories or left out whose one is, so a public chat has all public
    /// ones.
    is_exact: bool,
    done: String,
}

impl Case {
    fn new(seed: u64, base: &Path) -> Self {
        let local = base.join(seed.to_string());
        std::fs::create_dir_all(&local).unwrap();
        Self {
            dice: Dice(seed),
            server: MemoryServer {
                tool_router: ToolRouter::new(),
                instructions: String::new(),
                global_memory_dir: base.join("global"),
                local_memory_dir: local.clone(),
                consent: GlobalMemoryConsent::Gated,
            },
            local,
            words: BTreeMap::new(),
            next: 0,
            is_exact: true,
            done: format!("case {seed}"),
        }
    }

    fn path(&self, category: &str) -> PathBuf {
        self.local.join(format!("{category}.txt"))
    }

    /// `None` for a file that is not there.
    fn text(&self, category: &str) -> Option<String> {
        std::fs::read_to_string(self.path(category)).ok()
    }

    /// The entries of the store as the person's own list has them.
    fn listed(&self) -> Vec<MemoryEntry> {
        let store = self.server.inventory(MemoryScope::Local).unwrap();
        let entries = store.categories.into_iter().flat_map(|one| one.entries);
        entries.collect()
    }

    fn new_word(&mut self) -> String {
        self.next += 1;
        format!("word{}x", self.next)
    }

    /// A text of a few paragraphs with every kind of line between them, and its words.
    fn some_text(&mut self) -> (String, Vec<String>) {
        let mut lines = Vec::new();
        let mut words = Vec::new();
        let blank = |dice: &mut Dice, lines: &mut Vec<String>| {
            for _ in 0..=dice.below(3) {
                let nothing = if dice.one_in(2) { "" } else { dice.of(&HIDDEN) };
                lines.push(nothing.to_string());
            }
        };
        if self.dice.one_in(4) {
            blank(&mut self.dice, &mut lines);
        }
        for paragraph in 0..=self.dice.below(3) {
            if paragraph > 0 {
                blank(&mut self.dice, &mut lines);
            }
            for _ in 0..=self.dice.below(2) {
                let mut line = self
                    .dice
                    .of(&["", "", "", "# ", "#", "  ", "- ", "\u{feff}"])
                    .to_string();
                for _ in 0..=self.dice.below(2) {
                    let word = self.new_word();
                    line.push_str(&word);
                    line.push(' ');
                    words.push(word);
                }
                line.truncate(line.len() - self.dice.below(2));
                lines.push(line);
            }
        }
        if self.dice.one_in(3) {
            blank(&mut self.dice, &mut lines);
        }
        let end = self.dice.of(&LINE_ENDS);
        let is_mixed = self.dice.one_in(3);
        let dice = &mut self.dice;
        let text = joined(&lines, || if is_mixed { dice.of(&LINE_ENDS) } else { end });
        (text, words)
    }

    fn some_tags(&mut self) -> Vec<String> {
        (0..self.dice.below(3)).map(|_| self.new_word()).collect()
    }

    fn step(&mut self) {
        let category = self.dice.of(&CATEGORIES);
        match self.dice.below(12) {
            0..=3 => self.save(category),
            4 => self.older_save(category),
            5 => self.later_save(category),
            6 => self.delete(category),
            7 => self.remove(category),
            8 if self.dice.one_in(3) => self.join_files(category),
            _ => self.edit(category),
        }
    }

    fn save(&mut self, category: &str) {
        let whose = self.dice.of(&[Whose::Public, Whose::Private]);
        let origin = CallerCapability::from_caller_is_private(whose == Whose::Private);
        let (text, words) = self.some_text();
        let tags = self.some_tags();
        let _ = write!(
            self.done,
            "\n{whose:?} saves {text:?} with {tags:?} in {category}"
        );
        let words = words.into_iter().chain(tags.iter().cloned());
        self.words.extend(words.map(|word| (word, whose)));
        let tags: Vec<&str> = tags.iter().map(String::as_str).collect();
        self.server
            .remember(origin, category, &text, &tags, false)
            .unwrap();
    }

    /// What a Biorouter before this one appended: the text as it came, under one tag line.
    fn older_save(&mut self, category: &str) {
        let whose = self.dice.of(&[Whose::Public, Whose::Private]);
        let before = self.text(category).unwrap_or_default();
        let (text, words) = self.some_text();
        let tags = self.some_tags();
        let first: Vec<String> = whose.marks().into_iter().chain(tags.clone()).collect();
        let mut record = String::new();
        if !first.is_empty() {
            let _ = writeln!(record, "# {}", first.join(" "));
        }
        record.push_str(&text);
        record.push_str("\n\n");
        let _ = write!(self.done, "\nan older one saves {record:?} in {category}");
        let is_apart = before.is_empty() || before.ends_with("\n\n");
        self.is_exact &= is_apart && whose == Whose::Private;
        std::fs::write(self.path(category), before + &record).unwrap();
        let words = words.into_iter().chain(tags);
        self.words.extend(words.map(|word| (word, whose)));
    }

    /// What a Biorouter that names institutions adds: each paragraph under its own marks.
    fn later_save(&mut self, category: &str) {
        let whose = self
            .dice
            .of(&[Whose::At("ucsf"), Whose::At("stanford"), Whose::Public]);
        let mut text = self.text(category).unwrap_or_default();
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        for _ in 0..=self.dice.below(2) {
            let (tag, word) = (self.new_word(), self.new_word());
            let marks = match whose {
                Whose::Public => PUBLIC_ORIGIN_TAG.to_string(),
                _ => whose.marks().join(" "),
            };
            let _ = write!(text, "# {marks} {tag}\n{word}\n\n");
            self.words.extend([(tag, whose), (word, whose)]);
        }
        let _ = write!(
            self.done,
            "\na later one saves for {whose:?} in {category}: {text:?}"
        );
        std::fs::write(self.path(category), text).unwrap();
    }

    /// The person deletes one memory in their list.
    fn delete(&mut self, category: &str) {
        let scope = MemoryScope::Local;
        let entries = self.server.list_entries(category, scope).unwrap();
        if entries.is_empty() {
            return;
        }
        let entry = &entries[self.dice.below(entries.len())];
        let revision = self.server.category_revision(category, scope).unwrap();
        let _ = write!(self.done, "\nthe person deletes {entry:?} in {category}");
        let gone = self
            .server
            .delete_entry(category, scope, entry.index, &entry.digest, &revision);
        assert!(
            matches!(gone, Ok(EntryDeletion::Deleted { .. })),
            "{gone:?}\n{}",
            self.done
        );
        self.took_only(entry);
    }

    /// A chat removes one memory by its text.
    fn remove(&mut self, category: &str) {
        let entries = self
            .server
            .list_entries(category, MemoryScope::Local)
            .unwrap();
        if entries.is_empty() {
            return;
        }
        let content = &entries[self.dice.below(entries.len())].content;
        let first = entries
            .iter()
            .find(|entry| entry.content.trim() == content.trim());
        let _ = write!(self.done, "\na chat removes {content:?} in {category}");
        self.server
            .remove_specific_memory_internal(category, content, false)
            .unwrap();
        self.took_only(first.unwrap());
    }

    /// Takes the words that are in no file any more out of the store. Each was in this entry.
    fn took_only(&mut self, entry: &MemoryEntry) {
        let left: Vec<String> = self.listed().iter().map(shown_entry).collect();
        let entry = shown_entry(entry);
        let done = &self.done;
        self.words.retain(|word, _| {
            let is_there = left.iter().any(|text| text.contains(word.as_str()));
            assert!(
                is_there || entry.contains(word.as_str()),
                "{word} went too\n{done}"
            );
            is_there
        });
    }

    /// `cat other >> notes`, with the end of the first file as an editor left it.
    fn join_files(&mut self, into: &str) {
        let from = if into == "notes" { "other" } else { "notes" };
        let (Some(first), Some(second)) = (self.text(into), self.text(from)) else {
            return;
        };
        let keeps_its_end = self.dice.one_in(2);
        let first = if keeps_its_end {
            first.as_str()
        } else {
            first.trim_end_matches(['\r', '\n'])
        };
        let _ = write!(
            self.done,
            "\n{from} is joined to {into}, end kept: {keeps_its_end}"
        );
        std::fs::write(self.path(into), format!("{first}{second}")).unwrap();
        std::fs::remove_file(self.path(from)).unwrap();
        self.is_exact = false;
    }

    /// Something changes the file and keeps its words, in their order.
    fn edit(&mut self, category: &str) {
        let Some(text) = self.text(category) else {
            return;
        };
        let (how, is_exact, text) = edited(&mut self.dice, &text);
        let _ = write!(self.done, "\n{category}: {how}: {text:?}");
        self.is_exact &= is_exact;
        std::fs::write(self.path(category), text).unwrap();
    }

    /// What holds after every step: no answer to a public chat has a private word, a private chat
    /// and the person's list have every word, each word is listed under its own marks, and no
    /// file is written by any of the reading.
    fn check(&self, with_prompt: bool) {
        let files = CATEGORIES.map(|category| std::fs::read(self.path(category)).ok());
        if with_prompt {
            self.is_for_a_public_chat("a prompt", &self.server.compose_instructions(""));
        }
        for category in CATEGORIES {
            let read = self
                .server
                .retrieve(category, false, CallerCapability::Public);
            self.is_for_a_public_chat(category, &format!("{:?}", read.unwrap()));
        }
        let read = |asks| -> RetrievedMemories { self.server.retrieve_all(false, asks).unwrap() };
        let public = shown(&format!("{:?}", read(CallerCapability::Public)));
        self.is_for_a_public_chat("*", &public);

        let private = read(CallerCapability::Private);
        assert_eq!(private.withheld, 0, "{}", self.done);
        let listed = self.listed();
        for (word, whose) in &self.words {
            let has_it = |entry: &&MemoryEntry| shown_entry(entry).contains(word.as_str());
            let Some(entry) = listed.iter().find(has_it) else {
                panic!("{word} is lost\n{}", self.done);
            };
            assert!(
                whose.is_kept_in(&entry.tags),
                "{word} of {whose:?} is listed under {:?}\n{}",
                entry.tags,
                self.done
            );
            let (origin, _) = split_origin(&entry.tags);
            assert!(
                *whose != Whose::Public || !self.is_exact || origin == CallerCapability::Public,
                "{word} of {whose:?} is private\n{}",
                self.done
            );
        }
        let now = CATEGORIES.map(|category| std::fs::read(self.path(category)).ok());
        assert!(files == now, "reading wrote a file\n{}", self.done);
    }

    fn is_for_a_public_chat(&self, what: &str, answer: &str) {
        let answer = shown(answer);
        for (word, whose) in &self.words {
            assert!(
                *whose == Whose::Public || !answer.contains(word.as_str()),
                "a public chat reads {word} of {whose:?} in {what}\n{}\n{answer}",
                self.done
            );
        }
    }
}

/// One change to a file, whether every blank line and every mark is where it was, and what is
/// there now.
fn edited(dice: &mut Dice, text: &str) -> (&'static str, bool, String) {
    let mut lines = lines_of(text);
    let end = dice.of(&LINE_ENDS);
    let nothing = |dice: &mut Dice| dice.of(&HIDDEN).to_string();
    let at = dice.below(lines.len());
    match dice.below(18) {
        0 | 1 => ("one line end", true, joined(&lines, || end)),
        2 => {
            let text = joined(&lines, || dice.of(&LINE_ENDS));
            ("mixed line ends", true, text)
        }
        3 | 4 => {
            for line in &mut lines {
                line.truncate(line.trim_end().len());
            }
            ("line ends trimmed", true, joined(&lines, || end))
        }
        5 => {
            for line in lines.iter_mut().filter(|line| shows_nothing(line)) {
                *line = nothing(dice);
            }
            ("blank lines filled", true, joined(&lines, || "\n"))
        }
        6 => ("a byte order mark", true, format!("\u{feff}{text}")),
        7 => {
            lines[at].insert(0, '\u{feff}');
            ("a byte order mark inside", true, joined(&lines, || "\n"))
        }
        8 => {
            for line in &mut lines {
                line.push_str(&nothing(dice));
            }
            ("hidden line ends", true, joined(&lines, || "\n"))
        }
        9 => {
            for line in &mut lines {
                line.insert_str(0, "  ");
            }
            ("indented", true, joined(&lines, || end))
        }
        10 => {
            let text = text.trim_end_matches(['\r', '\n']);
            ("no last line end", true, text.to_string())
        }
        11 => {
            let mut was_blank = false;
            lines.retain(|line| {
                let is_blank = shows_nothing(line);
                let is_second = is_blank && was_blank;
                was_blank = is_blank;
                !is_second
            });
            ("blank lines squeezed", true, joined(&lines, || end))
        }
        12 => {
            let lines: Vec<String> = lines
                .into_iter()
                .flat_map(|line| [line, String::new()])
                .collect();
            ("a blank line after each", true, joined(&lines, || end))
        }
        13 => {
            lines.retain(|line| !shows_nothing(line));
            ("no blank line", false, joined(&lines, || end))
        }
        14 => {
            let blank = (0..lines.len()).filter(|at| shows_nothing(&lines[*at]));
            let blank: Vec<usize> = blank.collect();
            if !blank.is_empty() {
                lines.remove(dice.of(&blank));
            }
            ("a blank line less", false, joined(&lines, || end))
        }
        15 => {
            let text = joined(&lines, || if dice.one_in(3) { " " } else { "\n" });
            ("lines joined", false, text)
        }
        16 => {
            let words: Vec<String> = text.split(' ').map(String::from).collect();
            let text = joined(&words, || if dice.one_in(3) { "\n" } else { " " });
            ("lines wrapped", false, text)
        }
        _ if text.is_ascii() && dice.one_in(2) => {
            let text = text.chars().flat_map(|ch| [ch, '\0']).collect();
            ("UTF-16 without a byte order mark", false, text)
        }
        _ => {
            lines[at].push_str(&nothing(dice));
            ("one hidden line end", true, joined(&lines, || "\n"))
        }
    }
}

#[test]
fn no_file_gives_a_public_chat_a_word_of_a_private_memory() {
    let base = tempfile::tempdir().unwrap();
    let base = base.path();
    std::thread::scope(|threads| {
        for first in 0..THREADS {
            threads.spawn(move || {
                (first..CASES)
                    .step_by(THREADS as usize)
                    .for_each(|seed| run(seed, base))
            });
        }
    });
}

fn run(seed: u64, base: &Path) {
    let mut case = Case::new(seed, base);
    let steps = 2 + case.dice.below(8);
    for step in 0..steps {
        case.step();
        case.check(step + 1 == steps);
    }
    std::fs::remove_dir_all(&case.local).unwrap();
}
