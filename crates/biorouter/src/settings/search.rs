//! `settings__read search`: up to eight settings, best first.
//!
//! Ranked by the one catalog matcher, [`crate::catalog_search::rank`], over each entry's
//! label and id, its area, its `words`, its value labels and its help. It is lexical, so a
//! paraphrase ("easier on my eyes") is found only through an entry's `words`; the search
//! tests hold that. A value label that matched is named in the hit ("dark mode" finds
//! `appearance.theme` and says `dark`). A keyed family is also searched by the calling
//! chat's tool names and answers `id[key]` for its best key, listed once however many of its
//! keys match. Past the eighth hit the answer counts what it left out (preview 6, E19).

use std::cmp::Reverse;

use crate::catalog_search::{rank, term_matches, written_in, CatalogSearchHit, Weight};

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
    /// The calling chat's tools a keyed family matched by name, best first ([`key_score`]).
    /// One hit names them all: one row per tool crowded the approval mode out of "ask before
    /// tool" (preview 6, E11).
    pub keys: Vec<String>,
    /// The value whose label the query named.
    pub value: Option<&'a str>,
}

impl Hit<'_> {
    /// The key a keyed hit matched best, when it matched any.
    pub fn key(&self) -> Option<&str> {
        self.keys.first().map(String::as_str)
    }

    /// `id`, or `id[key]` for a keyed hit with its best key: a family line that showed only
    /// its id read as one setting for every tool, and a retry wrote both families (preview 7,
    /// strong E04).
    pub fn address(&self) -> String {
        match self.key() {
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
    /// Every setting that matched, the hits included: more than the hits when the search cut
    /// at [`MAX_HITS`], so the answer can say how many it left out (preview 6, E19).
    pub total: usize,
    /// The areas of the settings past the cut, first seen first, hidden ones left out.
    pub more_in: Vec<Area>,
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

/// Did a matched term come from anywhere but the id (its area counts, as a field of its
/// own)? `compact` listed six Advanced ids before the auto-compaction everyone means
/// (preview 6, E06), and two of them said it nowhere else.
fn beyond_the_id(row: &Row<'_>, matched_terms: &[String]) -> bool {
    matched_terms.is_empty()
        || fields(row)
            .iter()
            .skip(1)
            .any(|(text, _)| matched_terms.iter().any(|term| term_matches(term, text)))
}

/// Words that ask to see less, or shorter replies. A setting in [`HIDES_NOTHING`] is no way to
/// see less, so a query with one of these words never lists it (preview 6, strong E28: "quiet
/// mode tool output" turned the streaming switch off beside the output floor).
const ASKS_FOR_LESS: &[&str] = &[
    "quiet",
    "quieter",
    "quietly",
    "quietest",
    "less",
    "fewer",
    "hide",
    "hides",
    "hiding",
    "hidden",
    "silence",
    "silent",
    "silently",
    "mute",
    "muted",
    "verbose",
    "verbosity",
    "noise",
    "noisy",
    "terse",
    "short",
    "shorter",
    "brief",
    "briefer",
    "concise",
    "minimal",
    "suppress",
];

/// Settings that show no less at any value, each with the words that name it: a query that
/// asks to see less finds one only when it names it. Turning tool streaming off hides nothing,
/// and effort is how deep and fast the model thinks, never how much it says, so "shorter
/// replies" never finds it beside the reply-speed words it carries (preview 7, E27).
const HIDES_NOTHING: &[(&str, &[&str])] = &[
    (
        "advanced.tool_response_streaming",
        &["stream", "streaming", "streamed", "live"],
    ),
    (
        "this_chat.effort",
        &[
            "effort",
            "fast",
            "faster",
            "speed",
            "quick",
            "quicker",
            "think",
            "thinking",
            "deep",
            "deeper",
            "reasoning",
        ],
    ),
];

/// Words in a tool's name that say nothing about which tool it is: "ask before shell command
/// tool approval" listed `webdocuments__docx_tool` beside the shell (preview 7, strong E04).
const GENERIC_KEY_WORDS: &[&str] = &["tool", "tools"];

/// How well a query names one tool, best highest: the summed term strength, then how few of the
/// tool's words went unnamed ([`key_score`]).
type KeyScore = (u32, Reverse<usize>);

/// How well the `terms` the ranker matched on a keyed row name its tool `key`: for each term, 3
/// where it is one of the key's words and 2 where it starts one, summed, then how few of the
/// key's words went unmatched, so "shell" ranks `developer__shell` above `developer__shell_kill`.
/// `None` when only a generic word named it. A term inside a word or a plural never names a
/// tool, as before keys were ranked: "members" is not `memory__remember_memory`.
fn key_score(key: &str, terms: &[String]) -> Option<KeyScore> {
    let words = split_words(key);
    let mut strength = 0;
    let mut named = vec![false; words.len()];
    for term in terms
        .iter()
        .filter(|term| !GENERIC_KEY_WORDS.contains(&term.as_str()))
    {
        let mut best = 0;
        for (at, word) in words.iter().enumerate() {
            let here = if word == term {
                3
            } else if word.starts_with(term.as_str()) {
                2
            } else {
                0
            };
            if here > 0 {
                named[at] = true;
            }
            best = best.max(here);
        }
        strength += best;
    }
    (strength > 0).then(|| {
        (
            strength,
            Reverse(named.iter().filter(|named| !**named).count()),
        )
    })
}

/// A per-tool family that decides a tool only in one approval mode, and the family that decides
/// it in every gating mode. Smart approval tool permission is read only in Smart mode, after the
/// tool permission Manual and Smart both read, so its line says so and a search lists the tool
/// permission above it unless Smart mode is on (preview 7, strong E04 wrote both).
pub(crate) struct ModeOnly {
    pub id: &'static str,
    /// The `approvals.mode` value it is read in.
    pub mode: &'static str,
    /// The word that names it: a query that says it keeps the ranker's order.
    pub named_by: &'static str,
    /// What its line says.
    pub scope: &'static str,
    /// The family every gating mode reads, listed above it outside `mode`.
    pub below: &'static str,
}

/// See [`ModeOnly`].
pub(crate) const MODE_ONLY: &[ModeOnly] = &[ModeOnly {
    id: "approvals.smart_permission",
    mode: "smart_approve",
    named_by: "smart",
    scope: "only in Smart approval mode (approvals.mode smart_approve)",
    below: "approvals.tool_permission",
}];

/// Phrases that mean every tool at once, which only the approval mode sets: a query that
/// holds one lists [`EVERY_TOOL_SETTING`] first, above the per-tool families that share its
/// other words ("ask before tools" ranked Tool permission first; preview 6, E11 and E18).
/// The mode's own `words` carry each phrase, which a test holds.
pub(crate) const EVERY_TOOL: &[&str] = &["every tool", "all tools", "before tools", "run them"];

/// The setting [`EVERY_TOOL`] leads with.
pub(crate) const EVERY_TOOL_SETTING: &str = "approvals.mode";

/// Search the registry. `tool_names` are the calling chat's tools, which a keyed family's
/// keys come from.
pub fn search<'a>(registry: &'a Registry, query: &str, tool_names: &[String]) -> SearchResult<'a> {
    search_in(registry, query, tool_names, None, None)
}

