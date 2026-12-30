use std::{cmp::Ordering, collections::BinaryHeap, ops::ControlFlow};

use glam::{Vec2, Vec3, Vec3Swizzles};

use crate::grid::{Cell, Grid, Spot};

/// How far someone can be from the nearest floor, for example because they were pushed against
/// a wall.
const REACH: f32 = 1.5;
/// The same for a destination.
const GOAL_REACH: f32 = 1.0;
/// No search looks at more places than this.
const MOST: usize = 60_000;

/// A way to walk.
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    /// The corners, including both ends. It is possible to walk straight from each to the
    /// next.
    pub points: Vec<Vec3>,
    /// If not, there is no way, and this only leads as close as possible.
    pub complete: bool,
}

impl Path {
    /// In meters.
    pub fn length(&self) -> f32 {
        self.points.windows(2).map(|p| p[0].distance(p[1])).sum()
    }
}

/// An upright cylinder that is in the way for now, such as a person who stands there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Disc {
    pub center: Vec3,
    pub radius: f32,
}

impl Disc {
    fn covers(&self, point: Vec3) -> bool {
        let across = (point - self.center).xz().length_squared() < self.radius * self.radius;
        across && (point.y - self.center.y).abs() < 1.0
    }
}

/// A place that a search still has to look at.
struct Open {
    /// The length of the whole way through this place, at least.
    total: f32,
    /// The length up to here.
    length: f32,
    spot: Spot,
}

impl PartialEq for Open {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Open {}

impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Open {
    /// The heap returns the greatest first, which has to be the shortest way. Among equal
    /// ones, those that are nearly there save time.
    fn cmp(&self, other: &Self) -> Ordering {
        let total = other.total.total_cmp(&self.total);
        total.then(self.length.total_cmp(&other.length))
    }
}

/// What a search knows about each place.
struct Known {
    /// Where the places of each tile begin.
    first: Vec<usize>,
    places: Vec<(f32, Option<Spot>)>,
}

impl Known {
    fn new(grid: &Grid) -> Self {
        let mut count = 0;
        let first = grid.tile_sizes().map(|size| {
            let first = count;
            count += size;
            first
        });
        Self {
            first: first.collect(),
            places: vec![(f32::INFINITY, None); count],
        }
    }

    /// The length of the best way so far, and where it comes from.
    fn get(&mut self, spot: Spot) -> &mut (f32, Option<Spot>) {
        &mut self.places[self.first[spot.tile as usize] + spot.floor as usize]
    }
}

impl Grid {
    /// The shortest way between two places. If there is none, the way to the place that is
    /// closest to the destination. `None` if there is no floor near `from`.
    ///
    /// The destination counts as reached at the closest floor within a meter.
    ///
    /// Discs around `from` itself are ignored.
    pub fn find_path(&self, from: Vec3, to: Vec3, obstacles: &[Disc]) -> Option<Path> {
        let start = self.nearest_spot(from, REACH)?;
        let place = self.position(start);
        let goal = self.nearest_spot(to, GOAL_REACH);
        let target = goal.map_or(to, |goal| self.position(goal));
        let in_the_way = |disc: &Disc| !disc.covers(place) && !disc.covers(from);
        let obstacles: Vec<_> = obstacles.iter().copied().filter(in_the_way).collect();

        let estimate = |spot: Spot| self.position(spot).distance(target);
        let mut known = Known::new(self);
        *known.get(start) = (0.0, None);
        let mut open = BinaryHeap::from([Open {
            total: estimate(start),
            length: 0.0,
            spot: start,
        }]);
        let mut closest = (estimate(start), start);
        let mut looked_at = 0;
        while let Some(Open { length, spot, .. }) = open.pop() {
            if length > known.get(spot).0 {
                // There was a shorter way.
                continue;
            }
            let left = estimate(spot);
            if left < closest.0 {
                closest = (left, spot);
            }
            looked_at += 1;
            if Some(spot) == goal || looked_at > MOST {
                break;
            }
            self.neighbors(spot, |next, distance| {
                let length = length + distance;
                let best = known.get(next);
                if length < best.0 && !obstacles.iter().any(|o| o.covers(self.position(next))) {
                    *best = (length, Some(spot));
                    open.push(Open {
                        total: length + estimate(next),
                        length,
                        spot: next,
                    });
                }
            });
        }

        let end = closest.1;
        let complete = Some(end) == goal;
        let mut spots = vec![end];
        while let Some(from) = known.get(spots[spots.len() - 1]).1 {
            spots.push(from);
        }
        spots.reverse();
        let mut points = self.straighten(&spots, &obstacles);
        // The ends do not have to be in the center of a column.
        let is_near = |a: Vec3, b: Vec3| a.distance(b) < self.settings().cell_size;
        if is_near(from, points[0]) {
            points[0] = from;
        }
        if let Some(last) = points
            .last_mut()
            .filter(|last| complete && is_near(to, **last))
        {
            *last = to;
        }
        Some(Path { points, complete })
    }

