//! Plans waiting for an answer.
//!
//! An ambiguous import is a real pending-user-input state, not a guess made
//! quietly on the user's behalf (#115). That means the question and the answer
//! are two round trips, and the plan has to survive between them.
//!
//! ⚠ **Re-fetching the source on the answer would be a different archive.** A
//! branch moves; a preview that said "20 skills, entry point `hyperframes`" and
//! an install that wrote something else would make the preview a decoration.
//! So the resolved bytes are held here, keyed by an opaque id, and the answer
//! installs *that* plan.
//!
//! ⚠ **The id is random, never a clock reading.** It used to be the wall
//! clock's nanoseconds, which macOS reports to the microsecond: two previews in
//! one tick got the same id, the second insert silently replaced the first
//! plan, and answering the first preview installed the second one's archive.
//! A v4 UUID cannot be predicted from outside, and `PendingStore::park` still
//! refuses an id a held plan already has.
//!
//! The store is bounded in both directions — a short time-to-live and a cap on
//! how many plans are held — because an archive is up to 256 MiB and a user who
//! previews and walks away must not pin that until the daemon exits.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use uuid::Uuid;

use super::ImportPlan;

/// How long an unanswered plan is kept.
const TTL: Duration = Duration::from_secs(15 * 60);

/// How many unanswered plans are kept. The oldest is dropped past this.
const MAX_PENDING: usize = 8;

struct Pending {
    /// Which park this was, counted per store: what "oldest" means when the
    /// cap drops one. `created` alone can tie on a coarse clock, and a tie let
    /// the cap drop a newer plan before an older one.
    parked: u64,
    created: Instant,
    plan: ImportPlan,
}

#[derive(Default)]
struct Held {
    plans: HashMap<String, Pending>,
    parks: u64,
}

/// Parked plans, bounded by [`TTL`] and [`MAX_PENDING`].
///
/// The daemon holds one for the whole process (behind [`park`] and [`take`]).
/// A test holds its own, because the process-wide one is shared by every test
/// in a binary: a test that fills it to the cap evicts a plan another test
/// parked a moment earlier.
#[derive(Default)]
struct PendingStore {
    held: Mutex<Held>,
}

impl PendingStore {
    fn park(&self, plan: ImportPlan) -> String {
        let mut held = self.lock();
        held.plans
            .retain(|_, pending| pending.created.elapsed() < TTL);
        while held.plans.len() >= MAX_PENDING {
            let Some(oldest) = held
                .plans
                .iter()
                .min_by_key(|(_, pending)| pending.parked)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            held.plans.remove(&oldest);
        }
        // Never replace a held plan: an answer to it would install this one.
        let id = loop {
            let id = new_id();
            if !held.plans.contains_key(&id) {
                break id;
            }
        };
        held.parks += 1;
        let parked = held.parks;
        held.plans.insert(
            id.clone(),
            Pending {
                parked,
                created: Instant::now(),
                plan,
            },
        );
        id
    }

    fn take(&self, id: &str) -> Option<ImportPlan> {
        let mut held = self.lock();
        held.plans
            .retain(|_, pending| pending.created.elapsed() < TTL);
        held.plans.remove(id).map(|pending| pending.plan)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.lock().plans.len()
    }

    fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn store() -> &'static PendingStore {
    static STORE: OnceLock<PendingStore> = OnceLock::new();
    STORE.get_or_init(PendingStore::default)
}

fn new_id() -> String {
    format!("plan-{}", Uuid::new_v4().simple())
}

/// Park a plan and return the id that answers it.
pub fn park(plan: ImportPlan) -> String {
    store().park(plan)
}

