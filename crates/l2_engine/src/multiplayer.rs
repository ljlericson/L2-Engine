//! Playing with others, over the internet or in the same local network.
//!
//! One player is the *host*. Their computer decides about everything that happens, and tells
//! the others, the *guests*, what the world looks like. This is what the engine does:
//!
//! - Guests get the [scene](crate::scene) the way it is when they join, and see everything
//!   that appears, disappears or moves, including the poses of characters and bodies that fall
//!   down. The files that it uses, such as models, must be there already.
//! - Every player can control a character with a
//!   [`CharacterController`]. Their own one moves at once,
//!   without waiting for the host. If it turns out that something was in the way, it is
//!   corrected.
//! - The game can send [messages](Multiplayer::send) of its own.
//!
//! Hosting takes a few lines. The scene goes on as before:
//!
//! ```no_run
//! use l2_engine::{BoxError, Engine, scene::SceneId, multiplayer::{HostOptions, MultiplayerEvent}};
//!
//! fn host(engine: &mut Engine, level: SceneId) -> Result<(), BoxError> {
//!     engine.host_game(level, HostOptions { name: "Ann".into(), ..Default::default() })?;
//!     Ok(())
//! }
//!
//! // In `Game::update`.
//! fn update(engine: &mut Engine, level: &mut SceneId) {
//!     for event in engine.multiplayer.take_events() {
//!         match event {
//!             MultiplayerEvent::Joined(player) if !engine.multiplayer.is_guest() => {
//!                 let character = engine.spawn_prefab(*level, "player", ());
//!                 engine.multiplayer.set_character(player, character);
//!             }
//!             // Only guests get this. The old level is not needed anymore.
//!             MultiplayerEvent::SceneLoaded(scene) => {
//!                 engine.unload_scene(*level);
//!                 *level = scene;
//!             }
//!             _ => {}
//!         }
//!     }
//! }
//! ```
//!
//! # What the game has to do
//!
//! Only the host should run the rules of the game: enemies, doors, scores. Check
//! [`is_guest`](Multiplayer::is_guest) before. On the computers of guests, entities from the
//! host have a [`Mirrored`] component. Physics and navigation do not move them there, and
//! changes to them get lost. Everything else in the scene goes on, such as ropes and effects.
//!
//! What a guest wants to do has to be sent as a message, and the host decides whether it
//! happens. It should not believe everything. What everyone should see or hear, such as an
//! explosion, is a message from the host. Messages refer to entities by their [`NetId`].
//!
//! Of the components, only the position and the pose are kept up to date. For others, such as
//! the health, call [`mirror_component`](Multiplayer::mirror_component).
//!
//! Guests see everything about a tenth of a second late. When they shoot at someone, use
//! [`Physics::raycast_delayed`](crate::physics::Physics::raycast_delayed) with the
//! [delay](Message::delay) of the message, so that they hit what they have aimed at.
//!
//! # What it does not do
//!
//! Nothing is encrypted, and there is no server that helps players to find each other: over
//! the internet, the host has to open the [port](HostOptions::port) in their router. If the
//! host leaves, the game is over for everyone.

mod guest;
mod host;
mod state;
#[cfg(test)]
mod tests;

use std::{
    collections::BTreeMap,
    net::SocketAddr,
    sync::mpsc::{Receiver, TryRecvError, channel},
    thread,
    time::{Duration, Instant},
};

use l2_ecs::{Component, Entity, World};
use l2_net::{Found, LeaveReason, Search, Udp, own_address, resolve, wire};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    BoxError, Engine,
    character::CharacterController,
    physics::Physics,
    scene::{Resources, SceneId, Scenes},
};
use guest::GuestSide;
use host::HostSide;

/// Where games are usually found. If there already is one on this computer, the next few
/// ports are tried.
pub const DEFAULT_PORT: u16 = 47_620;
const PORTS: u16 = 4;

/// How many letters the name of a player can have.
pub const MAX_NAME: usize = 24;

/// How many fixed updates there are from one state of the world to the next one.
const INTERVAL: u32 = 3;

/// A player in the current game. The host is always [`HOST`](Self::HOST).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
pub struct PlayerId(u32);

impl PlayerId {
    pub const HOST: Self = Self(0);

    /// A number that is different for everyone who was ever in this game.
    pub fn number(self) -> u32 {
        self.0
    }
}

