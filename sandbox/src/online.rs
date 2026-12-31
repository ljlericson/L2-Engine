//! Playing with others. The host decides what happens: guests send it their wishes, and get
//! news about everything that the engine does not show by itself.

use std::{
    collections::HashMap,
    f32::consts::{PI, TAU},
};

use l2_engine::{
    BoxError, Engine, Hidden, KeyCode, PreviousTransform, Transform,
    character::CharacterController,
    ecs::Entity,
    math::{Quat, Vec3},
    multiplayer::{HostOptions, Message, Mirrored, MultiplayerEvent, NetId, PlayerId, To},
    ragdoll::Ragdoll,
    scene::Name,
    senses::Noise,
};
use serde::{Deserialize, Serialize};

use crate::{
    BALLS, Sandbox,
    bullets::Surface,
    enemies::Target,
    game_ui::MenuPage,
    health::Health,
    people::{Avatar, MagazineMoment, RELOAD, magazine_moment},
    pistol::{INTERVAL, MAGAZINE, SHOT_RANGE},
    random::Random,
    saves::Level,
    systems::{self, Lifetime},
};

/// The longest message in the chat, in characters.
pub const MAX_LINE: usize = 120;
/// For how many seconds a line of the chat is visible.
const VISIBLE: f32 = 9.0;
const MOST_LINES: usize = 6;
/// Seconds between two portions of water that others get to know about.
const POUR_INTERVAL: f32 = 0.1;
/// Seconds that a dead player has to wait, so that the last shot does not count.
pub const DEFEAT_PAUSE: f32 = 1.0;

/// What a guest wants to do.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Wish {
    Fire {
        from: Vec3,
        direction: Vec3,
    },
    Reload,
    Throw {
        what: Thrown,
        from: Vec3,
        direction: Vec3,
    },
    Shove {
        from: Vec3,
        direction: Vec3,
    },
    Blast {
        from: Vec3,
        direction: Vec3,
    },
    Pour(Pour),
    /// Continue after having died.
    Return,
    Say(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Thrown {
    Crate,
    /// An index into [`BALLS`].
    Ball(u8),
}

/// The water of a tenth of a second.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pour {
    pub position: Vec3,
    pub velocity: Vec3,
    pub is_first: bool,
}

/// What the host tells its guests.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum News {
    Surroundings(Surroundings),
    /// Someone has fired the pistol in their hand.
    Shot(NetId),
    /// The way of a bullet, for the pieces of glass that everyone has for themselves.
    Bullet {
        from: Vec3,
        direction: Vec3,
        reach: f32,
    },
    /// A bullet has hit a thing.
    Hole {
        surface: Surface,
        point: Vec3,
        normal: Vec3,
        direction: Vec3,
    },
    /// A bullet has hit a person.
    Blood {
        point: Vec3,
        normal: Vec3,
        /// Where it has left the body.
        exit: Option<Vec3>,
        direction: Vec3,
        power: f32,
    },
    Cut {
        rope: NetId,
        point: Vec3,
    },
    Shatter {
        pane: NetId,
        point: Vec3,
        push: Vec3,
        /// The pieces are the same for everyone at first.
        seed: u32,
    },
    /// Something has hit something else.
    Impact {
        thing: NetId,
        position: Vec3,
        speed: f32,
    },
    Magazine(NetId, MagazineMoment),
    Threw(Vec3),
    Blast(Vec3),
    Pour(Pour),
    /// The one who gets this was shot, and is this well now.
    Hurt {
        amount: f32,
        direction: Vec3,
    },
    Said(PlayerId, String),
}

/// What the host can change in the debug window or the menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Surroundings {
    time_of_day: f32,
    clouds: f32,
    gravity: f32,
}

/// Tells all guests, if there are any.
pub fn tell(engine: &mut Engine, news: &News) {
    engine.multiplayer.send(To::Guests, news);
}

/// Someone has fired the pistol in their hand, which others see and hear.
pub fn tell_shot(engine: &mut Engine, shooter: Entity) {
    if let Some(mut avatar) = engine.world.get_mut::<Avatar>(shooter) {
        avatar.recoil += 0.09;
    }
    if let Some(shooter) = engine.multiplayer.net_id(shooter) {
        tell(engine, &News::Shot(shooter));
    }
}

