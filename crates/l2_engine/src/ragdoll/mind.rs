//! What a body does while forces move it: keeping its balance, falling, and lying around.

use glam::{Quat, Vec3};
use rapier3d::prelude as rapier;

use super::{
    anatomy::*,
    body::{Body, Effort, Motion},
    figure::*,
};
use crate::{Transform, physics::from_vector};

pub(super) struct Mind {
    pub phase: Phase,
    /// Seconds since the phase began.
    time: f32,
    /// Where the body faces, as a turn around Y.
    heading: Quat,
    feet: [Foot; 2],
    /// Which foot moved last.
    stepped: usize,
    /// The foot that will be lifted as soon as the other one carries the weight.
    shift: Option<usize>,
    /// Seconds without solid ground below the feet.
    airborne: f32,
    /// Seconds in which nothing happened.
    calm: f32,
    /// How far the arms have rowed, in radians.
    swirl: f32,
    /// How weak each part is after a hit, from 0 to 1.
    numb: [f32; PARTS],
    hit: Option<Hit>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    Balancing,
    Falling,
    Down,
}

/// What should happen next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Decision {
    Continue,
    /// Back to the animation.
    Return,
    GetUp,
}

#[derive(Clone, Copy)]
struct Foot {
    /// Where the ankle is while the foot stands on the ground, but at the height of the sole.
    spot: Vec3,
    turn: Quat,
    step: Option<Step>,
}

#[derive(Clone, Copy)]
struct Step {
    from: Vec3,
    to: Vec3,
    time: f32,
    duration: f32,
}

/// Something that hurts.
struct Hit {
    part: usize,
    /// Relative to the part.
    place: Vec3,
    /// Where it came from. Has no length if that is unknown.
    source: Vec3,
    remaining: f32,
}

/// What the mind knows about the body, other than its [`Motion`].
pub(super) struct Situation<'a> {
    pub dt: f32,
    pub anatomy: &'a Anatomy,
    pub scale: f32,
    /// What the animation would look like at `place`.
    pub animated: &'a Figure,
    pub place: &'a Transform,
    /// From 0 to 1, or more for superhumans.
    pub strength: f32,
    pub conscious: bool,
}

/// A place that a hand moves to.
#[derive(Clone, Copy)]
struct Reach {
    wrist: Vec3,
    elbow: Vec3,
    /// How much of the arm's movement this is, from 0 to 1.
    weight: f32,
    tone: f32,
}

impl Mind {
    /// `ankle` is how far the ankles are above the soles.
    pub fn new(motion: &Motion, ankle: f32) -> Self {
        let turns = &motion.figure.turns;
        let foot = |i: usize| Foot {
            spot: motion.joints[FOOT + i] - Vec3::Y * ankle,
            turn: heading(turns[FOOT + i] * Vec3::Z),
            step: None,
        };
        Self {
            phase: Phase::Balancing,
            time: 0.0,
            heading: heading(turns[PELVIS] * Vec3::Z),
            feet: [foot(0), foot(1)],
            stepped: 0,
            shift: None,
            airborne: 0.0,
            calm: 0.0,
            swirl: 0.0,
            numb: [0.0; PARTS],
            hit: None,
        }
    }

    pub fn heading(&self) -> Quat {
        self.heading
    }

    pub fn enter(&mut self, phase: Phase) {
        self.phase = phase;
        self.time = 0.0;
        self.calm = 0.0;
        self.airborne = 0.0;
    }

    /// Something has hit the body. `force` is how much that changes the speed of a person,
    /// in m/s.
    pub fn feel(&mut self, part: usize, point: Vec3, source: Vec3, force: f32, motion: &Motion) {
        let force = (force / 1.5).min(1.0);
        // The surroundings go limp too.
        for other in 0..PARTS {
            let near = other == part || PARENT[other] == part || PARENT[part] == other;
            let numb = if near { 0.8 * force } else { 0.25 * force };
            self.numb[other] = self.numb[other].max(numb);
        }
        let known = self.hit.as_ref().is_some_and(|hit| hit.remaining > 1.0);
        if force > 0.5 && !known {
            let turn = motion.figure.turns[part];
            self.hit = Some(Hit {
                part,
                place: turn.inverse() * (point - motion.joints[part]),
                source: flat(source).normalize_or_zero(),
                remaining: 1.0 + force,
            });
        }
    }

