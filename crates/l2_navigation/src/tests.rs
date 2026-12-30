use std::ops::ControlFlow;

use glam::Vec3;

use crate::{Disc, Grid, GridSettings, Path, Space, Tile, TileBuilder, TileId};

/// Asks a function for the floors.
struct Floors<F>(F);

impl<F: FnMut(f32, f32, &mut Vec<f32>)> Space for Floors<F> {
    fn floors(&mut self, x: f32, z: f32, floors: &mut Vec<f32>) {
        (self.0)(x, z, floors);
    }
}

/// Builds all tiles between -6.4 and 12.8 meters.
fn grid(floors: impl FnMut(f32, f32, &mut Vec<f32>)) -> Grid {
    let mut grid = Grid::new(GridSettings::default());
    let mut space = Floors(floors);
    for x in -1..2 {
        for z in -1..2 {
            grid.insert(Tile::build(TileId { x, z }, grid.settings(), &mut space));
        }
    }
    grid
}

/// A flat floor except where `solid` is true.
fn flat(mut solid: impl FnMut(f32, f32) -> bool) -> Grid {
    grid(move |x, z, floors| {
        if !solid(x, z) {
            floors.push(0.0);
        }
    })
}

fn at(x: f32, z: f32) -> Vec3 {
    Vec3::new(x, 0.0, z)
}

fn check(grid: &Grid, path: &Path) {
    for ends in path.points.windows(2) {
        assert!(grid.can_walk(ends[0], ends[1]), "{path:?}");
    }
}

#[test]
fn paths_in_the_open_are_straight() {
    let grid = flat(|_, _| false);
    let (from, to) = (at(-3.0, -5.0), at(9.3, 2.1));
    let path = grid.find_path(from, to, &[]).unwrap();
    assert_eq!(path.points, [from, to]);
    assert!(path.complete);
}

#[test]
fn paths_lead_around_walls() {
    // A wall across tiles, with a door at its end.
    let grid = flat(|x, z| (3.0..3.4).contains(&x) && z < 8.0);
    let path = grid.find_path(at(0.0, 0.0), at(6.0, 0.0), &[]).unwrap();
    check(&grid, &path);
    assert!(path.complete);
    let shortest = 3f32.hypot(8.1) + 0.4 + 2.6f32.hypot(8.1);
    let length = path.length();
    assert!(
        length > shortest - 0.2 && length < shortest * 1.04,
        "{length}"
    );
    assert!(path.points.len() <= 5, "{path:?}");
}

#[test]
fn unreachable_places_are_approached() {
    let around = |x: f32, z: f32| (x - 6.0).abs().max((z - 6.0).abs());
    let grid = flat(|x, z| (1.0..1.5).contains(&around(x, z)));
    let path = grid.find_path(at(0.0, 0.0), at(6.0, 6.0), &[]).unwrap();
    assert!(!path.complete);
    let end = path.points[path.points.len() - 1];
    assert!((around(end.x, end.z) - 1.6).abs() < 0.11, "{end}");
    assert!(!grid.can_walk(at(0.0, 0.0), at(6.0, 6.0)));

    // Far away from everything.
    assert_eq!(grid.find_path(at(100.0, 0.0), at(0.0, 0.0), &[]), None);
    let path = grid.find_path(at(0.0, 0.0), at(100.0, 0.0), &[]).unwrap();
    assert!(!path.complete);
    assert!(path.points[path.points.len() - 1].x > 12.5);
}

#[test]
fn stairs_lead_to_another_floor() {
    // Ten steps up to a bridge that crosses the ground, with a cliff at its other end.
    let grid = grid(|x, z, floors| {
        let on_stairs = (0.0..2.0).contains(&z);
        match on_stairs {
            true if (0.0..3.0).contains(&x) => floors.push((x / 0.3).floor() * 0.2 + 0.2),
            true if (3.0..8.0).contains(&x) => floors.extend([2.1, 0.0]),
            _ => floors.push(0.0),
        }
    });
    let top = Vec3::new(7.5, 2.1, 1.0);
    let path = grid.find_path(at(9.0, 1.0), top, &[]).unwrap();
    assert!(path.complete);
    check(&grid, &path);
    // Around to the first step, and all the way back.
    assert!(path.length() > 15.0, "{path:?}");
    // Below the bridge.
    let below = grid.find_path(at(5.0, -2.0), at(5.0, 4.0), &[]).unwrap();
    assert!(below.points.iter().all(|point| point.y == 0.0));
    assert_eq!(below.points.len(), 2);
    assert_eq!(grid.nearest(Vec3::new(5.1, 1.9, 1.1), 1.0).unwrap().y, 2.1);
    assert_eq!(grid.nearest(Vec3::new(5.1, 0.3, 1.1), 1.0).unwrap().y, 0.0);
}

