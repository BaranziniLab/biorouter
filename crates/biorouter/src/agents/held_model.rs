//! A turn's model stays in the agent's slot until the turn ends.
//!
//! An agent has one slot for its model, and much of a turn reads it: the loop, a compaction, a
//! tool call that asks what it may reach, a helper that is started. A turn that was judged on one
//! model must not go on with another because somebody chose one in the meantime. While a turn
//! holds the slot, a bind from elsewhere is written to the chat's row and waits here; the slot
//! takes it when the turn has ended.
//!
//! Two kinds of turn hold the slot: one that was started on a model of its own
//! ([`crate::privacy::next_turn::on_model`]), whose model leaves again with it, and any turn of an
//! application's chat, whose page and profiles were judged by the model it started on.

use std::sync::{Arc, Mutex};

use super::types::SharedProvider;
use crate::providers::base::Provider;

type Slot = Option<Arc<dyn Provider>>;

#[derive(Default)]
struct State {
    /// The turns that hold the slot. One at a time, in an application.
    turns: usize,
    /// What the slot takes after them. `None`: what is in it stays.
    after: Option<Slot>,
}

/// The agent's side: who holds the slot and what comes after.
#[derive(Default)]
pub(super) struct HeldModel(Arc<Mutex<State>>);

/// One turn's side. The slot is free again when this is dropped, however the turn ends.
pub(super) struct ModelHold {
    slot: SharedProvider,
    state: Arc<Mutex<State>>,
}

fn locked(state: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn settle(state: &Mutex<State>, slot: &mut Slot) {
    let mut state = locked(state);
    if state.turns == 0 {
        if let Some(after) = state.after.take() {
            *slot = after;
        }
    }
}

impl HeldModel {
    /// Start a hold on what is in `slot`.
    pub(super) async fn hold(&self, slot: &SharedProvider) -> ModelHold {
        let mut inside = slot.lock().await;
        settle(&self.0, &mut inside);
        locked(&self.0).turns += 1;
        ModelHold {
            slot: Arc::clone(slot),
            state: Arc::clone(&self.0),
        }
    }

    /// Give the slot what waited for the end of a turn. Every reader and writer of the slot asks
    /// first, under the slot's lock, because the end of a turn cannot always wait for that lock.
    pub(super) fn settle(&self, slot: &mut Slot) {
        settle(&self.0, slot);
    }

    /// A turn puts its own model over `current`, which comes back when it ends.
    pub(super) fn comes_back(&self, current: &Slot) {
        let mut state = locked(&self.0);
        state.after.get_or_insert_with(|| current.clone());
    }

    /// Whether `model`, bound while a turn runs, has to wait for the end of that turn.
    pub(super) fn waits(&self, model: &Arc<dyn Provider>) -> bool {
        let mut state = locked(&self.0);
        let held = state.turns > 0;
        if held {
            state.after = Some(Some(Arc::clone(model)));
        }
        held
    }

    /// The model of the chat, which is not the one in the slot while a turn runs on its own.
    pub(super) fn of_the_chat(&self, slot: &Slot) -> Slot {
        locked(&self.0)
            .after
            .clone()
            .unwrap_or_else(|| slot.clone())
    }
}

impl Drop for ModelHold {
    fn drop(&mut self) {
        locked(&self.state).turns -= 1;
        if let Ok(mut slot) = self.slot.try_lock() {
            settle(&self.state, &mut slot);
            return;
        }
        // Somebody is at the slot. Every way through the agent settles it first; this is for the
        // few readers that hold the slot alone.
        let (slot, state) = (Arc::clone(&self.slot), Arc::clone(&self.state));
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move { settle(&state, &mut *slot.lock().await) });
        }
    }
}