    /// Decides what the muscles do in the next step.
    pub fn act(
        &mut self,
        motion: &Motion,
        situation: &Situation,
        body: &Body,
        simulation: &mut rapier::PhysicsWorld,
    ) -> Decision {
        let dt = situation.dt;
        self.time += dt;
        for numb in &mut self.numb {
            *numb = (*numb - dt / 0.6).max(0.0);
        }
        if let Some(hit) = &mut self.hit {
            hit.remaining -= dt;
        }
        self.hit.take_if(|hit| hit.remaining <= 0.0);

        body.clear_forces(simulation);
        let mut effort = Effort {
            bends: std::array::from_fn(|part| situation.animated.bend(part)),
            tone: [0.6; PARTS],
            speed: [12.0; PARTS],
        };
        let decision = match self.phase {
            Phase::Balancing => self.balance(motion, situation, body, &mut effort, simulation),
            Phase::Falling => self.fall(motion, situation, body, &mut effort, simulation),
            Phase::Down => self.lie(motion, situation, body, &mut effort, simulation),
        };
        if self.phase != Phase::Balancing {
            body.keep_upright(None, 0.0, motion, simulation);
        }
        for part in 0..PARTS {
            effort.tone[part] *= 1.0 - self.numb[part];
        }
        body.flex(&effort, motion, simulation);
        decision
    }