/// Refers to an entity on all computers. See [`Multiplayer::net_id`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NetId(u32);

/// An entity on the computer of a guest that follows the one of the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mirrored(pub NetId);

impl Component for Mirrored {}

#[derive(Clone, Debug, PartialEq)]
pub struct Player {
    pub id: PlayerId,
    /// Different for everyone, and not empty.
    pub name: String,
    /// How long it takes until the host gets an answer from them.
    pub ping: Duration,
    /// Whom they control. See [`Multiplayer::set_character`].
    pub character: Option<Entity>,
    /// Where they look, in radians to the left and up. Only the host knows this about others.
    /// See [`Multiplayer::look`].
    pub look: (f32, f32),
}

#[derive(Clone, Debug)]
pub struct HostOptions {
    /// What the host is called.
    pub name: String,
    /// Including the host.
    pub max_players: usize,
    pub port: u16,
}

impl Default for HostOptions {
    fn default() -> Self {
        Self {
            name: "Host".into(),
            max_players: 8,
            port: DEFAULT_PORT,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum MultiplayerEvent {
    /// Someone else is there. For guests, this includes those who were there before.
    Joined(PlayerId),
    /// With their name, as the player is not in the list anymore.
    Left(PlayerId, String),
    /// A guest is now in the scene of the host. This also happens whenever the host
    /// [shares](Engine::share_scene) another one, and the last one is gone then.
    SceneLoaded(SceneId),
    /// The game is over, or has never started, with the reason. The scene is still there, but
    /// it stands still.
    Disconnected(String),
}

/// Something that another player has sent.
#[derive(Clone, Debug, PartialEq)]
pub struct Message<T> {
    pub from: PlayerId,
    /// How many seconds ago the world was the way in which the sender has seen it. This is
    /// always 0 for guests.
    pub delay: f32,
    pub contents: T,
}

/// Who gets a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    Host,
    /// Only the host can do this.
    Player(PlayerId),
    /// All guests. Only the host can do this.
    Guests,
    /// All guests except for one, who knows already. Only the host can do this.
    GuestsExcept(PlayerId),
}

/// A game in the local network.
#[derive(Clone, Debug, PartialEq)]
pub struct FoundGame {
    /// For [`Engine::join_game`].
    pub address: String,
    /// What the host is called.
    pub name: String,
    pub players: usize,
    pub max_players: usize,
}

/// What a [`FoundGame`] is made from.
#[derive(Serialize, Deserialize)]
struct Info {
    /// Tells games apart that are found in two ways.
    game: u64,
    name: String,
    players: u32,
    max_players: u32,
}

/// Connects the game with others. See the [module](self). It is a part of the [`Engine`].
#[derive(Default)]
pub struct Multiplayer {
    /// Where this player looks, in radians to the left and up. The game should keep this up to
    /// date. The host turns the characters of others with it.
    pub look: (f32, f32),
    role: Role,
    /// Different games, and versions of a game, do not find each other.
    title: String,
    mirrored: Vec<String>,
    search: Option<Search>,
    /// Since the start.
    clock: Option<Instant>,
}

#[derive(Default)]
enum Role {
    #[default]
    Alone,
    /// Finds out which address belongs to a name.
    Resolving {
        name: String,
        address: Receiver<std::io::Result<SocketAddr>>,
    },
    Host(Box<HostSide>),
    Guest(Box<GuestSide>),
    /// It is over, and this is what the game does not know yet.
    Over(Vec<MultiplayerEvent>),
}

/// The parts of the engine that multiplayer changes.
pub(crate) struct Parts<'a> {
    pub world: &'a mut World,
    pub physics: &'a mut Physics,
    pub scenes: &'a mut Scenes,
    pub resources: Resources<'a>,
}

/// What a host says to a guest. Everything arrives, and in this order.
#[derive(Debug, Serialize, Deserialize)]
enum ToGuest {
    Welcome(PlayerId),
    Players(Vec<PlayerData>),
    /// Replaces the last one.
    Scene(Spawned),
    Spawn {
        parent: Option<NetId>,
        spawned: Spawned,
    },
    Despawn(Vec<NetId>),
    Component {
        entity: NetId,
        name: String,
        /// `None` if it was removed.
        value: Option<String>,
    },
    Game(Vec<u8>),
}

/// Entities as text, with their numbers in the same order, and how they are right now.
#[derive(Debug, Serialize, Deserialize)]
struct Spawned {
    text: String,
    entities: Vec<NetId>,
    tick: u32,
    states: Vec<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct PlayerData {
    id: PlayerId,
    name: String,
    /// In milliseconds.
    ping: u32,
    character: Option<NetId>,
}

/// What a guest says to the host. Everything arrives, and in this order.
#[derive(Debug, Serialize, Deserialize)]
enum ToHost {
    Game {
        /// The time of the world that the guest saw.
        tick: f32,
        contents: Vec<u8>,
    },
}

fn encode(value: &impl Serialize) -> Vec<u8> {
    wire::to_bytes(value).expect("messages only contain simple types")
}

/// What a game has received: from whom, how late they are, and the contents.
type Inbox = Vec<(PlayerId, f32, Vec<u8>)>;

impl Multiplayer {
    pub(crate) fn new(title: String) -> Self {
        Self {
            title,
            ..Self::default()
        }
    }