#[test]
fn nobody_squeezes_between_diagonal_corners() {
    // Two rooms that only touch in one point.
    let grid = flat(|x, z| (x < 2.0) != (z < 2.0));
    let path = grid.find_path(at(0.0, 0.0), at(4.0, 4.0), &[]).unwrap();
    assert!(!path.complete);
    assert!(!grid.can_walk(at(1.0, 1.0), at(3.0, 3.0)));
}

#[test]
fn people_in_the_way_are_avoided() {
    let grid = flat(|_, z| z.abs() > 2.0);
    let (from, to) = (at(-3.0, 0.0), at(5.0, 0.0));
    let someone = Disc {
        center: at(1.0, 0.0),
        radius: 0.7,
    };
    let path = grid.find_path(from, to, &[someone]).unwrap();
    assert!(path.complete && path.points.len() > 2);
    for ends in path.points.windows(2) {
        for i in 0..=20 {
            let point = ends[0].lerp(ends[1], i as f32 / 20.0);
            assert!(point.distance(someone.center) > 0.55, "{path:?}");
        }
    }
    // Someone on another floor, and someone who stands right here, do not matter.
    let elsewhere = [
        Disc {
            center: Vec3::new(1.0, 3.0, 0.0),
            ..someone
        },
        Disc {
            center: at(-3.2, 0.0),
            ..someone
        },
    ];
    let path = grid.find_path(from, to, &elsewhere).unwrap();
    assert_eq!(path.points.len(), 2);
}

#[test]
fn exploring_visits_the_nearest_places_first() {
    let grid = flat(|x, z| (1.0..1.4).contains(&x) && z < 4.0);
    let mut last = 0.0;
    let mut behind = f32::INFINITY;
    grid.explore(at(0.0, 0.0), 12.0, |place, distance| {
        assert!(distance >= last && distance <= 12.0);
        assert!(distance > place.length() - 0.3);
        last = distance;
        if place.x > 1.4 && place.z.abs() < 0.2 {
            behind = behind.min(distance);
        }
        ControlFlow::Continue(())
    });
    assert!(last > 11.0);
    // The distance is how far they walk, not how far away it is.
    assert!(behind > 8.0 && behind < 9.5, "{behind}");

    let mut count = 0;
    grid.explore(at(0.0, 0.0), 12.0, |_, _| {
        count += 1;
        match count {
            10 => ControlFlow::Break(()),
            _ => ControlFlow::Continue(()),
        }
    });
    assert_eq!(count, 10);
}

#[test]
fn tiles_can_be_replaced_and_built_bit_by_bit() {
    let mut grid = flat(|_, _| false);
    let id = TileId { x: 0, z: 0 };
    let mut wall = Floors(|x: f32, _: f32, floors: &mut Vec<f32>| {
        if !(3.0..3.4).contains(&x) {
            floors.push(0.0);
        }
    });
    let whole = Tile::build(id, grid.settings(), &mut wall);
    let mut builder = TileBuilder::new(id, grid.settings());
    let mut calls = 1;
    let tile = loop {
        match builder.advance(100, &mut wall) {
            Some(tile) => break tile,
            None => calls += 1,
        }
    };
    assert_eq!(calls, 11);
    assert_eq!(tile, whole);

    assert!(grid.can_walk(at(1.0, 1.0), at(5.0, 1.0)));
    grid.insert(tile);
    assert!(!grid.can_walk(at(1.0, 1.0), at(5.0, 1.0)));
    assert_eq!(grid.tiles().count(), 9);
}

/// Compares with a much simpler search, in worlds full of random pillars.
#[test]
fn paths_are_as_short_as_they_can_be() {
    let mut seed = 7u32;
    let mut random = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as f32 / (1 << 24) as f32
    };
    for _ in 0..20 {
        let pillars: Vec<_> = (0..45)
            .map(|_| at(random() * 19.0 - 6.4, random() * 19.0 - 6.4))
            .collect();
        let grid = flat(|x, z| pillars.iter().any(|p| p.distance(at(x, z)) < 0.9));
        let mut place = || {
            let point = at(random() * 19.0 - 6.4, random() * 19.0 - 6.4);
            grid.nearest(point, 3.0).unwrap()
        };
        let (from, to) = (place(), place());
        let mut distance = None;
        grid.explore(from, 1000.0, |place, length| {
            if place == to {
                distance = Some(length);
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        });
        let path = grid.find_path(from, to, &[]).unwrap();
        check(&grid, &path);
        assert_eq!(path.complete, distance.is_some());
        if let Some(distance) = distance {
            // Straight lines are shorter than those along the grid.
            assert!(path.length() <= distance + 1e-3);
            assert!(path.length() > distance * 0.9);
        }
    }
}
