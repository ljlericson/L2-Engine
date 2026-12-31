use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

use crate::wire::{Error, Reader, Writer};

/// Larger packets do not get through everywhere.
pub(crate) const MAX_PACKET: usize = 1200;
/// How many bytes a datagram can have.
pub const MAX_DATAGRAM: usize = 1150;
/// How many bytes a message can have.
pub const MAX_MESSAGE: usize = 8 << 20;

/// A connection that has more than this waiting is hopeless.
const MAX_WAITING: usize = 4 * MAX_MESSAGE;
const PIECE: usize = 1100;
/// How many pieces can be on their way at most. More would not fit into the memory that
/// operating systems have for packets that have not been read yet.
const MAX_WINDOW: f32 = 128.0;
const MIN_WINDOW: f32 = 4.0;
/// How far ahead of the next one a piece can be.
const MAX_EARLY: u32 = 512;
/// How many of the latest packets an acknowledgement is about, without the newest.
const HISTORY: u32 = 64;
/// So many later packets have to arrive before one counts as lost.
const OVERTAKING: u32 = 8;
const PING_INTERVAL: Duration = Duration::from_millis(500);
const TIMEOUT: Duration = Duration::from_secs(15);

/// What a packet consists of.
const PIECE_START: u8 = 0;
const PIECE_END: u8 = 1;
const DATAGRAM: u8 = 2;
const PING: u8 = 3;

/// One side of a connection. Makes packets out of messages and the other way around.
///
/// Each packet has a number, and says which packets of the other side have arrived. Messages
/// are cut into pieces with numbers of their own; those in lost packets are sent again.
pub(crate) struct Connection {
    now: Duration,
    /// Packets that have to be sent now.
    pub outgoing: Vec<Vec<u8>>,
    pub messages: Vec<Vec<u8>>,
    pub datagrams: Vec<Vec<u8>>,
    /// The numbers of the datagrams that the other side has received.
    pub delivered: Vec<u32>,

    /// The number of the next packet.
    sequence: u32,
    sent: VecDeque<Sent>,
    /// Those that have not arrived yet, or come after one that has not.
    pieces: VecDeque<Piece>,
    /// The number of the first of them.
    first_piece: u32,
    waiting: usize,
    /// How many pieces can be on their way.
    window: f32,
    /// Below, the window grows quickly.
    threshold: f32,
    last_loss: Duration,
    /// How often in a row nothing has come back.
    silence: u32,
    last_sent: Duration,

    /// The number of the newest packet that has arrived.
    newest: Option<u32>,
    /// Which ones before it have. The lowest bit is the one right before.
    earlier: u64,
    /// How many packets have arrived that the other side does not know about yet.
    unanswered: u32,
    next_piece: u32,
    early: BTreeMap<u32, (bool, Vec<u8>)>,
    /// The start of the next message.
    message: Vec<u8>,
    last_received: Duration,

    round_trip: Option<Duration>,
    deviation: Duration,
}

struct Sent {
    sequence: u32,
    time: Duration,
    pieces: Vec<u32>,
    datagram: bool,
    /// Its pieces are sent again already.
    lost: bool,
}

struct Piece {
    bytes: Vec<u8>,
    end: bool,
    state: PieceState,
}

#[derive(Clone, Copy, PartialEq)]
enum PieceState {
    Waiting,
    /// In the packet with this number.
    Sent(u32),
    Arrived,
}

impl Connection {
    pub fn new(now: Duration) -> Self {
        Self {
            now,
            outgoing: Vec::new(),
            messages: Vec::new(),
            datagrams: Vec::new(),
            delivered: Vec::new(),
            sequence: 0,
            sent: VecDeque::new(),
            pieces: VecDeque::new(),
            first_piece: 0,
            waiting: 0,
            window: 16.0,
            threshold: MAX_WINDOW,
            last_loss: Duration::ZERO,
            silence: 0,
            last_sent: now,
            newest: None,
            earlier: 0,
            unanswered: 0,
            next_piece: 0,
            early: BTreeMap::new(),
            message: Vec::new(),
            last_received: now,
            round_trip: None,
            deviation: Duration::ZERO,
        }
    }

    /// How long it takes until an answer comes back.
    pub fn round_trip(&self) -> Duration {
        self.round_trip.unwrap_or_default()
    }

    /// How many bytes of messages have not arrived yet.
    pub fn waiting(&self) -> usize {
        self.waiting
    }

    pub fn is_hopeless(&self) -> bool {
        self.now.saturating_sub(self.last_received) > TIMEOUT || self.waiting > MAX_WAITING
    }

    pub fn send(&mut self, message: &[u8]) {
        assert!(message.len() <= MAX_MESSAGE, "the message is too large");
        self.waiting += message.len();
        let count = message.len().div_ceil(PIECE).max(1);
        for i in 0..count {
            let end = message.len().min((i + 1) * PIECE);
            self.pieces.push_back(Piece {
                bytes: message[i * PIECE..end].to_vec(),
                end: i + 1 == count,
                state: PieceState::Waiting,
            });
        }
    }