    fn balance(
        &mut self,
        motion: &Motion,
        situation: &Situation,
        body: &Body,
        effort: &mut Effort,
        simulation: &mut rapier::PhysicsWorld,
    ) -> Decision {
        /// Beyond this, in meters, a step is necessary.
        const STEADY: f32 = 0.13;

        let Situation { dt, strength, .. } = *situation;
        let figure = &motion.figure;
        let ankle = situation.anatomy.ankle * situation.scale;
        let leg = figure.anchors[SHIN].length() + figure.anchors[FOOT].length();
        let standing = situation.animated.root.y - situation.place.translation.y;
        let gravity = (-from_vector(simulation.gravity).y).max(0.0);

        // Turn along with the pelvis.
        let facing = figure.turns[PELVIS] * Vec3::Z;
        if facing.y.abs() < 0.7 {
            let follow = 1.0 - (-dt * 4.0).exp();
            self.heading = self.heading.slerp(heading(facing), follow).normalize();
        }
        let forward = self.heading * Vec3::Z;
        let left = self.heading * Vec3::X;

        // Find out what the feet stand on.
        let mut grounds = [None; 2];
        for i in 0..2 {
            let foot = motion.joints[FOOT + i];
            let ground = body.ground(foot, 0.6, simulation);
            let height = ground.map(|ground| foot.y - ankle - ground);
            grounds[i] = ground.filter(|_| height.is_some_and(|height| height < 0.07));
        }
        let supports = |i: usize| {
            let lifted = self.feet[i]
                .step
                .is_some_and(|step| step.time < step.duration * 0.8);
            grounds[i].filter(|_| !lifted)
        };
        let supports = [supports(0), supports(1)];
        let soles = [0, 1].map(|i| {
            let ankle = motion.joints[FOOT + i];
            flat(ankle) + self.feet[i].turn * Vec3::Z * 0.045 * leg
        });
        let standing_on = supports.iter().flatten().count();
        self.airborne = if standing_on == 0 {
            self.airborne + dt
        } else {
            0.0
        };

        // Where to put a foot to stop: the capture point.
        let height =
            (motion.center.y - motion.joints[FOOT].y.min(motion.joints[FOOT + 1].y)).max(0.3 * leg);
        let sway = (gravity.max(1.0) / height).sqrt();
        let center = flat(motion.center);
        let velocity = flat(motion.velocity);
        let capture = center + velocity / sway;
        let (support, share) = match supports {
            [Some(_), Some(_)] => {
                let between = soles[1] - soles[0];
                let along = (capture - soles[0]).dot(between) / between.length_squared().max(1e-4);
                let share = along.clamp(0.0, 1.0);
                let support = soles[0] + between * share;
                // Neither foot is ever without weight, or it would slide.
                let share = share.clamp(0.25, 0.75);
                (support, [1.0 - share, share])
            }
            [Some(_), None] => (soles[0], [1.0, 0.0]),
            [None, Some(_)] => (soles[1], [0.0, 1.0]),
            [None, None] => ((soles[0] + soles[1]) / 2.0, [0.0, 0.0]),
        };
        let error = capture - support;
        let imbalance = error.length();
        let direction = error.normalize_or_zero();

        let trunk = figure.turns[PELVIS] * Vec3::Y + figure.turns[CHEST] * Vec3::Y;
        let ground = supports
            .iter()
            .flatten()
            .copied()
            .reduce(|a, b| (a + b) / 2.0);
        let sunk = ground.is_some_and(|ground| motion.joints[PELVIS].y - ground < 0.6 * standing);
        let lost = imbalance > leg * (0.4 + 0.6 * strength.min(1.5))
            || trunk.y < 2.0 * 0.5
            || sunk
            || self.airborne > 0.3
            || gravity < 1.0
            || (self.time > 6.0 && imbalance > 0.25 * leg);
        if lost || !situation.conscious || strength < 0.05 {
            self.enter(Phase::Falling);
            return Decision::Continue;
        }

        self.step(motion, body, simulation, dt, grounds, |i, landing| {
            // The body keeps tipping over while the foot is in the air.
            let ahead = support + error * (sway * landing).exp();
            // A little farther, to come to rest, and never across the other foot.
            let hips = figure.anchors[THIGH].x.abs();
            let goal = ahead + direction * 0.06 * leg + left * side(i) * hips;
            let hip = flat(motion.joints[THIGH + i]) + velocity * landing;
            let stride = (goal - hip).clamp_length_max(0.7 * leg);
            let aside = stride.dot(left);
            hip + stride - left * (aside - aside.clamp(-0.45 * leg, 0.45 * leg))
        });
        self.start_step(motion, &supports, error, left, STEADY, leg);
        if imbalance > STEADY || standing_on < 2 {
            self.shift = None;
        } else if self.shift.is_none() && soles[0].distance(soles[1]) > 0.6 * leg {
            // Do not stay in a split.
            let far = |i: usize| soles[i].distance(capture);
            self.shift = Some(if far(0) > far(1) { 0 } else { 1 });
        }
        if let Some(i) = self.shift {
            let carrier = 1 - i;
            if capture.distance(soles[carrier]) < 0.13 * leg {
                self.shift = None;
                let beside = left * side(i) * 2.1 * figure.anchors[THIGH].x.abs();
                let height = Vec3::Y * self.feet[carrier].spot.y;
                let to = flat(motion.joints[FOOT + carrier]) + beside + height;
                self.lift(i, motion, to, 0.36);
            }
        }

        // A wall is as good as a leg.
        let toward = if imbalance > 0.06 {
            direction
        } else {
            velocity.normalize_or_zero()
        };
        let worried = smooth(imbalance, 0.05, 0.2).max(smooth(velocity.length(), 0.3, 1.0));
        let wall = self.find_wall(motion, body, toward, simulation);
        let mut reaches: [Option<Reach>; 2] = [None; 2];
        let mut hold = Vec3::ZERO;
        if let Some((point, normal)) = wall.filter(|_| worried > 0.0) {
            for (i, reach) in reaches.iter_mut().enumerate() {
                let along = left.reject_from(normal).normalize_or(left);
                let wrist = point + along * side(i) * 0.2 * leg + normal * 0.08 * leg;
                let shoulder = motion.joints[UPPER_ARM + i];
                let arm = figure.anchors[LOWER_ARM].length() + figure.anchors[HAND].length();
                if shoulder.distance(wrist) > 1.25 * arm {
                    continue;
                }
                *reach = Some(Reach {
                    wrist,
                    elbow: left * side(i) - Vec3::Y - forward * 0.3,
                    weight: worried.max(0.6),
                    tone: 1.0,
                });
                if motion.joints[HAND + i].distance(wrist) < 0.15 * leg {
                    let slow = 1.5 - velocity.dot(normal) * 3.0;
                    hold += normal * slow.clamp(0.0, 2.5) * strength;
                }
            }
        }

        // The legs carry the weight and slow the body down. They push the ground just as much.
        if let (Some(ground), true) = (ground, standing_on > 0) {
            let crouch = (0.02 + 0.2 * imbalance).min(0.12) * leg;
            let hips =
                motion.joints[PELVIS].y - motion.joints[THIGH].y.min(motion.joints[THIGH + 1].y);
            let mut goal = standing - crouch;
            for i in 0..2 {
                if supports[i].is_some() {
                    let aside = flat(motion.joints[THIGH + i] - motion.joints[FOOT + i]).length();
                    let reach = 0.985 * leg;
                    let highest = (reach * reach - aside * aside).max(0.0).sqrt();
                    goal = goal.min(highest + ankle + hips);
                }
            }
            let above = motion.joints[PELVIS].y - ground;
            let lift = 0.88 * gravity + 60.0 * (goal - above) - 14.0 * motion.velocity.y;
            let lift = lift.clamp(0.0, gravity * (1.0 + 1.2 * strength));
            let grip = 2.4 * strength;
            let aside = center - support;
            let middle = match (self.shift, standing_on) {
                (Some(i), _) => soles[1 - i],
                (None, 2) => (soles[0] + soles[1]) / 2.0,
                _ => support,
            };
            let brake = (middle - center) * 22.0 - velocity * 7.0;
            let brake = brake.clamp_length_max(grip);
            let tip = aside * sway * sway;
            let push = (brake + tip).clamp_length_max(0.8 * lift) + hold;
            let mass: f32 = body.masses.iter().sum();
            let force = (push + Vec3::Y * lift) * mass;
            let trunk = PELVIS..=HEAD;
            let trunk_mass: f32 = body.masses[trunk.clone()].iter().sum();
            for part in trunk {
                body.add_force(part, force * body.masses[part] / trunk_mass, simulation);
            }
            let force = force - hold * mass;
            for i in 0..2 {
                body.add_force(FOOT + i, -force * share[i], simulation);
            }
        }

        // Bend against the fall, and stay upright otherwise.
        let animated = situation.animated;
        let usual = (situation.place.rotation * situation.anatomy.facing).inverse();
        let lean =
            Vec3::Y.cross(-velocity.normalize_or_zero()) * (0.14 * velocity.length()).min(0.35);
        let upright = [(PELVIS, 0.4), (CHEST, 1.0)].map(|(part, amount)| {
            let turn = self.heading * usual * animated.turns[part];
            (Quat::from_scaled_axis(lean * amount) * turn).normalize()
        });
        let grounded = if standing_on > 0 { 1.0 } else { 0.2 };
        let torque = 260.0 * strength * grounded * (1.0 - 0.5 * self.numb[CHEST]);
        body.keep_upright(Some(upright), torque, motion, simulation);

        self.move_legs(motion, body, ankle, forward, left, effort, simulation);

        // Row with the arms, more and more.
        self.swirl += dt * 11.0;
        let panic = smooth(imbalance, 0.1, 0.32);
        for (i, reach) in reaches.iter_mut().enumerate() {
            if reach.is_none() && panic < 0.5 {
                *reach = self.clutch(i, motion, left, forward);
            }
            if reach.is_none() && panic > 0.0 {
                let arm = figure.anchors[LOWER_ARM].length() + figure.anchors[HAND].length();
                let (sin, cos) = (self.swirl + i as f32 * 2.2).sin_cos();
                let outward =
                    left * side(i) * 0.75 + Vec3::Y * (0.15 + 0.3 * sin) + forward * 0.35 * cos;
                // Away from where the body falls, to pull it back.
                let outward = outward - direction * 0.3;
                *reach = Some(Reach {
                    wrist: motion.joints[UPPER_ARM + i] + outward * arm,
                    elbow: -Vec3::Y - forward * 0.5,
                    weight: panic,
                    tone: 0.8,
                });
            }
        }
        self.move_arms(&reaches, motion, effort);
        let source = self.hit.as_ref().map(|hit| hit.source).unwrap_or_default();
        let look = if source != Vec3::ZERO {
            source
        } else {
            direction * panic
        };
        look_at(look - Vec3::Y * 0.4 * look.length(), 0.8, motion, effort);

        // Is it over?
        let still = imbalance < STEADY && velocity.length() < 0.3 && standing_on == 2;
        let resting = self.feet.iter().all(|foot| foot.step.is_none());
        self.calm = if still && resting {
            self.calm + dt
        } else {
            0.0
        };
        if self.calm > 0.12 && self.shift.is_none() {
            let hips = figure.anchors[THIGH].x.abs();
            let home = |i: usize| flat(motion.joints[PELVIS]) + left * side(i) * hips * 1.1;
            let far = |i: usize| flat(motion.joints[FOOT + i]).distance(home(i));
            let i = if far(0) > far(1) { 0 } else { 1 };
            if far(i) > 0.16 * leg {
                self.shift = Some(i);
            } else if self.calm > 0.3 && self.hit.is_none() {
                return Decision::Return;
            }
        }
        Decision::Continue
    }

