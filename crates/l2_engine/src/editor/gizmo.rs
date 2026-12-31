//! Handles to move, turn and scale something with the mouse, and the math for pointing at
//! things.

use std::{array, f32::consts::TAU};

use egui::{Color32, Painter, Pos2, Stroke};
use glam::{Mat4, Quat, Vec2, Vec3};
use l2_render::{Bounds, Camera};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Move,
    Turn,
    Scale,
}

/// What can be grabbed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    /// Moves or scales along an axis, or turns around it.
    Axis(usize),
    /// Moves along the two other axes.
    Plane(usize),
    /// Moves along the screen, or scales everything.
    Center,
}

/// What dragging a handle does, compared to the start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    Move(Vec3),
    Turn(Quat),
    Scale(Vec3),
}

/// The size of the steps in which things change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Steps {
    /// In meters.
    pub distance: f32,
    /// In degrees.
    pub angle: f32,
    pub scale: f32,
}

/// What a camera sees in a window, whose size and places are in points.
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub camera: Camera,
    pub size: Vec2,
}

#[derive(Clone, Copy, Debug)]
pub struct Ray {
    pub origin: Vec3,
    pub direction: Vec3,
}

impl View {
    fn aspect(&self) -> f32 {
        self.size.x / self.size.y.max(1.0)
    }

    /// Where a point is seen, unless it is behind the camera.
    pub fn project(&self, point: Vec3) -> Option<Vec2> {
        let clip = self.camera.view_projection(self.aspect()) * point.extend(1.0);
        if clip.w <= self.camera.near {
            return None;
        }
        let place = clip.truncate().truncate() / clip.w;
        Some((place * Vec2::new(0.5, -0.5) + 0.5) * self.size)
    }

    /// Both ends of what is visible of a line.
    pub fn project_line(&self, a: Vec3, b: Vec3) -> Option<[Vec2; 2]> {
        let forward = self.camera.rotation * Vec3::NEG_Z;
        let depth = |p: Vec3| (p - self.camera.position).dot(forward) - self.camera.near * 1.1;
        let (da, db) = (depth(a), depth(b));
        let (a, b) = match (da > 0.0, db > 0.0) {
            (false, false) => return None,
            (true, true) => (a, b),
            (true, false) => (a, a.lerp(b, da / (da - db) * 0.999)),
            (false, true) => (b.lerp(a, db / (db - da) * 0.999), b),
        };
        Some([self.project(a)?, self.project(b)?])
    }

    /// From the camera through a point in the window.
    pub fn ray(&self, point: Vec2) -> Ray {
        let place = (point / self.size.max(Vec2::ONE) * 2.0 - 1.0) * Vec2::new(self.aspect(), -1.0);
        let place = place * (self.camera.fov_y / 2.0).tan();
        Ray {
            origin: self.camera.position,
            direction: (self.camera.rotation * place.extend(-1.0)).normalize(),
        }
    }

    /// How long something at a place must be to look as long as one point.
    fn point_size(&self, place: Vec3) -> f32 {
        let forward = self.camera.rotation * Vec3::NEG_Z;
        let depth = (place - self.camera.position).dot(forward);
        depth.max(self.camera.near) * 2.0 * (self.camera.fov_y / 2.0).tan() / self.size.y.max(1.0)
    }
}

impl Ray {
    pub fn at(&self, distance: f32) -> Vec3 {
        self.origin + self.direction * distance
    }

    /// How far away the ray enters a box, and the direction of the side there. `None` if it
    /// misses the box or begins inside of it.
    pub fn enter(&self, bounds: Bounds, transform: Mat4) -> Option<(f32, Vec3)> {
        /// Flat things have a side too.
        const THIN: f32 = 1e-4;
        if transform.determinant().abs() < 1e-12 {
            return None;
        }
        let inverse = transform.inverse();
        let origin = inverse.transform_point3(self.origin);
        // Not normalized, so that distances stay the same.
        let direction = inverse.transform_vector3(self.direction);
        let (mut enter, mut leave, mut side) = (0.0, f32::INFINITY, None);
        for axis in 0..3 {
            let (min, max) = (bounds.min[axis] - THIN, bounds.max[axis] + THIN);
            if direction[axis].abs() < 1e-9 {
                if origin[axis] < min || origin[axis] > max {
                    return None;
                }
                continue;
            }
            let a = (min - origin[axis]) / direction[axis];
            let b = (max - origin[axis]) / direction[axis];
            if a.min(b) > enter {
                enter = a.min(b);
                side = Some(Vec3::AXES[axis] * -direction[axis].signum());
            }
            leave = leave.min(a.max(b));
        }
        let side = side.filter(|_| enter <= leave)?;
        let normal = inverse.transpose().transform_vector3(side);
        Some((enter, normal.normalize_or(Vec3::Y)))
    }

