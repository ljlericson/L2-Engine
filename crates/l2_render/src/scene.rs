use glam::{Mat4, Vec2, Vec3};

use crate::{Camera, MaterialHandle, MeshHandle};

/// The sun: a light so far away that its rays are parallel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sun {
    /// The direction the light travels in. Need not be normalized.
    pub direction: Vec3,
    /// Color and brightness above the atmosphere. Below an
    /// [`Atmosphere`](Sky::Atmosphere), less light reaches the ground, and it
    /// turns orange when the sun is low.
    pub color: Vec3,
    /// Apparent radius in radians. A larger sun casts softer shadows.
    pub angular_radius: f32,
}

impl Default for Sun {
    fn default() -> Self {
        Self {
            direction: Vec3::new(-0.4, -1.0, -0.6),
            color: Vec3::splat(6.0),
            // The size of the real sun.
            angular_radius: 0.00465,
        }
    }
}

/// What surrounds the scene. It is visible in the background, fills shadows with
/// light, and is reflected by shiny materials.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sky {
    /// A realistic daytime sky whose colors follow from the position of the sun.
    Atmosphere(Atmosphere),
    /// The same color in all directions.
    Uniform(Vec3),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Atmosphere {
    /// Amount of dust and moisture in the air. 1 is a clear day; more makes the
    /// horizon paler and the glow around the sun larger.
    pub haze: f32,
    /// Color of the land beyond the scene, which reflects light from below.
    pub ground_albedo: Vec3,
}

impl Default for Atmosphere {
    fn default() -> Self {
        Self {
            haze: 1.0,
            ground_albedo: Vec3::splat(0.25),
        }
    }
}

/// A layer of volumetric clouds. The camera should stay below it.
///
/// Clouds brighten shadows and, as the sky becomes overcast, block the sun.
/// Single clouds do not cast shadows on the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clouds {
    /// How much of the sky is covered, from 0 to 1.
    pub coverage: f32,
    /// How opaque the clouds are. 1 is typical.
    pub density: f32,
    /// Height of the flat cloud base in meters.
    pub altitude: f32,
    /// Distance from the base to the highest tops in meters.
    pub thickness: f32,
    /// Movement along X and Z in meters per second.
    pub wind: Vec2,
}

impl Clouds {
    /// From 0 if the sun shines through gaps to 1 if there are none.
    pub(crate) fn overcast(&self) -> f32 {
        let t = ((self.coverage - 0.6) / 0.4).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t) * self.density.clamp(0.0, 1.0)
    }

    /// The height of the middle of the layer in kilometers.
    pub(crate) fn middle(&self) -> f32 {
        (self.altitude + self.thickness / 2.0) / 1000.0
    }
}

impl Default for Clouds {
    fn default() -> Self {
        Self {
            coverage: 0.45,
            density: 1.0,
            altitude: 1500.0,
            thickness: 1600.0,
            wind: Vec2::new(12.0, 5.0),
        }
    }
}

/// How the brightness of the scene is turned into colors on the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToneMapping {
    /// Compresses highlights smoothly, like film.
    #[default]
    Filmic,
    /// Shows values from 0 to 1 unchanged and cuts off the rest.
    None,
}

/// One object to draw.
#[derive(Clone, Copy, Debug)]
pub struct MeshInstance {
    pub mesh: MeshHandle,
    pub material: MaterialHandle,
    pub transform: Mat4,
}

/// Everything the renderer needs to draw one frame.
#[derive(Clone, Debug)]
pub struct Scene {
    pub camera: Camera,
    pub sun: Sun,
    pub sky: Sky,
    pub clouds: Option<Clouds>,
    /// How far from the camera shadows are drawn, in meters. Shorter distances
    /// give sharper shadows.
    pub shadow_distance: f32,
    /// Multiplies the brightness of the image.
    pub exposure: f32,
    pub tone_mapping: ToneMapping,
    /// How strongly bright areas glow, from 0 to 1.
    pub bloom: f32,
    /// Seconds since the start, for things that move by themselves.
    pub time: f32,
    pub instances: Vec<MeshInstance>,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            camera: Camera::default(),
            sun: Sun::default(),
            sky: Sky::Atmosphere(Atmosphere::default()),
            clouds: None,
            shadow_distance: 100.0,
            exposure: 1.0,
            tone_mapping: ToneMapping::default(),
            bloom: 0.04,
            time: 0.0,
            instances: Vec::new(),
        }
    }
}

impl Scene {
    pub fn draw(&mut self, mesh: MeshHandle, material: MaterialHandle, transform: Mat4) {
        self.instances.push(MeshInstance {
            mesh,
            material,
            transform,
        });
    }
}