    /// Whether someone could walk there in a straight line.
    pub fn can_walk(&self, from: Vec3, to: Vec3) -> bool {
        let near = self.settings().cell_size * 2.0;
        let start = self.nearest_spot(from, near);
        let end = self.nearest_spot(to, near);
        start
            .zip(end)
            .is_some_and(|(start, end)| self.is_straight(start, end, &[]))
    }

    /// Visits all places that can be reached, the nearest first, with the distance that
    /// someone has to walk there. Ends after `max_distance`, or when `visit` wants to.
    pub fn explore(
        &self,
        from: Vec3,
        max_distance: f32,
        mut visit: impl FnMut(Vec3, f32) -> ControlFlow<()>,
    ) {
        let Some(start) = self.nearest_spot(from, REACH) else {
            return;
        };
        let mut known = Known::new(self);
        *known.get(start) = (0.0, None);
        let mut open = BinaryHeap::from([Open {
            total: 0.0,
            length: 0.0,
            spot: start,
        }]);
        while let Some(Open { length, spot, .. }) = open.pop() {
            if length > known.get(spot).0 {
                continue;
            }
            if visit(self.position(spot), length).is_break() {
                return;
            }
            self.neighbors(spot, |next, distance| {
                let length = length + distance;
                let best = known.get(next);
                if length < best.0 && length <= max_distance {
                    *best = (length, Some(spot));
                    open.push(Open {
                        total: length,
                        length,
                        spot: next,
                    });
                }
            });
        }
    }

    /// Calls `found` with everything that is one step away, and the distance.
    fn neighbors(&self, spot: Spot, mut found: impl FnMut(Spot, f32)) {
        const SIDES: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
        let place = self.position(spot);
        let Cell { x, z } = self.cell(spot);
        let next = SIDES.map(|(dx, dz)| {
            let next = self.step(
                spot,
                Cell {
                    x: x + dx,
                    z: z + dz,
                },
            );
            if let Some(next) = next {
                found(next, self.position(next).distance(place));
            }
            next
        });
        for side in 0..4 {
            let other = (side + 1) % 4;
            // Not across the corner of something.
            let (Some(a), Some(b)) = (next[side], next[other]) else {
                continue;
            };
            let (first, second) = (SIDES[side], SIDES[other]);
            let corner = Cell {
                x: x + first.0 + second.0,
                z: z + first.1 + second.1,
            };
            if let Some(next) = self.step(a, corner)
                && self.step(b, corner) == Some(next)
            {
                found(next, self.position(next).distance(place));
            }
        }
    }

    /// Leaves out all places that are not needed as corners.
    fn straighten(&self, spots: &[Spot], obstacles: &[Disc]) -> Vec<Vec3> {
        let mut corners = vec![0];
        let mut at = 0;
        while at + 1 < spots.len() {
            let sees = |to: usize| self.is_straight(spots[at], spots[to], obstacles);
            // Looks twice as far each time, and then in between.
            let mut near = at + 1;
            let mut size = 2;
            while at + size < spots.len() && sees(at + size) {
                near = at + size;
                size *= 2;
            }
            let mut far = (at + size).min(spots.len());
            while far - near > 1 {
                let middle = (near + far) / 2;
                if sees(middle) {
                    near = middle;
                } else {
                    far = middle;
                }
            }
            at = near;
            corners.push(at);
        }
        corners
            .into_iter()
            .map(|corner| self.position(spots[corner]))
            .collect()
    }

    /// Whether all columns between two places can be walked through.
    fn is_straight(&self, from: Spot, to: Spot, obstacles: &[Disc]) -> bool {
        let end = self.cell(to);
        let mut cell = self.cell(from);
        let mut spot = from;
        let way = Vec2::new((end.x - cell.x) as f32, (end.z - cell.z) as f32);
        let side = (way.x.signum() as i32, way.y.signum() as i32);
        // The part of the way after which the line enters the next column in each direction.
        let size = way.abs().max(Vec2::splat(1e-9)).recip();
        let mut next = size * 0.5;
        while cell != end {
            let mut step = |x, z| {
                cell = Cell {
                    x: cell.x + x,
                    z: cell.z + z,
                };
                let there = self.step(spot, cell);
                spot = there.unwrap_or(spot);
                let free = |spot| !obstacles.iter().any(|o| o.covers(self.position(spot)));
                there.is_some_and(free)
            };
            let difference = (next.x - next.y) / size.min_element();
            let is_free = if difference.abs() < 1e-3 {
                // Exactly through a corner. Both columns beside it have to be free.
                next += size;
                step(0, side.1) && step(side.0, -side.1) && step(0, side.1)
            } else if difference < 0.0 {
                next.x += size.x;
                step(side.0, 0)
            } else {
                next.y += size.y;
                step(0, side.1)
            };
            if !is_free {
                return false;
            }
        }
        spot == to
    }
}
