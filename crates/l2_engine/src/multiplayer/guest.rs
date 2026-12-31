//! A computer that shows what another one decides.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    net::SocketAddr,
    time::Duration,
};

use l2_ecs::{Commands, Entity, World};
use l2_net::{
    Guest, GuestEvent, Transport,
    wire::{self, Error, Reader, Writer},
};

use super::{
    INTERVAL, Inbox, Mirrored, MultiplayerEvent, NetId, Parts, Player, PlayerData, PlayerId,
    Spawned, ToGuest, ToHost, controller, encode, explain,
    host::Input,
    state::{self, State},
};
use crate::{
    ModelRenderer, PreviousTransform, Transform,
    animation::{Animator, Puppet},
    character::{Control, Motion},
    hierarchy::forget_movement,
    navigation::Navigator,
    physics::{BodyKind, Joint, RigidBody},
    ragdoll::{Ragdoll, RagdollState},
    scene::{Resources, SceneId},
};

/// How many fixed updates the guest is behind what it has heard. Then, the next state is
/// usually there already, even if one gets lost.
const DELAY: f64 = 6.0;
/// Each input is sent this often, as some get lost.
const REPEATS: usize = 10;
/// How many states can arrive before the entity that they are about.
const MAX_EARLY: usize = 4096;

pub struct GuestSide {
    net: Guest,
    pub id: PlayerId,
    pub players: Vec<Player>,
    /// Their characters may not be there yet.
    characters: BTreeMap<PlayerId, NetId>,
    pub inbox: Inbox,
    pub events: Vec<MultiplayerEvent>,
    scene: Option<SceneId>,
    entities: BTreeMap<NetId, Mirror>,
    ids: HashMap<Entity, NetId>,
    /// The highest number that was ever used.
    highest: NetId,
    /// States of entities that are not there yet.
    early: BTreeMap<NetId, Vec<(u32, State)>>,
    /// The time of the latest state.
    newest: u32,
    /// The time that is shown. Like `newest`, it counts the host's fixed updates.
    shown: f64,
    prediction: Prediction,
}

struct Mirror {
    entity: Entity,
    /// The one that is shown, and those that follow, with their times.
    states: VecDeque<(u32, State)>,
    /// Whether the last of them is shown completely.
    settled: bool,
}

/// Moves the guest's own character before the host knows about it.
#[derive(Default)]
struct Prediction {
    character: Option<NetId>,
    /// The number of the last input.
    number: u32,
    /// What was not confirmed yet, with the result.
    history: VecDeque<(u32, Input, Option<Motion>)>,
    /// Where the character was on the host, after an input.
    truth: Option<(u32, Motion)>,
    /// Whether the host has not said anything about this character yet.
    is_new: bool,
}

impl GuestSide {
    pub fn new(
        transport: impl Transport + 'static,
        host: SocketAddr,
        protocol: u64,
        name: String,
    ) -> Self {
        let name: String = name.chars().take(super::MAX_NAME).collect();
        Self {
            net: Guest::new(transport, host, protocol, encode(&name)),
            // Until the host says something else.
            id: PlayerId(u32::MAX),
            players: Vec::new(),
            characters: BTreeMap::new(),
            inbox: Inbox::new(),
            events: Vec::new(),
            scene: None,
            entities: BTreeMap::new(),
            ids: HashMap::new(),
            highest: NetId(0),
            early: BTreeMap::new(),
            newest: 0,
            shown: 0.0,
            prediction: Prediction::default(),
        }
    }

    pub fn has_scene(&self) -> bool {
        self.scene.is_some()
    }

    pub fn net_id(&self, entity: Entity) -> Option<NetId> {
        self.ids.get(&entity).copied()
    }

    pub fn entity(&self, id: NetId) -> Option<Entity> {
        Some(self.entities.get(&id)?.entity)
    }

    pub fn send(&mut self, contents: Vec<u8>) {
        let tick = self.shown as f32;
        self.net.send(&encode(&ToHost::Game { tick, contents }));
    }

    pub fn flush(&mut self) {
        self.net.flush();
    }

