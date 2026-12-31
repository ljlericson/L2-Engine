//! The computer that decides about everything.

use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    time::Duration,
};

use glam::{Quat, Vec3};
use l2_ecs::{Entity, World};
use l2_net::{
    GuestId, Host, HostConfig, HostEvent, MAX_DATAGRAM, MAX_MESSAGE, Transport,
    wire::{self, Error, Reader, Writer},
};

use super::{
    HostOptions, INTERVAL, Inbox, Info, MultiplayerEvent, NetId, Parts, Player, PlayerData,
    PlayerId, Spawned, To, ToGuest, ToHost, controller, encode, explain, state, tidy_name,
};
use crate::{
    Transform,
    character::{Command, Control},
    hierarchy::{Parent, lineage},
    scene::{SceneId, remote::Prefabs},
    time::FIXED_DELTA,
};

/// How many datagrams a guest gets at once at most. If there is more to say, some entities
/// have to wait for the next time.
const MAX_DATAGRAMS: usize = 4;
/// How many fixed updates to wait for an answer, in addition to the time that it needs.
const PATIENCE: u32 = 8;
const PING_INTERVAL: u32 = 60;

pub struct HostSide {
    net: Host,
    pub port: u16,
    /// A random number, see [`Info`].
    game: u64,
    max_players: usize,
    scene: SceneId,
    /// Starts with the host.
    pub players: Vec<Player>,
    guests: BTreeMap<PlayerId, Guest>,
    pub inbox: Inbox,
    pub events: Vec<MultiplayerEvent>,
    outbox: Vec<(To, Vec<u8>)>,
    /// How many fixed updates there were.
    tick: u32,
    ids: BTreeMap<Entity, Known>,
    entities: BTreeMap<NetId, Entity>,
    last_id: u32,
    prefabs: Option<Prefabs>,
    /// The mirrored components of entities that have one, as text.
    components: BTreeMap<(NetId, usize), String>,
    /// What the guests know about the players.
    told: Vec<PlayerData>,
    /// Whether it was already mentioned that something is too large.
    warned: bool,
}

struct Known {
    id: NetId,
    parent: Option<Entity>,
}

/// Someone on another computer.
#[derive(Default)]
struct Guest {
    /// Whether the scene is on its way.
    has_scene: bool,
    seen: BTreeMap<NetId, Seen>,
    /// Which entities were in a datagram, by its number, with the tick.
    datagrams: BTreeMap<u32, (u32, Vec<NetId>)>,
    inputs: Inputs,
}

type Bytes = Rc<[u8]>;

/// What a guest knows about an entity.
struct Seen {
    /// The last state that has arrived for certain.
    arrived: Bytes,
    /// Those after it, with the number of their datagram.
    sent: Vec<(u32, Bytes)>,
    tick: u32,
}

/// What a guest wants its character to do.
#[derive(Default)]
struct Inputs {
    waiting: BTreeMap<u32, Input>,
    /// The number of the last one that was done.
    last: u32,
    /// How many were left over at least, recently.
    spare: usize,
    /// For how many fixed updates that was measured.
    measured: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Input {
    pub command: Command,
    pub look: (f32, f32),
}

impl Input {
    /// Movement is sent in fractions of a meter per second.
    const PRECISION: f32 = 256.0;

    /// Both sides have to do exactly the same.
    pub fn rounded(command: Command, look: (f32, f32)) -> Self {
        let mut writer = Writer::default();
        Self { command, look }.write(&mut writer);
        let bytes = writer.into_bytes();
        Self::read(&mut Reader::new(&bytes)).expect("this was just written")
    }

    pub fn write(&self, writer: &mut Writer) {
        let Command {
            movement,
            jump,
            crouch,
        } = self.command;
        writer.u8(u8::from(jump) | u8::from(crouch) << 1);
        for value in [movement.x, movement.z] {
            // Nobody walks faster than this.
            let value = value.clamp(-100.0, 100.0) * Self::PRECISION;
            writer.signed(value.round() as i64);
        }
        for angle in [self.look.0, self.look.1] {
            let share = (angle / std::f32::consts::TAU).rem_euclid(1.0);
            writer.bytes(&((share * 65536.0) as u32 as u16).to_le_bytes());
        }
    }

