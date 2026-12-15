//! The usage report's "By chat" grouping ([`UsageGroup::Chat`]).
//!
//! It reads the same relation as every other grouping (`BILLABLE_USAGE`,
//! through `billable_usage_grain_sql_keyed`) with the chat as one more key, and
//! prices and sums each chat's grain rows with the same `BucketAcc`, so the
//! rows of "By chat" add up to exactly what "By day" or "By model" add up to.
//!
//! Three rules shape the rows:
//!
//! - **A subagent is counted in the chat that started it.** Its own row is a
//!   working chat a person never opened; its parent is where the spend was
//!   asked for. The parent's row says how many subagents and what they cost. A
//!   subagent whose parent chat is gone stays a row of its own.
//! - **Deleted chats share one row.** A delete folds a chat's spend into
//!   `deleted_chat_usage`, which keeps no trace of the chat (F10), so there is
//!   no name or id to show, only that the money was spent.
//! - **A chat the caller may not be shown is summed into one unnamed row**
//!   (`withhold`), so a total never drops what was spent, and no name, id or
//!   count reaches a caller the chat listing would refuse it to.
//!
//! [`UsageGroup::Chat`]: super::UsageGroup::Chat

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{
    billable_usage_grain_sql_keyed, resolve_grain_pricing, BucketAcc, ResolvedPricing,
    SessionManager, SessionStorage, UsageGrainRow, UsageReportRow,
};
use crate::privacy::SessionClassification;

/// What one "By chat" row stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UsageChatKind {
    /// A chat a person had, with its subagents.
    Chat,
    /// A scheduled run, with its subagents.
    Scheduled,
    /// A subagent whose parent chat no longer exists.
    Subagent,
    /// Every chat deleted since: their spend stays, their names do not.
    Deleted,
    /// Chats this caller may not be shown, summed with no name.
    Withheld,
}

/// The chat a [`UsageGroup::Chat`](super::UsageGroup::Chat) row belongs to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageReportChat {
    pub kind: UsageChatKind,
    /// The chat's id, to open it. `None` for the deleted and withheld rows.
    pub session_id: Option<String>,
    /// The chat's name, or `None` when it has none yet (and always for the
    /// deleted and withheld rows).
    pub name: Option<String>,
    /// Subagents whose usage is counted in this row.
    #[serde(default)]
    pub subagents: i64,
    /// The subagents' billed tokens, already inside the row's own totals.
    /// `None` when one of their requests reported no billed total.
    #[serde(default)]
    pub subagent_total_tokens: Option<i64>,
    /// The subagents' priced dollars, already inside the row's own cost.
    /// `None` when nothing of theirs is priced (or there are none).
    #[serde(default)]
    pub subagent_cost: Option<f64>,
}

/// One grain row of the chat grouping: the shared grain plus the chat it came
/// from (`None` for a deleted chat's row).
#[derive(sqlx::FromRow)]
struct ChatGrainRow {
    chat_id: Option<String>,
    #[sqlx(flatten)]
    grain: UsageGrainRow,
}

/// What the report needs to know about one chat that has usage in the range.
#[derive(sqlx::FromRow)]
struct ChatFacts {
    id: String,
    session_type: String,
    name: Option<String>,
    privacy_tier: String,
    parent_id: Option<String>,
    parent_type: Option<String>,
    parent_name: Option<String>,
    parent_tier: Option<String>,
}

/// The row a chat's usage is counted in, before it is priced.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Owner {
    Chat { id: String },
    Deleted,
    Withheld,
}

struct ChatAcc {
    kind: UsageChatKind,
    name: Option<String>,
    total: BucketAcc,
    subagent: BucketAcc,
    subagent_ids: HashSet<String>,
}

impl ChatAcc {
    fn new(kind: UsageChatKind, name: Option<String>) -> Self {
        Self {
            kind,
            name,
            total: BucketAcc::default(),
            subagent: BucketAcc::default(),
            subagent_ids: HashSet::new(),
        }
    }

