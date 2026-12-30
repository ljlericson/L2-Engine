//! Finds out which objects can be seen from where, to leave out the others.
//!
//! A frame shows the scene from many views: that of the camera, and one for each shadow
//! map. What none of them sees costs nothing beyond this check.

use glam::{Mat4, Vec3};

use crate::{
    LightInstance,
    camera::ViewVolume,
    lights::{FACES, MAX_SHADOWED, sides},
    shadows::{CASCADES, Cascades},
};

pub(crate) const CAMERA_VIEW: usize = 0;
/// The view of the first shadow map of the sun.
pub(crate) const FIRST_CASCADE_VIEW: usize = 1;
/// The view of the first shadow map of a point light.
pub(crate) const FIRST_LIGHT_VIEW: usize = FIRST_CASCADE_VIEW + CASCADES;
pub(crate) const VIEWS: usize = FIRST_LIGHT_VIEW + MAX_SHADOWED * FACES;

/// The views that see an object, with one bit for each. The camera has the highest bit.
///
/// When objects are sorted by this, the camera sees all or none of those in a row, and other
/// views see few gaps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Visibility(u64);

const _: () = assert!(VIEWS <= u64::BITS as usize);

impl Visibility {
    fn add(&mut self, view: usize) {
        self.0 |= 1 << (63 - view);
    }

    pub fn is_seen_by(self, view: usize) -> bool {
        self.0 >> (63 - view) & 1 != 0
    }

    /// Whether it is on any shadow map of a point light.
    pub fn is_seen_by_lights(self) -> bool {
        self.0 << FIRST_LIGHT_VIEW != 0
    }

    pub fn is_seen(self) -> bool {
        self.0 != 0
    }
}

/// A point light that casts shadows.
pub(crate) struct LightViews {
    /// The shadow map that it draws onto.
    pub map: usize,
    pub position: Vec3,
    range: f32,
    pub sides: [(Mat4, ViewVolume); FACES],
}

impl LightViews {
    pub fn new(map: usize, instance: &LightInstance) -> Self {
        Self {
            map,
            position: instance.position,
            range: instance.light.range,
            sides: sides(instance),
        }
    }

    pub fn view(&self, side: usize) -> usize {
        FIRST_LIGHT_VIEW + self.map * FACES + side
    }
}

/// All the views of a frame.
pub(crate) struct Views<'a> {
    pub camera: &'a ViewVolume,
    /// `None` if the sun does not shine.
    pub cascades: Option<&'a Cascades>,
    pub lights: &'a [LightViews],
}

impl Views<'_> {
    /// Finds the views that may see something in a sphere. Without `culling`, all of them do.
    pub fn of(
        &self,
        (center, radius): (Vec3, f32),
        casts_shadow: bool,
        culling: bool,
    ) -> Visibility {
        let mut seen = Visibility::default();
        if !culling || self.camera.contains(center, radius) {
            seen.add(CAMERA_VIEW);
        }
        if !casts_shadow {
            return seen;
        }
        let cascades = self.cascades.iter().flat_map(|cascades| &cascades.cascades);
        for (i, cascade) in cascades.enumerate() {
            if !culling || cascade.contains(center, radius) {
                seen.add(FIRST_CASCADE_VIEW + i);
            }
        }
        for light in self.lights {
            let reach = light.range + radius;
            if culling && center.distance_squared(light.position) >= reach * reach {
                continue;
            }
            for (side, (_, volume)) in light.sides.iter().enumerate() {
                if !culling || volume.contains(center, radius) {
                    seen.add(light.view(side));
                }
            }
        }
        seen
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Camera, PointLight};

    #[test]
    fn objects_are_seen_by_the_views_they_are_in() {
        let camera = Camera::default();
        let light = LightInstance {
            position: Vec3::new(50.0, 0.0, 0.0),
            light: PointLight {
                range: 5.0,
                ..Default::default()
            },
        };
        let to_sun = Vec3::Y;
        let cascades = Cascades::new(&camera, 1.0, to_sun, 30.0, 2048, std::iter::empty());
        let lights = [LightViews::new(1, &light)];
        let views = Views {
            camera: &ViewVolume::of_camera(&camera, 1.0),
            cascades: Some(&cascades),
            lights: &lights,
        };
        let seen = |x: f32, y: f32, z: f32, casts_shadow| {
            let visibility = views.of((Vec3::new(x, y, z), 0.5), casts_shadow, true);
            let views = (0..VIEWS).filter(|view| visibility.is_seen_by(*view));
            views.collect::<Vec<_>>()
        };
        let last = CASCADES;
        let in_front = seen(0.0, 0.0, -25.0, true);
        assert_eq!((in_front[0], in_front.last()), (CAMERA_VIEW, Some(&last)));
        assert_eq!(seen(0.0, 0.0, -25.0, false), [CAMERA_VIEW]);
        // Out of sight, but its shadow is not.
        assert_eq!(seen(0.0, 40.0, -25.0, true), in_front[1..]);
        assert_eq!(seen(0.0, 0.0, 200.0, true), []);
        // The first side looks along X.
        assert_eq!(seen(53.0, 0.0, 0.0, true), [FIRST_LIGHT_VIEW + FACES]);
        assert_eq!(seen(56.0, 0.0, 0.0, true), []);

        let all = views.of((Vec3::Z * 200.0, 0.5), true, false);
        let all = (0..VIEWS).filter(|view| all.is_seen_by(*view)).count();
        assert_eq!(all, 1 + CASCADES + FACES);
    }

    #[test]
    fn sorting_puts_everything_that_the_camera_sees_in_a_row() {
        let visibility = |views: &[usize]| {
            let mut visibility = Visibility::default();
            views.iter().for_each(|view| visibility.add(*view));
            visibility
        };
        let mut objects = [
            visibility(&[0, 3]),
            visibility(&[1, 2, VIEWS - 1]),
            visibility(&[0]),
            visibility(&[2]),
            visibility(&[0, 1]),
        ];
        objects.sort();
        let camera = objects.map(|object| object.is_seen_by(CAMERA_VIEW));
        assert_eq!(camera, [false, false, true, true, true]);
    }
}