    /// Continues the steps that the feet are taking. `goal` finds out where a foot should
    /// be after some seconds.
    fn step(
        &mut self,
        motion: &Motion,
        body: &Body,
        simulation: &rapier::PhysicsWorld,
        dt: f32,
        grounds: [Option<f32>; 2],
        goal: impl Fn(usize, f32) -> Vec3,
    ) {
        for (i, foot) in self.feet.iter_mut().enumerate() {
            let Some(step) = &mut foot.step else {
                continue;
            };
            step.time += dt;
            let remaining = step.duration - step.time;
            // Wait for the ground, but not forever.
            if (remaining <= 0.0 && grounds[i].is_some()) || remaining < -0.15 {
                foot.spot = flat(motion.joints[FOOT + i]) + Vec3::Y * step.to.y;
                foot.step = None;
                continue;
            }
            let hurried = step.duration < 0.34;
            if hurried && remaining > 0.35 * step.duration {
                let mut to = goal(i, remaining);
                let probe = to + Vec3::Y * step.from.y;
                to.y = body.ground(probe, 0.6, simulation).unwrap_or(step.from.y);
                step.to = to;
            }
        }
    }

    /// Takes a step if the body would fall otherwise.
    fn start_step(
        &mut self,
        motion: &Motion,
        supports: &[Option<f32>; 2],
        error: Vec3,
        left: Vec3,
        steady: f32,
        leg: f32,
    ) {
        for i in 0..2 {
            let foot = self.feet[i];
            let place = motion.joints[FOOT + i];
            if foot.step.is_none() && flat(place).distance(flat(foot.spot)) > 0.08 * leg {
                // It slipped or was kicked away.
                self.feet[i].spot = Vec3::new(place.x, foot.spot.y, place.z);
            }
        }
        if self.feet.iter().any(|foot| foot.step.is_some()) {
            return;
        }
        let imbalance = error.length();
        let floating = (0..2).find(|i| supports[*i].is_none());

        let i = match floating {
            // The other one carries the body.
            Some(i) => i,
            None if imbalance < steady => return,
            None => {
                let aside = error.dot(left);
                let behind = |i: usize| -motion.joints[FOOT + i].dot(error);
                if self.time < 0.05 && aside.abs() > 0.6 * imbalance {
                    // Widen the stance first.
                    if aside > 0.0 { 0 } else { 1 }
                } else if (behind(0) - behind(1)).abs() < 0.1 * leg * imbalance {
                    1 - self.stepped
                } else if behind(0) > behind(1) {
                    0
                } else {
                    1
                }
            }
        };
        let place = flat(motion.joints[FOOT + i]) + Vec3::Y * self.feet[i].spot.y;
        let duration = 0.31 - 0.11 * smooth(imbalance, 0.1, 0.4);
        self.lift(i, motion, place, duration);
    }

