use std::{
    collections::{BTreeMap, VecDeque},
    hash::{BuildHasher, RandomState},
    net::SocketAddr,
    time::Duration,
};

use super::{GuestId, LeaveReason, MAX_DATA, Packet, Peer, random};
use crate::transport::Transport;

/// How long a cookie is valid at least.
const COOKIE_TIME: Duration = Duration::from_secs(10);

#[derive(Clone, Debug)]
pub struct HostConfig {
    /// Guests need to have the same number. It stands for the game and its version.
    pub protocol: u64,
    pub max_guests: usize,
    /// What someone sees who [searches](crate::Search) for games, up to 900 bytes.
    pub info: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HostEvent {
    /// The data is what the guest has given to [`Guest::new`](crate::Guest::new).
    Joined(GuestId, Vec<u8>),
    Message(GuestId, Vec<u8>),
    Datagram(GuestId, Vec<u8>),
    /// The guest has received the datagram with this number. If this does not happen, it may
    /// have received it nevertheless.
    Delivered(GuestId, u32),
    Left(GuestId, LeaveReason),
}

/// Waits for guests, and exchanges messages with them.
pub struct Host {
    transport: Box<dyn Transport>,
    config: HostConfig,
    now: Duration,
    guests: BTreeMap<GuestId, Member>,
    addresses: BTreeMap<SocketAddr, GuestId>,
    last_id: u32,
    /// For the cookies.
    secret: RandomState,
    /// Who has joined recently, as an old packet must not make them join again.
    recent: VecDeque<(Duration, u64)>,
    events: Vec<HostEvent>,
}

struct Member {
    peer: Peer,
    nonce: u64,
}

impl Host {
    pub fn new(transport: impl Transport + 'static, config: HostConfig) -> Self {
        assert!(config.info.len() <= MAX_DATA, "the info is too large");
        Self {
            transport: Box::new(transport),
            config,
            now: Duration::ZERO,
            guests: BTreeMap::new(),
            addresses: BTreeMap::new(),
            last_id: 0,
            secret: RandomState::new(),
            recent: VecDeque::new(),
            events: Vec::new(),
        }
    }

    /// See [`HostConfig::info`].
    pub fn set_info(&mut self, info: Vec<u8>) {
        assert!(info.len() <= MAX_DATA, "the info is too large");
        self.config.info = info;
    }

    pub fn guests(&self) -> impl Iterator<Item = GuestId> {
        self.guests.keys().copied()
    }

    /// How long it takes until the guest could answer something.
    pub fn round_trip(&self, guest: GuestId) -> Option<Duration> {
        Some(self.guests.get(&guest)?.peer.connection.round_trip())
    }

    /// How many bytes of messages have not arrived at the guest yet.
    pub fn waiting(&self, guest: GuestId) -> usize {
        let member = self.guests.get(&guest);
        member.map_or(0, |member| member.peer.connection.waiting())
    }

    /// The message leaves with the next [`flush`](Self::flush). Does nothing if the guest has
    /// left already.
    pub fn send(&mut self, guest: GuestId, message: &[u8]) {
        if let Some(member) = self.guests.get_mut(&guest) {
            member.peer.connection.send(message);
        }
    }

    /// Returns the number of the datagram, see [`HostEvent::Delivered`].
    pub fn send_datagram(&mut self, guest: GuestId, datagram: &[u8]) -> Option<u32> {
        let member = self.guests.get_mut(&guest)?;
        Some(member.peer.connection.send_datagram(datagram))
    }

    /// Ends the connection, which does not cause an event.
    pub fn kick(&mut self, guest: GuestId, reason: impl Into<String>) {
        let mut reason = reason.into();
        reason.truncate(reason.floor_char_boundary(MAX_DATA));
        self.remove(guest, Some(&LeaveReason::Kicked(reason)));
    }

    /// Tells everyone that it is over.
    pub fn close(&mut self) {
        for guest in self.guests().collect::<Vec<_>>() {
            self.remove(guest, Some(&LeaveReason::Closed));
        }
    }

    fn remove(&mut self, guest: GuestId, goodbye: Option<&LeaveReason>) {
        let Some(member) = self.guests.remove(&guest) else {
            return;
        };
        self.addresses.remove(&member.peer.address);
        if let Some(reason) = goodbye {
            member.peer.say_goodbye(reason, &mut *self.transport);
        }
    }

