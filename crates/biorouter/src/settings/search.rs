//! `settings__read search`: up to eight settings, best first.
//!
//! Ranked by the one catalog matcher, [`crate::catalog_search::rank`], over each entry's
//! label and id, its area, its `words`, its value labels and its help. It is lexical, so a
//! paraphrase ("easier on my eyes") is found only through an entry's `words`; the search
//! tests hold that. A value label that matched is named in the hit ("dark mode" finds
//! `appearance.theme` and says `dark`). A keyed family is also searched by the calling
//! chat's tool names and answers `id[key]`.

use crate::catalog_search::{rank, Weight};

use super::registry::{Area, Entry, Registry};

/// The most hits one search returns.
pub const MAX_HITS: usize = 8;

/// Words that say a query is about settings rather than which one.
const NOISE: &[&str] = &[
    "setting",
    "settings",
    "biorouter",
    "change",
    "turn",
    "set",
    "make",
    "option",
    "preference",
];

/// One search result.
#[derive(Debug, Clone)]
pub struct Hit<'a> {
    pub entry: &'a Entry,
    /// The keyed key, for a hit on one tool of a keyed family.
    pub key: Option<String>,
    /// The value whose label the query named.
    pub value: Option<&'a str>,
}

impl Hit<'_> {
    /// `id`, or `id[key]` for a keyed hit.
    pub fn address(&self) -> String {
        match &self.key {
            Some(key) => format!("{}[{key}]", self.entry.id),
            None => self.entry.id.clone(),
        }
    }
}

/// The answer to a search: hits, or the closest areas when nothing matched.
#[derive(Debug, Clone)]
pub struct SearchResult<'a> {
    pub hits: Vec<Hit<'a>>,
    pub closest_areas: Vec<Area>,
}

/// One searchable row: an entry, or one key of a keyed family.
struct Row<'a> {
    entry: &'a Entry,
    key: Option<String>,
    area: &'static str,
}

fn fields<'b, 'a: 'b>(row: &'b Row<'a>) -> Vec<(&'b str, Weight)> {
    let entry = row.entry;
    let mut fields = vec![
        (entry.id.as_str(), Weight::Name),
        (entry.label.as_str(), Weight::Name),
        (row.area, Weight::Label),
        (entry.help.as_str(), Weight::Prose),
    ];
    fields.extend(
        entry
            .words
            .iter()
            .map(|word| (word.as_str(), Weight::Label)),
    );
    for (value, label) in entry.value_labels() {
        fields.push((value, Weight::Label));
        fields.push((label, Weight::Label));
    }
    if let Some(key) = &row.key {
        fields.push((key.as_str(), Weight::Name));
    }
    fields
}

/// Search the registry. `tool_names` are the calling chat's tools, which a keyed family's
/// keys come from.
pub fn search<'a>(registry: &'a Registry, query: &str, tool_names: &[String]) -> SearchResult<'a> {
    search_in(registry, query, tool_names, None)
}

/// [`search`] within one area, when `area` names one: `describe {area, query}` asks both.
pub fn search_in<'a>(
    registry: &'a Registry,
    query: &str,
    tool_names: &[String],
    area: Option<Area>,
) -> SearchResult<'a> {
    let within = |entry: &&Entry| area.is_none_or(|area| entry.area == area);
    let mut rows: Vec<Row<'a>> = registry
        .settings
        .iter()
        .filter(within)
        .map(|entry| Row {
            entry,
            key: None,
            area: entry.area.as_str(),
        })
        .collect();
    for entry in registry
        .settings
        .iter()
        .filter(within)
        .filter(|entry| entry.is_keyed())
    {
        for tool in tool_names {
            rows.push(Row {
                entry,
                key: Some(tool.clone()),
                area: entry.area.as_str(),
            });
        }
    }

    let ranked = rank(query, NOISE, rows.iter(), fields);
    let terms = ranked.terms.clone();
    let mut found: Vec<Hit<'a>> = Vec::new();
    for hit in ranked.hits {
        let row = hit.entry;
        // A keyed row counts only when its key matched; otherwise the family row stands.
        if let Some(key) = &row.key {
            let key_words: Vec<String> = split_words(key);
            let key_matched = hit
                .matched_terms
                .iter()
                .any(|term| key_words.iter().any(|word| word.starts_with(term.as_str())));
            if !key_matched {
                continue;
            }
        }
        let candidate = Hit {
            entry: row.entry,
            key: row.key.clone(),
            value: named_value(row.entry, &terms, query),
        };
        if found
            .iter()
            .any(|existing| existing.address() == candidate.address())
        {
            continue;
        }
        found.push(candidate);
    }
    lift(&mut found, names_this_chat(query));
    found.truncate(MAX_HITS);
    let hits = found;

    let closest_areas = match (hits.is_empty(), area) {
        (false, _) => Vec::new(),
        (true, Some(area)) => vec![area],
        (true, None) => closest_areas(registry, query),
    };
    SearchResult {
        hits,
        closest_areas,
    }
}

