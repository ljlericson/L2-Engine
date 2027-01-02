use glam::{Mat4, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::{
    Camera, Canvas, Decal, DecalInstance, LiquidBurst, MaterialHandle, MeshHandle, ParticleBurst,
    Solid,
};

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
/// Clouds cast shadows on the scene, and light up what is in the shade.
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

/// Hides what is far away behind a color, such as that of the sky at the horizon.
///
/// Only what the camera sees changes. Light, shadows and mirror images stay as they are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fog {
    /// What it looks like where nothing shines through. Linear, like the light of the sun
    /// and sky, so [`Scene::exposure`] changes it, too.
    pub color: Vec3,
    /// Everything closer to the camera than this many meters is clear.
    pub start: f32,
    /// From this distance in meters on, it gets no denser.
    pub end: f32,
    /// How much it hides at most, from 0 to 1. With 1, nothing can be seen behind it.
    pub density: f32,
    /// How quickly it thins out above the camera: each meter, this fraction of it is lost.
    /// It keeps the sky and clouds higher up clear. With 0, the whole sky is hidden. At the
    /// height of the camera and below, the fog is the same everywhere.
    pub falloff: f32,
}

impl Default for Fog {
    fn default() -> Self {
        Self {
            color: Vec3::new(0.6, 0.7, 0.8),
            start: 50.0,
            end: 500.0,
            density: 1.0,
            falloff: 0.02,
        }
    }
}

/// A light that shines in all directions from one place, such as a lamp.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PointLight {
    /// Color and brightness, measured at a distance of one meter. At twice the
    /// distance, a quarter remains. Compare with [`Sun::color`].
    pub color: Vec3,
    /// Nothing farther away than this many meters is lit. A smaller range is
    /// faster to draw.
    pub range: f32,
    /// Size of the light source in meters. A larger one casts softer shadows.
    /// Objects within this distance, such as the bulb itself, cast no shadow.
    pub radius: f32,
    /// Whether objects block the light. Only the eight most important lights in
    /// view cast shadows at the same time.
    pub shadows: bool,
}

impl Default for PointLight {
    fn default() -> Self {
        Self {
            color: Vec3::splat(10.0),
            range: 15.0,
            radius: 0.05,
            shadows: true,
        }
    }
}

/// A light and where it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightInstance {
    pub light: PointLight,
    pub position: Vec3,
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
    /// For meshes that follow bones.
    pub skin: Option<SkinInstance>,
    /// Whether it blocks light.
    pub casts_shadow: bool,
}

/// Refers to bones added with [`Scene::add_skin`]. Only valid for that scene, until its
/// bones are cleared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SkinInstance {
    pub(crate) first: u32,
    pub(crate) count: u32,
}

/// Everything the renderer needs to draw one frame.
#[derive(Clone, Debug)]
pub struct Scene {
    pub camera: Camera,
    pub sun: Sun,
    pub sky: Sky,
    pub clouds: Option<Clouds>,
    pub fog: Option<Fog>,
    /// How far from the camera shadows are drawn, in meters. Shorter distances
    /// give sharper shadows.
    pub shadow_distance: f32,
    /// Multiplies the brightness of the image.
    pub exposure: f32,
    pub tone_mapping: ToneMapping,
    /// How strongly bright areas glow, from 0 to 1.
    pub bloom: f32,
    /// Seconds since the start, for things that move by themselves, such as clouds,
    /// particles and liquids.
    pub time: f32,
    /// In m/s², for particles and liquids.
    pub gravity: Vec3,
    pub instances: Vec<MeshInstance>,
    /// See [`add_skin`](Self::add_skin).
    pub bones: Vec<Mat4>,
    /// Up to 256 of those in view are drawn, starting with the most important.
    pub lights: Vec<LightInstance>,
    pub decals: Vec<DecalInstance>,
    /// Those that appear in this frame. The renderer remembers them until they are gone.
    pub particles: Vec<ParticleBurst>,
    /// What appears in this frame, like the particles.
    pub liquids: Vec<LiquidBurst>,
    /// What liquids and particles cannot enter. See [`Renderer::uses_solids`].
    ///
    /// [`Renderer::uses_solids`]: crate::Renderer::uses_solids
    pub solids: Vec<Solid>,
    /// Drawn on top of everything else.
    pub canvas: Canvas,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            camera: Camera::default(),
            sun: Sun::default(),
            sky: Sky::Atmosphere(Atmosphere::default()),
            clouds: None,
            fog: None,
            shadow_distance: 100.0,
            exposure: 1.0,
            tone_mapping: ToneMapping::default(),
            bloom: 0.04,
            time: 0.0,
            gravity: Vec3::new(0.0, -9.81, 0.0),
            instances: Vec::new(),
            bones: Vec::new(),
            lights: Vec::new(),
            decals: Vec::new(),
            particles: Vec::new(),
            liquids: Vec::new(),
            solids: Vec::new(),
            canvas: Canvas::default(),
        }
    }
}

impl Scene {
    pub fn draw(&mut self, mesh: MeshHandle, material: MaterialHandle, transform: Mat4) {
        self.instances.push(MeshInstance {
            mesh,
            material,
            transform,
            skin: None,
            casts_shadow: true,
        });
    }

    /// Adds the bones of a character, which several of its meshes can follow. Each
    /// matrix takes vertices from where they are in the mesh to where the bone moves
    /// them.
    pub fn add_skin(&mut self, bones: &[Mat4]) -> SkinInstance {
        let first = self.bones.len() as u32;
        self.bones.extend_from_slice(bones);
        SkinInstance {
            first,
            count: bones.len() as u32,
        }
    }

    /// Draws a mesh that follows bones. The transform is applied after that. A mesh
    /// without a [`skin`](crate::MeshData::skin) is drawn as usual.
    pub fn draw_skinned(
        &mut self,
        mesh: MeshHandle,
        material: MaterialHandle,
        transform: Mat4,
        skin: SkinInstance,
    ) {
        self.instances.push(MeshInstance {
            mesh,
            material,
            transform,
            skin: Some(skin),
            casts_shadow: true,
        });
    }

    /// Removes everything that is drawn, but keeps the camera, the light of the sun and
    /// sky, and the fog.
    pub fn clear(&mut self) {
        self.instances.clear();
        self.bones.clear();
        self.lights.clear();
        self.decals.clear();
        self.particles.clear();
        self.liquids.clear();
        self.solids.clear();
        self.canvas.clear();
    }

    /// See [`DecalInstance::transform`].
    pub fn add_decal(&mut self, decal: Decal, transform: Mat4) {
        self.decals.push(DecalInstance { decal, transform });
    }

    pub fn add_light(&mut self, light: PointLight, position: Vec3) {
        self.lights.push(LightInstance { light, position });
    }
}
