use std::{
    net::{Ipv4Addr, SocketAddr},
    time::Duration,
};

use crate::{
    endpoint::{Packet, random},
    transport::Transport,
};

const REPEAT: Duration = Duration::from_secs(1);
/// How long a game is still listed that does not answer any more.
const MEMORY: Duration = Duration::from_secs(4);
/// There could be someone who pretends to have thousands of games.
const MAX_FOUND: usize = 64;

/// Looks for hosts in the local network.
pub struct Search {
    transport: Box<dyn Transport>,
    protocol: u64,
    targets: Vec<SocketAddr>,
    nonce: u64,
    asked: Option<Duration>,
    found: Vec<Found>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub address: SocketAddr,
    /// See [`HostConfig::info`](crate::HostConfig::info).
    pub info: Vec<u8>,
    seen: Duration,
}

impl Search {
    /// Asks every computer in the local network whether it has a game on one of the ports.
    pub fn new(
        transport: impl Transport + 'static,
        protocol: u64,
        ports: impl IntoIterator<Item = u16>,
    ) -> Self {
        // This computer does not always get what is meant for everyone.
        let addresses = [Ipv4Addr::BROADCAST, Ipv4Addr::LOCALHOST];
        let ports = ports.into_iter();
        Self {
            transport: Box::new(transport),
            protocol,
            targets: ports
                .flat_map(|port| addresses.map(|address| SocketAddr::from((address, port))))
                .collect(),
            nonce: random(),
            asked: None,
            found: Vec::new(),
        }
    }

    /// Returns the games that are there at the moment, sorted by address. A game on this
    /// computer can be there twice.
    pub fn update(&mut self, now: Duration) -> &[Found] {
        while let Some((address, packet)) = self.transport.receive() {
            let Some(Packet::Found { nonce, info }) = Packet::from_bytes(&packet) else {
                continue;
            };
            if nonce != self.nonce {
                continue;
            }
            let found = Found {
                address,
                info,
                seen: now,
            };
            match self
                .found
                .binary_search_by_key(&address, |found| found.address)
            {
                Ok(i) => self.found[i] = found,
                Err(i) if self.found.len() < MAX_FOUND => self.found.insert(i, found),
                Err(_) => {}
            }
        }
        self.found.retain(|found| now - found.seen < MEMORY);
        if self.asked.is_none_or(|asked| now - asked >= REPEAT) {
            self.asked = Some(now);
            let (protocol, nonce) = (self.protocol, self.nonce);
            let packet = Packet::Search { protocol, nonce }.to_bytes();
            for &target in &self.targets {
                self.transport.send(target, &packet);
            }
        }
        &self.found
    }
}