    fn lift(&mut self, i: usize, motion: &Motion, to: Vec3, duration: f32) {
        let place = motion.joints[FOOT + i];
        self.feet[i].step = Some(Step {
            from: Vec3::new(place.x, self.feet[i].spot.y, place.z),
            to,
            time: 0.0,
            duration,
        });
        self.feet[i].turn = self.heading;
        self.stepped = i;
    }

    fn move_legs(
        &self,
        motion: &Motion,
        body: &Body,
        ankle: f32,
        forward: Vec3,
        left: Vec3,
        effort: &mut Effort,
        simulation: &mut rapier::PhysicsWorld,
    ) {
        let figure = &motion.figure;
        for (i, foot) in self.feet.iter().enumerate() {
            let mut goal = foot.spot + Vec3::Y * ankle;
            let mut pitch = 0.0;
            if let Some(step) = &foot.step {
                let t = (step.time / step.duration).min(1.0);
                let across = smooth(t, 0.0, 0.9);
                let distance = step.from.distance(step.to);
                let lift = (0.06 + 0.12 * distance) * (t * std::f32::consts::PI).sin();
                goal = step.from.lerp(step.to, across) + Vec3::Y * (ankle + lift);
                pitch = 0.35 * (t * std::f32::consts::TAU).sin() * distance.min(1.0);

                // The muscles alone are a little late.
                let place = motion.joints[FOOT + i];
                let ends_soon = (step.duration - step.time).max(0.05);
                let speed = (goal - place) / ends_soon.min(0.07);
                let mass = body.masses[FOOT + i] + 0.3 * body.masses[SHIN + i];
                let pull = (speed - motion.velocities[FOOT + i]) * 25.0;
                let pull = pull.clamp_length_max(160.0) * mass;
                body.add_force(FOOT + i, pull, simulation);
                body.add_force(PELVIS, -pull, simulation);
            }
            let hip = motion.joints[THIGH + i];
            let lengths = [SHIN + i, FOOT + i].map(|part| figure.anchors[part].length());
            let knee = forward + left * side(i) * 0.12;
            let [thigh, shin] = reach(hip, goal, lengths, knee, Bend::Knee);
            let sole = foot.turn * Quat::from_rotation_x(pitch);
            effort.bends[THIGH + i] = figure.turns[PELVIS].inverse() * thigh;
            effort.bends[SHIN + i] = thigh.inverse() * shin;
            effort.bends[FOOT + i] = figure.turns[SHIN + i].inverse() * sole;
            for part in [THIGH, SHIN, FOOT] {
                effort.tone[part + i] = 1.0;
                effort.speed[part + i] = 22.0;
            }
        }
    }