    /// Returns its number, for `delivered`.
    pub fn send_datagram(&mut self, datagram: &[u8]) -> u32 {
        assert!(datagram.len() <= MAX_DATAGRAM, "the datagram is too large");
        let mut packet = self.start_packet();
        packet.u8(DATAGRAM);
        packet.sized(datagram);
        self.finish_packet(packet, Vec::new(), true)
    }

    /// Notices what got lost, and makes packets of what is waiting.
    pub fn flush(&mut self, now: Duration) {
        self.now = now;
        self.expire();
        self.send_pieces();
        if self.now.saturating_sub(self.last_sent) >= PING_INTERVAL {
            let mut packet = self.start_packet();
            packet.u8(PING);
            self.finish_packet(packet, Vec::new(), false);
        }
        if self.unanswered > 0 {
            self.answer();
        }
    }

    fn send_pieces(&mut self) {
        let on_the_way = |piece: &&Piece| matches!(piece.state, PieceState::Sent(_));
        let mut room = (self.window as usize).saturating_sub(
            self.pieces
                .iter()
                .take(MAX_EARLY as usize)
                .filter(on_the_way)
                .count(),
        );
        let mut i = 0;
        while room > 0 {
            let mut packet = self.start_packet();
            let mut included = Vec::new();
            // The other side does not accept what is too far ahead.
            while i < self.pieces.len().min(MAX_EARLY as usize) && room > 0 {
                let piece = &mut self.pieces[i];
                if piece.state == PieceState::Waiting {
                    // The start of a piece takes up to eight bytes.
                    if packet.len() + piece.bytes.len() + 8 > MAX_PACKET - PREFIX {
                        break;
                    }
                    piece.state = PieceState::Sent(self.sequence);
                    let index = self.first_piece + i as u32;
                    packet.u8(if piece.end { PIECE_END } else { PIECE_START });
                    packet.number(index.into());
                    packet.sized(&piece.bytes);
                    included.push(index);
                    room -= 1;
                }
                i += 1;
            }
            if included.is_empty() {
                break;
            }
            self.finish_packet(packet, included, false);
        }
    }

    /// Every packet says what has arrived.
    fn start_packet(&self) -> Writer {
        let mut packet = Writer::default();
        packet.u32(self.sequence);
        // Zero is nothing at all.
        packet.u32(self.newest.map_or(0, |newest| newest + 1));
        packet.u64(self.earlier);
        packet
    }

    fn finish_packet(&mut self, packet: Writer, pieces: Vec<u32>, datagram: bool) -> u32 {
        let sequence = self.sequence;
        self.sequence += 1;
        self.unanswered = 0;
        self.last_sent = self.now;
        self.outgoing.push(packet.into_bytes());
        self.sent.push_back(Sent {
            sequence,
            time: self.now,
            pieces,
            datagram,
            lost: false,
        });
        sequence
    }

    /// Only says what has arrived. Nobody needs to know whether that arrives.
    fn answer(&mut self) {
        let packet = self.start_packet();
        self.unanswered = 0;
        self.sequence += 1;
        self.outgoing.push(packet.into_bytes());
    }

    /// How long to wait for an answer.
    fn patience(&self) -> Duration {
        let usual = match self.round_trip {
            Some(round_trip) => round_trip + 4 * self.deviation + Duration::from_millis(50),
            None => Duration::from_millis(500),
        };
        (usual * (1 << self.silence.min(4))).min(Duration::from_secs(2))
    }

    fn expire(&mut self) {
        let patience = self.patience();
        let now = self.now;
        let too_long = |sent: &Sent| now.saturating_sub(sent.time) > patience;
        let lost: Vec<usize> = (0..self.sent.len())
            .take_while(|&i| too_long(&self.sent[i]))
            .filter(|&i| !self.sent[i].lost)
            .collect();
        if !lost.is_empty() {
            self.silence += 1;
        }
        for i in lost {
            self.lose(i);
        }
        // An answer could still come, but not much later.
        while self.sent.len() > 2 * HISTORY as usize + MAX_EARLY as usize
            || self.sent.front().is_some_and(|sent| {
                sent.lost && now.saturating_sub(sent.time) > Duration::from_secs(5)
            })
        {
            self.sent.pop_front();
        }
    }

    fn lose(&mut self, i: usize) {
        let sent = &mut self.sent[i];
        sent.lost = true;
        if sent.pieces.is_empty() {
            return;
        }
        for &index in &sent.pieces {
            let piece = index
                .checked_sub(self.first_piece)
                .and_then(|i| self.pieces.get_mut(i as usize));
            if let Some(piece) = piece
                && piece.state == PieceState::Sent(sent.sequence)
            {
                piece.state = PieceState::Waiting;
            }
        }
        // Several losses at about the same time have the same reason.
        if sent.time >= self.last_loss {
            self.last_loss = self.now;
            self.window = (self.window * 0.6).max(MIN_WINDOW);
            self.threshold = self.window;
        }
    }