    fn into_row(self, session_id: Option<String>) -> UsageReportRow {
        let subagents = self.subagent_ids.len() as i64;
        let (subagent_total_tokens, subagent_cost) = if subagents > 0 {
            (self.subagent.total_tokens, self.subagent.cost())
        } else {
            (None, None)
        };
        let mut row = self.total.into_row();
        row.chat = Some(UsageReportChat {
            kind: self.kind,
            session_id,
            name: self.name,
            subagents,
            subagent_total_tokens,
            subagent_cost,
        });
        row
    }
}

fn kind_of(session_type: &str) -> UsageChatKind {
    match session_type {
        "scheduled" => UsageChatKind::Scheduled,
        "sub_agent" => UsageChatKind::Subagent,
        _ => UsageChatKind::Chat,
    }
}

/// Roll chat grain rows up into one row per chat. Pure so the grouping, the
/// subagent roll-up and the withholding are tested without a database.
///
/// `withhold(id, tier)` is asked once per chat a row would name (the parent,
/// for a subagent) and `true` moves that chat's usage into the withheld row.
fn rollup_by_chat(
    grain: Vec<ChatGrainRow>,
    facts: &HashMap<String, ChatFacts>,
    resolved: &ResolvedPricing,
    withhold: &dyn Fn(&str, SessionClassification) -> bool,
) -> Vec<UsageReportRow> {
    let mut chats: BTreeMap<Owner, ChatAcc> = BTreeMap::new();
    let mut withheld_cache: HashMap<String, bool> = HashMap::new();
    let mut is_withheld = |id: &str, tier: &str| -> bool {
        *withheld_cache
            .entry(id.to_string())
            .or_insert_with(|| withhold(id, SessionClassification::from_stored(tier)))
    };

    for ChatGrainRow { chat_id, grain } in grain {
        // Which row this grain row belongs to, and whether it is a subagent's.
        let (owner, kind, name, via_subagent) =
            match chat_id.as_deref().and_then(|id| facts.get(id)) {
                // A deleted chat's row, or a live row whose chat was deleted
                // between the two reads: its spend is real, its name is gone.
                None => (Owner::Deleted, UsageChatKind::Deleted, None, None),
                Some(facts) => match (&facts.parent_id, &facts.parent_tier) {
                    (Some(parent), Some(parent_tier)) => {
                        // A subagent can be more private than its parent, so both
                        // are asked: its spend is shown under the parent's name
                        // only when the caller could be shown each of them.
                        if is_withheld(&facts.id, &facts.privacy_tier)
                            || is_withheld(parent, parent_tier)
                        {
                            (Owner::Withheld, UsageChatKind::Withheld, None, None)
                        } else {
                            (
                                Owner::Chat { id: parent.clone() },
                                kind_of(facts.parent_type.as_deref().unwrap_or("user")),
                                facts.parent_name.clone(),
                                Some(facts.id.clone()),
                            )
                        }
                    }
                    _ => {
                        if is_withheld(&facts.id, &facts.privacy_tier) {
                            (Owner::Withheld, UsageChatKind::Withheld, None, None)
                        } else {
                            (
                                Owner::Chat {
                                    id: facts.id.clone(),
                                },
                                kind_of(&facts.session_type),
                                facts.name.clone(),
                                None,
                            )
                        }
                    }
                },
            };
        let acc = chats
            .entry(owner)
            .or_insert_with(|| ChatAcc::new(kind, name));
        acc.total.add(&grain, resolved);
        if let Some(child) = via_subagent {
            acc.subagent.add(&grain, resolved);
            acc.subagent_ids.insert(child);
        }
    }

    let mut rows: Vec<UsageReportRow> = chats
        .into_iter()
        .map(|(owner, acc)| {
            let session_id = match owner {
                Owner::Chat { id } => Some(id),
                Owner::Deleted | Owner::Withheld => None,
            };
            acc.into_row(session_id)
        })
        .collect();
    // Costliest first; an unpriced row after every priced one, heaviest first.
    rows.sort_by(|a, b| {
        b.cost
            .unwrap_or(-1.0)
            .total_cmp(&a.cost.unwrap_or(-1.0))
            .then(b.total_tokens.cmp(&a.total_tokens))
            .then((b.input_tokens + b.output_tokens).cmp(&(a.input_tokens + a.output_tokens)))
    });
    rows
}