    /// The point where it goes through a plane.
    fn cross(&self, place: Vec3, normal: Vec3) -> Option<Vec3> {
        let toward = self.direction.dot(normal);
        let distance = (place - self.origin).dot(normal) / toward;
        // Far too flat to tell where that is.
        (toward.abs() > 0.02 && distance > 0.0).then(|| self.at(distance))
    }

    /// Where a line is closest to the ray, as the distance from `place`.
    fn along(&self, place: Vec3, axis: Vec3) -> Option<f32> {
        let apart = place - self.origin;
        let angle = axis.dot(self.direction);
        let difference = 1.0 - angle * angle;
        (difference > 1e-3)
            .then(|| (angle * apart.dot(self.direction) - axis.dot(apart)) / difference)
    }
}

/// The handles of a tool around some place.
#[derive(Clone, Copy, Debug)]
pub struct Gizmo {
    pub tool: Tool,
    pub place: Vec3,
    /// How the axes are turned.
    pub axes: Quat,
}

// In points.
const LENGTH: f32 = 84.0;
const RING: f32 = 76.0;
const CENTER: f32 = 9.0;
/// From where to where the squares go, which move things along two axes.
const SQUARE: [f32; 2] = [22.0, 38.0];
/// How close is close enough to grab something.
const NEAR: f32 = 8.0;

impl Gizmo {
    fn axis(&self, axis: usize) -> Vec3 {
        self.axes * Vec3::AXES[axis]
    }

    /// The corners of the square between the two other axes.
    fn square(&self, axis: usize, unit: f32) -> [Vec3; 4] {
        let (a, b) = (self.axis((axis + 1) % 3), self.axis((axis + 2) % 3));
        let [near, far] = SQUARE.map(|length| length * unit);
        [(near, near), (far, near), (far, far), (near, far)]
            .map(|(x, y)| self.place + a * x + b * y)
    }

    fn ring(&self, axis: usize, unit: f32) -> Vec<Vec3> {
        const PARTS: usize = 64;
        let (a, b) = (self.axis((axis + 1) % 3), self.axis((axis + 2) % 3));
        let angles = (0..=PARTS).map(|i| i as f32 / PARTS as f32 * TAU);
        angles
            .map(|angle| self.place + (a * angle.cos() + b * angle.sin()) * RING * unit)
            .collect()
    }

    /// What the pointer would grab.
    pub fn handle_at(&self, view: &View, pointer: Vec2) -> Option<Handle> {
        let center = view.project(self.place)?;
        let unit = view.point_size(self.place);
        if self.tool != Tool::Turn && center.distance(pointer) <= CENTER {
            return Some(Handle::Center);
        }
        if self.tool == Tool::Move {
            let inside = |axis: &usize| {
                let corners = self.square(*axis, unit).map(|corner| view.project(corner));
                let corners: Option<Vec<_>> = corners.into_iter().collect();
                corners.is_some_and(|corners| is_inside(pointer, &corners))
            };
            if let Some(axis) = (0..3).find(inside) {
                return Some(Handle::Plane(axis));
            }
        }
        let distance = |axis: usize| {
            let points = match self.tool {
                Tool::Turn => self.ring(axis, unit),
                _ => vec![
                    self.place,
                    self.place + self.axis(axis) * (LENGTH + 6.0) * unit,
                ],
            };
            let lines = points
                .windows(2)
                .filter_map(|p| view.project_line(p[0], p[1]));
            let distances = lines.map(|[a, b]| distance_to_line(pointer, a, b));
            distances.fold(f32::INFINITY, f32::min)
        };
        let distances: [f32; 3] = array::from_fn(distance);
        let nearest = (0..3).min_by(|a, b| distances[*a].total_cmp(&distances[*b]))?;
        (distances[nearest] <= NEAR).then_some(Handle::Axis(nearest))
    }

