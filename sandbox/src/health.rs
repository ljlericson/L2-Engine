//! How well the player is, and how it feels to be shot.

use l2_engine::{
    ecs::Component,
    math::{Quat, Vec2, Vec3, Vec4},
    render::{Canvas, CanvasVertex, Paint},
};
use serde::{Deserialize, Serialize};

/// How well a player is. People who are not players only have the strength of their body.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Health {
    /// From 0 to 1.
    amount: f32,
    /// Seconds since the last hit.
    rest: f32,
    #[serde(skip)]
    hits: Vec<Hit>,
}
impl Component for Health {}

#[derive(Clone, Copy, Debug)]
struct Hit {
    /// Points to where the bullet came from.
    from: Vec3,
    /// Seconds.
    age: f32,
}

/// How long the mark of a hit is visible, in seconds.
const VISIBLE: f32 = 1.4;

impl Default for Health {
    fn default() -> Self {
        Self {
            amount: 1.0,
            rest: 0.0,
            hits: Vec::new(),
        }
    }
}

impl Health {
    /// `direction` is that of the bullet.
    pub fn hurt(&mut self, damage: f32, direction: Vec3) {
        self.amount = (self.amount - damage).max(0.0);
        self.rest = 0.0;
        self.hits.push(Hit {
            from: -direction,
            age: 0.0,
        });
    }

    /// Someone else knows better.
    pub fn set_amount(&mut self, amount: f32) {
        self.amount = amount.clamp(0.0, 1.0);
    }

    pub fn amount(&self) -> f32 {
        self.amount
    }

    /// Whether there was a hit since the last [`update`](Self::update).
    pub fn was_just_hurt(&self) -> bool {
        self.hits.iter().any(|hit| hit.age == 0.0)
    }

    pub fn is_dead(&self) -> bool {
        self.amount <= 0.0
    }

    pub fn update(&mut self, dt: f32) {
        /// Seconds without a hit after which the player recovers.
        const PAUSE: f32 = 5.0;
        const PER_SECOND: f32 = 0.12;
        self.rest += dt;
        if self.rest > PAUSE && !self.is_dead() {
            self.amount = (self.amount + PER_SECOND * dt).min(1.0);
        }
        self.hits.retain_mut(|hit| {
            hit.age += dt;
            hit.age < VISIBLE
        });
    }

    /// Red edges, and marks around the center that show where the shots came from. `yaw` is
    /// the direction in which the player looks.
    pub fn draw(&self, yaw: f32, size: Vec2, canvas: &mut Canvas) {
        let fresh = |hit: &Hit| 1.0 - hit.age / VISIBLE;
        let latest = self.hits.iter().map(fresh).fold(0.0, f32::max);
        let weak = ((0.55 - self.amount) / 0.55).max(0.0);
        let edge = (0.35 * latest * latest + 0.5 * weak).min(0.7);
        if edge > 0.01 {
            draw_edges(size, Vec4::new(0.45, 0.0, 0.0, edge), canvas);
        }
        for hit in &self.hits {
            let from = Quat::from_rotation_y(-yaw) * hit.from;
            // Ahead is up.
            let direction = Vec2::new(from.x, from.z).normalize_or(Vec2::Y);
            draw_mark(size, direction, fresh(hit), canvas);
        }
    }
}

fn draw_edges(size: Vec2, color: Vec4, canvas: &mut Canvas) {
    let width = 0.28 * size.min_element();
    let (outer, inner) = (color, color.with_w(0.0));
    let corners = |inset: f32| {
        [
            Vec2::splat(inset),
            Vec2::new(size.x - inset, inset),
            size - inset,
            Vec2::new(inset, size.y - inset),
        ]
    };
    let (outside, inside) = (corners(0.0), corners(width));
    for i in 0..4 {
        let j = (i + 1) % 4;
        quad(
            [outside[i], outside[j], inside[j], inside[i]],
            [outer, outer, inner, inner],
            canvas,
        );
    }
}

/// A part of a ring around the center of the screen.
fn draw_mark(size: Vec2, direction: Vec2, strength: f32, canvas: &mut Canvas) {
    const PIECES: usize = 8;
    /// In radians.
    const LENGTH: f32 = 0.7;
    let radius = 0.2 * size.y;
    let point = |i: usize, radius: f32| {
        let angle = (i as f32 / PIECES as f32 - 0.5) * LENGTH;
        size / 2.0 + Vec2::from_angle(angle).rotate(direction) * radius
    };
    let color = |i: usize| {
        let side = (2.0 * i as f32 / PIECES as f32 - 1.0).abs();
        Vec4::new(0.9, 0.03, 0.01, 0.85 * strength * (1.0 - side * side))
    };
    for i in 0..PIECES {
        let thick = radius * 1.09;
        quad(
            [
                point(i, radius),
                point(i + 1, radius),
                point(i + 1, thick),
                point(i, thick),
            ],
            [color(i), color(i + 1), color(i + 1), color(i)],
            canvas,
        );
    }
}

fn quad(corners: [Vec2; 4], colors: [Vec4; 4], canvas: &mut Canvas) {
    let vertices = [0, 1, 2, 3].map(|i| CanvasVertex {
        position: corners[i],
        uv: Vec2::ZERO,
        color: CanvasVertex::encode(colors[i]),
    });
    canvas.triangles(vertices, &[0, 1, 2, 0, 2, 3], Paint::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_player_recovers_after_a_while_but_not_from_death() {
        let mut health = Health::default();
        health.hurt(0.5, Vec3::X);
        assert!(health.was_just_hurt());
        health.update(4.0);
        assert!(!health.was_just_hurt());
        assert_eq!(health.amount(), 0.5);
        for _ in 0..600 {
            health.update(1.0 / 60.0);
        }
        assert_eq!(health.amount(), 1.0);
        health.hurt(2.0, Vec3::X);
        assert!(health.is_dead());
        health.update(60.0);
        assert!(health.is_dead());
    }
}