    /// Returns why the game is over, if it is.
    pub fn receive(&mut self, now: Duration, parts: &mut Parts) -> Option<String> {
        for event in self.net.update(now) {
            match event {
                GuestEvent::Joined | GuestEvent::Delivered(_) => {}
                GuestEvent::Left(reason) => return Some(explain(&reason)),
                GuestEvent::Message(bytes) => {
                    let message = wire::from_bytes(&bytes).map_err(|error| error.to_string());
                    if let Err(error) = message.and_then(|message| self.obey(message, parts)) {
                        return Some(error);
                    }
                }
                GuestEvent::Datagram(bytes) => {
                    if let Err(error) = self.read_states(&bytes) {
                        log::debug!("a state makes no sense: {error}");
                    }
                }
            }
        }
        // Characters can come after the players.
        for player in &mut self.players {
            let character = self.characters.get(&player.id);
            let character = character.and_then(|id| self.entities.get(id));
            player.character = character.map(|mirror| mirror.entity);
        }
        None
    }

    fn obey(&mut self, message: ToGuest, parts: &mut Parts) -> Result<(), String> {
        match message {
            ToGuest::Welcome(id) => self.id = id,
            ToGuest::Players(players) => self.update_players(players),
            ToGuest::Game(contents) => self.inbox.push((PlayerId::HOST, 0.0, contents)),
            ToGuest::Scene(spawned) => {
                if let Some(old) = self.scene.take() {
                    parts.scenes.unload(old, parts.world);
                }
                self.entities.clear();
                self.ids.clear();
                let (world, resources) = (&mut *parts.world, reborrow(&mut parts.resources));
                let loaded = parts.scenes.load_shared(&spawned.text, world, resources);
                let (scene, entities) = loaded.map_err(|error| error.to_string())?;
                self.scene = Some(scene);
                self.adopt(&spawned, &entities, parts.world)?;
                self.events.push(MultiplayerEvent::SceneLoaded(scene));
            }
            ToGuest::Spawn { parent, spawned } => {
                let scene = self.scene.ok_or("there is no scene")?;
                let parent = parent.and_then(|id| self.entity(id));
                let (world, resources) = (&mut *parts.world, reborrow(&mut parts.resources));
                let entities = parts
                    .scenes
                    .spawn_shared(scene, &spawned.text, parent, world, resources)
                    .map_err(|error| error.to_string())?;
                self.adopt(&spawned, &entities, parts.world)?;
            }
            ToGuest::Despawn(entities) => {
                for id in entities {
                    if let Some(mirror) = self.entities.remove(&id) {
                        self.ids.remove(&mirror.entity);
                        let _ = parts.world.despawn(mirror.entity);
                    }
                }
            }
            ToGuest::Component {
                entity,
                name,
                value,
            } => {
                let scene = self.scene.ok_or("there is no scene")?;
                if let Some(entity) = self.entity(entity) {
                    let (world, resources) = (&mut *parts.world, reborrow(&mut parts.resources));
                    let value = value.as_deref();
                    parts
                        .scenes
                        .set_component(scene, &name, value, entity, world, resources)?;
                }
            }
        }
        Ok(())
    }

    fn update_players(&mut self, players: Vec<PlayerData>) {
        let old = std::mem::take(&mut self.players);
        for player in &old {
            if !players.iter().any(|data| data.id == player.id) {
                let name = player.name.clone();
                self.events.push(MultiplayerEvent::Left(player.id, name));
            }
        }
        self.characters.clear();
        for data in players {
            if data.id != self.id && !old.iter().any(|player| player.id == data.id) {
                self.events.push(MultiplayerEvent::Joined(data.id));
            }
            if let Some(character) = data.character {
                self.characters.insert(data.id, character);
            }
            self.players.push(Player {
                id: data.id,
                name: data.name,
                ping: Duration::from_millis(data.ping.into()),
                character: None,
                look: (0.0, 0.0),
            });
        }
        let character = self.characters.get(&self.id).copied();
        if character != self.prediction.character {
            self.prediction.character = character;
            self.prediction.history.clear();
            self.prediction.truth = None;
            self.prediction.is_new = true;
        }
    }

