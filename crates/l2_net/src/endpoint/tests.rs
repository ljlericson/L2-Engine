use super::{guest::State, *};
use crate::{Conditions, Search, SimulatedNetwork, SimulatedSocket};

const TICK: Duration = Duration::from_micros(16_667);
const BAD: Conditions = Conditions {
    latency: Duration::from_millis(60),
    jitter: Duration::from_millis(40),
    loss: 0.2,
    duplicates: 0.1,
};

fn address(number: u8) -> SocketAddr {
    SocketAddr::from(([10, 0, 0, number], 4000))
}

struct World {
    network: SimulatedNetwork,
    now: Duration,
    host: Host,
    guests: Vec<Guest>,
    host_events: Vec<HostEvent>,
    guest_events: Vec<Vec<GuestEvent>>,
}

fn config() -> HostConfig {
    HostConfig {
        protocol: 7,
        max_guests: 2,
        info: b"a game".to_vec(),
    }
}

impl World {
    fn new(conditions: Conditions, guests: u8) -> Self {
        let network = SimulatedNetwork::new(conditions);
        let mut world = Self {
            host: Host::new(network.socket(address(1)), config()),
            network,
            now: Duration::from_secs(100),
            guests: Vec::new(),
            host_events: Vec::new(),
            guest_events: Vec::new(),
        };
        for i in 0..guests {
            world.add(i + 2, 7);
        }
        world
    }

    fn add(&mut self, number: u8, protocol: u64) {
        let socket = self.network.socket(address(number));
        let guest = Guest::new(socket, address(1), protocol, vec![number]);
        self.guests.push(guest);
        self.guest_events.push(Vec::new());
    }

    fn step(&mut self) {
        self.now += TICK;
        self.network.advance(TICK);
        self.host_events.extend(self.host.update(self.now));
        self.host.flush();
        for (guest, events) in self.guests.iter_mut().zip(&mut self.guest_events) {
            events.extend(guest.update(self.now));
            guest.flush();
        }
    }

    fn run(&mut self, seconds: f32) {
        for _ in 0..(seconds * 60.0) as u32 {
            self.step();
        }
    }

    fn messages(&self, guest: usize) -> Vec<&[u8]> {
        let events = self.guest_events[guest].iter();
        events
            .filter_map(|event| match event {
                GuestEvent::Message(bytes) => Some(&bytes[..]),
                _ => None,
            })
            .collect()
    }
}

fn long(seed: usize, length: usize) -> Vec<u8> {
    (0..length)
        .map(|i| (i * 31 + i / 251 + seed) as u8)
        .collect()
}

#[test]
fn guests_join_and_leave() {
    let mut world = World::new(Conditions::default(), 2);
    world.run(0.2);
    assert!(world.guests.iter().all(Guest::is_connected));
    let joined = |id, data| HostEvent::Joined(GuestId(id), vec![data]);
    assert_eq!(world.host_events, [joined(1, 2), joined(2, 3)]);

    world.host_events.clear();
    world.guests[0].leave();
    world.run(0.1);
    let left = HostEvent::Left(GuestId(1), LeaveReason::Left);
    assert_eq!(world.host_events, [left]);

    world.host.kick(GuestId(2), "no reason");
    world.run(0.1);
    let kicked = GuestEvent::Left(LeaveReason::Kicked("no reason".into()));
    assert_eq!(world.guest_events[1].last(), Some(&kicked));
    assert_eq!(world.host.guests().count(), 0);
}

#[test]
fn guests_learn_why_they_cannot_join() {
    let mut world = World::new(Conditions::default(), 2);
    world.run(0.2);
    world.add(9, 7);
    world.add(10, 8);
    world.run(0.2);
    let left = |reason| [GuestEvent::Left(reason)];
    assert_eq!(world.guest_events[2], left(LeaveReason::Full));
    assert_eq!(world.guest_events[3], left(LeaveReason::Version));

    // Nobody is there at all.
    let socket = world.network.socket(address(20));
    world
        .guests
        .push(Guest::new(socket, address(99), 7, Vec::new()));
    world.guest_events.push(Vec::new());
    world.run(9.0);
    assert_eq!(world.guest_events[4], left(LeaveReason::TimedOut));
}