    /// An error means that the other side does not follow the rules.
    pub fn receive(&mut self, packet: &[u8], now: Duration) -> Result<(), Error> {
        self.now = now;
        let mut reader = Reader::new(packet);
        let sequence = reader.u32()?;
        let (newest, earlier) = (reader.u32()?, reader.u64()?);
        let is_new = self.remember(sequence);
        if !reader.is_empty() {
            self.unanswered += 1;
        }
        self.last_received = now;
        self.acknowledge(newest, earlier);
        if !is_new {
            return Ok(());
        }
        while !reader.is_empty() {
            match reader.u8()? {
                kind @ (PIECE_START | PIECE_END) => {
                    let index = u32::try_from(reader.number()?).map_err(|_| Error::Invalid)?;
                    let bytes = reader.sized()?;
                    self.receive_piece(index, kind == PIECE_END, bytes)?;
                }
                DATAGRAM => self.datagrams.push(reader.sized()?.to_vec()),
                PING => {}
                _ => return Err(Error::Invalid),
            }
        }
        // Otherwise the other side would only learn about the latest of them.
        if self.unanswered >= HISTORY / 2 {
            self.answer();
        }
        Ok(())
    }

    /// Whether the packet has not arrived before. For a very old one, nobody knows.
    fn remember(&mut self, sequence: u32) -> bool {
        let Some(newest) = self.newest else {
            self.newest = Some(sequence);
            return true;
        };
        if sequence > newest {
            let distance = sequence - newest;
            let moved = self.earlier.checked_shl(distance).unwrap_or(0);
            // The one that was the newest so far.
            self.earlier = moved | 1_u64.checked_shl(distance - 1).unwrap_or(0);
            self.newest = Some(sequence);
            return true;
        }
        if sequence == newest || newest - sequence > HISTORY {
            return false;
        }
        let bit = 1 << (newest - sequence - 1);
        let is_new = self.earlier & bit == 0;
        self.earlier |= bit;
        is_new
    }

    fn acknowledge(&mut self, newest: u32, earlier: u64) {
        let Some(newest) = newest.checked_sub(1) else {
            return;
        };
        let has_arrived = |sequence: u32| match newest.checked_sub(sequence) {
            Some(0) => true,
            Some(distance @ 1..=HISTORY) => earlier & (1 << (distance - 1)) != 0,
            _ => false,
        };
        let mut kept = VecDeque::with_capacity(self.sent.len());
        for sent in std::mem::take(&mut self.sent) {
            if !has_arrived(sent.sequence) {
                kept.push_back(sent);
                continue;
            }
            self.silence = 0;
            self.measure(self.now.saturating_sub(sent.time));
            if sent.datagram {
                self.delivered.push(sent.sequence);
            }
            for index in sent.pieces {
                self.piece_arrived(index);
            }
        }
        self.sent = kept;
        while self
            .pieces
            .front()
            .is_some_and(|piece| piece.state == PieceState::Arrived)
        {
            self.pieces.pop_front();
            self.first_piece += 1;
        }
        for i in 0..self.sent.len() {
            let sent = &self.sent[i];
            if !sent.lost && sent.sequence.saturating_add(OVERTAKING) <= newest {
                self.lose(i);
            }
        }
    }

    fn piece_arrived(&mut self, index: u32) {
        let piece = index
            .checked_sub(self.first_piece)
            .and_then(|i| self.pieces.get_mut(i as usize));
        if let Some(piece) = piece
            && piece.state != PieceState::Arrived
        {
            piece.state = PieceState::Arrived;
            self.waiting -= piece.bytes.len();
            piece.bytes = Vec::new();
            self.window += match self.window < self.threshold {
                true => 1.0,
                false => 1.0 / self.window,
            };
            self.window = self.window.min(MAX_WINDOW);
        }
    }

    fn measure(&mut self, time: Duration) {
        let Some(round_trip) = &mut self.round_trip else {
            self.round_trip = Some(time);
            self.deviation = time / 2;
            return;
        };
        self.deviation = (self.deviation * 3 + time.abs_diff(*round_trip)) / 4;
        *round_trip = (*round_trip * 7 + time) / 8;
    }

    fn receive_piece(&mut self, index: u32, end: bool, bytes: &[u8]) -> Result<(), Error> {
        if index < self.next_piece {
            // Sent again although it had arrived.
            return Ok(());
        }
        if index - self.next_piece >= MAX_EARLY {
            return Err(Error::Invalid);
        }
        self.early.insert(index, (end, bytes.to_vec()));
        while let Some((end, bytes)) = self.early.remove(&self.next_piece) {
            self.next_piece += 1;
            if self.message.len() + bytes.len() > MAX_MESSAGE {
                return Err(Error::TooLong);
            }
            self.message.extend(bytes);
            if end {
                self.messages.push(std::mem::take(&mut self.message));
            }
        }
        Ok(())
    }
}

/// What the endpoints put in front of the packets of a connection: what kind of packet it is,
/// and the secret number.
pub(crate) const PREFIX: usize = 9;