    /// Looks for something to lean on.
    fn find_wall(
        &self,
        motion: &Motion,
        body: &Body,
        direction: Vec3,
        simulation: &rapier::PhysicsWorld,
    ) -> Option<(Vec3, Vec3)> {
        let figure = &motion.figure;
        if direction == Vec3::ZERO {
            return None;
        }
        let arm = figure.anchors[LOWER_ARM].length() + figure.anchors[HAND].length();
        let from = motion.centers[CHEST];
        let (distance, normal) = body.look(from, direction, 1.5 * arm, simulation)?;
        let flat_normal = flat(normal).try_normalize()?;
        let steep = normal.y.abs() < 0.5 && flat_normal.dot(direction) < -0.4;
        steep.then_some((from + direction * distance, flat_normal))
    }

    /// The hand that holds on to where it hurts.
    fn clutch(&self, i: usize, motion: &Motion, left: Vec3, forward: Vec3) -> Option<Reach> {
        let hit = self.hit.as_ref()?;
        let point = motion.joints[hit.part] + motion.figure.turns[hit.part] * hit.place;
        // Lower legs are too far away, and a hand cannot reach its own arm.
        let is_arm = (UPPER_ARM..THIGH).contains(&hit.part);
        let other_side = is_arm && side(i) == side(hit.part);
        if hit.part >= SHIN || other_side {
            return None;
        }
        let distance = |i: usize| motion.joints[UPPER_ARM + i].distance(point);
        if !is_arm && distance(i) > distance(1 - i) {
            return None;
        }
        let outward = (point - motion.centers[hit.part]).normalize_or_zero();
        Some(Reach {
            wrist: point + outward * 0.05 - Vec3::Y * 0.03,
            elbow: left * side(i) - Vec3::Y * 0.6 - forward * 0.3,
            weight: smooth(hit.remaining, 0.0, 0.4),
            tone: 0.7,
        })
    }