/// The player on this computer has begun to reload.
pub fn tell_reload(engine: &mut Engine, player: Option<Entity>) {
    engine.multiplayer.send(To::Host, &Wish::Reload);
    let avatar = player.and_then(|player| engine.world.get_mut::<Avatar>(player));
    if let Some(mut avatar) = avatar {
        avatar.reload = Some(0.0);
    }
}

/// Lets a guest know if the one who was shot is theirs.
pub fn tell_hurt(engine: &mut Engine, person: Entity, amount: f32, direction: Vec3) {
    let mut players = engine.multiplayer.players().iter();
    let player = players.find(|player| player.character == Some(person));
    if let Some(player) = player.map(|player| player.id) {
        let news = News::Hurt { amount, direction };
        engine.multiplayer.send(To::Player(player), &news);
    }
}

/// What the player has entered in the menu, and what only matters while others are there.
pub struct Online {
    pub name: String,
    pub address: String,
    /// Where new players begin.
    start: Transform,
    /// What the guests know.
    told: Surroundings,
    /// Seconds until they get to know more.
    tell_in: f32,
    /// What a guest returns to in the end, once it is in the scene of the host.
    parked: Option<Level>,
    lines: Vec<Line>,
    /// What is being written.
    draft: Option<Draft>,
    random: Random,
    /// How much each guest does at the moment, see [`Online::allows`].
    effort: HashMap<PlayerId, f32>,
    /// Where others were at their last step, and how much of the next one is done.
    strides: HashMap<Entity, (Vec3, f32)>,
    pour_in: f32,
    /// Whether the host knows that the player wants to go on.
    wants_return: bool,
}

/// A line of the chat.
struct Line {
    text: String,
    /// Seconds.
    age: f32,
}

#[derive(Default)]
pub struct Draft {
    pub text: String,
    /// Whether the text field had the time to get the focus.
    pub is_open: bool,
}

impl Default for Online {
    fn default() -> Self {
        Self {
            name: String::new(),
            address: String::new(),
            start: Transform::default(),
            told: Surroundings::default(),
            tell_in: 0.0,
            parked: None,
            lines: Vec::new(),
            draft: None,
            random: Random::new(23),
            effort: HashMap::new(),
            strides: HashMap::new(),
            pour_in: 0.0,
            wants_return: false,
        }
    }
}

impl Online {
    pub fn is_writing(&self) -> bool {
        self.draft.is_some()
    }

    pub fn draft(&mut self) -> &mut Option<Draft> {
        &mut self.draft
    }

    /// The latest lines of the chat, and how visible they are.
    pub fn lines(&self) -> impl Iterator<Item = (&str, f32)> {
        let is_writing = self.is_writing();
        self.lines.iter().map(move |line| {
            let left = (VISIBLE - line.age).clamp(0.0, 1.0);
            (&*line.text, if is_writing { 1.0 } else { left })
        })
    }

    pub fn add_line(&mut self, text: String) {
        self.lines.push(Line { text, age: 0.0 });
        if self.lines.len() > MOST_LINES {
            self.lines.remove(0);
        }
    }

    /// Whether a guest may do something that usually takes this many seconds. A few things
    /// can arrive at once, but nobody can do more in the long run.
    fn allows(&mut self, player: PlayerId, seconds: f32) -> bool {
        const MOST: f32 = 0.6;
        let effort = self.effort.entry(player).or_default();
        if *effort + seconds > MOST {
            return false;
        }
        *effort += seconds;
        true
    }

    fn rest(&mut self, dt: f32) {
        self.effort.retain(|_, effort| {
            *effort -= dt;
            *effort > 0.0
        });
        for line in &mut self.lines {
            line.age += dt;
        }
        self.pour_in -= dt;
        self.tell_in -= dt;
    }
}