impl SessionStorage {
    /// The [`UsageGroup::Chat`](super::UsageGroup::Chat) report over the
    /// inclusive `[from, to]` unix-second window. See the module documentation.
    pub(super) async fn get_chat_usage_report(
        &self,
        from: i64,
        to: i64,
        withhold: &(dyn Fn(&str, SessionClassification) -> bool + Send + Sync),
    ) -> Result<Vec<UsageReportRow>> {
        let pool = self.pool().await?;
        let grain = sqlx::query_as::<_, ChatGrainRow>(&billable_usage_grain_sql_keyed(
            "''",
            Some("u.session_id"),
            "u.ts >= ?1 AND u.ts <= ?2",
        ))
        .bind(from)
        .bind(to)
        .fetch_all(pool)
        .await?;

        let ids: Vec<&str> = grain
            .iter()
            .filter_map(|row| row.chat_id.as_deref())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let facts: HashMap<String, ChatFacts> = if ids.is_empty() {
            HashMap::new()
        } else {
            sqlx::query_as::<_, ChatFacts>(
                "SELECT s.id AS id,
                        s.session_type AS session_type,
                        COALESCE(NULLIF(s.name, ''), NULLIF(s.description, '')) AS name,
                        s.privacy_tier AS privacy_tier,
                        p.id AS parent_id,
                        p.session_type AS parent_type,
                        COALESCE(NULLIF(p.name, ''), NULLIF(p.description, '')) AS parent_name,
                        p.privacy_tier AS parent_tier
                   FROM sessions s
                   LEFT JOIN sessions p
                     ON s.session_type = 'sub_agent' AND p.id = s.parent_session_id
                  WHERE s.id IN (SELECT value FROM json_each(?1))",
            )
            .bind(serde_json::to_string(&ids)?)
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(|facts| (facts.id.clone(), facts))
            .collect()
        };

        let grain_rows: Vec<UsageGrainRow> = grain.iter().map(|row| row.grain.clone()).collect();
        let pricing = resolve_grain_pricing(&grain_rows).await;
        Ok(rollup_by_chat(grain, &facts, &pricing, withhold))
    }
}