    pub fn paint(&self, view: &View, painter: &Painter, marked: Option<Handle>) {
        const COLORS: [Color32; 3] = [
            Color32::from_rgb(240, 80, 80),
            Color32::from_rgb(110, 210, 80),
            Color32::from_rgb(80, 140, 255),
        ];
        const MARKED: Color32 = Color32::from_rgb(255, 220, 60);
        let Some(center) = view.project(self.place) else {
            return;
        };
        let unit = view.point_size(self.place);
        let color = |handle: Handle, usual: Color32| match marked == Some(handle) {
            true => MARKED,
            false => usual,
        };
        for (axis, usual) in COLORS.into_iter().enumerate() {
            let paint = color(Handle::Axis(axis), usual);
            if self.tool == Tool::Turn {
                for points in self.ring(axis, unit).windows(2) {
                    let toward = view.camera.position - self.place;
                    // The half behind it is hard to see.
                    let hidden = (points[0] - self.place).dot(toward) < 0.0;
                    let paint = if hidden {
                        paint.gamma_multiply(0.25)
                    } else {
                        paint
                    };
                    if let Some(line) = view.project_line(points[0], points[1]) {
                        painter.line_segment(line.map(pos), Stroke::new(2.5, paint));
                    }
                }
                continue;
            }
            let end = self.place + self.axis(axis) * LENGTH * unit;
            let Some([from, to]) = view.project_line(self.place, end) else {
                continue;
            };
            painter.line_segment([pos(from), pos(to)], Stroke::new(3.0, paint));
            let forward = (to - from).normalize_or_zero();
            let side = forward.perp();
            let tip = match self.tool {
                Tool::Move => vec![to + forward * 11.0, to + side * 5.5, to - side * 5.5],
                _ => vec![
                    to + side * 5.0 - forward * 5.0,
                    to + side * 5.0 + forward * 5.0,
                    to - side * 5.0 + forward * 5.0,
                    to - side * 5.0 - forward * 5.0,
                ],
            };
            let tip = tip.into_iter().map(pos).collect();
            painter.add(egui::Shape::convex_polygon(tip, paint, Stroke::NONE));
            if self.tool == Tool::Move {
                let corners = self.square(axis, unit).map(|corner| view.project(corner));
                let corners: Option<Vec<_>> = corners.into_iter().collect();
                if let Some(corners) = corners {
                    let paint = color(Handle::Plane(axis), usual);
                    let corners = corners.into_iter().map(pos).collect();
                    let stroke = Stroke::new(1.0, paint);
                    let fill = paint.gamma_multiply(0.45);
                    painter.add(egui::Shape::convex_polygon(corners, fill, stroke));
                }
            }
        }
        if self.tool != Tool::Turn {
            let paint = color(Handle::Center, Color32::WHITE);
            painter.circle_filled(pos(center), 5.0, paint.gamma_multiply(0.9));
            painter.circle_stroke(pos(center), 5.0, Stroke::new(1.0, Color32::BLACK));
        }
    }
}

/// A handle that was grabbed.
#[derive(Clone, Copy, Debug)]
pub struct Drag {
    gizmo: Gizmo,
    pub handle: Handle,
    pointer: Vec2,
    start: Start,
}

#[derive(Clone, Copy, Debug)]
enum Start {
    /// The distance from the center along an axis.
    Distance(f32),
    Point(Vec3),
}

impl Drag {
    pub fn new(gizmo: Gizmo, handle: Handle, view: &View, pointer: Vec2) -> Option<Self> {
        let ray = view.ray(pointer);
        let start = match (gizmo.tool, handle) {
            (Tool::Turn, Handle::Axis(axis)) => {
                Start::Point(ray.cross(gizmo.place, gizmo.axis(axis))?)
            }
            (_, Handle::Axis(axis)) => Start::Distance(ray.along(gizmo.place, gizmo.axis(axis))?),
            (_, Handle::Plane(axis)) => Start::Point(ray.cross(gizmo.place, gizmo.axis(axis))?),
            (_, Handle::Center) => Start::Point(ray.cross(gizmo.place, ahead(view))?),
        };
        Some(Self {
            gizmo,
            handle,
            pointer,
            start,
        })
    }

