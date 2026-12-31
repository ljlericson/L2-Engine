mod guest;
mod host;

use std::{
    fmt,
    hash::{BuildHasher, RandomState},
    net::SocketAddr,
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::{
    connection::{Connection, MAX_PACKET, PREFIX},
    transport::Transport,
    wire::{self, Reader, Writer},
};

pub use guest::{Guest, GuestEvent};
pub use host::{Host, HostConfig, HostEvent};

/// How many bytes a guest can send along when it joins, and a host when someone searches.
pub(crate) const MAX_DATA: usize = 900;

/// The start of everything that does not belong to a connection. The last byte changes
/// whenever this crate can no longer talk to older versions of itself.
const MAGIC: [u8; 4] = *b"L2N\x01";
/// The first byte of what does belong to one.
const PACKET: u8 = 0;
const GOODBYE: u8 = 1;

/// One of the guests of a [`Host`]. Never used again after it has left.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GuestId(pub u32);

/// Why someone is not connected any more, or never was.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LeaveReason {
    /// On purpose.
    Left,
    /// The host has stopped.
    Closed,
    /// The host did not want the guest, and says why.
    Kicked(String),
    /// There are as many guests as possible.
    Full,
    /// The host has a different game, or another version of it.
    Version,
    /// Nothing has arrived for a long time.
    TimedOut,
    /// Something arrived that makes no sense.
    Nonsense,
}

impl fmt::Display for LeaveReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Left => "left",
            Self::Closed => "the game was closed",
            Self::Kicked(reason) => reason,
            Self::Full => "the game is full",
            Self::Version => "the other game has a different version",
            Self::TimedOut => "there was no answer",
            Self::Nonsense => "the connection is broken",
        })
    }
}

/// Everything that is said without a connection. Whoever wants to join has to repeat the
/// `cookie`, which shows that it really is at its address. The `nonce` is a random number
/// that shows that an answer belongs to a question.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Packet {
    Search {
        protocol: u64,
        nonce: u64,
    },
    Found {
        nonce: u64,
        info: Vec<u8>,
    },
    Hello {
        protocol: u64,
        nonce: u64,
    },
    Challenge {
        nonce: u64,
        cookie: u64,
    },
    Join {
        nonce: u64,
        cookie: u64,
        data: Vec<u8>,
    },
    Welcome {
        nonce: u64,
        token: u64,
    },
    Refused {
        nonce: u64,
        reason: LeaveReason,
    },
}

impl Packet {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut writer = Writer::default();
        writer.bytes(&MAGIC);
        writer.sized(&wire::to_bytes(self).expect("packets can be serialized"));
        let mut bytes = writer.into_bytes();
        // The answer must not be larger, or someone could pretend to be somebody else, who
        // would then be flooded with answers.
        if matches!(self, Self::Search { .. } | Self::Hello { .. }) {
            bytes.resize(MAX_PACKET, 0);
        }
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let mut reader = Reader::new(bytes.strip_prefix(&MAGIC)?);
        let packet = wire::from_bytes(reader.sized().ok()?).ok()?;
        let should_be_large = matches!(packet, Self::Search { .. } | Self::Hello { .. });
        (!should_be_large || bytes.len() >= MAX_PACKET).then_some(packet)
    }
}

/// A number that nobody can guess.
pub(crate) fn random() -> u64 {
    // The standard library gets its keys from the operating system.
    RandomState::new().hash_one(0)
}

/// A connection, and where it leads to.
struct Peer {
    address: SocketAddr,
    token: u64,
    connection: Connection,
}

impl Peer {
    fn new(address: SocketAddr, token: u64, now: Duration) -> Self {
        Self {
            address,
            token,
            connection: Connection::new(now),
        }
    }

    fn prefix(&self, kind: u8) -> Writer {
        let mut writer = Writer::default();
        writer.u8(kind);
        writer.u64(self.token);
        writer
    }

    /// Sends the packets that the connection has made.
    fn transmit(&mut self, transport: &mut dyn Transport) {
        for packet in std::mem::take(&mut self.connection.outgoing) {
            let mut writer = self.prefix(PACKET);
            writer.bytes(&packet);
            transport.send(self.address, &writer.into_bytes());
        }
    }

    fn say_goodbye(&self, reason: &LeaveReason, transport: &mut dyn Transport) {
        let mut writer = self.prefix(GOODBYE);
        writer.bytes(&wire::to_bytes(reason).expect("reasons can be serialized"));
        let packet = writer.into_bytes();
        // Nobody will repeat it if it gets lost.
        for _ in 0..4 {
            transport.send(self.address, &packet);
        }
    }

    /// Returns why the connection has ended, if it has.
    fn receive(&mut self, packet: &[u8], now: Duration) -> Option<LeaveReason> {
        let (start, contents) = packet.split_at_checked(PREFIX)?;
        let token = u64::from_le_bytes(start[1..].try_into().ok()?);
        if token != self.token {
            return None;
        }
        match start[0] {
            PACKET => {
                let result = self.connection.receive(contents, now);
                result.is_err().then_some(LeaveReason::Nonsense)
            }
            GOODBYE => Some(wire::from_bytes(contents).unwrap_or(LeaveReason::Left)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