    pub fn read(reader: &mut Reader) -> Result<Self, Error> {
        let flags = reader.u8()?;
        let most = (100.0 * Self::PRECISION) as i64;
        let mut speed = || Ok(reader.signed()?.clamp(-most, most) as f32 / Self::PRECISION);
        let movement = Vec3::new(speed()?, 0.0, speed()?);
        let mut angle = || {
            let bytes = reader.bytes(2)?;
            let share = f32::from(u16::from_le_bytes([bytes[0], bytes[1]])) / 65536.0;
            // From -π to π.
            Ok((share - (share + 0.5).floor()) * std::f32::consts::TAU)
        };
        Ok(Self {
            command: Command {
                movement,
                jump: flags & 1 != 0,
                crouch: flags & 2 != 0,
            },
            look: (angle()?, angle()?),
        })
    }
}

impl Inputs {
    /// How many fixed updates pass before a command that was waiting for too long is noticed.
    const MEASURE: u32 = 60;

    fn receive(&mut self, datagram: &[u8]) -> Result<(), Error> {
        let mut reader = Reader::new(datagram);
        let first = u32::try_from(reader.number()?).map_err(|_| Error::Invalid)?;
        for number in first.. {
            if reader.is_empty() {
                break;
            }
            let input = Input::read(&mut reader)?;
            if number > self.last {
                self.waiting.insert(number, input);
            }
        }
        while self.waiting.len() > 60 {
            self.waiting.pop_first();
        }
        Ok(())
    }