    /// `None` if the pointer is where nothing sensible would happen.
    pub fn change(&self, view: &View, pointer: Vec2, steps: Option<Steps>) -> Option<Change> {
        let Gizmo { tool, place, axes } = self.gizmo;
        let ray = view.ray(pointer);
        match (tool, self.handle, self.start) {
            (Tool::Move, Handle::Axis(axis), Start::Distance(start)) => {
                let distance = ray.along(place, self.gizmo.axis(axis))? - start;
                let way = Vec3::AXES[axis] * distance;
                Some(self.moved(way, &[axis], steps))
            }
            (Tool::Move, Handle::Plane(axis), Start::Point(start)) => {
                let way = ray.cross(place, self.gizmo.axis(axis))? - start;
                let others = [(axis + 1) % 3, (axis + 2) % 3];
                Some(self.moved(axes.inverse() * way, &others, steps))
            }
            (Tool::Move, Handle::Center, Start::Point(start)) => {
                let way = ray.cross(place, ahead(view))? - start;
                Some(self.moved(axes.inverse() * way, &[0, 1, 2], steps))
            }
            (Tool::Turn, Handle::Axis(axis), Start::Point(start)) => {
                let normal = self.gizmo.axis(axis);
                let (from, to) = (start - place, ray.cross(place, normal)? - place);
                let angle = from.cross(to).dot(normal).atan2(from.dot(to));
                let angle = match steps {
                    Some(steps) => snapped(angle, steps.angle.to_radians()),
                    None => angle,
                };
                Some(Change::Turn(Quat::from_axis_angle(normal, angle)))
            }
            (Tool::Scale, Handle::Axis(axis), Start::Distance(start)) => {
                let factor = ray.along(place, self.gizmo.axis(axis))? / start;
                let mut factors = Vec3::ONE;
                factors[axis] = sensible_scale(factor, steps);
                Some(Change::Scale(factors))
            }
            (Tool::Scale, Handle::Center, _) => {
                let way = (pointer - self.pointer) * Vec2::new(1.0, -1.0);
                let factor = (way.element_sum() / 150.0).exp();
                Some(Change::Scale(Vec3::splat(sensible_scale(factor, steps))))
            }
            _ => None,
        }
    }

    /// A way along the axes of the gizmo.
    fn moved(&self, mut way: Vec3, along: &[usize], steps: Option<Steps>) -> Change {
        let Gizmo { place, axes, .. } = self.gizmo;
        if let Some(steps) = steps {
            for axis in along {
                // On a grid in the world, if the axes are those of the world.
                let start = match axes == Quat::IDENTITY {
                    true => place[*axis],
                    false => 0.0,
                };
                way[*axis] = snapped(start + way[*axis], steps.distance) - start;
            }
        }
        Change::Move(axes * way)
    }
}

fn ahead(view: &View) -> Vec3 {
    view.camera.rotation * Vec3::NEG_Z
}

fn snapped(value: f32, step: f32) -> f32 {
    match step > 0.0 {
        true => (value / step).round() * step,
        false => value,
    }
}

fn sensible_scale(factor: f32, steps: Option<Steps>) -> f32 {
    let factor = steps.map_or(factor, |steps| snapped(factor, steps.scale));
    factor.clamp(0.01, 1000.0)
}

pub fn pos(point: Vec2) -> Pos2 {
    Pos2::new(point.x, point.y)
}

fn distance_to_line(point: Vec2, a: Vec2, b: Vec2) -> f32 {
    let way = b - a;
    let amount = (point - a).dot(way) / way.length_squared().max(1e-6);
    point.distance(a + way * amount.clamp(0.0, 1.0))
}