/// [`search`] within one area, when `area` names one (`describe {area, query}` asks both), in
/// the approval mode `approval_mode` (`approvals.mode`'s value, `None` when unread), which
/// orders the [`MODE_ONLY`] families.
pub fn search_in<'a>(
    registry: &'a Registry,
    query: &str,
    tool_names: &[String],
    area: Option<Area>,
    approval_mode: Option<&str>,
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

    let said = split_words(query);
    if said
        .iter()
        .any(|word| ASKS_FOR_LESS.contains(&word.as_str()))
    {
        rows.retain(|row| {
            HIDES_NOTHING
                .iter()
                .find(|(id, _)| *id == row.entry.id)
                .is_none_or(|(_, names)| said.iter().any(|word| names.contains(&word.as_str())))
        });
    }

    let ranked = rank(query, NOISE, rows.iter(), fields);
    let terms = ranked.terms;
    let mut ranked = ranked.hits;
    // The ranker's order, with an Advanced setting matched only by its id below every other hit,
    // even one that holds the query as written ("response" is written in
    // `advanced.large_response_tokens`): "response" listed three Advanced tunables and nothing
    // else, and all three were changed for "faster replies" (preview 7, weak E27). Then two ties
    // broken (preview 6, E06): among hits that hold the query as written and match as many
    // terms, one whose label, words or help match ranks above one matched only by its id, then
    // a setting outside Advanced (the agent loop's tunables, the area of last resort) above one
    // in it. The sort is stable, so the ranker's score still orders what is left tied.
    ranked.sort_by_key(|hit| {
        let beyond = beyond_the_id(hit.entry, &hit.matched_terms);
        let advanced = hit.entry.entry.area == Area::Advanced;
        Reverse((
            beyond || !advanced,
            hit.written,
            hit.matched_terms.len(),
            beyond,
            !advanced,
        ))
    });
    let mut found = one_hit_per_family(ranked, &terms, query);
    lead_every_tool(&mut found, &said);
    lift(&mut found, names_this_chat(query));
    order_mode_only(&mut found, approval_mode, &said);
    let total = found.len();
    let mut more_in: Vec<Area> = Vec::new();
    for hit in found.iter().skip(MAX_HITS) {
        if !hit.entry.area.is_hidden() && !more_in.contains(&hit.entry.area) {
            more_in.push(hit.entry.area);
        }
    }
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
        total,
        more_in,
    }
}