/// What others see of a line, whatever someone has sent.
fn tidy_line(text: &str) -> Option<String> {
    let text = text.chars().filter(|letter| !letter.is_control());
    let text: String = text.take(MAX_LINE).collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The direction in which a body has to be turned, for a player who looks along `yaw`. Models
/// face the other way.
fn body_rotation(yaw: f32) -> Quat {
    Quat::from_rotation_y(yaw + PI)
}

impl Sandbox {
    /// Lets others join the current game.
    pub fn host_game(&mut self, engine: &mut Engine) {
        if self.player.dead {
            self.notify("Start again first".into());
            return;
        }
        let options = HostOptions {
            name: self.online.name.clone(),
            ..Default::default()
        };
        match engine.host_game(self.scene, options) {
            Ok(_) => {
                self.online.told = Surroundings::default();
                self.online.lines.clear();
                // Not standing still anymore.
                let page = self.menu;
                self.set_menu(engine, page);
            }
            Err(error) => self.notify(error.to_string()),
        }
    }

    pub fn join_game(&mut self, engine: &mut Engine, address: &str) {
        let address = address.trim();
        if address.is_empty() {
            self.notify("Whom do you want to join?".into());
            return;
        }
        // The game goes on afterwards.
        self.online.parked = None;
        if !self.player.dead
            && let Err(error) = self.park(engine)
        {
            self.notify(error.to_string());
            return;
        }
        engine.join_game(address, &self.online.name);
        let page = self.menu;
        self.set_menu(engine, page);
    }

    /// Continues alone.
    pub fn leave_game(&mut self, engine: &mut Engine) {
        let was_host = engine.multiplayer.is_host();
        let others = engine.multiplayer.players().iter();
        let others: Vec<_> = others.filter_map(|player| player.character).collect();
        engine.leave_game();
        self.online.draft = None;
        if was_host {
            for other in others {
                if Some(other) != self.player.entity {
                    let _ = engine.world.despawn(other);
                }
            }
            self.leave_body(engine);
        }
        self.return_from_guest(engine);
        let page = self.menu;
        self.set_menu(engine, page);
    }

    /// Someone who is alone has no body.
    fn leave_body(&mut self, engine: &mut Engine) {
        if self.player.dead {
            self.open(engine, self.level);
            return;
        }
        let Some(body) = self.player.entity else {
            return;
        };
        let Some(place) = engine.world.get::<Transform>(body).map(|place| *place) else {
            return;
        };
        let health = engine
            .world
            .get::<Health>(body)
            .map(|health| health.clone());
        let _ = engine.world.despawn(body);
        let place = Transform {
            rotation: Quat::from_rotation_y(self.player.yaw()),
            ..place
        };
        let player = engine.world.spawn((
            place,
            CharacterController::default(),
            health.unwrap_or_default(),
            Name("player".into()),
        ));
        engine.add_to_scene(player, self.scene);
        self.player.change_body(engine, player);
    }

    /// Continues what the player did before being in the scene of someone else.
    fn return_from_guest(&mut self, engine: &mut Engine) {
        if let Some(level) = self.online.parked.take() {
            self.open(engine, level);
        }
    }

    /// Runs once per frame, before everything else.
    pub fn update_online(&mut self, engine: &mut Engine) {
        self.online.rest(engine.time.delta());
        for event in engine.multiplayer.take_events() {
            self.handle(engine, event);
        }
        let looks_for_games = self.menu == Some(MenuPage::Online);
        if !looks_for_games || engine.multiplayer.is_online() {
            engine.multiplayer.stop_search();
        }
        if !engine.multiplayer.is_online() {
            return;
        }
        engine.multiplayer.look = (self.player.yaw() + PI, self.player.pitch());
        if engine.multiplayer.is_host() {
            for wish in engine.multiplayer.receive::<Wish>() {
                self.fulfil(engine, wish);
            }
            self.tell_surroundings(engine);
        } else if !engine.multiplayer.is_joining() {
            for news in engine.multiplayer.receive::<News>() {
                self.show_news(engine, news.contents);
            }
            self.enter_own_character(engine);
            // The host decides about these.
            let known = self.online.told;
            self.settings.time_of_day = known.time_of_day;
            self.settings.clouds.coverage = known.clouds;
            self.settings.gravity = known.gravity;
            engine.physics.gravity = Vec3::Y * known.gravity;
        }
        let enter = engine.input.key_just_pressed(KeyCode::Enter);
        if enter && self.menu.is_none() && !self.player.dead && !self.online.is_writing() {
            self.online.draft = Some(Draft::default());
        }
    }

    fn handle(&mut self, engine: &mut Engine, event: MultiplayerEvent) {
        let name = |engine: &Engine, id| {
            let player = engine.multiplayer.player(id);
            player.map_or_else(String::new, |player| player.name.clone())
        };
        match event {
            MultiplayerEvent::Joined(id) => {
                let name = name(engine, id);
                // Guests hear this about everyone who was there before them.
                if engine.multiplayer.is_host() || self.player.entity.is_some() {
                    self.online.add_line(format!("{name} has joined"));
                }
                let news = News::Surroundings(self.online.told);
                engine.multiplayer.send(To::Player(id), &news);
            }
            MultiplayerEvent::Left(id, name) => {
                self.online.add_line(format!("{name} has left"));
                self.online.effort.remove(&id);
            }
            MultiplayerEvent::SceneLoaded(scene) => {
                if self.online.parked.is_none() {
                    engine.unload_scene(self.scene);
                    self.online.lines.clear();
                    self.online.told = self.surroundings();
                    // Nobody can continue after having died.
                    self.online.parked = Some(match self.player.dead {
                        true => Level::Main,
                        false => Level::Parked,
                    });
                    self.set_menu(engine, None);
                }
                self.scene = scene;
                self.player.enter(engine, None);
                self.prepare_scene(engine);
                self.cover = 1.0;
            }
            MultiplayerEvent::Disconnected(reason) => {
                self.online.draft = None;
                self.return_from_guest(engine);
                let page = self.menu;
                self.set_menu(engine, page);
                self.notify(format!("The connection has ended: {reason}"));
            }
        }
    }

    /// Lets a guest control the body that the host has made.
    fn enter_own_character(&mut self, engine: &mut Engine) {
        let own = engine.multiplayer.own_id();
        let body = engine.multiplayer.player(own);
        let Some(body) = body.and_then(|player| player.character) else {
            // It will be there soon.
            self.cover = 1.0;
            return;
        };
        if self.player.entity == Some(body) {
            return;
        }
        if let Some(old) = self.player.entity {
            let _ = engine.world.remove::<Hidden>(old);
        }
        self.enter_body(engine, body);
        self.online.wants_return = false;
    }

    /// Begins, or continues after having died.
    fn enter_body(&mut self, engine: &mut Engine, body: Entity) {
        let _ = engine.world.insert(body, Hidden);
        self.player.enter(engine, Some(body));
        self.pistol.set_rounds(MAGAZINE);
        self.defeat = None;
    }

    fn surroundings(&self) -> Surroundings {
        Surroundings {
            time_of_day: self.settings.time_of_day,
            clouds: self.settings.clouds.coverage,
            gravity: self.settings.gravity,
        }
    }

    fn tell_surroundings(&mut self, engine: &mut Engine) {
        let now = self.surroundings();
        if now != self.online.told && self.online.tell_in <= 0.0 {
            self.online.told = now;
            self.online.tell_in = 0.1;
            tell(engine, &News::Surroundings(now));
        }
    }

    /// Gives everyone a body who has none. Runs on the host, in every fixed update.
    pub fn update_bodies(&mut self, engine: &mut Engine, dt: f32) {
        let players = engine.multiplayer.players().iter();
        let players: Vec<_> = players.map(|p| (p.id, p.character, p.look)).collect();
        for (id, body, look) in players {
            let Some(body) = body.filter(|body| engine.world.contains(*body)) else {
                if let Err(error) = self.spawn_body(engine, id) {
                    self.leave_game(engine);
                    self.notify(error.to_string());
                    return;
                }
                continue;
            };
            let is_own = id == PlayerId::HOST;
            let health = engine.world.get_mut::<Health>(body);
            let is_dead = health.is_some_and(|mut health| {
                if !is_own {
                    health.update(dt);
                }
                health.is_dead()
            });
            if let Some(mut ragdoll) = engine.world.get_mut::<Ragdoll>(body)
                && is_dead
                && ragdoll.steady
            {
                ragdoll.steady = false;
                ragdoll.knock_out(f32::INFINITY);
            }
            let Some(mut avatar) = engine.world.get::<Avatar>(body).map(|avatar| *avatar) else {
                continue;
            };
            if let Some(before) = avatar.reload {
                if let Some(moment) = magazine_moment(before, dt) {
                    // The own hands are in front of the camera, and do this themselves.
                    let guns = &mut self.bullets.guns;
                    guns.show_magazine(engine, self.scene, body, moment, !is_own);
                }
                avatar.reload = Some(before + dt).filter(|time| *time < RELOAD && !is_dead);
            }
            if !is_dead {
                avatar.step(&engine.world, body, look, dt);
            }
            let _ = engine.world.insert(body, avatar);
        }
    }

    fn spawn_body(&mut self, engine: &mut Engine, id: PlayerId) -> Result<(), BoxError> {
        let is_own = id == PlayerId::HOST;
        // The one from the scene's file is only a place, without a body.
        let plain = self.player.entity.filter(|_| is_own);
        let plain = plain.filter(|entity| engine.world.get::<Ragdoll>(*entity).is_none());
        let place = plain.and_then(|plain| Some(*engine.world.get::<Transform>(plain)?));
        let health = plain.and_then(|plain| Some(engine.world.get::<Health>(plain)?.clone()));
        if let Some(place) = place {
            self.online.start = place;
        }
        let place = place.unwrap_or_else(|| self.free_place(engine));
        let forward = place.rotation * Vec3::NEG_Z;
        let place = Transform {
            rotation: body_rotation((-forward.x).atan2(-forward.z)),
            ..place
        };
        let bundle = (place, health.unwrap_or_default(), Avatar::default());
        let body = engine.spawn_prefab(self.scene, "player", bundle);
        let body = body.ok_or("This saved game is too old to play it with others")?;
        engine.multiplayer.set_character(id, Some(body));
        if let Some(plain) = plain {
            let _ = engine.world.despawn(plain);
            let _ = engine.world.insert(body, Hidden);
            self.player.change_body(engine, body);
        } else if is_own {
            self.enter_body(engine, body);
        }
        Ok(())
    }

    /// Somewhere near the start where nobody else is.
    fn free_place(&self, engine: &Engine) -> Transform {
        let start = self.online.start;
        let mut others = engine.world.query::<(&CharacterController, &Transform)>();
        let others: Vec<_> = others.iter().map(|(_, t)| t.translation).collect();
        let rings = [(0.0, 1), (1.3, 6), (2.6, 12)];
        let places = rings.into_iter().flat_map(|(radius, count)| {
            (0..count).map(move |i| {
                let turn = Quat::from_rotation_y(i as f32 / count as f32 * TAU);
                start.translation + turn * Vec3::Z * radius
            })
        });
        let physics = &engine.physics;
        let mut free = places.filter_map(|place| {
            let up = |height: f32| Vec3::Y * height;
            let can_go = |height| {
                let from = start.translation + up(height);
                physics.is_clear(from, place + up(height))
            };
            let ground = physics.raycast_where(place + up(0.8), Vec3::NEG_Y, 1.6, |entity| {
                engine.world.get::<CharacterController>(entity).is_none()
            });
            let place = ground?.point;
            let is_free = others.iter().all(|other| other.distance(place) > 1.0);
            (is_free && can_go(0.4) && can_go(1.4)).then_some(place)
        });
        Transform {
            translation: free.next().unwrap_or(start.translation),
            ..start
        }
    }

    /// Lets someone continue who has died. The old body stays for a while.
    pub fn return_player(&mut self, engine: &mut Engine, id: PlayerId) {
        let body = engine.multiplayer.player(id).and_then(|p| p.character);
        if let Some(body) = body {
            // From now on, it is like everything else that lies around.
            let _ = engine.world.remove::<Health>(body);
            let _ = engine.world.remove::<Avatar>(body);
            let _ = engine.world.remove::<Hidden>(body);
            let _ = engine.world.insert(body, Lifetime(25.0));
        }
        engine.multiplayer.set_character(id, None);
    }

    /// The player on this computer wants to go on.
    pub fn wish_return(&mut self, engine: &mut Engine) {
        if engine.multiplayer.is_host() {
            self.return_player(engine, PlayerId::HOST);
            // The next fixed update finds a new body.
            self.defeat = None;
        } else if !self.online.wants_return {
            self.online.wants_return = true;
            engine.multiplayer.send(To::Host, &Wish::Return);
        }
    }

    /// Does what a guest wants, as far as that is possible.
    fn fulfil(&mut self, engine: &mut Engine, wish: Message<Wish>) {
        let Message {
            from: id,
            delay,
            contents,
        } = wish;
        let seconds = match &contents {
            Wish::Fire { .. } => INTERVAL,
            Wish::Pour(_) => 0.05,
            _ => 0.1,
        };
        // Other things have to wait until the player tries again, but not this.
        let is_important = matches!(contents, Wish::Return);
        if !self.online.allows(id, seconds) && !is_important {
            return;
        }
        if let Wish::Say(text) = contents {
            self.spread(engine, id, &text);
            return;
        }
        let player = engine.multiplayer.player(id);
        let Some(body) = player.and_then(|player| player.character) else {
            return;
        };
        let health = engine.world.get::<Health>(body);
        let is_dead = health.is_none_or(|health| health.is_dead());
        if is_dead {
            if contents == Wish::Return {
                self.return_player(engine, id);
            }
            return;
        }
        let Some(eyes) = eyes_of(engine, body) else {
            return;
        };
        match contents {
            Wish::Fire { from, direction } => {
                let Some((from, direction)) = check_aim(engine, eyes, from, direction) else {
                    return;
                };
                let random = &mut self.online.random;
                self.bullets.fire(
                    engine,
                    self.scene,
                    Some(body),
                    from,
                    direction,
                    delay,
                    random,
                );
                self.bullets.guns.show_shot(engine, self.scene, body);
                tell_shot(engine, body);
                engine.noises.make(Noise {
                    position: from,
                    range: SHOT_RANGE,
                    source: Some(body),
                });
            }
            Wish::Reload => {
                if let Some(mut avatar) = engine.world.get_mut::<Avatar>(body) {
                    avatar.reload.get_or_insert(0.0);
                }
            }
            Wish::Throw {
                what,
                from,
                direction,
            } => {
                if let Some((from, direction)) = check_aim(engine, eyes, from, direction) {
                    self.throw(engine, what, from, direction);
                    self.play_throw(engine, Some(from));
                    let news = News::Threw(from);
                    engine.multiplayer.send(To::GuestsExcept(id), &news);
                }
            }
            Wish::Shove { from, direction } => {
                if let Some((from, direction)) = check_aim(engine, eyes, from, direction) {
                    self.shove(engine, Some(body), from, direction, delay);
                }
            }
            Wish::Blast { from, direction } => {
                if let Some((from, direction)) = check_aim(engine, eyes, from, direction) {
                    self.blast(engine, Some(body), from, direction);
                }
            }
            Wish::Pour(pour) => {
                let is_possible = pour.position.is_finite() && pour.velocity.is_finite();
                if is_possible && pour.position.distance(eyes) < 3.0 {
                    let velocity = pour.velocity.clamp_length_max(8.0);
                    let pour = Pour { velocity, ..pour };
                    self.show_pour(engine, pour);
                    let news = News::Pour(pour);
                    engine.multiplayer.send(To::GuestsExcept(id), &news);
                }
            }
            Wish::Return | Wish::Say(_) => {}
        }
    }

    fn show_news(&mut self, engine: &mut Engine, news: News) {
        let own = self.player.entity;
        let entity = |engine: &Engine, id| engine.multiplayer.entity(id);
        match news {
            News::Surroundings(surroundings) => self.online.told = surroundings,
            News::Shot(shooter) => {
                // The own shots were already seen and heard.
                if let Some(shooter) = entity(engine, shooter).filter(|e| Some(*e) != own) {
                    self.bullets.guns.show_shot(engine, self.scene, shooter);
                }
            }
            News::Bullet {
                from,
                direction,
                reach,
            } => self
                .bullets
                .glass
                .loosen_along(engine, from, direction, reach),
            News::Hole {
                surface,
                point,
                normal,
                direction,
            } => self
                .bullets
                .show_hole(engine, surface, point, normal, direction),
            News::Blood {
                point,
                normal,
                exit,
                direction,
                power,
            } => self
                .bullets
                .show_blood(engine, point, normal, exit, direction, power),
            News::Cut { rope, point } => {
                if let Some(rope) = entity(engine, rope) {
                    self.bullets.cut(engine, rope, point);
                }
            }
            News::Shatter {
                pane,
                point,
                push,
                seed,
            } => {
                let glass = &mut self.bullets.glass;
                glass.shatter_known(engine, self.scene, pane, point, push, seed);
            }
            News::Impact {
                thing,
                position,
                speed,
            } => {
                if let Some(thing) = entity(engine, thing) {
                    systems::play_impact(engine, thing, position, speed);
                }
            }
            News::Magazine(person, moment) => {
                if let Some(person) = entity(engine, person).filter(|e| Some(*e) != own) {
                    let guns = &mut self.bullets.guns;
                    guns.show_magazine(engine, self.scene, person, moment, true);
                }
            }
            News::Threw(from) => self.play_throw(engine, Some(from)),
            News::Blast(center) => self.show_blast(engine, center),
            News::Pour(pour) => self.show_pour(engine, pour),
            News::Hurt { amount, direction } => {
                let health = own.and_then(|own| engine.world.get_mut::<Health>(own));
                if let Some(mut health) = health {
                    health.hurt(0.0, direction);
                    health.set_amount(amount);
                }
            }
            News::Said(player, text) => self.hear(engine, player, &text),
        }
    }

    /// Says something to everyone.
    pub fn say(&mut self, engine: &mut Engine, text: &str) {
        if engine.multiplayer.is_host() {
            self.spread(engine, PlayerId::HOST, text);
        } else if tidy_line(text).is_some() {
            // It comes back.
            let wish = Wish::Say(text.to_owned());
            engine.multiplayer.send(To::Host, &wish);
        }
    }

    fn spread(&mut self, engine: &mut Engine, player: PlayerId, text: &str) {
        if let Some(text) = tidy_line(text) {
            self.hear(engine, player, &text);
            tell(engine, &News::Said(player, text));
        }
    }

    fn hear(&mut self, engine: &Engine, player: PlayerId, text: &str) {
        if let Some(player) = engine.multiplayer.player(player) {
            self.online.add_line(format!("{}: {text}", player.name));
        }
    }

    /// Everyone whom the enemies attack.
    pub fn targets(&self, engine: &Engine) -> Vec<Target> {
        let target = |entity: Entity| {
            let health = engine.world.get::<Health>(entity);
            if health.is_some_and(|health| health.is_dead()) {
                return None;
            }
            let feet = engine.world.get::<Transform>(entity)?.translation;
            let character = engine.world.get::<CharacterController>(entity)?;
            Some(Target {
                entity,
                feet,
                eyes: feet + Vec3::Y * character.eye_height(1.0),
                velocity: character.velocity(),
                crouched: character.is_crouched(),
            })
        };
        let own = self.player.entity.filter(|_| self.player.has_hands());
        let others = engine.multiplayer.players().iter();
        let others = others.filter(|player| player.id != PlayerId::HOST);
        let others = others.filter_map(|player| player.character);
        own.into_iter().chain(others).filter_map(target).collect()
    }

    /// Lets others see the water that the player pours. Runs in every frame in which they do.
    pub fn tell_pour(&mut self, engine: &mut Engine, position: Vec3, velocity: Vec3, first: bool) {
        if !engine.multiplayer.is_online() || (self.online.pour_in > 0.0 && !first) {
            return;
        }
        self.online.pour_in = POUR_INTERVAL;
        let pour = Pour {
            position,
            velocity,
            is_first: first,
        };
        tell(engine, &News::Pour(pour));
        engine.multiplayer.send(To::Host, &Wish::Pour(pour));
    }

    fn show_pour(&self, engine: &mut Engine, pour: Pour) {
        const PORTIONS: u8 = 4;
        // Where it is by now, so that there are no gaps.
        for i in 0..PORTIONS {
            let time = POUR_INTERVAL / f32::from(PORTIONS);
            let position = pour.position + pour.velocity * time * f32::from(i);
            self.pour(engine, position, pour.velocity, time);
        }
        if pour.is_first {
            self.play_splash(engine, Some(pour.position));
        }
    }

    /// The host's bodies tell when they take a step. On the computer of a guest, this is a
    /// guess from how far they went.
    pub fn play_guessed_footsteps(&mut self, engine: &mut Engine) {
        let dt = engine.time.fixed_delta();
        let own = self.player.entity;
        let mut steps = Vec::new();
        let strides = std::mem::take(&mut self.online.strides);
        let mut query = engine
            .world
            .query::<(Entity, &Mirrored, &Ragdoll, &Transform)>();
        for (entity, _, ragdoll, place) in query.iter() {
            if Some(entity) == own || ragdoll.in_control() {
                continue;
            }
            let place = place.translation;
            let (last, share) = strides.get(&entity).copied().unwrap_or((place, 0.0));
            let speed = last.distance(place) / dt;
            // Nobody runs this fast.
            let share = match speed {
                0.3..12.0 => share + speed * dt / (0.45 + 0.13 * speed),
                _ => 0.0,
            };
            if share >= 1.0 {
                steps.push((place, speed));
            }
            self.online.strides.insert(entity, (place, share.fract()));
        }
        drop(query);
        for (place, speed) in steps {
            systems::play_footstep(engine, self.player.steps(), place, speed);
        }
    }

    /// The names of the others and where they are, if they can be seen.
    pub fn visible_names(&self, engine: &Engine) -> Vec<(String, Vec3)> {
        /// In meters.
        const FARTHEST: f32 = 40.0;
        let own = engine.multiplayer.own_id();
        let others = engine.multiplayer.players().iter();
        let others = others.filter(|player| player.id != own);
        let names = others.filter_map(|player| {
            let body = player.character?;
            let now = *engine.world.get::<Transform>(body)?;
            let before = engine.world.get::<PreviousTransform>(body);
            let alpha = engine.time.alpha();
            let place = before.map_or(now, |before| before.0.interpolate(&now, alpha));
            let is_down = engine.world.get::<Ragdoll>(body)?.in_control();
            let height = if is_down { 0.6 } else { 2.0 };
            let place = place.translation + Vec3::Y * height;
            let eyes = self.player.position();
            let is_near = place.distance(eyes) < FARTHEST;
            let is_visible = is_near && engine.physics.is_clear(eyes, place);
            is_visible.then(|| (player.name.clone(), place))
        });
        names.collect()
    }

    /// What a guest throws, or the player on this computer.
    pub fn thrown(&mut self) -> Thrown {
        let ball = Thrown::Ball(self.next_ball as u8);
        self.next_ball = (self.next_ball + 1) % BALLS.len();
        ball
    }
}

/// Where the eyes of a body are, seen by the host.
fn eyes_of(engine: &Engine, body: Entity) -> Option<Vec3> {
    let feet = engine.world.get::<Transform>(body)?.translation;
    let character = engine.world.get::<CharacterController>(body)?;
    Some(feet + Vec3::Y * character.eye_height(1.0))
}

/// Guests are a little ahead of what the host knows about them. But if someone claims to be
/// somewhere else or behind a wall, their real place counts.
fn check_aim(engine: &Engine, eyes: Vec3, from: Vec3, direction: Vec3) -> Option<(Vec3, Vec3)> {
    let is_clear = |from| engine.physics.is_clear(eyes, from);
    trust(eyes, from, direction, is_clear)
}

fn trust(
    eyes: Vec3,
    from: Vec3,
    direction: Vec3,
    is_clear: impl Fn(Vec3) -> bool,
) -> Option<(Vec3, Vec3)> {
    /// In meters.
    const FAR: f32 = 1.5;
    let direction = direction.try_normalize()?;
    let is_possible = from.is_finite() && from.distance(eyes) < FAR && is_clear(from);
    Some((if is_possible { from } else { eyes }, direction))
}

/// How the entity of a [`Player`](crate::player::Player) is turned with a body, compared to one without.
pub fn body_turn(engine: &Engine, entity: Entity) -> f32 {
    match engine.world.get::<Ragdoll>(entity) {
        Some(_) => PI,
        None => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_shoots_from_where_they_are_not() {
        let eyes = Vec3::Y * 1.7;
        let near = eyes + Vec3::X * 0.5;
        let trust = |from, direction, clear| trust(eyes, from, direction, |_| clear);
        assert_eq!(trust(near, Vec3::X * 9.0, true), Some((near, Vec3::X)));
        // Through a wall, from far away, and from nowhere.
        assert_eq!(trust(near, Vec3::X, false), Some((eyes, Vec3::X)));
        assert_eq!(trust(Vec3::X * 50.0, Vec3::X, true), Some((eyes, Vec3::X)));
        assert_eq!(trust(Vec3::NAN, Vec3::X, true), Some((eyes, Vec3::X)));
        assert_eq!(trust(near, Vec3::NAN, true), None);
        assert_eq!(trust(near, Vec3::ZERO, true), None);
    }

    #[test]
    fn nobody_shoots_faster_than_a_pistol_can() {
        let mut online = Online::default();
        let guest = PlayerId::default();
        let mut shots = 0;
        for _ in 0..600 {
            for _ in 0..5 {
                shots += u32::from(online.allows(guest, INTERVAL));
            }
            online.rest(1.0 / 60.0);
        }
        let most = 10.0 / INTERVAL;
        assert!(
            shots as f32 > 0.9 * most && shots as f32 <= most + 8.0,
            "{shots}"
        );
    }

    #[test]
    fn lines_are_short_and_disappear() {
        assert_eq!(tidy_line(" hello\n\u{7} "), Some("hello".into()));
        assert_eq!(tidy_line(" \t\n"), None);
        assert_eq!(
            tidy_line(&"é".repeat(500)).unwrap().chars().count(),
            MAX_LINE
        );

        let mut online = Online::default();
        for i in 0..10 {
            online.add_line(i.to_string());
        }
        assert_eq!(online.lines().count(), MOST_LINES);
        assert!(online.lines().all(|(_, visible)| visible == 1.0));
        online.rest(VISIBLE);
        assert!(online.lines().all(|(_, visible)| visible == 0.0));
        // Whoever writes wants to know what the others have said.
        online.draft = Some(Draft::default());
        assert!(online.lines().all(|(_, visible)| visible == 1.0));
    }
}