    /// Makes new entities follow those of the host.
    fn adopt(
        &mut self,
        spawned: &Spawned,
        entities: &[Entity],
        world: &mut World,
    ) -> Result<(), String> {
        let counts = [spawned.entities.len(), spawned.states.len()];
        if counts != [entities.len(); 2] {
            return Err("the scene is different from that of the host".into());
        }
        if self.newest == 0 {
            self.shown = f64::from(spawned.tick) - DELAY;
        }
        self.newest = self.newest.max(spawned.tick);
        for ((id, state), entity) in spawned.entities.iter().zip(&spawned.states).zip(entities) {
            let state = State::read(&mut Reader::new(state)).map_err(|error| error.to_string())?;
            tame(world, *entity, *id, &state);
            let mut mirror = Mirror {
                entity: *entity,
                states: [(spawned.tick, state)].into(),
                settled: false,
            };
            for (tick, state) in self.early.remove(id).unwrap_or_default() {
                mirror.add(tick, state);
            }
            self.entities.insert(*id, mirror);
            self.ids.insert(*entity, *id);
            self.highest = self.highest.max(*id);
        }
        // These will never come.
        self.early.retain(|id, _| *id > self.highest);
        Ok(())
    }

    fn read_states(&mut self, datagram: &[u8]) -> Result<(), Error> {
        let mut reader = Reader::new(datagram);
        let tick = reader.u32()?;
        self.newest = self.newest.max(tick);
        let input = reader.number()? as u32;
        let character = NetId(reader.number()? as u32);
        if character != NetId(0) {
            let motion = state::read_motion(&mut reader)?;
            let known = self.prediction.truth.as_ref();
            if Some(character) == self.prediction.character
                && known.is_none_or(|(known, _)| *known <= input)
            {
                self.prediction.truth = Some((input, motion));
            }
        }
        while !reader.is_empty() {
            let id = NetId(reader.number()? as u32);
            let state = State::read(&mut reader)?;
            if let Some(mirror) = self.entities.get_mut(&id) {
                mirror.add(tick, state);
            } else if id > self.highest && self.early.len() < MAX_EARLY {
                let states = self.early.entry(id).or_default();
                if states.len() < 64 {
                    states.push((tick, state));
                }
            }
        }
        Ok(())
    }

    /// Moves everything to where it was on the host a moment ago.
    pub fn show(&mut self, world: &mut World) {
        let behind = f64::from(self.newest) - DELAY - self.shown;
        self.shown += match behind.abs() < 30.0 {
            // A little faster or slower, as the clocks are not the same.
            true => 1.0 + (behind * 0.03).clamp(-0.15, 0.15),
            false => behind,
        };
        let mut commands = Commands::new();
        for (id, mirror) in &mut self.entities {
            let is_own = self.prediction.character == Some(*id);
            if mirror.settled && !is_own {
                continue;
            }
            let state = mirror.at(self.shown);
            let own = is_own && state.ragdoll == RagdollState::Animated;
            apply(world, mirror.entity, &state, own, &mut commands);
            if is_own {
                self.prediction.correct(world, mirror.entity, own);
            }
        }
        commands.apply(world);
    }

    /// Lets the host know what the player does, right before that happens here.
    pub fn send_command(&mut self, world: &World, look: (f32, f32)) {
        let prediction = &mut self.prediction;
        let mirror = prediction.character.and_then(|id| self.entities.get(&id));
        let Some(mut character) = mirror.and_then(|mirror| controller(world, mirror.entity)) else {
            return;
        };
        let input = Input::rounded(character.command(), look);
        character.movement = input.command.movement;
        prediction.number += 1;
        prediction
            .history
            .push_back((prediction.number, input, None));
        if prediction.history.len() > 180 {
            prediction.history.pop_front();
        }
        let first = prediction.history.len().saturating_sub(REPEATS);
        let recent = prediction.history.range(first..);
        let mut writer = Writer::default();
        writer.number(prediction.history[first].0.into());
        for (_, input, _) in recent {
            input.write(&mut writer);
        }
        self.net.send_datagram(&writer.into_bytes());
    }

    /// Notes where the character got.
    pub fn remember(&mut self, world: &World) {
        let prediction = &mut self.prediction;
        let mirror = prediction.character.and_then(|id| self.entities.get(&id));
        if let Some(mirror) = mirror
            && let Some(character) = controller(world, mirror.entity)
            && let Some(transform) = world.get::<Transform>(mirror.entity)
            && let Some((_, _, result)) = prediction.history.back_mut()
        {
            *result = Some(character.motion(transform.translation));
        }
    }
}

