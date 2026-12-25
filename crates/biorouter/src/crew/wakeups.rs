//! What tells the keeper that this computer woke up or went to another network, and whether a
//! bridge lived through it.
//!
//! Neither ends a bridge by itself: most sleeps are short, and a new network can still reach the
//! server over the old connection. So a bridge is asked first ([`CrewManager::answers`]). The
//! keeper sees a sleep on its own clock.

use super::keepalive::{Checked, LOOK_AGAIN};
use super::keeper::Addresses;
use super::CrewManager;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, UdpSocket};
use std::time::Instant;

/// Stands in for a server whose address is not known yet: an address kept for documentation
/// (RFC 5737), so the way there is the way to the internet.
const SOMEWHERE: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
/// Any port: nothing is sent to it.
const DISCARD: u16 = 9;

/// The addresses of this computer, as its routes are now.
pub(super) struct ThisComputer;

impl Addresses for ThisComputer {
    /// "Connecting" a UDP socket only picks the route: it sends nothing and looks up no name, on
    /// every system.
    fn local_for(&self, server: Option<IpAddr>) -> Option<IpAddr> {
        let server = server.unwrap_or(SOMEWHERE);
        let any = match server {
            IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        };
        let socket = UdpSocket::bind((any, 0)).ok()?;
        socket.connect((server, DISCARD)).ok()?;
        let local = socket.local_addr().ok()?.ip();
        (!local.is_unspecified()).then_some(local)
    }
}

impl CrewManager {
    /// Whether `id`'s bridge still reaches the workspace, asked with one `hello` and the usual
    /// limit. One that does not is retired, and the keeper is told. A bridge that is carrying a
    /// request is left to that request.
    pub(super) async fn answers(&self, id: &str) -> bool {
        let began = Instant::now();
        loop {
            let Some(bridge) = self.transports.lock().await.get(id).cloned() else {
                return false;
            };
            let Ok(held) = bridge.clone().try_lock_owned() else {
                if !self.is_being_checked(&bridge) {
                    return true;
                }
                // Its answer serves here too.
                tokio::time::sleep(LOOK_AGAIN).await;
                continue;
            };
            let answered_meanwhile = held.is_usable() && held.idle_for() < began.elapsed();
            let alive = answered_meanwhile
                || matches!(self.check(id, &bridge, held).await, Ok(Checked::Alive));
            return alive && self.is_current_transport(id, &bridge).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_local_address_is_the_one_a_route_uses() {
        let loopback = IpAddr::V4(Ipv4Addr::LOCALHOST);
        assert_eq!(ThisComputer.local_for(Some(loopback)), Some(loopback));
        // Without a network there is none, and never one that says nothing.
        let elsewhere = ThisComputer.local_for(None);
        assert!(elsewhere.is_none_or(|address| !address.is_unspecified() && address != loopback));
    }
}