    /// What to do in the next fixed update. Usually this is one input. But if the network is
    /// uneven, there can be none, and more later.
    fn take(&mut self) -> Vec<Input> {
        let mut inputs = Vec::new();
        let mut take = |waiting: &mut BTreeMap<_, _>, last: &mut u32| {
            if let Some((number, input)) = waiting.pop_first() {
                *last = number;
                inputs.push(input);
            }
        };
        take(&mut self.waiting, &mut self.last);
        self.spare = match self.measured {
            0 => self.waiting.len(),
            _ => self.spare.min(self.waiting.len()),
        };
        self.measured += 1;
        if self.measured >= Self::MEASURE {
            self.measured = 0;
            // One of them only makes everything late. Doing this rarely also means that
            // nobody becomes faster by sending more.
            if self.spare > 1 {
                take(&mut self.waiting, &mut self.last);
            }
        }
        inputs
    }
}

impl HostSide {
    pub fn new(
        transport: impl Transport + 'static,
        protocol: u64,
        port: u16,
        scene: SceneId,
        options: HostOptions,
    ) -> Self {
        let config = HostConfig {
            protocol,
            max_guests: options.max_players.saturating_sub(1),
            info: Vec::new(),
        };
        let host = Player {
            id: PlayerId::HOST,
            name: tidy_name(&options.name),
            ping: Duration::ZERO,
            character: None,
            look: (0.0, 0.0),
        };
        let random = std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), 0);
        let mut side = Self {
            net: Host::new(transport, config),
            port,
            game: random,
            max_players: options.max_players,
            scene,
            players: vec![host],
            guests: BTreeMap::new(),
            inbox: Inbox::new(),
            events: Vec::new(),
            outbox: Vec::new(),
            tick: 0,
            ids: BTreeMap::new(),
            entities: BTreeMap::new(),
            last_id: 0,
            prefabs: None,
            components: BTreeMap::new(),
            told: Vec::new(),
            warned: false,
        };
        side.update_info();
        side
    }

    fn update_info(&mut self) {
        let info = Info {
            game: self.game,
            name: self.players[0].name.clone(),
            players: self.players.len() as u32,
            max_players: self.max_players as u32,
        };
        self.net.set_info(encode(&info));
    }

    pub fn set_scene(&mut self, scene: SceneId) {
        self.scene = scene;
        // Numbers are never used again, so nobody can mix them up.
        self.ids.clear();
        self.entities.clear();
        self.components.clear();
        self.prefabs = None;
        for guest in self.guests.values_mut() {
            guest.has_scene = false;
            guest.seen.clear();
            guest.datagrams.clear();
        }
        for player in &mut self.players {
            player.character = None;
        }
    }

    pub fn set_character(&mut self, player: PlayerId, character: Option<Entity>) {
        if let Some(player) = self.players.iter_mut().find(|known| known.id == player) {
            player.character = character;
        }
    }

    pub fn net_id(&self, entity: Entity) -> Option<NetId> {
        Some(self.ids.get(&entity)?.id)
    }

    pub fn entity(&self, id: NetId) -> Option<Entity> {
        self.entities.get(&id).copied()
    }

    /// The message leaves after what has happened to the scene until then.
    pub fn send(&mut self, to: To, contents: Vec<u8>) {
        self.outbox.push((to, contents));
    }

    pub fn kick(&mut self, player: PlayerId, reason: &str) {
        self.net.kick(GuestId(player.0), reason);
        self.remove(player);
    }

    fn remove(&mut self, id: PlayerId) {
        self.guests.remove(&id);
        if let Some(i) = self
            .players
            .iter()
            .skip(1)
            .position(|player| player.id == id)
        {
            let player = self.players.remove(i + 1);
            self.events.push(MultiplayerEvent::Left(id, player.name));
            self.update_info();
        }
    }

    fn post(&mut self, player: PlayerId, message: &ToGuest) {
        self.post_bytes(player, &encode(message));
    }

    fn post_bytes(&mut self, player: PlayerId, bytes: &[u8]) {
        if bytes.len() > MAX_MESSAGE {
            log::error!("player {} left, because a message is too large", player.0);
            self.kick(player, "the scene is too large");
            return;
        }
        self.net.send(GuestId(player.0), bytes);
    }

    /// Those who have the scene.
    fn audience(&self) -> Vec<PlayerId> {
        let guests = self.guests.iter().filter(|(_, guest)| guest.has_scene);
        guests.map(|(id, _)| *id).collect()
    }

    fn broadcast(&mut self, message: &ToGuest) {
        let bytes = encode(message);
        for player in self.audience() {
            self.post_bytes(player, &bytes);
        }
    }

    pub fn receive(&mut self, now: Duration) {
        for event in self.net.update(now) {
            match event {
                HostEvent::Joined(guest, data) => {
                    let id = PlayerId(guest.0);
                    let name = wire::from_bytes::<String>(&data).unwrap_or_default();
                    self.welcome(id, &tidy_name(&name));
                }
                HostEvent::Left(guest, reason) => {
                    let id = PlayerId(guest.0);
                    log::info!("player {} left: {}", id.0, explain(&reason));
                    self.remove(id);
                }
                HostEvent::Message(guest, bytes) => {
                    let id = PlayerId(guest.0);
                    match wire::from_bytes(&bytes) {
                        Ok(ToHost::Game { tick, contents }) => {
                            let delay = (self.tick as f32 - tick) * FIXED_DELTA;
                            // Not a number becomes 0.
                            let delay = delay.max(0.0).min(0.5);
                            self.inbox.push((id, delay, contents));
                        }
                        Err(_) => self.kick(id, "the connection is broken"),
                    }
                }
                HostEvent::Datagram(guest, bytes) => {
                    if let Some(guest) = self.guests.get_mut(&PlayerId(guest.0))
                        && let Err(error) = guest.inputs.receive(&bytes)
                    {
                        log::debug!("an input makes no sense: {error}");
                    }
                }
                HostEvent::Delivered(guest, number) => {
                    if let Some(guest) = self.guests.get_mut(&PlayerId(guest.0)) {
                        guest.delivered(number);
                    }
                }
            }
        }
        for player in &mut self.players {
            let ping = self.net.round_trip(GuestId(player.id.0));
            player.ping = ping.unwrap_or_default();
        }
    }

    fn welcome(&mut self, id: PlayerId, name: &str) {
        let taken = |name: &str| self.players.iter().any(|player| player.name == name);
        let mut unique = name.to_owned();
        for i in 2.. {
            if !taken(&unique) {
                break;
            }
            unique = format!("{name} ({i})");
        }
        self.players.push(Player {
            id,
            name: unique,
            ping: Duration::ZERO,
            character: None,
            look: (0.0, 0.0),
        });
        self.guests.insert(id, Guest::default());
        self.post(id, &ToGuest::Welcome(id));
        self.events.push(MultiplayerEvent::Joined(id));
        self.update_info();
    }

    /// Does what the guests want.
    pub fn move_characters(&mut self, world: &World) {
        for player in &mut self.players {
            let Some(guest) = self.guests.get_mut(&player.id) else {
                continue;
            };
            let inputs = guest.inputs.take();
            let Some(mut character) = player.character.and_then(|e| controller(world, e)) else {
                continue;
            };
            let commands = inputs.iter().map(|input| input.command).collect();
            character.control = Control::Remote(commands);
            drop(character);
            if let Some(input) = inputs.last() {
                player.look = input.look;
                let transform = player.character.and_then(|e| world.get_mut::<Transform>(e));
                if let Some(mut transform) = transform {
                    transform.rotation = Quat::from_rotation_y(input.look.0);
                }
            }
        }
    }

    /// Tells everyone what has happened.
    pub fn share(&mut self, parts: &Parts, mirrored: &[String]) {
        self.tick += 1;
        self.share_changes(parts);
        self.share_scene(parts);
        self.share_players();
        if self.tick % 6 == 0 {
            self.share_components(parts, mirrored);
        }
        for (to, contents) in std::mem::take(&mut self.outbox) {
            let message = encode(&ToGuest::Game(contents));
            for player in self.audience() {
                let meant = match to {
                    To::Host => false,
                    To::Player(id) => id == player,
                    To::Guests => true,
                    To::GuestsExcept(id) => id != player,
                };
                if meant {
                    self.post_bytes(player, &message);
                }
            }
        }
        if self.tick % INTERVAL == 0 && !self.guests.is_empty() {
            self.share_states(parts.world);
        }
    }

    /// Finds out which entities are new or gone.
    fn share_changes(&mut self, parts: &Parts) {
        let world = &*parts.world;
        let found = parts.scenes.shared_entities(self.scene, world);
        let set: BTreeSet<_> = found.iter().copied().collect();
        let parent = |entity| world.get::<Parent>(entity).map(|parent| parent.0);
        // What was attached to something else counts as another one.
        let moved = |entity: Entity| {
            let known = self.ids.get(&entity);
            known.is_some_and(|known| known.parent != parent(entity))
        };
        let gone: Vec<_> = self
            .ids
            .iter()
            .filter(|(entity, _)| !set.contains(entity) || lineage(world, **entity).any(moved))
            .map(|(entity, known)| (*entity, known.id))
            .collect();
        for (entity, id) in &gone {
            self.ids.remove(entity);
            self.entities.remove(id);
            for guest in self.guests.values_mut() {
                guest.seen.remove(id);
            }
        }
        if !gone.is_empty() {
            let gone_ids: BTreeSet<_> = gone.iter().map(|(_, id)| *id).collect();
            self.components.retain(|(id, _), _| !gone_ids.contains(id));
            self.broadcast(&ToGuest::Despawn(gone_ids.into_iter().collect()));
        }

        let is_new = |entity: &Entity| !self.ids.contains_key(entity);
        let new: BTreeSet<_> = found.iter().copied().filter(is_new).collect();
        if new.is_empty() {
            return;
        }
        if self.audience().is_empty() {
            for entity in new {
                self.add(entity, world);
            }
            return;
        }
        let roots = new.iter().copied();
        let roots = roots.filter(|e| parent(*e).is_none_or(|parent| !new.contains(&parent)));
        let roots: Vec<_> = roots.collect();
        let (scenes, library) = (&*parts.scenes, &*parts.resources.library);
        if self.prefabs.is_none() {
            self.prefabs = scenes.share_prefabs(self.scene, library);
        }
        let Some(prefabs) = &self.prefabs else {
            return;
        };
        let shared = scenes.share_entities(self.scene, &roots, found, prefabs, world, library);
        for (root, (text, entities)) in roots.into_iter().zip(shared) {
            for entity in &entities {
                self.add(*entity, world);
            }
            let spawned = self.describe(text, &entities, world);
            for guest in self.guests.values_mut().filter(|guest| guest.has_scene) {
                guest.learn(&spawned);
            }
            // It could be attached to something that others cannot see.
            let parent = parent(root).and_then(|parent| self.net_id(parent));
            self.broadcast(&ToGuest::Spawn { parent, spawned });
        }
    }

    fn add(&mut self, entity: Entity, world: &World) {
        self.last_id += 1;
        let id = NetId(self.last_id);
        let parent = world.get::<Parent>(entity).map(|parent| parent.0);
        self.ids.insert(entity, Known { id, parent });
        self.entities.insert(id, entity);
    }

    fn describe(&self, text: String, entities: &[Entity], world: &World) -> Spawned {
        Spawned {
            text,
            entities: entities.iter().filter_map(|e| self.net_id(*e)).collect(),
            tick: self.tick,
            states: entities.iter().map(|e| state::write(world, *e)).collect(),
        }
    }

    /// Those who are new get the whole scene.
    fn share_scene(&mut self, parts: &Parts) {
        if self.guests.values().all(|guest| guest.has_scene) {
            return;
        }
        let shared = parts
            .scenes
            .share(self.scene, parts.world, parts.resources.library);
        let Some((text, entities)) = shared else {
            return;
        };
        let spawned = self.describe(text, &entities, parts.world);
        let mut new = Vec::new();
        for (id, guest) in self.guests.iter_mut().filter(|(_, guest)| !guest.has_scene) {
            guest.has_scene = true;
            guest.learn(&spawned);
            new.push(*id);
        }
        let message = encode(&ToGuest::Scene(spawned));
        log::info!("the scene is on its way: {} KB", message.len() / 1024);
        for player in new {
            self.post_bytes(player, &message);
        }
        self.told.clear();
    }

    fn share_players(&mut self) {
        let is_time = self.tick % PING_INTERVAL == 0;
        let players = self.players.iter().map(|player| {
            let ping = player.ping.as_millis() as u32;
            let told = self.told.iter().find(|told| told.id == player.id);
            PlayerData {
                id: player.id,
                name: player.name.clone(),
                ping: told.filter(|_| !is_time).map_or(ping, |told| told.ping),
                character: player.character.and_then(|entity| self.net_id(entity)),
            }
        });
        let players: Vec<_> = players.collect();
        if players != self.told {
            self.told.clone_from(&players);
            self.broadcast(&ToGuest::Players(players));
        }
    }

    fn share_components(&mut self, parts: &Parts, mirrored: &[String]) {
        let mut changes = Vec::new();
        for (i, name) in mirrored.iter().enumerate() {
            for (id, entity) in &self.entities {
                let (world, library) = (&*parts.world, &*parts.resources.library);
                let scenes = &parts.scenes;
                let text = scenes.component_text(self.scene, name, *entity, world, library);
                let known = self.components.get(&(*id, i));
                if text.as_ref() != known {
                    changes.push((*id, i, text));
                }
            }
        }
        for (entity, i, value) in changes {
            match &value {
                Some(value) => self.components.insert((entity, i), value.clone()),
                None => self.components.remove(&(entity, i)),
            };
            let name = mirrored[i].clone();
            self.broadcast(&ToGuest::Component {
                entity,
                name,
                value,
            });
        }
    }

    fn share_states(&mut self, world: &World) {
        let states = self.entities.iter();
        let states = states.map(|(id, entity)| (*id, state::write(world, *entity).into()));
        let mut states: BTreeMap<NetId, Bytes> = states.collect();
        states.retain(|id, state| {
            let fits = state.len() < MAX_DATAGRAM - 100;
            if !fits && !self.warned {
                log::warn!(
                    "entity {} is not mirrored, since it has too many bones",
                    id.0
                );
                self.warned = true;
            }
            fits
        });
        for player in &self.players {
            let guest = self.guests.get_mut(&player.id);
            let Some(guest) = guest.filter(|guest| guest.has_scene) else {
                continue;
            };
            let waited = player.ping.as_secs_f32() / FIXED_DELTA;
            let patience = waited as u32 + PATIENCE;
            let needed = guest.needed(&states, self.tick, patience);

            let mut header = Writer::default();
            header.u32(self.tick);
            header.number(guest.inputs.last.into());
            let character = player.character.and_then(|entity| {
                let id = self.ids.get(&entity)?.id;
                let feet = world.get::<Transform>(entity)?.translation;
                Some((id, controller(world, entity)?.motion(feet)))
            });
            header.number(character.map_or(0, |(id, _)| id.0.into()));
            if let Some((_, motion)) = character {
                state::write_motion(&mut header, &motion);
            }

            let mut needed = needed.into_iter().peekable();
            for i in 0..MAX_DATAGRAMS {
                if i > 0 && needed.peek().is_none() {
                    break;
                }
                let mut datagram = header.clone();
                let mut included = Vec::new();
                while let Some(id) = needed.peek() {
                    let state = &states[id];
                    if datagram.len() + state.len() + 5 > MAX_DATAGRAM {
                        break;
                    }
                    datagram.number(id.0.into());
                    datagram.bytes(state);
                    included.push(*id);
                    needed.next();
                }
                let guest_id = GuestId(player.id.0);
                let bytes = datagram.into_bytes();
                let Some(number) = self.net.send_datagram(guest_id, &bytes) else {
                    break;
                };
                for id in &included {
                    if let Some(seen) = guest.seen.get_mut(id) {
                        seen.sent.push((number, states[id].clone()));
                        seen.tick = self.tick;
                    }
                }
                guest.datagrams.insert(number, (self.tick, included));
            }
        }
    }

    pub fn flush(&mut self) {
        self.net.flush();
    }
}

