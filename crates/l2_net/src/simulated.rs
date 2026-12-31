use std::{
    collections::BTreeMap,
    net::SocketAddr,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use crate::Transport;

/// A network inside of the program, for tests. Clones are the same network.
#[derive(Clone, Default)]
pub struct SimulatedNetwork(Arc<Mutex<State>>);

/// How bad a network is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Conditions {
    /// How long a packet takes at least.
    pub latency: Duration,
    /// How much longer it can take. Packets can overtake each other then.
    pub jitter: Duration,
    /// Which share of the packets gets lost, from 0 to 1.
    pub loss: f32,
    /// Which share arrives twice.
    pub duplicates: f32,
}

#[derive(Default)]
struct State {
    now: Duration,
    conditions: Conditions,
    /// By when they arrive, and a number that tells them apart.
    packets: BTreeMap<(Duration, u64), Packet>,
    count: u64,
    random: u64,
    bytes: u64,
}

struct Packet {
    from: SocketAddr,
    to: SocketAddr,
    contents: Vec<u8>,
}

impl SimulatedNetwork {
    pub fn new(conditions: Conditions) -> Self {
        let network = Self::default();
        network.set_conditions(conditions);
        network
    }

    /// Only for packets that are sent from now on.
    pub fn set_conditions(&self, conditions: Conditions) {
        self.lock().conditions = conditions;
    }

    pub fn socket(&self, address: SocketAddr) -> SimulatedSocket {
        SimulatedSocket {
            network: self.clone(),
            address,
        }
    }

    pub fn advance(&self, time: Duration) {
        self.lock().now += time;
    }

    /// How many bytes were sent altogether.
    pub fn bytes(&self) -> u64 {
        self.lock().bytes
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    /// From 0 to 1.
    fn random(&mut self) -> f32 {
        // SplitMix64.
        self.random = self.random.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.random;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 40) as f32 / (1 << 24) as f32
    }
}

/// One of the addresses in a [`SimulatedNetwork`].
pub struct SimulatedSocket {
    network: SimulatedNetwork,
    address: SocketAddr,
}

impl Transport for SimulatedSocket {
    fn send(&mut self, to: SocketAddr, packet: &[u8]) {
        let mut state = self.network.lock();
        state.bytes += packet.len() as u64;
        let Conditions {
            latency,
            jitter,
            loss,
            duplicates,
        } = state.conditions;
        let copies = match state.random() {
            random if random < loss => 0,
            _ if state.random() < duplicates => 2,
            _ => 1,
        };
        for _ in 0..copies {
            let arrival = state.now + latency + jitter.mul_f32(state.random());
            state.count += 1;
            let key = (arrival, state.count);
            let packet = Packet {
                from: self.address,
                to,
                contents: packet.to_vec(),
            };
            state.packets.insert(key, packet);
        }
    }

    fn receive(&mut self) -> Option<(SocketAddr, Vec<u8>)> {
        let mut state = self.network.lock();
        let now = state.now;
        let arrived = state.packets.range(..=(now, u64::MAX));
        let mut own = arrived.filter(|(_, packet)| packet.to == self.address);
        let key = *own.next()?.0;
        drop(own);
        let packet = state.packets.remove(&key)?;
        Some((packet.from, packet.contents))
    }
}