    /// Whether this player is the host or a guest, or about to become one.
    pub fn is_online(&self) -> bool {
        !matches!(self.role, Role::Alone | Role::Over(_))
    }

    pub fn is_host(&self) -> bool {
        matches!(self.role, Role::Host(_))
    }

    /// Whether another computer decides what happens. This is also true while the scene is
    /// still on its way.
    pub fn is_guest(&self) -> bool {
        matches!(self.role, Role::Guest(_) | Role::Resolving { .. })
    }

    /// Whether the scene of the host has not arrived yet.
    pub fn is_joining(&self) -> bool {
        match &self.role {
            Role::Resolving { .. } => true,
            Role::Guest(guest) => !guest.has_scene(),
            _ => false,
        }
    }

    /// Where guests can connect to, if this is the host.
    pub fn port(&self) -> Option<u16> {
        match &self.role {
            Role::Host(host) => Some(host.port),
            _ => None,
        }
    }

    /// What others in the same network have to enter to join this host. `None` if this is not a
    /// host, or if the computer is not connected.
    pub fn address(&self) -> Option<String> {
        let port = self.port()?;
        let address = own_address()?;
        Some(match port {
            DEFAULT_PORT => address.to_string(),
            _ => format!("{address}:{port}"),
        })
    }

    /// Everyone in the game, starting with the host. Empty while playing alone.
    pub fn players(&self) -> &[Player] {
        match &self.role {
            Role::Host(host) => &host.players,
            Role::Guest(guest) => &guest.players,
            _ => &[],
        }
    }

    pub fn player(&self, id: PlayerId) -> Option<&Player> {
        self.players().iter().find(|player| player.id == id)
    }

    /// The player on this computer.
    pub fn own_id(&self) -> PlayerId {
        match &self.role {
            Role::Guest(guest) => guest.id,
            _ => PlayerId::HOST,
        }
    }

    /// Decides which entity a player controls. It needs a [`CharacterController`] for that.
    /// A guest's one no longer does what the game on this computer says. Only the host can do
    /// this.
    pub fn set_character(&mut self, player: PlayerId, character: Option<Entity>) {
        if let Role::Host(host) = &mut self.role {
            host.set_character(player, character);
        }
    }

    /// The number of an entity from the shared scene, to mention it in a message. New entities
    /// get theirs at the end of a fixed update.
    pub fn net_id(&self, entity: Entity) -> Option<NetId> {
        match &self.role {
            Role::Host(host) => host.net_id(entity),
            Role::Guest(guest) => guest.net_id(entity),
            _ => None,
        }
    }

    /// The opposite of [`net_id`](Self::net_id). The entity may have disappeared since the
    /// message was sent.
    pub fn entity(&self, id: NetId) -> Option<Entity> {
        match &self.role {
            Role::Host(host) => host.entity(id),
            Role::Guest(guest) => guest.entity(id),
            _ => None,
        }
    }

    /// Lets guests know whenever a component of an entity in the scene changes. This is its name
    /// in [scene files](crate::scene). It takes up to a tenth of a second.
    ///
    /// This is not meant for components that change all the time.
    pub fn mirror_component(&mut self, name: &str) {
        self.mirrored.push(name.to_owned());
    }

