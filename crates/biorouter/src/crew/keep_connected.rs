//! Connects what the person wants connected from the start of the service, not only from their
//! first click.
//!
//! Only the service behind the desktop app and `biorouter crew` does this. Any other process
//! with Crew in it keeps up what a person connected through it, and nothing else.
//!
//! Two services on one profile would meet every server twice. So one of them holds a lock for as
//! long as it runs, and the other asks for that lock now and then and takes over when it is free.

use super::server_label::known_label;
use super::stay_connected::StayConnected;
use super::CrewManager;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::{spawn_blocking, JoinHandle};
use tokio_util::sync::CancellationToken;

/// The first seconds of a service belong to what the person waits for.
const AFTER_START: Duration = Duration::from_secs(3);
const ASK_AGAIN: Duration = Duration::from_secs(15);

/// Keep the connections that the person wants up, until `stop`. Returns at once, and nothing in
/// the service waits for a dial. The task ends when every dial of this process has.
pub fn keep_connected(stop: CancellationToken) -> JoinHandle<()> {
    tokio::spawn(async move {
        match spawn_blocking(super::manager).await {
            Ok(Ok(manager)) => keep(&manager, stop).await,
            Ok(Err(error)) => {
                tracing::warn!(%error, "Crew connects nothing by itself, because its settings can't be read");
            }
            Err(_) => {}
        }
    })
}

async fn keep(manager: &CrewManager, stop: CancellationToken) {
    let Some(keeper) = manager.keeper() else {
        return;
    };
    keeper.keep_all_soon(true);
    // Asked for now, so that a first list has the person's own names for the servers when it can:
    // no list waits for them.
    for saved in &manager.registry.lock().await.connections {
        known_label(&saved.ssh_target, saved.port);
    }
    let ours = stop.run_until_cancelled(async {
        let ours = our_turn(&manager.choices, || keeper.keep_all_soon(false)).await;
        keeper.keep_all_soon(true);
        tokio::time::sleep(AFTER_START).await;
        keeper.keep_all();
        ours
    });
    let _ours = ours.await;
    stop.cancelled().await;
    keeper.stop().await;
}

/// Wait until no other Biorouter keeps this profile's connections, and what the person wants is
/// saved: nothing is dialled that cannot be counted there. Calls `not_yet` when that takes time.
async fn our_turn(choices: &Arc<StayConnected>, not_yet: impl Fn()) -> std::fs::File {
    let mut said = false;
    loop {
        let choices = choices.clone();
        let turn = spawn_blocking(move || {
            // A profile from before these choices were kept gets its file here.
            choices.upgrade()?;
            choices.lock_keeping()
        });
        match turn.await {
            Ok(Ok(Some(ours))) => return ours,
            Ok(Err(error)) if !said => {
                said = true;
                tracing::warn!(%error, "Crew connects nothing by itself, because it can't save what it does");
            }
            _ => {}
        }
        not_yet();
        tokio::time::sleep(ASK_AGAIN).await;
    }
}