#[test]
fn messages_arrive_in_order_through_a_bad_network() {
    let mut world = World::new(BAD, 2);
    world.run(4.0);
    assert!(world.guests.iter().all(Guest::is_connected));
    // Which of them was first depends on the network.
    let [first, second] = [2, 3].map(|number| {
        let id = world.host_events.iter().find_map(|event| match event {
            HostEvent::Joined(guest, data) if data == &[number] => Some(*guest),
            _ => None,
        });
        id.unwrap()
    });
    let mut expected = Vec::new();
    for i in 0..200 {
        let message = long(i, i * i % 5000);
        world.host.send(first, &message);
        world.guests[1].send(&message);
        expected.push(message);
        world.step();
    }
    world.run(30.0);
    assert_eq!(world.messages(0).len(), expected.len());
    assert!(world.messages(0) == expected);
    let received: Vec<_> = world
        .host_events
        .iter()
        .filter_map(|event| match event {
            HostEvent::Message(guest, bytes) => Some((*guest, &bytes[..])),
            _ => None,
        })
        .collect();
    let expected = expected.iter().map(|bytes| (second, &bytes[..]));
    assert!(received.into_iter().eq(expected));
}

#[test]
fn large_messages_do_not_take_long() {
    let conditions = Conditions {
        latency: Duration::from_millis(30),
        loss: 0.01,
        ..Conditions::default()
    };
    let mut world = World::new(conditions, 1);
    world.run(1.0);
    let message = long(5, 1_000_000);
    world.host.send(GuestId(1), &message);
    let start = world.now;
    while world.messages(0).is_empty() {
        world.step();
        assert!(world.now - start < Duration::from_secs(10));
    }
    assert!(world.messages(0) == [message]);
    println!("1 MB took {:?}", world.now - start);
    world.run(0.5);
    assert_eq!(world.host.waiting(GuestId(1)), 0);
}

#[test]
fn datagrams_arrive_at_most_once() {
    let mut world = World::new(BAD, 1);
    world.run(3.0);
    let mut numbers = Vec::new();
    for i in 0..600_u32 {
        numbers.push(
            world
                .host
                .send_datagram(GuestId(1), &i.to_le_bytes())
                .unwrap(),
        );
        world.step();
    }
    world.run(1.0);
    let mut received: Vec<u32> = world.guest_events[0]
        .iter()
        .filter_map(|event| match event {
            GuestEvent::Datagram(bytes) => Some(u32::from_le_bytes(bytes[..].try_into().unwrap())),
            _ => None,
        })
        .collect();
    received.sort();
    let count = received.len();
    received.dedup();
    assert_eq!(received.len(), count);
    assert!((400..560).contains(&count), "{count} arrived");

    // The host learns about most of them, and never about one that has not arrived.
    let mut known = 0;
    for event in &world.host_events {
        if let HostEvent::Delivered(_, number) = event {
            let i = numbers.iter().position(|other| other == number).unwrap() as u32;
            assert!(received.contains(&i));
            known += 1;
        }
    }
    assert!(known > count * 9 / 10, "{known} of {count}");
}

#[test]
fn round_trips_are_measured() {
    let conditions = Conditions {
        latency: Duration::from_millis(50),
        ..Conditions::default()
    };
    let mut world = World::new(conditions, 1);
    world.run(5.0);
    let measured = [
        world.guests[0].round_trip(),
        world.host.round_trip(GuestId(1)).unwrap(),
    ];
    for time in measured {
        assert!((100..145).contains(&time.as_millis()), "{time:?}");
    }
}

#[test]
fn nothing_happening_takes_little_bandwidth() {
    let mut world = World::new(Conditions::default(), 1);
    world.run(1.0);
    let before = world.network.bytes();
    world.run(10.0);
    let rate = (world.network.bytes() - before) / 10;
    assert!(rate < 250, "{rate} bytes per second");
}

#[test]
fn lost_connections_end() {
    let mut world = World::new(Conditions::default(), 1);
    world.run(0.5);
    world.network.set_conditions(Conditions {
        loss: 1.0,
        ..Conditions::default()
    });
    world.host.send(GuestId(1), b"lost");
    world.run(10.0);
    assert!(world.guests[0].is_connected());
    // It was only an interruption.
    world.network.set_conditions(Conditions::default());
    world.run(3.0);
    assert_eq!(world.messages(0), [b"lost"]);

    world.network.set_conditions(Conditions {
        loss: 1.0,
        ..Conditions::default()
    });
    world.run(16.0);
    let left = GuestEvent::Left(LeaveReason::TimedOut);
    assert_eq!(world.guest_events[0].last(), Some(&left));
    let left = HostEvent::Left(GuestId(1), LeaveReason::TimedOut);
    assert_eq!(world.host_events.last(), Some(&left));
}