impl SessionManager {
    /// The usage report by chat over `[from, to]` (inclusive, unix seconds),
    /// with every chat for which `withhold(id, tier)` answers `true` summed
    /// into one unnamed row. [`Self::get_usage_report`] with
    /// [`UsageGroup::Chat`](super::UsageGroup::Chat) withholds nothing.
    pub async fn get_usage_report_by_chat(
        &self,
        from: i64,
        to: i64,
        withhold: &(dyn Fn(&str, SessionClassification) -> bool + Send + Sync),
    ) -> Result<Vec<UsageReportRow>> {
        self.storage.get_chat_usage_report(from, to, withhold).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grain(model: &str, provider: &str, tokens: i64, turns: i64) -> UsageGrainRow {
        UsageGrainRow {
            day: String::new(),
            model_id: Some(model.to_string()),
            provider: Some(provider.to_string()),
            input_tokens: tokens,
            output_tokens: 0,
            total_tokens: Some(tokens),
            cache_read_tokens: Some(0),
            cache_creation_tokens: Some(0),
            turns,
            input_complete: 1,
            output_complete: 1,
            cache_read_complete: 1,
            cache_creation_complete: 1,
            prompt_band: 0,
            side_requests: 0,
        }
    }

    fn facts(id: &str, kind: &str, name: Option<&str>, tier: &str) -> ChatFacts {
        ChatFacts {
            id: id.to_string(),
            session_type: kind.to_string(),
            name: name.map(str::to_string),
            privacy_tier: tier.to_string(),
            parent_id: None,
            parent_type: None,
            parent_name: None,
            parent_tier: None,
        }
    }

    fn child_of(id: &str, parent: &ChatFacts) -> ChatFacts {
        ChatFacts {
            parent_id: Some(parent.id.clone()),
            parent_type: Some(parent.session_type.clone()),
            parent_name: parent.name.clone(),
            parent_tier: Some(parent.privacy_tier.clone()),
            ..facts(id, "sub_agent", Some("worker"), &parent.privacy_tier)
        }
    }

    fn row(chat: Option<&str>, tokens: i64) -> ChatGrainRow {
        ChatGrainRow {
            chat_id: chat.map(str::to_string),
            grain: grain("unpriced-model", "nobody", tokens, 1),
        }
    }

    fn table(list: Vec<ChatFacts>) -> HashMap<String, ChatFacts> {
        list.into_iter().map(|f| (f.id.clone(), f)).collect()
    }

    #[test]
    fn a_subagent_is_counted_in_its_parent_chat() {
        let parent = facts("a", "user", Some("Plan"), "public");
        let child = child_of("a-child", &parent);
        let facts = table(vec![parent, child]);
        let rows = rollup_by_chat(
            vec![row(Some("a"), 100), row(Some("a-child"), 40)],
            &facts,
            &ResolvedPricing::new(),
            &|_, _| false,
        );
        assert_eq!(rows.len(), 1);
        let chat = rows[0].chat.as_ref().unwrap();
        assert_eq!(chat.session_id.as_deref(), Some("a"));
        assert_eq!(chat.name.as_deref(), Some("Plan"));
        assert_eq!(chat.subagents, 1);
        assert_eq!(chat.subagent_total_tokens, Some(40));
        assert_eq!(rows[0].total_tokens, Some(140));
        assert_eq!(rows[0].turns, 2);
    }

    #[test]
    fn deleted_chats_share_one_unnamed_row() {
        let rows = rollup_by_chat(
            vec![row(None, 10), row(None, 5), row(Some("gone"), 7)],
            &HashMap::new(),
            &ResolvedPricing::new(),
            &|_, _| false,
        );
        assert_eq!(rows.len(), 1);
        let chat = rows[0].chat.as_ref().unwrap();
        assert_eq!(chat.kind, UsageChatKind::Deleted);
        assert_eq!(chat.session_id, None);
        assert_eq!(rows[0].total_tokens, Some(22));
    }

    #[test]
    fn a_withheld_chat_keeps_its_spend_and_loses_its_name() {
        let open = facts("open", "user", Some("Open"), "public");
        let private = facts("secret", "user", Some("Secret title"), "private");
        let child = child_of("secret-child", &private);
        let facts = table(vec![open, private, child]);
        let rows = rollup_by_chat(
            vec![
                row(Some("open"), 10),
                row(Some("secret"), 20),
                row(Some("secret-child"), 30),
            ],
            &facts,
            &ResolvedPricing::new(),
            &|_, tier| tier == SessionClassification::Private,
        );
        let total: i64 = rows.iter().map(|r| r.total_tokens.unwrap()).sum();
        assert_eq!(total, 60, "nothing spent is dropped");
        let withheld = rows
            .iter()
            .find(|r| r.chat.as_ref().unwrap().kind == UsageChatKind::Withheld)
            .unwrap();
        assert_eq!(withheld.total_tokens, Some(50));
        let chat = withheld.chat.as_ref().unwrap();
        assert_eq!(chat.session_id, None);
        assert_eq!(chat.name, None);
        assert_eq!(chat.subagents, 0, "no count of what was withheld");
        let text = serde_json::to_string(&rows).unwrap();
        assert!(!text.contains("secret"), "{text}");
        assert!(!text.contains("Secret title"), "{text}");
    }

    mod store {
        use super::super::super::{SessionManager, SessionType, UsageGroup, UsageLedgerEntry};
        use super::super::UsageChatKind;
        use crate::privacy::SessionClassification;
        use chrono::{Local, NaiveDate, TimeZone};
        use tempfile::TempDir;

        const SOL: &str = "gpt-5.6-sol-2026-07-09";

        fn turn(
            session_id: &str,
            key: &str,
            model: &str,
            provider: &str,
            tokens: i32,
        ) -> UsageLedgerEntry {
            UsageLedgerEntry {
                event_key: key.to_string(),
                session_id: session_id.to_string(),
                schedule_id: None,
                current_total_tokens: Some(tokens),
                current_input_tokens: Some(tokens),
                current_output_tokens: Some(0),
                billed_total_tokens: Some(i64::from(tokens)),
                input_tokens: Some(tokens),
                output_tokens: Some(0),
                model_id: Some(model.to_string()),
                provider: Some(provider.to_string()),
                cache_read_tokens: Some(0),
                cache_creation_tokens: Some(0),
            }
        }

        async fn chat(
            sm: &SessionManager,
            temp: &TempDir,
            name: &str,
            kind: SessionType,
        ) -> String {
            sm.create_session(temp.path().to_path_buf(), name.into(), kind)
                .await
                .unwrap()
                .id
        }

        async fn set_ts(sm: &SessionManager, key: &str, ts: i64) {
            let pool = sm.storage().pool().await.unwrap();
            sqlx::query("UPDATE token_events SET ts = ?1 WHERE event_key = ?2")
                .bind(ts)
                .bind(key)
                .execute(pool)
                .await
                .unwrap();
        }

        fn local(y: i32, m: u32, d: u32, h: u32, min: u32, sec: u32) -> i64 {
            let naive = NaiveDate::from_ymd_opt(y, m, d)
                .unwrap()
                .and_hms_opt(h, min, sec)
                .unwrap();
            Local
                .from_local_datetime(&naive)
                .earliest()
                .unwrap()
                .timestamp()
        }

        fn close(a: f64, b: f64) -> bool {
            (a - b).abs() < 1e-9
        }

        /// The report's promise: however it is split, the rows add up to the
        /// same tokens, turns, decision requests and dollars, deleted chats and
        /// subagents included.
        #[tokio::test]
        async fn every_grouping_adds_up_to_the_same_total() {
            let temp = TempDir::new().unwrap();
            let sm = SessionManager::new(temp.path().to_path_buf());
            let plan = chat(&sm, &temp, "Plan a study", SessionType::User).await;
            let worker = chat(&sm, &temp, "worker", SessionType::SubAgent).await;
            sm.update(&worker)
                .parent_session_id(Some(plan.clone()))
                .apply()
                .await
                .unwrap();
            let nightly = chat(&sm, &temp, "Nightly digest", SessionType::Scheduled).await;
            let gone = chat(&sm, &temp, "Deleted later", SessionType::User).await;
            for entry in [
                turn(&plan, "p1", SOL, "versa_azure", 1_000),
                turn(&plan, "p2", "mystery-model", "nobody", 300),
                turn(&worker, "w1", SOL, "versa_azure", 400),
                turn(&nightly, "n1", SOL, "versa_azure", 250),
                turn(&gone, "g1", SOL, "versa_azure", 600),
            ] {
                assert!(sm.apply_usage_event(entry).await.unwrap());
            }
            sm.delete_session(&gone).await.unwrap();

            let mut totals = Vec::new();
            for group in [
                UsageGroup::Day,
                UsageGroup::Month,
                UsageGroup::Model,
                UsageGroup::Provider,
                UsageGroup::DayModel,
                UsageGroup::Chat,
            ] {
                let rows = sm.get_usage_report(0, i64::MAX, group).await.unwrap();
                let tokens: i64 = rows.iter().map(|r| r.total_tokens.unwrap()).sum();
                let turns: i64 = rows.iter().map(|r| r.turns).sum();
                let cost: f64 = rows.iter().filter_map(|r| r.cost).sum();
                let unpriced = rows.iter().any(|r| r.has_unpriced);
                totals.push((group, tokens, turns, cost, unpriced));
            }
            let (_, tokens, turns, cost, unpriced) = totals[0];
            assert_eq!((tokens, turns), (2_550, 5));
            assert!(cost > 0.0);
            assert!(unpriced, "the unknown model is named, never dropped");
            for (group, t, n, c, u) in &totals {
                assert_eq!((*t, *n, *u), (tokens, turns, unpriced), "{group:?}");
                assert!(close(*c, cost), "{group:?}: {c} != {cost}");
            }

            let by_chat = sm
                .get_usage_report(0, i64::MAX, UsageGroup::Chat)
                .await
                .unwrap();
            assert_eq!(by_chat.len(), 3, "{by_chat:?}");
            let plan_row = by_chat
                .iter()
                .find(|r| r.chat.as_ref().unwrap().session_id.as_deref() == Some(plan.as_str()))
                .unwrap();
            let plan_chat = plan_row.chat.as_ref().unwrap();
            assert_eq!(plan_chat.kind, UsageChatKind::Chat);
            assert_eq!(plan_chat.name.as_deref(), Some("Plan a study"));
            assert_eq!(plan_chat.subagents, 1);
            assert_eq!(plan_chat.subagent_total_tokens, Some(400));
            assert_eq!(plan_row.total_tokens, Some(1_700));
            assert!(plan_row.has_unpriced);
            let kinds: Vec<UsageChatKind> = by_chat
                .iter()
                .map(|r| r.chat.as_ref().unwrap().kind)
                .collect();
            assert!(kinds.contains(&UsageChatKind::Scheduled));
            assert!(kinds.contains(&UsageChatKind::Deleted));
            assert!(
                by_chat
                    .iter()
                    .all(|r| r.date.is_none() && r.model_id.is_none()),
                "{by_chat:?}"
            );
        }

        /// A month is the LOCAL calendar month, and a window that starts at
        /// local midnight on the 1st holds a chat deleted since (its spend is
        /// dated at its day's local midnight).
        #[tokio::test]
        async fn months_and_days_follow_the_local_calendar() {
            let temp = TempDir::new().unwrap();
            let sm = SessionManager::new(temp.path().to_path_buf());
            let kept = chat(&sm, &temp, "Kept", SessionType::User).await;
            let gone = chat(&sm, &temp, "Gone", SessionType::User).await;
            for entry in [
                turn(&kept, "late-nov", SOL, "versa_azure", 10),
                turn(&kept, "early-dec", SOL, "versa_azure", 20),
                turn(&gone, "gone-dec", SOL, "versa_azure", 40),
            ] {
                assert!(sm.apply_usage_event(entry).await.unwrap());
            }
            set_ts(&sm, "late-nov", local(2026, 11, 30, 23, 59, 59)).await;
            set_ts(&sm, "early-dec", local(2026, 12, 1, 0, 0, 0)).await;
            set_ts(&sm, "gone-dec", local(2026, 12, 1, 0, 0, 30)).await;
            sm.delete_session(&gone).await.unwrap();

            let months = sm
                .get_usage_report(0, i64::MAX, UsageGroup::Month)
                .await
                .unwrap();
            let by_month: Vec<(String, i64)> = months
                .iter()
                .map(|r| (r.date.clone().unwrap(), r.total_tokens.unwrap()))
                .collect();
            assert_eq!(
                by_month,
                vec![("2026-11".to_string(), 10), ("2026-12".to_string(), 60)]
            );

            let december = local(2026, 12, 1, 0, 0, 0);
            let end = local(2026, 12, 31, 23, 59, 59);
            for group in [UsageGroup::Day, UsageGroup::Chat, UsageGroup::Provider] {
                let rows = sm.get_usage_report(december, end, group).await.unwrap();
                let tokens: i64 = rows.iter().map(|r| r.total_tokens.unwrap()).sum();
                assert_eq!(tokens, 60, "{group:?}: {rows:?}");
            }
            let days = sm
                .get_usage_report(december, end, UsageGroup::Day)
                .await
                .unwrap();
            assert_eq!(days.len(), 1);
            assert_eq!(days[0].date.as_deref(), Some("2026-12-01"));
        }

        /// What the route asks for: a chat the caller may not be shown keeps
        /// its spend in the total and loses its name and id.
        #[tokio::test]
        async fn a_withheld_chat_is_summed_without_its_name() {
            let temp = TempDir::new().unwrap();
            let sm = SessionManager::new(temp.path().to_path_buf());
            let open = chat(&sm, &temp, "Open notes", SessionType::User).await;
            let private = chat(&sm, &temp, "Patient cohort", SessionType::User).await;
            let pool = sm.storage().pool().await.unwrap();
            sqlx::query("UPDATE sessions SET privacy_tier = 'private' WHERE id = ?1")
                .bind(&private)
                .execute(pool)
                .await
                .unwrap();
            for entry in [
                turn(&open, "o1", SOL, "versa_azure", 10),
                turn(&private, "s1", SOL, "versa_azure", 90),
            ] {
                assert!(sm.apply_usage_event(entry).await.unwrap());
            }
            let rows = sm
                .get_usage_report_by_chat(0, i64::MAX, &|_, tier| {
                    tier == SessionClassification::Private
                })
                .await
                .unwrap();
            let tokens: i64 = rows.iter().map(|r| r.total_tokens.unwrap()).sum();
            assert_eq!(tokens, 100);
            let text = serde_json::to_string(&rows).unwrap();
            assert!(!text.contains("Patient cohort"), "{text}");
            assert!(!text.contains(&private), "{text}");
            assert!(text.contains("Open notes"), "{text}");
        }
    }

    #[test]
    fn a_private_subagent_of_a_public_chat_is_withheld_on_its_own() {
        let parent = facts("open", "user", Some("Open"), "public");
        let child = ChatFacts {
            privacy_tier: "private".to_string(),
            ..child_of("open-child", &parent)
        };
        let facts = table(vec![parent, child]);
        let rows = rollup_by_chat(
            vec![row(Some("open"), 10), row(Some("open-child"), 5)],
            &facts,
            &ResolvedPricing::new(),
            &|_, tier| tier == SessionClassification::Private,
        );
        assert_eq!(rows.len(), 2, "{rows:?}");
        let open = rows
            .iter()
            .find(|r| r.chat.as_ref().unwrap().session_id.as_deref() == Some("open"))
            .unwrap();
        assert_eq!(open.total_tokens, Some(10));
        assert_eq!(open.chat.as_ref().unwrap().subagents, 0);
    }

    #[test]
    fn an_orphaned_subagent_is_its_own_row() {
        let orphan = facts("orphan", "sub_agent", Some("Worker"), "public");
        let rows = rollup_by_chat(
            vec![row(Some("orphan"), 9)],
            &table(vec![orphan]),
            &ResolvedPricing::new(),
            &|_, _| false,
        );
        let chat = rows[0].chat.as_ref().unwrap();
        assert_eq!(chat.kind, UsageChatKind::Subagent);
        assert_eq!(chat.session_id.as_deref(), Some("orphan"));
        assert_eq!(chat.subagents, 0);
    }
}