/// Take a parked plan. `None` if it never existed or has expired — which the
/// caller must report as "ask again", never as "install the default".
pub fn take(id: &str) -> Option<ImportPlan> {
    store().take(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::skill_package::{Evidence, ImportKind, SourceProvenance};
    use std::collections::HashSet;

    fn a_plan(id: &str) -> ImportPlan {
        ImportPlan {
            origin: None,
            baam: None,
            kind: ImportKind::Bundle,
            id: id.to_string(),
            display_name: id.to_string(),
            version: None,
            entry_point: None,
            groups: Default::default(),
            components: Vec::new(),
            evidence: Evidence::StructuralInference,
            ambiguity: None,
            source: SourceProvenance::default(),
            shadows: Vec::new(),
            files: Vec::new(),
        }
    }

    // Each test below holds a store of its own. They used the process-wide
    // one, so the cap test's eleven parks could evict the plan another test
    // had parked and not yet taken, when the two ran on parallel threads.

    #[test]
    fn a_parked_plan_comes_back_once_and_only_once() {
        let store = PendingStore::default();
        let id = store.park(a_plan("first"));
        assert_eq!(
            store.take(&id).map(|plan| plan.id).as_deref(),
            Some("first")
        );
        assert!(store.take(&id).is_none(), "an answered plan is consumed");
    }

    #[test]
    fn an_unknown_id_is_absent_rather_than_a_default() {
        let store = PendingStore::default();
        let held = store.park(a_plan("held"));
        assert!(store.take("plan-does-not-exist").is_none());
        assert_eq!(store.len(), 1, "a miss consumes nothing");
        assert!(store.take(&held).is_some());
    }

    #[test]
    fn the_store_is_bounded_so_a_forgotten_preview_cannot_pin_an_archive() {
        let store = PendingStore::default();
        let ids: Vec<String> = (0..MAX_PENDING + 3)
            .map(|i| store.park(a_plan(&format!("p{i}"))))
            .collect();
        assert_eq!(store.len(), MAX_PENDING);
        // The oldest were dropped; the most recent survive, each as its own plan.
        for id in &ids[..3] {
            assert!(store.take(id).is_none(), "{id} outlived the cap");
        }
        for (i, id) in ids.iter().enumerate().skip(3) {
            assert_eq!(store.take(id).map(|plan| plan.id), Some(format!("p{i}")));
        }
    }

    #[test]
    fn plans_parked_back_to_back_never_share_an_id() {
        // Catches a clock-derived id: parks in one tick of the clock got one id,
        // and each later insert replaced the plan the earlier preview named.
        let store = PendingStore::default();
        let first: Vec<String> = (0..MAX_PENDING)
            .map(|i| store.park(a_plan(&format!("p{i}"))))
            .collect();
        assert_eq!(
            first.iter().collect::<HashSet<_>>().len(),
            MAX_PENDING,
            "{first:?}"
        );
        assert_eq!(store.len(), MAX_PENDING, "every plan up to the cap is held");
        for (i, id) in first.iter().enumerate() {
            assert!(id.starts_with("plan-"), "{id}");
            assert_eq!(store.take(id).map(|plan| plan.id), Some(format!("p{i}")));
        }

        // Ten times the count at which a clock id collided in 24 of 30 runs
        // on macOS, so such an id fails here in practically every run.
        const MANY: usize = 20_000;
        let many: Vec<String> = (0..MANY)
            .map(|i| store.park(a_plan(&format!("q{i}"))))
            .collect();
        assert_eq!(many.iter().collect::<HashSet<_>>().len(), MANY);
        assert_eq!(store.len(), MAX_PENDING);
        for (i, id) in many.iter().enumerate().skip(MANY - MAX_PENDING) {
            assert_eq!(store.take(id).map(|plan| plan.id), Some(format!("q{i}")));
        }
    }

    #[test]
    fn the_public_functions_share_one_process_wide_store() {
        // Alone in a process, so no test parking on a parallel thread can evict
        // this plan between `park` and `take`.
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let id = park(a_plan("daemon"));
        assert_eq!(store().len(), 1);
        assert_eq!(take(&id).map(|plan| plan.id).as_deref(), Some("daemon"));
        assert!(take(&id).is_none(), "an answered plan is consumed");
        assert_eq!(store().len(), 0);
    }
}