#[test]
fn someone_who_starts_again_gets_a_new_connection() {
    let mut world = World::new(Conditions::default(), 1);
    world.run(0.2);
    // Crashed, so there was no goodbye.
    world.guests[0].state = State::Left;
    world.guests.clear();
    world.guest_events.clear();
    world.add(2, 7);
    world.run(0.2);
    assert!(world.guests[0].is_connected());
    let left = HostEvent::Left(GuestId(1), LeaveReason::Left);
    let joined = HostEvent::Joined(GuestId(2), vec![2]);
    assert_eq!(world.host_events[1..], [left, joined]);
}

fn receive_all(socket: &mut SimulatedSocket) -> Vec<Vec<u8>> {
    std::iter::from_fn(|| socket.receive())
        .map(|(_, packet)| packet)
        .collect()
}

#[test]
fn strangers_cannot_do_anything() {
    let mut world = World::new(Conditions::default(), 1);
    world.run(0.2);
    let token = world.guests[0].token_for_tests();
    let mut stranger = world.network.socket(address(66));

    // Joins without having been asked for the cookie.
    let (nonce, cookie) = (1, 2);
    let data = Vec::new();
    stranger.send(
        address(1),
        &Packet::Join {
            nonce,
            cookie,
            data,
        }
        .to_bytes(),
    );
    // A question that is too small.
    let small = Packet::Hello { protocol: 7, nonce }.to_bytes();
    stranger.send(address(1), &small[..100]);
    // The right number, but from the wrong address.
    let mut packet = vec![GOODBYE];
    packet.extend(token.to_le_bytes());
    stranger.send(address(1), &packet);
    // Pretends to be the guest, but does not know the number.
    let mut liar = world.network.socket(address(2));
    packet[3] ^= 1;
    liar.send(address(1), &packet);
    // Just noise.
    let mut noise = 1_u32;
    for length in 0..300 {
        let mut bytes: Vec<u8> = (0..length)
            .map(|_| {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (noise >> 24) as u8
            })
            .collect();
        liar.send(address(1), &bytes);
        bytes.splice(0..0, MAGIC);
        stranger.send(address(1), &bytes);
    }
    world.run(0.2);
    assert_eq!(receive_all(&mut stranger), Vec::<Vec<u8>>::new());
    assert_eq!(world.host_events.len(), 1);
    assert!(world.guests[0].is_connected());
    assert_eq!(world.host.guests().count(), 1);

    // Someone who knows the number but talks nonsense is thrown out.
    let mut packet = vec![PACKET];
    packet.extend(token.to_le_bytes());
    packet.extend(1000_u32.to_le_bytes());
    packet.extend([0; 12]);
    packet.push(200);
    liar.send(address(1), &packet);
    world.run(0.2);
    let left = HostEvent::Left(GuestId(1), LeaveReason::Nonsense);
    assert_eq!(world.host_events.last(), Some(&left));
}

#[test]
fn old_packets_do_not_make_someone_join_again() {
    let mut world = World::new(Conditions::default(), 0);
    let mut socket = world.network.socket(address(2));
    let nonce = 5;
    socket.send(address(1), &Packet::Hello { protocol: 7, nonce }.to_bytes());
    world.run(0.1);
    let answer = Packet::from_bytes(&receive_all(&mut socket)[0]);
    let Some(Packet::Challenge { cookie, .. }) = answer else {
        panic!("there is no challenge")
    };
    let data = Vec::new();
    let join = Packet::Join {
        nonce,
        cookie,
        data,
    }
    .to_bytes();
    socket.send(address(1), &join);
    world.run(0.1);
    assert_eq!(world.host.guests().count(), 1);
    world.host.kick(GuestId(1), "");
    socket.send(address(1), &join);
    world.run(0.1);
    assert_eq!(world.host.guests().count(), 0);
}

#[test]
fn games_in_the_local_network_can_be_found() {
    let network = SimulatedNetwork::default();
    let here = SocketAddr::from(([127, 0, 0, 1], 4001));
    let mut host = Host::new(network.socket(here), config());
    let mut search = Search::new(network.socket(address(3)), 7, 4000..4003);
    let mut other = Search::new(network.socket(address(4)), 8, 4000..4003);
    let mut now = Duration::from_secs(1);
    for _ in 0..10 {
        network.advance(TICK);
        now += TICK;
        search.update(now);
        other.update(now);
        host.update(now);
    }
    let found = search.update(now);
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].address, &found[0].info[..]),
        (here, &b"a game"[..])
    );
    assert!(other.update(now).is_empty());
    assert!(search.update(now + Duration::from_secs(5)).is_empty());
}