impl Guest {
    /// It gets these entities for certain.
    fn learn(&mut self, spawned: &Spawned) {
        for (id, state) in spawned.entities.iter().zip(&spawned.states) {
            let seen = Seen {
                arrived: state.as_slice().into(),
                sent: Vec::new(),
                tick: spawned.tick,
            };
            self.seen.insert(*id, seen);
        }
    }

    fn delivered(&mut self, number: u32) {
        let Some((_, entities)) = self.datagrams.remove(&number) else {
            return;
        };
        for id in entities {
            let Some(seen) = self.seen.get_mut(&id) else {
                continue;
            };
            if let Some(i) = seen.sent.iter().position(|(sent, _)| *sent == number) {
                // Those before it are outdated.
                let (_, state) = seen.sent.drain(..=i).next_back().expect("there is one");
                seen.arrived = state;
            }
        }
    }

    /// What the guest does not know yet, starting with what has waited for the longest time.
    fn needed(&mut self, states: &BTreeMap<NetId, Bytes>, tick: u32, patience: u32) -> Vec<NetId> {
        // No answer will come for these.
        self.datagrams.retain(|_, (sent, _)| tick - *sent < 600);
        let mut needed = Vec::new();
        for (id, state) in states {
            let Some(seen) = self.seen.get_mut(id) else {
                continue;
            };
            let overdue = tick - seen.tick > patience;
            let needs = match seen.sent.last() {
                Some((_, sent)) => sent != state || overdue,
                None => seen.arrived != *state,
            };
            if needs {
                needed.push((seen.tick, *id));
            }
            // If the connection is bad, this would grow.
            if seen.sent.len() > 64 {
                seen.sent.remove(0);
            }
        }
        needed.sort();
        needed.into_iter().map(|(_, id)| id).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(speed: f32) -> Input {
        let command = Command {
            movement: Vec3::X * speed,
            ..Default::default()
        };
        Input::rounded(command, (0.0, 0.0))
    }

    /// Sends the given numbers.
    fn send(inputs: &mut Inputs, numbers: std::ops::RangeInclusive<u32>) {
        let mut writer = Writer::default();
        writer.number((*numbers.start()).into());
        for number in numbers {
            input(number as f32).write(&mut writer);
        }
        inputs.receive(&writer.into_bytes()).unwrap();
    }

    #[test]
    fn inputs_stay_the_same_after_rounding() {
        let command = Command {
            movement: Vec3::new(1.234_567, 5.0, -5.6),
            jump: true,
            crouch: false,
        };
        let rounded = Input::rounded(command, (3.0, -1.5));
        assert!((rounded.command.movement - Vec3::new(1.234_567, 0.0, -5.6)).length() < 0.005);
        assert!((rounded.look.0 - 3.0).abs() < 1e-3 && (rounded.look.1 + 1.5).abs() < 1e-3);
        assert!(rounded.command.jump && !rounded.command.crouch);
        assert_eq!(
            Input::rounded(rounded.command, rounded.look).command,
            rounded.command
        );
    }

    #[test]
    fn every_input_is_done_once_and_in_order() {
        let mut inputs = Inputs::default();
        send(&mut inputs, 1..=2);
        send(&mut inputs, 1..=3);
        assert_eq!(inputs.take(), [input(1.0)]);
        send(&mut inputs, 1..=3);
        assert_eq!(inputs.take(), [input(2.0)]);
        assert_eq!(inputs.take(), [input(3.0)]);
        assert_eq!(inputs.take(), []);
        assert_eq!(inputs.last, 3);
        // The fourth got lost.
        send(&mut inputs, 5..=5);
        assert_eq!(inputs.take(), [input(5.0)]);
    }

    #[test]
    fn sending_more_does_not_make_anyone_faster() {
        let mut inputs = Inputs::default();
        let mut done = 0;
        for i in 0..600 {
            send(&mut inputs, i * 3 + 1..=i * 3 + 3);
            done += inputs.take().len();
        }
        assert!(done <= 610, "{done}");
    }

    #[test]
    fn inputs_do_not_wait_for_long() {
        let mut inputs = Inputs::default();
        // There was an interruption.
        for i in 0..1200 {
            if !(100..110).contains(&i) {
                send(&mut inputs, (i + 1_u32).saturating_sub(12).max(1)..=i + 1);
            }
            inputs.take();
        }
        assert!(inputs.waiting.len() <= 1, "{}", inputs.waiting.len());
    }
}