fn reborrow<'a>(resources: &'a mut Resources) -> Resources<'a> {
    Resources {
        library: resources.library,
        renderer: resources.renderer,
    }
}

/// Keeps everything in the engine from moving an entity.
fn tame(world: &mut World, entity: Entity, id: NetId, state: &State) {
    if let Some(mut body) = world.get_mut::<RigidBody>(entity) {
        body.kind = BodyKind::Kinematic;
    }
    if let Some(mut ragdoll) = world.get_mut::<Ragdoll>(entity) {
        ragdoll.imitate(state.ragdoll);
    }
    if let Some(mut character) = controller(world, entity) {
        character.control = Control::Remote(Vec::new());
    }
    world.remove::<Joint>(entity);
    world.remove::<Navigator>(entity);
    let _ = world.insert(entity, Mirrored(id));
    if world.get::<Animator>(entity).is_some() {
        let _ = world.insert(entity, Puppet::default());
    }
}

/// `own` characters are already where they should be.
fn apply(world: &World, entity: Entity, state: &State, own: bool, commands: &mut Commands) {
    if let (Some(place), false) = (state.place, own)
        && let Some(mut transform) = world.get_mut::<Transform>(entity)
        && *transform != place
    {
        let before = std::mem::replace(&mut *transform, place);
        drop(transform);
        if before.translation.distance(place.translation) > 2.0 {
            forget_movement(world, entity, place);
        } else if world.get::<PreviousTransform>(entity).is_none() {
            commands.insert(entity, PreviousTransform(before));
        }
    }
    if let Some(mut ragdoll) = world.get_mut::<Ragdoll>(entity) {
        ragdoll.imitate(state.ragdoll);
    }
    if let Some(pose) = &state.pose
        && let Some(mut puppet) = world.get_mut::<Puppet>(entity)
        && let Some(model) = world.get::<ModelRenderer>(entity)
    {
        let rest = model.0.contents().rig.skeleton.rest_pose();
        puppet.0 = pose.complete(&rest);
    }
}

impl Mirror {
    fn add(&mut self, tick: u32, state: State) {
        let Some((last, before)) = self.states.back() else {
            return;
        };
        if tick <= *last {
            // It is late, or has overtaken another one.
            return;
        }
        // After a short time, something else was probably lost.
        if tick - last > 4 * INTERVAL {
            // Nothing arrives while nothing changes, so it only started to move now.
            let before = before.clone();
            self.states.push_back((tick - INTERVAL, before));
        }
        self.states.push_back((tick, state));
        self.settled = false;
    }

    fn at(&mut self, time: f64) -> State {
        while self
            .states
            .get(1)
            .is_some_and(|(tick, _)| f64::from(*tick) <= time)
        {
            self.states.pop_front();
        }
        let (tick, state) = &self.states[0];
        match self.states.get(1) {
            Some((next_tick, next)) if time > f64::from(*tick) => {
                let amount = (time - f64::from(*tick)) / f64::from(next_tick - tick);
                state.blend(next, amount as f32)
            }
            Some(_) => state.clone(),
            None => {
                self.settled = true;
                state.clone()
            }
        }
    }
}

impl Prediction {
    /// Compares what has happened with what the host says. `own` is whether the player is in
    /// control of the character.
    fn correct(&mut self, world: &World, entity: Entity, own: bool) {
        let Some(mut character) = controller(world, entity) else {
            return;
        };
        if !own {
            character.control = Control::Remote(Vec::new());
            self.truth = None;
            return;
        }
        if !matches!(character.control, Control::Corrected(..)) {
            character.control = Control::Own;
        }
        let Some((number, truth)) = self.truth.take() else {
            return;
        };
        let expected = self.history.iter().find(|(known, ..)| *known == number);
        let expected = expected.and_then(|(_, _, result)| *result);
        self.history.retain(|(known, ..)| *known > number);
        let is_right = match expected {
            Some(expected) => {
                expected.feet.distance(truth.feet) < 0.01
                    && expected.velocity.distance(truth.velocity) < 0.1
                    && expected.crouched == truth.crouched
            }
            // The same news again.
            None => !self.is_new,
        };
        self.is_new = false;
        if !is_right {
            let since = self.history.iter().map(|(_, input, _)| input.command);
            character.control = Control::Corrected(truth, since.collect());
        }
    }
}