    /// Sends something to others, who get it with [`receive`](Self::receive). All messages of
    /// a player arrive, and in this order. Does nothing if the recipient is not there.
    ///
    /// A game should have one type of message, usually an `enum`. It must not need to know
    /// its own format, as types with `#[serde(untagged)]`, `skip_serializing_if` or `flatten`
    /// do.
    pub fn send<T: Serialize>(&mut self, to: To, message: &T) {
        let contents = match wire::to_bytes(message) {
            Ok(contents) => contents,
            Err(error) => {
                log::error!("a message cannot be sent: {error}");
                return;
            }
        };
        match &mut self.role {
            Role::Host(host) => host.send(to, contents),
            Role::Guest(guest) if to == To::Host => guest.send(contents),
            _ => {}
        }
    }

    /// Takes the messages that have arrived since the last time.
    pub fn receive<T: DeserializeOwned>(&mut self) -> Vec<Message<T>> {
        let inbox = match &mut self.role {
            Role::Host(host) => std::mem::take(&mut host.inbox),
            Role::Guest(guest) => std::mem::take(&mut guest.inbox),
            _ => Inbox::new(),
        };
        let read = |(from, delay, bytes): (PlayerId, f32, Vec<u8>)| {
            let contents = wire::from_bytes(&bytes);
            let contents = contents.inspect_err(|error| {
                log::warn!("a message of player {} makes no sense: {error}", from.0);
            });
            Some(Message {
                from,
                delay,
                contents: contents.ok()?,
            })
        };
        inbox.into_iter().filter_map(read).collect()
    }

    /// What has happened since the last time.
    pub fn take_events(&mut self) -> Vec<MultiplayerEvent> {
        match &mut self.role {
            Role::Host(host) => std::mem::take(&mut host.events),
            Role::Guest(guest) => std::mem::take(&mut guest.events),
            Role::Over(events) => {
                let events = std::mem::take(events);
                self.role = Role::Alone;
                events
            }
            _ => Vec::new(),
        }
    }

    /// Throws a player out. Only the host can do this.
    pub fn kick(&mut self, player: PlayerId, reason: &str) {
        if let Role::Host(host) = &mut self.role {
            host.kick(player, reason);
        }
    }

    /// Looks for games in the local network, until [`stop_search`](Self::stop_search).
    pub fn search(&mut self) {
        if self.search.is_none() {
            match Udp::new(0) {
                Ok(socket) => {
                    let ports = DEFAULT_PORT..DEFAULT_PORT + PORTS;
                    self.search = Some(Search::new(socket, self.protocol(), ports));
                }
                Err(error) => log::warn!("could not look for games: {error}"),
            }
        }
    }

    pub fn stop_search(&mut self) {
        self.search = None;
    }

    /// The games that were found.
    pub fn found(&mut self) -> Vec<FoundGame> {
        let now = self.now();
        let found = self.search.as_mut().map(|search| search.update(now));
        list_games(found.unwrap_or_default())
    }

    fn now(&mut self) -> Duration {
        self.clock.get_or_insert_with(Instant::now).elapsed()
    }