    fn move_arms(&self, reaches: &[Option<Reach>; 2], motion: &Motion, effort: &mut Effort) {
        let figure = &motion.figure;
        for (i, reaching) in reaches.iter().enumerate() {
            let Some(to) = reaching else {
                continue;
            };
            let shoulder = motion.joints[UPPER_ARM + i];
            let lengths = [LOWER_ARM + i, HAND + i].map(|part| figure.anchors[part].length());
            let [upper, lower] = reach(shoulder, to.wrist, lengths, to.elbow, Bend::Elbow);
            let bends = [
                (UPPER_ARM, figure.turns[CHEST].inverse() * upper),
                (LOWER_ARM, upper.inverse() * lower),
                (HAND, Quat::IDENTITY),
            ];
            for (part, bend) in bends {
                let part = part + i;
                effort.bends[part] = effort.bends[part].slerp(bend, to.weight).normalize();
                effort.tone[part] = effort.tone[part].max(to.tone * to.weight);
                effort.speed[part] = 14.0;
            }
        }
    }

    fn fall(
        &mut self,
        motion: &Motion,
        situation: &Situation,
        body: &Body,
        effort: &mut Effort,
        simulation: &mut rapier::PhysicsWorld,
    ) -> Decision {
        let figure = &motion.figure;
        let standing = situation.animated.root.y - situation.place.translation.y;
        let leg = figure.anchors[SHIN].length() + figure.anchors[FOOT].length();
        let ankle = situation.anatomy.ankle * situation.scale;
        let pelvis = motion.joints[PELVIS];
        let ground = body.ground(pelvis, 4.0, simulation);
        let upright = figure.turns[PELVIS] * Vec3::Y + figure.turns[CHEST] * Vec3::Y;

        let low = ground.is_some_and(|ground| {
            let chest = motion.joints[CHEST].y - ground;
            pelvis.y - ground < 0.4 * standing && chest < 0.75 * standing
        });
        self.calm = if low { self.calm + situation.dt } else { 0.0 };
        if self.calm > 0.2 || self.time > 8.0 {
            self.enter(Phase::Down);
            return Decision::Continue;
        }
        // Someone who jumps down does not have to lie down.
        let landed = ground.is_some_and(|ground| pelvis.y - ground > 0.75 * standing)
            && upright.y > 2.0 * 0.85
            && motion.velocity.y.abs() < 1.0
            && flat(motion.velocity).length() < 1.2;
        if landed && self.time > 0.1 && situation.conscious && situation.strength >= 0.05 {
            let hit = self.hit.take();
            *self = Self {
                hit,
                ..Self::new(motion, ankle)
            };
            return Decision::Continue;
        }

        if !situation.conscious {
            relax(effort);
            return Decision::Continue;
        }
        let forward = figure.turns[CHEST] * Vec3::Z;
        let left = figure.turns[CHEST] * Vec3::X;
        // Where the upper body goes.
        let lean = flat(upright) * 0.8 + flat(motion.velocities[CHEST]) * 0.4;
        let direction = lean
            .try_normalize()
            .unwrap_or(flat(forward).normalize_or(Vec3::Z));
        let ahead = direction.dot(flat(forward).normalize_or(Vec3::Z));
        let backward = smooth(-ahead, 0.1, 0.6);

        // Curl up a little. Falling backward, the head must not hit the ground first.
        let bend = |x: f32| Quat::from_rotation_x(x);
        effort.bends[SPINE] = bend(0.15 + 0.3 * backward);
        effort.bends[CHEST] = bend(0.1 + 0.3 * backward);
        effort.bends[HEAD] = bend(-0.3 + 0.9 * backward);
        for i in 0..2 {
            let lead = if i == self.stepped { 0.3 } else { 0.0 };
            effort.bends[THIGH + i] = bend(-0.35 - lead - 0.3 * backward);
            effort.bends[SHIN + i] = bend(0.6 + lead);
            effort.bends[FOOT + i] = bend(0.2);
        }
        effort.tone = [0.45; PARTS];
        effort.speed = [9.0; PARTS];
        effort.tone[HEAD] = 0.9;

        // Catch the ground with the hands.
        self.swirl += situation.dt * 11.0;
        let near = motion.joints[CHEST].y - ground.unwrap_or(f32::NEG_INFINITY);
        let reaches = [0, 1].map(|i| {
            if near > 2.5 * standing {
                // Not yet. There is nothing to do but to row with the arms.
                let (sin, cos) = (self.swirl + i as f32 * 2.2).sin_cos();
                let around = Vec3::Y * (0.2 + 0.5 * sin) + forward * 0.5 * cos;
                let arm = left * side(i) * 0.6 + around;
                return Some(Reach {
                    wrist: motion.joints[UPPER_ARM + i] + arm * leg * 0.7,
                    elbow: -forward,
                    weight: 0.8,
                    tone: 0.8,
                });
            }
            let shoulder = motion.joints[UPPER_ARM + i];
            let mut wrist = shoulder + direction * 0.4 * leg + left * side(i) * 0.12 * leg;
            wrist.y = ground.unwrap_or(wrist.y - leg) + 0.06 * leg;
            Some(Reach {
                wrist,
                elbow: left * side(i) - forward * 0.5,
                weight: smooth(self.time, 0.0, 0.2),
                tone: 1.0,
            })
        });
        self.move_arms(&reaches, motion, effort);
        Decision::Continue
    }

