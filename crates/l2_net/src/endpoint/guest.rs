use std::{net::SocketAddr, time::Duration};

use super::{LeaveReason, MAX_DATA, Packet, Peer, random};
use crate::transport::Transport;

/// How often to ask, as a question may get lost.
const REPEAT: Duration = Duration::from_millis(250);
/// How long to try.
const PATIENCE: Duration = Duration::from_secs(8);

#[derive(Clone, Debug, PartialEq)]
pub enum GuestEvent {
    /// The connection is there.
    Joined,
    Message(Vec<u8>),
    Datagram(Vec<u8>),
    /// The host has received the datagram with this number. If this does not happen, it may
    /// have received it nevertheless.
    Delivered(u32),
    /// Nothing will happen after this.
    Left(LeaveReason),
}

/// A connection to a [`Host`](crate::Host).
pub struct Guest {
    transport: Box<dyn Transport>,
    host: SocketAddr,
    protocol: u64,
    nonce: u64,
    data: Vec<u8>,
    now: Duration,
    pub(super) state: State,
    events: Vec<GuestEvent>,
}

pub(super) enum State {
    Joining {
        since: Option<Duration>,
        last: Option<Duration>,
        /// What the host wants to hear.
        cookie: Option<u64>,
    },
    Connected(Box<Peer>),
    Left,
}

impl Guest {
    /// Starts to connect. The host gets the data, which can have up to 900 bytes, before
    /// anything else.
    pub fn new(
        transport: impl Transport + 'static,
        host: SocketAddr,
        protocol: u64,
        data: Vec<u8>,
    ) -> Self {
        assert!(data.len() <= MAX_DATA, "the data is too large");
        Self {
            transport: Box::new(transport),
            host,
            protocol,
            nonce: random(),
            data,
            now: Duration::ZERO,
            state: State::Joining {
                since: None,
                last: None,
                cookie: None,
            },
            events: Vec::new(),
        }
    }

    pub fn is_connected(&self) -> bool {
        matches!(self.state, State::Connected(_))
    }

    /// How long it takes until the host could answer something.
    pub fn round_trip(&self) -> Duration {
        match &self.state {
            State::Connected(peer) => peer.connection.round_trip(),
            _ => Duration::ZERO,
        }
    }

    /// The message leaves with the next [`flush`](Self::flush). Does nothing without a
    /// connection.
    pub fn send(&mut self, message: &[u8]) {
        if let State::Connected(peer) = &mut self.state {
            peer.connection.send(message);
        }
    }

    /// Returns the number of the datagram, see [`GuestEvent::Delivered`].
    pub fn send_datagram(&mut self, datagram: &[u8]) -> Option<u32> {
        match &mut self.state {
            State::Connected(peer) => Some(peer.connection.send_datagram(datagram)),
            _ => None,
        }
    }

    /// Tells the host. This does not cause an event.
    pub fn leave(&mut self) {
        if let State::Connected(peer) = &self.state {
            peer.say_goodbye(&LeaveReason::Left, &mut *self.transport);
        }
        self.state = State::Left;
    }

    fn end(&mut self, reason: LeaveReason) {
        self.state = State::Left;
        self.events.push(GuestEvent::Left(reason));
    }

    /// Handles everything that has arrived. The time can start anywhere, but must not go
    /// back.
    pub fn update(&mut self, now: Duration) -> Vec<GuestEvent> {
        self.now = now;
        while let Some((from, packet)) = self.transport.receive() {
            if from != self.host {
                continue;
            }
            match Packet::from_bytes(&packet) {
                Some(packet) => self.answer(packet),
                None => self.receive(&packet),
            }
        }
        match &mut self.state {
            State::Joining { since, .. } => {
                if now - *since.get_or_insert(now) > PATIENCE {
                    self.end(LeaveReason::TimedOut);
                }
            }
            State::Connected(peer) if peer.connection.is_hopeless() => {
                peer.say_goodbye(&LeaveReason::TimedOut, &mut *self.transport);
                self.end(LeaveReason::TimedOut);
            }
            _ => {}
        }
        std::mem::take(&mut self.events)
    }

    /// Sends what is waiting. Best done after everything of one moment has been said.
    pub fn flush(&mut self) {
        match &mut self.state {
            State::Joining { last, cookie, .. } => {
                if last.is_some_and(|last| self.now - last < REPEAT) {
                    return;
                }
                *last = Some(self.now);
                let (protocol, nonce) = (self.protocol, self.nonce);
                let packet = match *cookie {
                    None => Packet::Hello { protocol, nonce },
                    Some(cookie) => Packet::Join {
                        nonce,
                        cookie,
                        data: self.data.clone(),
                    },
                };
                self.transport.send(self.host, &packet.to_bytes());
            }
            State::Connected(peer) => {
                peer.connection.flush(self.now);
                peer.transmit(&mut *self.transport);
            }
            State::Left => {}
        }
    }

    fn answer(&mut self, packet: Packet) {
        let State::Joining { last, cookie, .. } = &mut self.state else {
            return;
        };
        match packet {
            Packet::Challenge { nonce, cookie: new } if nonce == self.nonce => {
                if cookie.is_none() {
                    // Answer right away.
                    *last = None;
                }
                *cookie = Some(new);
            }
            Packet::Welcome { nonce, token } if nonce == self.nonce => {
                let peer = Peer::new(self.host, token, self.now);
                self.state = State::Connected(Box::new(peer));
                self.events.push(GuestEvent::Joined);
            }
            Packet::Refused { nonce, reason } if nonce == self.nonce => self.end(reason),
            _ => {}
        }
    }

    fn receive(&mut self, packet: &[u8]) {
        let State::Connected(peer) = &mut self.state else {
            return;
        };
        let end = peer.receive(packet, self.now);
        let connection = &mut peer.connection;
        self.events
            .extend(connection.messages.drain(..).map(GuestEvent::Message));
        self.events
            .extend(connection.datagrams.drain(..).map(GuestEvent::Datagram));
        self.events
            .extend(connection.delivered.drain(..).map(GuestEvent::Delivered));
        if let Some(reason) = end {
            if reason == LeaveReason::Nonsense {
                peer.say_goodbye(&reason, &mut *self.transport);
            }
            self.end(reason);
        }
    }
}

#[cfg(test)]
impl Guest {
    pub fn token_for_tests(&self) -> u64 {
        match &self.state {
            State::Connected(peer) => peer.token,
            _ => panic!("there is no connection"),
        }
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        self.leave();
    }
}