    /// A number that is the same for everyone who can play together.
    fn protocol(&self) -> u64 {
        // The hash functions of the standard library can change. This is FNV-1a.
        let bytes = self.title.bytes().chain(*b"\0engine 1");
        bytes.fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    fn host(&mut self, scene: SceneId, options: HostOptions) -> std::io::Result<u16> {
        self.role = Role::Alone;
        let mut result = Udp::new(options.port);
        for i in 1..PORTS {
            if result.is_err() {
                result = Udp::new(options.port.saturating_add(i));
            }
        }
        let socket = result?;
        let port = socket.port()?;
        let host = HostSide::new(socket, self.protocol(), port, scene, options);
        self.role = Role::Host(Box::new(host));
        Ok(port)
    }

    fn join(&mut self, address: &str, name: &str) {
        let (sender, receiver) = channel();
        let address = address.to_owned();
        thread::spawn(move || {
            // Nobody listens anymore if the player has changed their mind.
            let _ = sender.send(resolve(&address, DEFAULT_PORT));
        });
        self.role = Role::Resolving {
            name: name.to_owned(),
            address: receiver,
        };
    }

    fn leave(&mut self) {
        // Dropping a connection says goodbye.
        self.role = Role::Alone;
    }

    /// Runs once per frame, before the fixed updates.
    pub(crate) fn update(&mut self, parts: &mut Parts) {
        let now = self.now();
        let over = match &mut self.role {
            Role::Resolving { name, address } => match address.try_recv() {
                Ok(Ok(address)) => match Udp::new(0) {
                    Ok(socket) => {
                        let name = std::mem::take(name);
                        let guest = GuestSide::new(socket, address, self.protocol(), name);
                        self.role = Role::Guest(Box::new(guest));
                        None
                    }
                    Err(error) => Some(error.to_string()),
                },
                Ok(Err(error)) => Some(format!("the address was not found: {error}")),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some("the address was not found".into()),
            },
            Role::Host(host) => {
                host.receive(now);
                None
            }
            Role::Guest(guest) => guest.receive(now, parts),
            _ => None,
        };
        if let Some(reason) = over {
            let mut events = self.take_events();
            events.push(MultiplayerEvent::Disconnected(reason));
            self.role = Role::Over(events);
        }
        let hosting = self.is_host();
        parts.physics.remember_people(hosting);
    }

    /// Runs at the start of a fixed update.
    pub(crate) fn before_game(&mut self, parts: &mut Parts) {
        match &mut self.role {
            Role::Host(host) => host.move_characters(parts.world),
            Role::Guest(guest) => guest.show(parts.world),
            _ => {}
        }
    }

    /// Runs after the game's part of a fixed update.
    pub(crate) fn after_game(&mut self, world: &World) {
        if let Role::Guest(guest) = &mut self.role {
            guest.send_command(world, self.look);
        }
    }

    /// Runs at the end of a fixed update.
    pub(crate) fn after_physics(&mut self, parts: &mut Parts) {
        match &mut self.role {
            Role::Host(host) => {
                host.players[0].look = self.look;
                host.share(parts, &self.mirrored);
            }
            Role::Guest(guest) => guest.remember(parts.world),
            _ => {}
        }
    }

    /// Runs once per frame, after the fixed updates.
    pub(crate) fn flush(&mut self) {
        match &mut self.role {
            Role::Host(host) => host.flush(),
            Role::Guest(guest) => guest.flush(),
            _ => {}
        }
    }
}

fn list_games(found: &[Found]) -> Vec<FoundGame> {
    let mut games = BTreeMap::new();
    for found in found {
        let Ok(info) = wire::from_bytes::<Info>(&found.info) else {
            continue;
        };
        games.entry(info.game).or_insert(FoundGame {
            address: found.address.to_string(),
            name: tidy_name(&info.name),
            players: info.players as usize,
            max_players: info.max_players as usize,
        });
    }
    let mut games: Vec<_> = games.into_values().collect();
    games.sort_by(|a, b| (&a.name, &a.address).cmp(&(&b.name, &b.address)));
    games
}

/// What others see, whatever a player has sent.
fn tidy_name(name: &str) -> String {
    let name: String = name.chars().filter(|letter| !letter.is_control()).collect();
    let name: String = name.trim().chars().take(MAX_NAME).collect();
    match name.trim() {
        "" => "Player".into(),
        name => name.into(),
    }
}

fn explain(reason: &LeaveReason) -> String {
    reason.to_string()
}

fn controller(world: &World, entity: Entity) -> Option<l2_ecs::RefMut<'_, CharacterController>> {
    world.get_mut::<CharacterController>(entity)
}

impl Engine {
    /// Lets others join the scene, which goes on as before. Returns the port that they have to
    /// connect to. See [`multiplayer`](crate::multiplayer).
    pub fn host_game(&mut self, scene: SceneId, options: HostOptions) -> Result<u16, BoxError> {
        let port = self.multiplayer.host(scene, options);
        Ok(port.map_err(|error| format!("could not open a port: {error}"))?)
    }

    /// Everyone goes to another scene. The host should do this before it unloads the old one.
    pub fn share_scene(&mut self, scene: SceneId) {
        if let Role::Host(host) = &mut self.multiplayer.role {
            host.set_scene(scene);
        }
    }

    /// Connects to a host, whose address can be something like `192.168.1.7`, `example.com`
    /// or `example.com:47620`. A [`MultiplayerEvent`] tells whether this has worked.
    pub fn join_game(&mut self, address: &str, name: &str) {
        self.multiplayer.join(address, name);
    }

    /// Ends the connection to others. For the host, this ends the game for everyone. Does not
    /// cause an event.
    pub fn leave_game(&mut self) {
        self.multiplayer.leave();
    }
}