/// Does the query name the chat it is asked in ("this chat", "this conversation", "the current
/// chat")? `this` is a filler word to the ranker, so the ranker cannot tell.
fn names_this_chat(query: &str) -> bool {
    let words = split_words(query);
    words.windows(2).any(|pair| {
        matches!(pair[0].as_str(), "this" | "current")
            && matches!(pair[1].as_str(), "chat" | "conversation")
    })
}

/// This chat's own settings and the default every chat starts from (preview 5, E06). Entries of
/// `this_chat` with no default of their own are in [`CHAT_ONLY`]; a test holds the two lists to
/// the registry, so a new `this_chat` entry is a decision.
pub(crate) const CHAT_DEFAULTS: &[(&str, &str)] = &[
    ("this_chat.auto_compaction", "contexts.auto_compaction"),
    ("this_chat.usage_limit", "usage.chat_default_limit"),
];

/// `this_chat` entries no machine setting is the default of.
pub(crate) const CHAT_ONLY: &[&str] = &["this_chat.effort"];

/// The scope tiebreak (preview 5, E06): where a search finds both this chat's own value and the
/// default every chat starts from, the default ranks first unless the query names this chat,
/// and this chat's value ranks first when it does. "Compact chats automatically when they are
/// 70% full" wrote this chat's auto-compaction. The one that ranked lower moves just above the
/// other; nothing is removed.
fn lift(found: &mut Vec<Hit<'_>>, names_this_chat: bool) {
    let at = |found: &[Hit<'_>], id: &str| {
        found
            .iter()
            .position(|hit| hit.key.is_none() && hit.entry.id == id)
    };
    for (chat, default) in CHAT_DEFAULTS {
        let (first, second) = if names_this_chat {
            (*chat, *default)
        } else {
            (*default, *chat)
        };
        if let (Some(ahead), Some(behind)) =
            (at(found.as_slice(), second), at(found.as_slice(), first))
        {
            if behind > ahead {
                let lifted = found.remove(behind);
                found.insert(ahead, lifted);
            }
        }
    }
}

fn split_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The value whose label or name the query used, when exactly one did.
fn named_value<'a>(entry: &'a Entry, terms: &[String], query: &str) -> Option<&'a str> {
    let phrase = query.trim().to_lowercase();
    let mut named = entry.value_labels().into_iter().filter(|(value, label)| {
        let words: Vec<String> = split_words(value)
            .into_iter()
            .chain(split_words(label))
            .collect();
        phrase == value.to_lowercase()
            || phrase == label.to_lowercase()
            || terms
                .iter()
                .any(|term| words.iter().any(|word| word == term))
    });
    let first = named.next()?;
    if named.next().is_some() {
        return None;
    }
    Some(first.0)
}

/// The areas whose name or summary is closest to a query that found nothing, at most three;
/// all visible areas when none is close.
fn closest_areas(registry: &Registry, query: &str) -> Vec<Area> {
    let visible: Vec<_> = registry
        .areas
        .iter()
        .filter(|info| !info.id.is_hidden())
        .collect();
    let ranked = rank(query, NOISE, visible.iter().copied(), |info| {
        vec![
            (info.id.as_str(), Weight::Name),
            (info.label.as_str(), Weight::Name),
            (info.summary.as_str(), Weight::Label),
        ]
    });
    let close: Vec<Area> = ranked.hits.iter().take(3).map(|hit| hit.entry.id).collect();
    if close.is_empty() {
        visible.iter().map(|info| info.id).collect()
    } else {
        close
    }
}

/// The three ids nearest an unknown one, for "Did you mean".
pub fn nearest_ids<'a>(registry: &'a Registry, unknown: &str) -> Vec<&'a str> {
    let query = unknown.replace(['.', '_', '[', ']'], " ");
    rank(&query, NOISE, registry.settings.iter(), |entry| {
        let mut fields = vec![
            (entry.id.as_str(), Weight::Name),
            (entry.label.as_str(), Weight::Name),
        ];
        fields.extend(
            entry
                .words
                .iter()
                .map(|word| (word.as_str(), Weight::Label)),
        );
        fields
    })
    .hits
    .into_iter()
    .take(3)
    .map(|hit| hit.entry.id.as_str())
    .collect()
}