/// Whether a point is in a convex shape.
fn is_inside(point: Vec2, corners: &[Vec2]) -> bool {
    let next = corners.iter().cycle().skip(1);
    let sides = corners
        .iter()
        .zip(next)
        .map(|(a, b)| (b - a).perp_dot(point - a));
    let sides: Vec<_> = sides.collect();
    sides.iter().all(|side| *side > 0.0) || sides.iter().all(|side| *side < 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Looks at the origin from 10 meters away.
    fn view() -> View {
        let position = Vec3::new(4.0, 6.0, 7.0);
        let ahead = -position.normalize();
        let yaw = (-ahead.x).atan2(-ahead.z);
        View {
            camera: Camera {
                position,
                rotation: Quat::from_rotation_y(yaw) * Quat::from_rotation_x(ahead.y.asin()),
                ..Default::default()
            },
            size: Vec2::new(1600.0, 900.0),
        }
    }

    fn gizmo(tool: Tool) -> Gizmo {
        Gizmo {
            tool,
            place: Vec3::new(0.5, 0.2, -0.3),
            axes: Quat::IDENTITY,
        }
    }

    #[test]
    fn rays_go_where_the_pointer_is() {
        let view = view();
        let center = view.project(Vec3::ZERO).unwrap();
        assert!(center.distance(view.size / 2.0) < 0.01);
        for point in [Vec3::X * 2.0, Vec3::new(-1.0, 2.0, 0.5)] {
            let ray = view.ray(view.project(point).unwrap());
            let distance = point.distance(ray.origin);
            assert!(ray.at(distance).distance(point) < 1e-3);
        }
        assert_eq!(view.project(Vec3::new(8.0, 12.0, 14.0)), None);
    }

    #[test]
    fn rays_find_boxes() {
        let unit = Bounds {
            min: Vec3::splat(-0.5),
            max: Vec3::splat(0.5),
        };
        let place = Mat4::from_scale_rotation_translation(
            Vec3::new(1.0, 1.0, 4.0),
            Quat::from_rotation_y(TAU / 4.0),
            Vec3::X * 10.0,
        );
        let ray = |origin| Ray {
            origin,
            direction: Vec3::X,
        };
        let (distance, side) = ray(Vec3::ZERO).enter(unit, place).unwrap();
        assert!((distance - 8.0).abs() < 1e-3, "{distance}");
        assert!(side.distance(Vec3::NEG_X) < 1e-3, "{side}");
        assert_eq!(ray(Vec3::Y).enter(unit, place), None);
        assert_eq!(ray(Vec3::X * 10.0).enter(unit, place), None);
        assert_eq!(ray(Vec3::X * 20.0).enter(unit, place), None);
        // Something flat.
        let flat = Bounds {
            min: Vec3::new(-1.0, 0.0, -1.0),
            max: Vec3::new(1.0, 0.0, 1.0),
        };
        let down = Ray {
            origin: Vec3::Y * 3.0,
            direction: Vec3::NEG_Y,
        };
        let (distance, side) = down.enter(flat, Mat4::IDENTITY).unwrap();
        assert!((distance - 3.0).abs() < 1e-3 && side == Vec3::Y);
    }

    /// Drags from the handle to where `target` is seen.
    fn drag(tool: Tool, from: Vec3, to: Vec3, steps: Option<Steps>) -> (Handle, Change) {
        let (view, gizmo) = (view(), gizmo(tool));
        let start = view.project(from).unwrap();
        let handle = gizmo.handle_at(&view, start).unwrap();
        let drag = Drag::new(gizmo, handle, &view, start).unwrap();
        let end = view.project(to).unwrap();
        (handle, drag.change(&view, end, steps).unwrap())
    }

    #[test]
    fn things_follow_the_pointer() {
        let place = gizmo(Tool::Move).place;
        for axis in 0..3 {
            let grab = place + Vec3::AXES[axis] * 0.7;
            let (handle, change) = drag(Tool::Move, grab, grab + Vec3::AXES[axis] * 1.5, None);
            assert_eq!(handle, Handle::Axis(axis));
            let Change::Move(way) = change else {
                panic!("{change:?}");
            };
            assert!(way.distance(Vec3::AXES[axis] * 1.5) < 1e-2, "{way}");
        }
        // Along the ground.
        let unit = view().point_size(place);
        let grab = place + Vec3::new(30.0, 0.0, 30.0) * unit;
        let goal = grab + Vec3::new(1.0, 0.0, -2.0);
        let (handle, change) = drag(Tool::Move, grab, goal, None);
        assert_eq!(handle, Handle::Plane(1));
        let Change::Move(way) = change else {
            panic!("{change:?}");
        };
        assert!(way.distance(Vec3::new(1.0, 0.0, -2.0)) < 1e-2, "{way}");
    }

    #[test]
    fn steps_lead_to_round_places() {
        let steps = Steps {
            distance: 0.25,
            angle: 15.0,
            scale: 0.1,
        };
        let place = gizmo(Tool::Move).place;
        let grab = place + Vec3::X * 0.7;
        let (_, change) = drag(Tool::Move, grab, grab + Vec3::X * 1.1, Some(steps));
        let Change::Move(way) = change else {
            panic!("{change:?}");
        };
        assert!((place + way).distance(Vec3::new(1.5, 0.2, -0.3)) < 1e-4);
        let round = snapped(0.3, steps.angle.to_radians()).to_degrees();
        assert!((round - 15.0).abs() < 1e-3);
    }

    #[test]
    fn rings_turn_and_boxes_scale() {
        let view = view();
        let place = gizmo(Tool::Turn).place;
        let radius = RING * view.point_size(place);
        // On the ring around Y, on the side of the camera.
        let at =
            |degrees: f32| place + Quat::from_rotation_y(degrees.to_radians()) * Vec3::Z * radius;
        let (handle, change) = drag(Tool::Turn, at(35.0), at(65.0), None);
        assert_eq!(handle, Handle::Axis(1));
        let Change::Turn(turn) = change else {
            panic!("{change:?}");
        };
        assert!(turn.angle_between(Quat::from_rotation_y(30_f32.to_radians())) < 0.01);

        let grab = place + Vec3::Y * 0.5;
        let (_, change) = drag(Tool::Scale, grab, place + Vec3::Y, None);
        let Change::Scale(scale) = change else {
            panic!("{change:?}");
        };
        assert!(scale.distance(Vec3::new(1.0, 2.0, 1.0)) < 0.02, "{scale}");
        let (handle, _) = drag(Tool::Scale, place, place + Vec3::Y, None);
        assert_eq!(handle, Handle::Center);
    }
}