/// A query's words as a name: lowercase, without the words that say it is about settings
/// ("Terminal settings" is `terminal`).
fn as_a_name(query: &str) -> String {
    split_words(query)
        .into_iter()
        .filter(|word| !NOISE.contains(&word.as_str()) && !matches!(word.as_str(), "the" | "my"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The area a query names and nothing else ("terminal", "Terminal settings", "this chat"),
/// which is answered as that area's listing rather than as eight of its settings (preview 6,
/// E19). A hidden area is never named.
pub fn area_named(registry: &Registry, query: &str) -> Option<Area> {
    let said = as_a_name(query);
    if said.is_empty() {
        return None;
    }
    registry
        .areas
        .iter()
        .filter(|info| !info.id.is_hidden())
        .find(|info| {
            split_words(info.id.as_str()).join(" ") == said
                || split_words(&info.label).join(" ") == said
        })
        .map(|info| info.id)
}

/// The settings outside `area` that the query names by their whole label, listed after the
/// area's own: "dictionary" is the Dictionary area and the capability called Dictionary.
pub fn same_name_elsewhere<'a>(registry: &'a Registry, area: Area, query: &str) -> Vec<&'a Entry> {
    let said = as_a_name(query);
    registry
        .settings
        .iter()
        .filter(|entry| entry.area != area && !entry.area.is_hidden())
        .filter(|entry| split_words(&entry.label).join(" ") == said)
        .collect()
}

/// List the approval mode first when the query holds a phrase of [`EVERY_TOOL`].
fn lead_every_tool(found: &mut Vec<Hit<'_>>, said: &[String]) {
    let said = said.join(" ");
    if !EVERY_TOOL.iter().any(|phrase| written_in(&said, phrase)) {
        return;
    }
    if let Some(at) = found
        .iter()
        .position(|hit| hit.entry.id == EVERY_TOOL_SETTING)
    {
        let mode = found.remove(at);
        found.insert(0, mode);
    }
}

/// One hit per setting, in the ranked rows' order. A keyed family is one hit, at its best row,
/// naming every tool a row of it matched, best first ([`key_score`]); a keyed row counts only
/// when a term the ranker matched names its tool by more than a generic word, and otherwise the
/// family row stands.
fn one_hit_per_family<'a>(
    ranked: Vec<CatalogSearchHit<'_, Row<'a>>>,
    terms: &[String],
    query: &str,
) -> Vec<Hit<'a>> {
    let mut found: Vec<Hit<'a>> = Vec::new();
    // The keys each family matched, with how well, sorted best first below.
    let mut scored: Vec<Vec<(String, KeyScore)>> = Vec::new();
    for hit in ranked {
        let row = hit.entry;
        let key = match &row.key {
            Some(key) => match key_score(key, &hit.matched_terms) {
                Some(score) => Some((key.clone(), score)),
                None => continue,
            },
            None => None,
        };
        if let Some(at) = found
            .iter()
            .position(|existing| existing.entry.id == row.entry.id)
        {
            if let Some((key, score)) = key {
                if !scored[at].iter().any(|(seen, _)| *seen == key) {
                    scored[at].push((key, score));
                }
            }
            continue;
        }
        found.push(Hit {
            entry: row.entry,
            keys: Vec::new(),
            value: named_value(row.entry, terms, query),
        });
        scored.push(key.into_iter().collect());
    }
    for (hit, mut keys) in found.iter_mut().zip(scored) {
        // Stable: equal scores keep the ranker's order, which is the chat's tool order.
        keys.sort_by_key(|(_, score)| Reverse(*score));
        hit.keys = keys.into_iter().map(|(key, _)| key).collect();
    }
    found
}

/// Outside its mode, list a [`MODE_ONLY`] family just below the family every gating mode reads,
/// when the ranker put it above. In its mode, or when the query names it ("smart permissions"),
/// the ranker's order stands.
fn order_mode_only(found: &mut Vec<Hit<'_>>, approval_mode: Option<&str>, said: &[String]) {
    for family in MODE_ONLY {
        if approval_mode == Some(family.mode) || said.iter().any(|word| word == family.named_by) {
            continue;
        }
        let at = |found: &[Hit<'_>], id: &str| found.iter().position(|hit| hit.entry.id == id);
        if let (Some(only), Some(every)) = (at(found, family.id), at(found, family.below)) {
            if only < every {
                let lifted = found.remove(every);
                found.insert(only, lifted);
            }
        }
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

/// This chat's own settings and the default every chat starts from (preview 5, E06). A test
/// holds the list to the registry, with the `this_chat` entries that have no default of their
/// own, so a new `this_chat` entry is a decision.
pub(crate) const CHAT_DEFAULTS: &[(&str, &str)] = &[
    ("this_chat.auto_compaction", "contexts.auto_compaction"),
    ("this_chat.usage_limit", "usage.chat_default_limit"),
];

/// The scope tiebreak (preview 5, E06): where a search finds both this chat's own value and the
/// default every chat starts from, the default ranks first unless the query names this chat,
/// and this chat's value ranks first when it does. "Compact chats automatically when they are
/// 70% full" wrote this chat's auto-compaction. The one that ranked lower moves just above the
/// other; nothing is removed.
fn lift(found: &mut Vec<Hit<'_>>, names_this_chat: bool) {
    let at = |found: &[Hit<'_>], id: &str| {
        found
            .iter()
            .position(|hit| hit.keys.is_empty() && hit.entry.id == id)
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