    /// Handles everything that has arrived. The time can start anywhere, but must not go
    /// back.
    pub fn update(&mut self, now: Duration) -> Vec<HostEvent> {
        self.now = now;
        while let Some((from, packet)) = self.transport.receive() {
            if let Some(packet) = Packet::from_bytes(&packet) {
                self.answer(from, packet);
            } else if let Some(&guest) = self.addresses.get(&from) {
                self.receive(guest, &packet);
            }
        }
        for guest in self.guests().collect::<Vec<_>>() {
            if self.guests[&guest].peer.connection.is_hopeless() {
                self.remove(guest, Some(&LeaveReason::TimedOut));
                self.events
                    .push(HostEvent::Left(guest, LeaveReason::TimedOut));
            }
        }
        while self
            .recent
            .front()
            .is_some_and(|(time, _)| now - *time > 2 * COOKIE_TIME)
        {
            self.recent.pop_front();
        }
        std::mem::take(&mut self.events)
    }

    /// Sends what is waiting. Best done after everything of one moment has been said.
    pub fn flush(&mut self) {
        for member in self.guests.values_mut() {
            member.peer.connection.flush(self.now);
            member.peer.transmit(&mut *self.transport);
        }
    }

    fn receive(&mut self, guest: GuestId, packet: &[u8]) {
        let Some(member) = self.guests.get_mut(&guest) else {
            return;
        };
        let end = member.peer.receive(packet, self.now);
        let connection = &mut member.peer.connection;
        let messages = connection.messages.drain(..);
        self.events
            .extend(messages.map(|bytes| HostEvent::Message(guest, bytes)));
        let datagrams = connection.datagrams.drain(..);
        self.events
            .extend(datagrams.map(|bytes| HostEvent::Datagram(guest, bytes)));
        let delivered = connection.delivered.drain(..);
        self.events
            .extend(delivered.map(|number| HostEvent::Delivered(guest, number)));
        if let Some(reason) = end {
            let goodbye = (reason == LeaveReason::Nonsense).then_some(&reason);
            self.remove(guest, goodbye);
            self.events.push(HostEvent::Left(guest, reason));
        }
    }

    /// Depends on the address, and on a secret. So nothing needs to be remembered about
    /// someone who may not even exist.
    fn cookie(&self, address: SocketAddr, nonce: u64, age: u64) -> u64 {
        let period = self.now.as_secs() / COOKIE_TIME.as_secs();
        self.secret
            .hash_one((address, nonce, period.wrapping_sub(age)))
    }

    fn answer(&mut self, from: SocketAddr, packet: Packet) {
        let answer = match packet {
            Packet::Search { protocol, nonce } if protocol == self.config.protocol => {
                Packet::Found {
                    nonce,
                    info: self.config.info.clone(),
                }
            }
            Packet::Hello { protocol, nonce } if protocol != self.config.protocol => {
                Packet::Refused {
                    nonce,
                    reason: LeaveReason::Version,
                }
            }
            Packet::Hello { nonce, .. } => Packet::Challenge {
                nonce,
                cookie: self.cookie(from, nonce, 0),
            },
            Packet::Join {
                nonce,
                cookie,
                data,
            } => {
                if ![0, 1]
                    .iter()
                    .any(|&age| cookie == self.cookie(from, nonce, age))
                {
                    return;
                }
                match self.join(from, nonce, data) {
                    Some(answer) => answer,
                    None => return,
                }
            }
            _ => return,
        };
        self.transport.send(from, &answer.to_bytes());
    }

    fn join(&mut self, from: SocketAddr, nonce: u64, data: Vec<u8>) -> Option<Packet> {
        if let Some(&guest) = self.addresses.get(&from) {
            let member = &self.guests[&guest];
            if member.nonce == nonce {
                // The first answer got lost.
                let token = member.peer.token;
                return Some(Packet::Welcome { nonce, token });
            }
        }
        if self.recent.iter().any(|(_, recent)| *recent == nonce) {
            return None;
        }
        // Someone who comes back from the same address has started again.
        if let Some(&guest) = self.addresses.get(&from) {
            self.remove(guest, None);
            self.events.push(HostEvent::Left(guest, LeaveReason::Left));
        }
        if self.guests.len() >= self.config.max_guests {
            let reason = LeaveReason::Full;
            return Some(Packet::Refused { nonce, reason });
        }
        self.recent.push_back((self.now, nonce));
        self.last_id += 1;
        let (guest, token) = (GuestId(self.last_id), random());
        let peer = Peer::new(from, token, self.now);
        self.guests.insert(guest, Member { peer, nonce });
        self.addresses.insert(from, guest);
        self.events.push(HostEvent::Joined(guest, data));
        Some(Packet::Welcome { nonce, token })
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.close();
    }
}