    fn lie(
        &mut self,
        motion: &Motion,
        situation: &Situation,
        body: &Body,
        effort: &mut Effort,
        simulation: &mut rapier::PhysicsWorld,
    ) -> Decision {
        relax(effort);
        if !situation.conscious || situation.strength < 0.05 {
            self.calm = 0.0;
            return Decision::Continue;
        }
        let forward = motion.figure.turns[CHEST] * Vec3::Z;
        let left = motion.figure.turns[CHEST] * Vec3::X;
        // Never completely limp.
        let awake = smooth(self.time, 0.2, 0.8);
        for part in 1..PARTS {
            effort.tone[part] = 0.06 + 0.1 * awake;
        }
        let reaches = [0, 1].map(|i| {
            let reach = self.clutch(i, motion, left, forward)?;
            Some(Reach {
                tone: 0.35 * awake,
                ..reach
            })
        });
        self.move_arms(&reaches, motion, effort);

        let still = motion.velocity.length() < 0.3 && motion.spins[PELVIS].length() < 1.0;
        self.calm = if still { self.calm + situation.dt } else { 0.0 };
        let ground = body.ground(motion.joints[PELVIS], 4.0, simulation);
        // The weaker, the longer it takes.
        let pause = 0.5 + 0.7 / situation.strength.min(1.0);
        // Those who lie on something that moves cannot wait for it to stop.
        let rested = (self.calm > 0.4 && self.time > pause) || self.time > pause + 5.0;
        if rested && ground.is_some() {
            return Decision::GetUp;
        }
        Decision::Continue
    }
}

/// Muscles that do nothing, except for the friction that joints always have.
fn relax(effort: &mut Effort) {
    effort.tone = [0.04; PARTS];
    effort.speed = [0.0; PARTS];
}

/// Turns the head toward `direction`, as far as that is comfortable.
fn look_at(direction: Vec3, weight: f32, motion: &Motion, effort: &mut Effort) {
    let chest = motion.figure.turns[CHEST];
    let Some(direction) = (chest.inverse() * direction).try_normalize() else {
        return;
    };
    let yaw = direction.x.atan2(direction.z).clamp(-1.0, 1.0);
    let pitch = (-direction.y).asin().clamp(-0.5, 0.6);
    let turn = Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch);
    effort.bends[HEAD] = effort.bends[HEAD].slerp(turn, weight).normalize();
}
