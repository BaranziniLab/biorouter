//! Bind direct Crew instructions to the saved descriptor using local state only.

use biorouter::crew::{manager, Connection};
use biorouter::permission::direct_request::Intent;
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub async fn bind_direct_request(intent: Intent) -> Option<Intent> {
    if matches!(intent, Intent::Install { .. }) {
        return Some(intent);
    }
    bind_saved_intent(intent, &manager().ok()?.list().await)
}

pub(super) fn bind_saved_intent(intent: Intent, saved: &[Connection]) -> Option<Intent> {
    let selector = match &intent {
        Intent::Connect { connection } | Intent::Send { connection, .. } => connection,
        Intent::Install { .. } => return None,
    };

    let selector = (!selector.is_empty()).then_some(selector.as_str());
    let (_, id) = super::super::crew::names::choose_connection(saved, selector, true).ok()?;
    let connection = unique_id(saved, id.as_deref()?)?;
    match intent {
        Intent::Connect { .. } => connect_intent(connection),
        Intent::Send { channel, text, .. } => send_intent(connection, &channel, &text),
        Intent::Install { .. } => None,
    }
}

fn unique_id<'a>(saved: &'a [Connection], id: &str) -> Option<&'a Connection> {
    let mut matches = saved
        .iter()
        .filter(|connection| connection.id.eq_ignore_ascii_case(id));
    let found = matches.next()?;
    matches.next().is_none().then_some(found)
}

pub(super) fn connection_identity(connection: &Connection) -> Option<String> {
    if [
        &connection.id,
        &connection.workspace_id,
        &connection.cluster_connection_id,
        &connection.ssh_target,
        &connection.device_id,
        &connection.public_key,
    ]
    .iter()
    .any(|value| value.is_empty())
    {
        return None;
    }
    biorouter_crew::invitation::workspace_key_fingerprint(&connection.workspace_public_key)?;
    let mut descriptor = serde_json::to_value(connection).ok()?;
    let fields = descriptor.as_object_mut()?;
    fields.remove("status");
    fields.remove("last_error");
    let bytes = serde_json::to_vec(&descriptor).ok()?;
    Some(hex::encode(Sha256::digest(bytes)))
}

pub(super) async fn connection_unchanged(connection: &Connection) -> bool {
    let Ok(crew) = manager() else {
        return false;
    };
    let saved = crew.list().await;
    let Some(saved) = unique_id(&saved, &connection.id) else {
        return false;
    };
    connection_identity(connection)
        .is_some_and(|expected| connection_identity(saved) == Some(expected))
}

pub(super) fn connect_intent(connection: &Connection) -> Option<Intent> {
    Some(Intent::Connect {
        connection: connection_identity(connection)?,
    })
}

pub(super) fn send_intent(connection: &Connection, selector: &str, text: &str) -> Option<Intent> {
    Some(Intent::Send {
        connection: connection_identity(connection)?,
        channel: selector.to_owned(),
        text: text.to_owned(),
    })
}

pub(super) fn resolved_send_intent(
    connection: &Connection,
    snapshot: &Value,
    typed: &str,
    channel_id: &str,
    text: &str,
) -> Option<Intent> {
    let workspace = &snapshot["workspace"];
    if workspace["id"].as_str()? != connection.workspace_id
        || !matches!(workspace["mode"].as_str()?, "public" | "private")
    {
        return None;
    }

    // UUID resolution can succeed outside a partial snapshot. Without a known
    // destination the crossing check cannot rule out a public-safe channel.
    let channels = snapshot["channels"].as_array()?;
    let mut destinations = channels.iter().filter(|entry| {
        entry["id"]
            .as_str()
            .is_some_and(|id| id.eq_ignore_ascii_case(channel_id))
    });
    let destination = destinations.next()?;
    if destination["id"].as_str()? != channel_id
        || destinations.next().is_some()
        || !matches!(
            destination["classification"].as_str()?,
            "restricted" | "public_safe"
        )
    {
        return None;
    }
    let selector = typed.strip_prefix('#').unwrap_or(typed);
    if let Ok(id) = Uuid::parse_str(selector) {
        if id.to_string() != selector || selector != channel_id {
            return None;
        }
    } else {
        if snapshot["totals"].get("channels").is_some_and(|total| {
            total
                .as_u64()
                .is_none_or(|total| total != channels.len() as u64)
        }) {
            return None;
        }
        let mut named = channels
            .iter()
            .filter(|channel| channel["name"].as_str() == Some(selector));
        if named.next()?["id"].as_str()? != channel_id || named.next().is_some() {
            return None;
        }
    }
    send_intent(connection, selector, text)
}
