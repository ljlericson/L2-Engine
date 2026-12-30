use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Mat4, Vec3};
use std::{mem, time::Duration};
use wgpu::util::DeviceExt;

use crate::{
    Bounds, GpuContext, LightInstance, Material, MeshData, Scene, TextureData,
    ambient_occlusion::{AmbientOcclusion, AmbientOcclusionTargets},
    camera::ViewVolume,
    canvas::CanvasRenderer,
    clouds::{self, CloudRenderer, CloudShadow},
    details::{DetailTargets, Details},
    environment::{Environment, sunlight},
    frame::{FrameInputs, FrameRaw},
    gpu_util::{HDR_FORMAT, bind_group, constant_buffer, extent, texture, uniform_buffer},
    lights::{self, LightRaw, LightShadowMaps, MAX_LIGHTS},
    liquid::LiquidSimulation,
    liquid_surface::LiquidSurface,
    particles::{Particles, Side},
    pipelines::{InstanceRaw, Pipelines, SAMPLES},
    post::{PostProcessing, PostTargets},
    scene::SkinInstance,
    shadows::{CASCADES, Cascades, ShadowMaps, bounding_sphere},
    skinning::{GpuSkin, Skinning},
    solids::Solids,
    texture::{GpuTexture, TextureUploader},
    timer::GpuTimer,
    transparency::{
        Area, Picture, TintMaps, Transparency, TransparencyRenderer, TransparencyTargets,
        distance_to_box, steps,
    },
    visibility::{
        CAMERA_VIEW, FIRST_CASCADE_VIEW, FIRST_LIGHT_VIEW, LightViews, VIEWS, Views, Visibility,
    },
};

/// Refers to a mesh uploaded with [`Renderer::add_mesh`]. Only valid for the
/// renderer that returned it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MeshHandle(u32);

/// Refers to a texture uploaded with [`Renderer::add_texture`]. Only valid for
/// the renderer that returned it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TextureHandle(u32);

#[cfg(test)]
impl TextureHandle {
    pub(crate) fn for_test(index: u32) -> Self {
        Self(index)
    }
}

/// Refers to a material created with [`Renderer::add_material`]. Only valid for
/// the renderer that returned it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MaterialHandle(u32);

struct GpuMaterial {
    uniform: wgpu::Buffer,
    /// In the order of the bindings in `mesh.wgsl`.
    textures: [MaterialTexture; 5],
    bind_group: wgpu::BindGroup,
    cutout: bool,
    double_sided: bool,
    transparency: Option<Transparency>,
}

/// Keeps a texture alive for as long as a material uses it.
struct MaterialTexture {
    /// `None` for the white placeholder.
    handle: Option<TextureHandle>,
    view: wgpu::TextureView,
    sampler: wgpu::Sampler,
}

impl MaterialTexture {
    fn new(handle: Option<TextureHandle>, texture: &GpuTexture) -> Self {
        Self {
            handle,
            view: texture.view.clone(),
            sampler: texture.sampler.clone(),
        }
    }
}

struct GpuMesh {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
    /// Without following any bones.
    bounds: Option<Bounds>,
    skin: Option<GpuSkin>,
}

/// Mirrors `Material` in `mesh.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MaterialRaw {
    base_color: [f32; 4],
    emissive: [f32; 4],
    metallic: f32,
    roughness: f32,
    occlusion_strength: f32,
    alpha_cutoff: f32,
    transmission: f32,
    refractive_index: f32,
    reflectance: f32,
    thickness: f32,
    blend: f32,
    double_sided: f32,
    padding: [f32; 2],
}

/// Instances with equal keys are drawn together. The fields are ordered from
/// the most to the least expensive to switch between.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct BatchKey {
    transparency: Option<Transparency>,
    casts_shadow: bool,
    cutout: bool,
    /// The transform mirrors the mesh, which reverses its winding.
    mirrored: bool,
    double_sided: bool,
    material: MaterialHandle,
    mesh: MeshHandle,
    skin: Option<SkinInstance>,
}

struct Batch {
    key: BatchKey,
    /// Where the vertices are in the buffer of those that follow bones.
    moved_vertices: Option<i32>,
    instances: std::ops::Range<u32>,
}

/// An instance in the scene.
struct Object {
    key: BatchKey,
    transform: Mat4,
    /// The center and radius of a sphere around it.
    bounds: (Vec3, f32),
    visibility: Visibility,
    /// From the camera. Only needed for what can be seen through.
    distance: f32,
}

/// The objects that can be seen from anywhere, sorted into batches.
struct DrawList {
    batches: Vec<Batch>,
    /// Of each instance.
    visibility: Vec<Visibility>,
    /// What the camera sees that can be seen through, from the farthest to the nearest.
    transparent: Vec<Transparent>,
}

struct Transparent {
    /// An index into the batches.
    batch: usize,
    instance: u32,
    /// The center and radius of a sphere around it.
    bounds: (Vec3, f32),
}

/// What the renderer had to do for a frame. Returned by [`Renderer::stats`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameStats {
    /// How many [instances](Scene::instances) the scene has.
    pub objects: usize,
    /// How many of them may be in view of the camera.
    pub in_view: usize,
    /// How many are out of view, but may throw a shadow into it.
    pub only_shadows: usize,
    /// How often the GPU was told to draw some of them, for the picture as well as for
    /// shadows. Fewer are better.
    pub draw_calls: usize,
    /// How many triangles that were, all in all.
    pub triangles: u64,
}

/// What a pass over the scene's meshes writes.
#[derive(Clone, Copy, PartialEq)]
enum MeshPass {
    SunShadow,
    /// What sunlight becomes on its way through glass.
    SunTint,
    LampShadow,
    Depth,
    /// The depth of what can be seen through.
    TransparentDepth,
    Color,
}

/// Everything whose size depends on the size of the screen.
struct Targets {
    size: (u32, u32),
    depth: wgpu::TextureView,
    multisampled: wgpu::TextureView,
    scene: wgpu::Texture,
    scene_view: wgpu::TextureView,
    details: DetailTargets,
    ambient_occlusion: AmbientOcclusionTargets,
    /// Created when there is first something to see through.
    transparency: Option<TransparencyTargets>,
    lighting: wgpu::BindGroup,
    post: PostTargets,
}

/// Draws scenes.
///
/// Each frame goes through these passes: moving what follows bones, as well as liquids and
/// particles, shadow maps, depth, ambient occlusion, stains and decals, clouds and their
/// shadows, colors with the sky behind them, liquids, glass and the like, particles, bloom
/// and tone mapping, and the canvas.
pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipelines: Pipelines,
    texture_uploader: TextureUploader,
    /// Used by materials without a texture.
    white: GpuTexture,
    /// `None` if removed. Their places are not used again, so that old handles
    /// never refer to something else.
    textures: Vec<Option<GpuTexture>>,
    materials: Vec<GpuMaterial>,
    meshes: Vec<GpuMesh>,

    frame: wgpu::Buffer,
    /// The view-projection matrices of the camera, the shadow cascades, and the
    /// shadow maps of point lights.
    views: wgpu::Buffer,
    view_stride: u32,
    frame_bind_group: wgpu::BindGroup,
    instances: wgpu::Buffer,
    skinning: Skinning,
    lights: wgpu::Buffer,

    environment: Environment,
    shadow_maps: ShadowMaps,
    light_shadow_maps: LightShadowMaps,
    cloud_shadow_map: wgpu::TextureView,
    ambient_occlusion: AmbientOcclusion,
    /// Created together with the first material that can be seen through.
    transparency: Option<TransparencyRenderer>,
    no_tint: TintMaps,
    /// Whether something was replaced that all surfaces use.
    lighting_changed: bool,
    /// Created when a scene first has clouds, since generating them takes time.
    clouds: Option<CloudRenderer>,
    no_clouds: wgpu::TextureView,
    post: PostProcessing,
    canvas: CanvasRenderer,

    details: Details,
    solids: Solids,
    particles: Particles,
    /// Created when a scene first has any.
    liquid: Option<(LiquidSimulation, LiquidSurface)>,

    targets: Option<Targets>,
    previous_view_projection: Mat4,
    frame_number: u32,
    /// Of the previous frame.
    time: Option<f32>,

    /// Whether to leave out what cannot be seen. This never changes the picture, so there
    /// is no reason to turn it off other than to see how much time it saves.
    pub culling: bool,
    stats: FrameStats,
    timer: Option<GpuTimer>,
}

impl Renderer {
    /// Creates a renderer that draws into targets of the given format, which
    /// should be an sRGB format.
    pub fn new(gpu: &GpuContext, target_format: wgpu::TextureFormat) -> Self {
        let device = gpu.device.clone();
        let pipelines = Pipelines::new(&device);
        let texture_uploader = TextureUploader::new(&device);
        let white = texture_uploader.upload(&device, &gpu.queue, &TextureData::white());

        let frame = uniform_buffer(&device, "frame", size_of::<FrameRaw>() as u64);
        let view_stride = (size_of::<Mat4>() as u32)
            .next_multiple_of(device.limits().min_uniform_buffer_offset_alignment);
        let views = uniform_buffer(&device, "views", u64::from(view_stride) * VIEWS as u64);
        let frame_bind_group = bind_group(
            &device,
            "frame",
            &pipelines.frame_layout,
            &[
                (0, frame.as_entire_binding()),
                (
                    1,
                    wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &views,
                        offset: 0,
                        size: wgpu::BufferSize::new(size_of::<Mat4>() as u64),
                    }),
                ),
            ],
        );

        // A single pixel through which the sky shows completely.
        let no_clouds = device
            .create_texture_with_data(
                &gpu.queue,
                &wgpu::TextureDescriptor {
                    label: Some("no clouds"),
                    size: extent(1, 1, 1),
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                },
                Default::default(),
                &[0, 0, 0, 255],
            )
            .create_view(&Default::default());

        let solids = Solids::new(&device);
        let particles = Particles::new(
            &device,
            &pipelines.frame_layout,
            &pipelines.lighting_layout,
            &solids,
        );
        Self {
            queue: gpu.queue.clone(),
            texture_uploader,
            white,
            textures: Vec::new(),
            materials: Vec::new(),
            meshes: Vec::new(),
            frame,
            views,
            view_stride,
            frame_bind_group,
            instances: create_instance_buffer(&device, 64),
            skinning: Skinning::new(&device),
            lights: uniform_buffer(
                &device,
                "lights",
                LIGHTS_OFFSET + (MAX_LIGHTS * size_of::<LightRaw>()) as u64,
            ),
            environment: Environment::new(&device),
            shadow_maps: ShadowMaps::new(&device),
            light_shadow_maps: LightShadowMaps::new(&device),
            cloud_shadow_map: clouds::create_shadow_map(&device),
            ambient_occlusion: AmbientOcclusion::new(&device),
            transparency: None,
            no_tint: TintMaps::none(&device),
            lighting_changed: false,
            clouds: None,
            no_clouds,
            post: PostProcessing::new(&device, target_format),
            canvas: CanvasRenderer::new(&device, target_format),
            details: Details::new(&device),
            solids,
            particles,
            liquid: None,
            targets: None,
            previous_view_projection: Mat4::IDENTITY,
            frame_number: 0,
            time: None,
            culling: true,
            stats: FrameStats::default(),
            timer: None,
            pipelines,
            device,
        }
    }

    /// # Panics
    ///
    /// If the mesh has a skin whose length does not match the number of vertices.
    pub fn add_mesh(&mut self, mesh: &MeshData) -> MeshHandle {
        self.meshes.push(self.upload_mesh(mesh));
        MeshHandle(self.meshes.len() as u32 - 1)
    }

    /// Changes the shape of everything that uses a mesh.
    ///
    /// # Panics
    ///
    /// Like [`add_mesh`](Self::add_mesh).
    pub fn replace_mesh(&mut self, handle: MeshHandle, mesh: &MeshData) {
        self.meshes[handle.0 as usize] = self.upload_mesh(mesh);
    }

    fn upload_mesh(&self, mesh: &MeshData) -> GpuMesh {
        let buffer = |label, contents, usage| {
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents,
                    usage,
                })
        };
        let storage = wgpu::BufferUsages::STORAGE;
        let mut usage = wgpu::BufferUsages::VERTEX;
        if !mesh.skin.is_empty() {
            assert_eq!(mesh.skin.len(), mesh.vertices.len(), "wrong skin");
            usage |= storage;
        }
        let vertices = buffer("mesh vertices", bytemuck::cast_slice(&mesh.vertices), usage);
        let skin = (!mesh.skin.is_empty()).then(|| {
            let skin = buffer("mesh skin", bytemuck::cast_slice(&mesh.skin), storage);
            self.skinning
                .create_skin(&self.device, mesh, &vertices, &skin)
        });
        GpuMesh {
            vertices,
            skin,
            indices: buffer(
                "mesh indices",
                bytemuck::cast_slice(&mesh.indices),
                wgpu::BufferUsages::INDEX,
            ),
            index_count: mesh.indices.len() as u32,
            bounds: mesh.bounds(),
        }
    }

    /// Uploads a texture and generates its mipmaps.
    ///
    /// # Panics
    ///
    /// If the pixel data does not match the size, or if the texture is empty or
    /// larger than the GPU supports.
    pub fn add_texture(&mut self, texture: &TextureData) -> TextureHandle {
        self.textures.push(Some(self.texture_uploader.upload(
            &self.device,
            &self.queue,
            texture,
        )));
        TextureHandle(self.textures.len() as u32 - 1)
    }

    /// Replaces the part of a texture that starts at `position`, counted in pixels
    /// from the top left. The sampling of `data` is ignored.
    ///
    /// # Panics
    ///
    /// If the data does not fit, or has another color space than the texture.
    pub fn update_texture(
        &mut self,
        texture: TextureHandle,
        position: (u32, u32),
        data: &TextureData,
    ) {
        let target = get_texture(&self.textures, texture);
        self.texture_uploader
            .write(&self.device, &self.queue, target, position, data);
    }

    /// Exchanges a texture for another, which may have a different size, color space
    /// and sampling. Materials that use it show the new one.
    ///
    /// # Panics
    ///
    /// Like [`add_texture`](Self::add_texture), and if the texture was removed.
    pub fn replace_texture(&mut self, handle: TextureHandle, data: &TextureData) {
        let slot = &mut self.textures[handle.0 as usize];
        assert!(slot.is_some(), "the texture was removed");
        let texture = self
            .texture_uploader
            .upload(&self.device, &self.queue, data);
        for material in &mut self.materials {
            let mut uses_it = false;
            for used in &mut material.textures {
                if used.handle == Some(handle) {
                    *used = MaterialTexture::new(Some(handle), &texture);
                    uses_it = true;
                }
            }
            if uses_it {
                let layout = &self.pipelines.material_layout;
                material.bind_group =
                    bind_material(&self.device, layout, &material.uniform, &material.textures);
            }
        }
        *slot = Some(texture);
    }

    /// Frees a texture. Materials that already use it keep it; anything else that
    /// uses the handle from now on panics.
    pub fn remove_texture(&mut self, texture: TextureHandle) {
        self.textures[texture.0 as usize] = None;
    }

    /// The largest width and height of a texture.
    pub fn max_texture_size(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    pub fn add_material(&mut self, material: &Material) -> MaterialHandle {
        let material = self.create_material(material);
        self.materials.push(material);
        MaterialHandle(self.materials.len() as u32 - 1)
    }

    /// Changes the look of everything that uses a material.
    pub fn update_material(&mut self, handle: MaterialHandle, material: &Material) {
        self.materials[handle.0 as usize] = self.create_material(material);
    }

    fn create_material(&mut self, material: &Material) -> GpuMaterial {
        let transparency = Transparency::of(material);
        if transparency.is_some() && self.transparency.is_none() {
            let renderer = TransparencyRenderer::new(&self.device, &self.pipelines);
            self.transparency = Some(renderer);
            self.lighting_changed = true;
        }
        // Without a normal map, a strength of zero ignores the white placeholder.
        let normal_strength = match material.normal_texture {
            Some(_) => material.normal_strength,
            None => 0.0,
        };
        let raw = MaterialRaw {
            base_color: material.base_color.to_array(),
            emissive: material.emissive.extend(normal_strength).to_array(),
            metallic: material.metallic,
            roughness: material.roughness,
            occlusion_strength: material.occlusion_strength,
            alpha_cutoff: match (material.alpha_cutoff, material.blend) {
                (Some(cutoff), _) => cutoff,
                // Nobody can see that.
                (None, true) => 0.004,
                // No alpha is below zero, so this keeps every pixel.
                (None, false) => 0.0,
            },
            transmission: match transparency {
                Some(_) => material.transmission.clamp(0.0, 1.0),
                None => 0.0,
            },
            refractive_index: material.refractive_index.max(1.0),
            reflectance: reflectance(material.refractive_index),
            thickness: material.thickness.max(0.0),
            blend: f32::from(material.blend),
            double_sided: f32::from(material.double_sided),
            padding: [0.0; 2],
        };
        let uniform = constant_buffer(&self.device, "material", &raw);

        let textures = [
            material.base_color_texture,
            material.metallic_roughness_texture,
            material.normal_texture,
            material.occlusion_texture,
            material.emissive_texture,
        ]
        .map(|handle| {
            let texture = match handle {
                Some(handle) => get_texture(&self.textures, handle),
                None => &self.white,
            };
            MaterialTexture::new(handle, texture)
        });
        let layout = &self.pipelines.material_layout;
        GpuMaterial {
            bind_group: bind_material(&self.device, layout, &uniform, &textures),
            uniform,
            textures,
            cutout: material.alpha_cutoff.is_some(),
            double_sided: material.double_sided,
            transparency,
        }
    }

    /// What the latest frame consisted of.
    pub fn stats(&self) -> FrameStats {
        self.stats
    }

    /// Whether to measure how long the GPU takes; see [`take_gpu_times`](Self::take_gpu_times).
    /// By default, this is off. Some GPUs cannot do it, and then nothing happens.
    pub fn set_gpu_timing(&mut self, enabled: bool) {
        match enabled {
            true if self.timer.is_none() => self.timer = GpuTimer::new(&self.device, &self.queue),
            true => {}
            false => self.timer = None,
        }
    }

    /// Returns how long the GPU took for each part of a frame, in the order in which it did
    /// them. This becomes known a few frames later. Each call returns another frame, the
    /// oldest one first, or `None` if there are no more for now.
    pub fn take_gpu_times(&mut self) -> Option<Vec<(&'static str, Duration)>> {
        self.timer.as_mut()?.take(&self.device)
    }

    /// Whether [`Scene::solids`] matter, because there is something that could touch them, or
    /// that sticks to them. Until then, there is no need to fill in the list.
    pub fn uses_solids(&self) -> bool {
        let liquid = self.liquid.as_ref().map(|(liquid, _)| liquid);
        let liquid = liquid.is_some_and(|liquid| liquid.is_active() || liquid.has_stains());
        liquid || self.particles.region().is_some()
    }

    /// Gets everything ready that liquids need. Otherwise, this happens when the first one
    /// appears, and the game stands still for a moment: some 20 ms, but several hundred if
    /// the graphics driver has never seen the shaders before. Call it while loading.
    pub fn prepare_liquids(&mut self) {
        if self.liquid.is_none() {
            let pipelines = &self.pipelines;
            let (frame, lighting) = (&pipelines.frame_layout, &pipelines.lighting_layout);
            self.liquid = Some((
                LiquidSimulation::new(&self.device, &self.solids),
                LiquidSurface::new(&self.device, frame, lighting),
            ));
        }
    }

    /// Moves liquids and particles.
    fn simulate(&mut self, encoder: &mut wgpu::CommandEncoder, scene: &Scene) {
        let time = scene.time;
        // After a pause, nothing should have moved far.
        let dt = (time - self.time.replace(time).unwrap_or(time)).clamp(0.0, 0.05);
        if !scene.liquids.is_empty() {
            self.prepare_liquids();
        }
        let queue = &self.queue;
        self.particles
            .update(queue, &scene.particles, scene.gravity, time, dt);
        let work = self
            .liquid
            .as_mut()
            .map(|(liquid, _)| liquid.update(queue, &scene.liquids, scene.gravity, time, dt));
        if self.uses_solids() {
            let liquid = self.liquid.as_ref().and_then(|(liquid, _)| liquid.region());
            let regions = [liquid, self.particles.region()];
            let region = regions
                .into_iter()
                .flatten()
                .reduce(|[a, b], [c, d]| [a.min(c), b.max(d)]);
            self.solids.update(queue, &scene.solids, region);
        }
        if let (Some((liquid, _)), Some(work)) = (&self.liquid, work) {
            liquid.run(encoder, work);
        }
        self.particles.run(encoder, time, dt);
    }

    /// Draws `scene` into `target`, whose size in pixels must be `size`.
    pub fn render(&mut self, target: &wgpu::TextureView, size: (u32, u32), scene: &Scene) {
        let mut objects = self.collect_objects(scene);
        let aspect = size.0 as f32 / size.1 as f32;
        let camera = ViewVolume::of_camera(&scene.camera, aspect);
        let selected = lights::select(&scene.lights, &camera);
        let shadowed: Vec<_> = lights::shadowed(&selected).map(LightViews::new).collect();
        let maps_replaced = self.light_shadow_maps.reserve(&self.device, shadowed.len())
            | mem::take(&mut self.lighting_changed);
        let mut targets = match self.targets.take() {
            Some(mut targets) if targets.size == size => {
                if maps_replaced {
                    targets.lighting =
                        self.create_lighting(&targets.ambient_occlusion.result, &targets.details);
                }
                targets
            }
            _ => self.create_targets(size),
        };

        let to_sun = -scene.sun.direction.normalize_or(Vec3::NEG_Y);
        // Saves the work for shadows that nobody can see.
        let overcast = scene.clouds.as_ref().is_some_and(|c| c.overcast() >= 1.0);
        let sun_color = match overcast {
            true => Vec3::ZERO,
            false => sunlight(&scene.sky, &scene.sun, to_sun, 0.0),
        };
        let cascades = (sun_color.max_element() > 0.0).then(|| {
            let casters = objects.iter().filter(|object| object.key.casts_shadow);
            let casters = casters.map(|object| object.bounds);
            let distance = scene.shadow_distance.max(1.0);
            Cascades::new(&scene.camera, aspect, to_sun, distance, casters)
        });
        let views = Views {
            camera: &camera,
            cascades: cascades.as_ref(),
            lights: &shadowed,
        };
        for object in &mut objects {
            object.visibility = views.of(object.bounds, object.key.casts_shadow, self.culling);
        }
        let mut stats = FrameStats {
            objects: objects.len(),
            ..Default::default()
        };
        objects.retain(|object| object.visibility.is_seen());
        let in_view = objects
            .iter()
            .filter(|object| object.visibility.is_seen_by(CAMERA_VIEW));
        stats.in_view = in_view.count();
        stats.only_shadows = objects.len() - stats.in_view;
        let tinted = std::array::from_fn(|i| {
            let view = FIRST_CASCADE_VIEW + i;
            let is_glass = |object: &Object| object.key.transparency.is_some();
            objects
                .iter()
                .any(|object| is_glass(object) && object.visibility.is_seen_by(view))
        });
        let list = self.upload_objects(scene, objects);
        self.write_uniforms(scene, aspect, to_sun, sun_color, cascades.as_ref(), tinted);
        self.write_lights(&selected);

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        let mut timer = self.timer.take();
        if let Some(timer) = &mut timer {
            timer.start(&mut encoder);
        }
        let mut end_part = |encoder: &mut wgpu::CommandEncoder, name| {
            if let Some(timer) = &mut timer {
                timer.end_part(encoder, name);
            }
        };
        self.skinning.run(&mut encoder, |mesh| {
            self.meshes[mesh.0 as usize].skin.as_ref()
        });
        end_part(&mut encoder, "moving characters");
        self.simulate(&mut encoder, scene);
        end_part(&mut encoder, "moving liquids and particles");
        self.environment.update(
            &self.queue,
            &mut encoder,
            &scene.sky,
            &scene.sun,
            to_sun,
            scene.clouds.as_ref(),
        );
        end_part(&mut encoder, "light of the sky");
        if cascades.is_some() {
            for (i, layer) in self.shadow_maps.layers.iter().enumerate() {
                let view = FIRST_CASCADE_VIEW + i;
                let mut pass = begin_shadow_pass(&mut encoder, layer);
                self.draw_batches(&mut pass, MeshPass::SunShadow, view, &list, &mut stats);
                drop(pass);
                if let Some(transparency) = self.transparency.as_ref().filter(|_| tinted[i]) {
                    let layer = &transparency.tint_maps.layers[i];
                    let mut pass = begin_tint_pass(&mut encoder, layer);
                    self.draw_batches(&mut pass, MeshPass::SunTint, view, &list, &mut stats);
                }
            }
        }
        end_part(&mut encoder, "shadows of the sun");
        let sides = shadowed.iter().flat_map(|light| &light.sides);
        for (i, (matrix, _)) in sides.enumerate() {
            let view = FIRST_LIGHT_VIEW + i;
            self.write_view(view, matrix);
            let mut pass = begin_shadow_pass(&mut encoder, &self.light_shadow_maps.sides[i]);
            self.draw_batches(&mut pass, MeshPass::LampShadow, view, &list, &mut stats);
        }
        end_part(&mut encoder, "shadows of lamps");
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("depth"),
                depth_stencil_attachment: Some(depth_attachment(
                    &targets.depth,
                    // Reversed Z: 0 is infinitely far away.
                    wgpu::LoadOp::Clear(0.0),
                    wgpu::StoreOp::Store,
                )),
                ..Default::default()
            });
            self.draw_batches(&mut pass, MeshPass::Depth, CAMERA_VIEW, &list, &mut stats);
        }
        end_part(&mut encoder, "depth");
        self.ambient_occlusion
            .draw(&mut encoder, &targets.ambient_occlusion);
        end_part(&mut encoder, "ambient occlusion");

        let liquid = self.liquid.as_ref().map(|(liquid, _)| liquid);
        let stains = liquid.filter(|liquid| liquid.has_stains());
        self.details.draw(
            &self.device,
            &self.queue,
            &mut encoder,
            &targets.details,
            &self.frame,
            &targets.depth,
            &scene.decals,
            stains.map(|liquid| (liquid, &self.solids)),
            |handle| {
                let texture = handle.map(|handle| get_texture(&self.textures, handle));
                let texture = texture.unwrap_or(&self.white);
                (&texture.view, &texture.sampler)
            },
        );
        end_part(&mut encoder, "stains and decals");

        let cloud_view = match &scene.clouds {
            Some(clouds) => {
                let renderer = self
                    .clouds
                    .get_or_insert_with(|| CloudRenderer::new(&self.device, &self.queue));
                if cascades.is_some() {
                    let target = &self.cloud_shadow_map;
                    renderer.draw_shadows(&self.device, &mut encoder, &self.frame, target);
                }
                renderer.draw(
                    &self.device,
                    &self.queue,
                    &mut encoder,
                    size,
                    &self.frame,
                    &self.environment,
                    clouds,
                    sunlight(&scene.sky, &scene.sun, to_sun, clouds.middle()),
                    scene.time,
                )
            }
            None => {
                if let Some(clouds) = &mut self.clouds {
                    clouds.reset();
                }
                &self.no_clouds
            }
        };
        end_part(&mut encoder, "clouds");
        let sky_bind_group = bind_group(
            &self.device,
            "sky",
            &self.pipelines.sky.get_bind_group_layout(0),
            &[
                (0, self.frame.as_entire_binding()),
                (1, wgpu::BindingResource::TextureView(&self.environment.sky)),
                (2, wgpu::BindingResource::Sampler(&self.environment.sampler)),
                (3, wgpu::BindingResource::TextureView(cloud_view)),
            ],
        );
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("color"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.multisampled,
                    depth_slice: None,
                    resolve_target: Some(&targets.scene_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(depth_attachment(
                    &targets.depth,
                    wgpu::LoadOp::Load,
                    // Liquids and particles compare with it.
                    wgpu::StoreOp::Store,
                )),
                ..Default::default()
            });
            pass.set_bind_group(2, &targets.lighting, &[]);
            self.draw_batches(&mut pass, MeshPass::Color, CAMERA_VIEW, &list, &mut stats);
            pass.set_pipeline(&self.pipelines.sky);
            pass.set_bind_group(0, &sky_bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        end_part(&mut encoder, "surfaces and sky");
        if let Some((liquid, surface)) = &mut self.liquid
            && liquid.is_active()
        {
            surface.draw(
                &self.device,
                &mut encoder,
                liquid,
                &self.frame,
                &targets.depth,
                (&targets.scene, &targets.scene_view),
                &self.frame_bind_group,
                &targets.lighting,
            );
        }
        end_part(&mut encoder, "liquids");
        let has_glass = !list.transparent.is_empty();
        if has_glass {
            self.draw_transparent(
                &mut encoder,
                &mut targets,
                &list,
                &camera,
                scene.time,
                &mut stats,
            );
        }
        end_part(&mut encoder, "glass");
        let glass = targets.transparency.as_ref().filter(|_| has_glass);
        self.particles.draw(
            &self.device,
            &mut encoder,
            &targets.depth,
            glass.map(|glass| (&glass.front, Side::Front)),
            &targets.scene_view,
            &self.frame_bind_group,
            &targets.lighting,
            scene.time,
        );
        end_part(&mut encoder, "particles");
        self.post.draw(&mut encoder, &targets.post, target);
        end_part(&mut encoder, "bloom and tone mapping");
        self.canvas.draw(
            &self.device,
            &self.queue,
            &mut encoder,
            target,
            size,
            &scene.canvas,
            |texture| match texture {
                Some(handle) => get_texture(&self.textures, handle),
                None => &self.white,
            },
        );
        end_part(&mut encoder, "canvas");
        if let Some(timer) = &mut timer {
            timer.finish(&mut encoder);
        }
        self.queue.submit([encoder.finish()]);
        if let Some(timer) = &mut timer {
            timer.submitted();
        }

        self.timer = timer;
        self.stats = stats;
        self.targets = Some(targets);
        self.frame_number = self.frame_number.wrapping_add(1);
    }

    /// Draws everything that can be seen through, together with the particles behind it.
    fn draw_transparent(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &mut Targets,
        list: &DrawList,
        camera: &ViewVolume,
        time: f32,
        stats: &mut FrameStats,
    ) {
        let Some(renderer) = &self.transparency else {
            return;
        };
        let picture = Picture {
            scene: &targets.scene_view,
            multisampled: &targets.multisampled,
            depth: &targets.depth,
        };
        let glass = targets.transparency.get_or_insert_with(|| {
            renderer.create_targets(&self.device, targets.size, &self.frame, picture)
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("depth of the first glass"),
                depth_stencil_attachment: Some(depth_attachment(
                    &glass.front,
                    wgpu::LoadOp::Clear(0.0),
                    wgpu::StoreOp::Store,
                )),
                ..Default::default()
            });
            self.draw_batches(
                &mut pass,
                MeshPass::TransparentDepth,
                CAMERA_VIEW,
                list,
                stats,
            );
        }
        self.particles.draw(
            &self.device,
            encoder,
            &targets.depth,
            Some((&glass.front, Side::Behind)),
            &targets.scene_view,
            &self.frame_bind_group,
            &targets.lighting,
            time,
        );

        let liquid = self.liquid.as_ref();
        let liquid = liquid.filter(|(liquid, _)| liquid.is_active());
        let liquid = liquid.and_then(|(_, surface)| surface.front());
        let behind = renderer.bind(&self.device, glass, liquid);
        let kind = |thing: &Transparent| list.batches[thing.batch].key.transparency;
        let bends = |thing| matches!(kind(thing), Some(Transparency::Bending { .. }));
        let blurs = |thing| matches!(kind(thing), Some(Transparency::Bending { blurs: true }));
        let areas = list.transparent.iter();
        let areas = areas.map(|thing| (Area::of_sphere(thing.bounds, camera), bends(thing)));
        for step in steps(&areas.collect::<Vec<_>>()) {
            let (is_first, things) = (step.start == 0, &list.transparent[step]);
            let blurred = things.iter().any(blurs);
            let mut pass = renderer.begin_step(encoder, glass, picture, is_first, blurred);
            pass.set_bind_group(0, &self.frame_bind_group, &[0]);
            pass.set_bind_group(2, &targets.lighting, &[]);
            pass.set_bind_group(3, &behind, &[]);
            pass.set_vertex_buffer(1, self.instances.slice(..));
            for thing in things {
                let batch = &list.batches[thing.batch];
                let key = &batch.key;
                let Some(transparency) = key.transparency else {
                    continue;
                };
                let instances = thing.instance..thing.instance + 1;
                self.bind_batch(&mut pass, batch);
                for pipeline in renderer.passes(transparency, key.mirrored, key.double_sided) {
                    pass.set_pipeline(pipeline);
                    self.draw_instances(&mut pass, batch, instances.clone(), stats);
                }
            }
        }
    }

    /// Writes the data for all shaders. Without `cascades`, the sun does not shine. `tinted`
    /// is whether some of its light goes through glass.
    fn write_uniforms(
        &mut self,
        scene: &Scene,
        aspect: f32,
        to_sun: Vec3,
        sun_color: Vec3,
        cascades: Option<&Cascades>,
        tinted: [bool; CASCADES],
    ) {
        let cloud_shadow = scene
            .clouds
            .as_ref()
            .filter(|_| cascades.is_some())
            .map(|clouds| CloudShadow::new(clouds, scene.camera.position, to_sun));

        let view_projection = scene.camera.view_projection(aspect);
        let raw = FrameRaw::new(&FrameInputs {
            scene,
            aspect,
            previous_view_projection: self.previous_view_projection,
            to_sun,
            sun_color,
            cascades,
            tinted,
            cloud_shadow: cloud_shadow.as_ref(),
            number: self.frame_number,
        });
        self.previous_view_projection = view_projection;
        self.queue
            .write_buffer(&self.frame, 0, bytemuck::bytes_of(&raw));

        let cascade_matrices = cascades
            .iter()
            .flat_map(|cascades| cascades.cascades.iter().map(|cascade| cascade.matrix));
        for (i, view) in std::iter::once(view_projection)
            .chain(cascade_matrices)
            .enumerate()
        {
            self.write_view(CAMERA_VIEW + i, &view);
        }
    }

    fn write_view(&self, index: usize, view_projection: &Mat4) {
        let offset = index as u64 * u64::from(self.view_stride);
        self.queue
            .write_buffer(&self.views, offset, bytemuck::bytes_of(view_projection));
    }

    fn write_lights(&self, selected: &[&LightInstance]) {
        let count = [selected.len() as u32, 0, 0, 0];
        self.queue
            .write_buffer(&self.lights, 0, bytemuck::bytes_of(&count));
        let raw = lights::to_raw(selected);
        self.queue
            .write_buffer(&self.lights, LIGHTS_OFFSET, bytemuck::cast_slice(&raw));
    }

    /// Finds out where the scene's instances are and what they need.
    fn collect_objects(&self, scene: &Scene) -> Vec<Object> {
        let instances = scene.instances.iter().map(|instance| {
            let material = &self.materials[instance.material.0 as usize];
            let mesh = &self.meshes[instance.mesh.0 as usize];
            let skin = instance.skin.filter(|skin| skin.count > 0);
            let moved = skin.zip(mesh.skin.as_ref());
            let bounds = match moved {
                Some((bones, skin)) => {
                    let range = bones.first as usize..(bones.first + bones.count) as usize;
                    skin.bounds(&scene.bones[range])
                }
                None => mesh.bounds,
            };
            let transform = instance.transform;
            Object {
                key: BatchKey {
                    transparency: material.transparency,
                    casts_shadow: instance.casts_shadow,
                    cutout: material.cutout,
                    mirrored: transform.determinant() < 0.0,
                    double_sided: material.double_sided,
                    material: instance.material,
                    mesh: instance.mesh,
                    skin: moved.map(|(bones, _)| bones),
                },
                transform,
                bounds: match bounds {
                    Some(bounds) => bounding_sphere(bounds, transform),
                    None => (transform.w_axis.truncate(), 0.0),
                },
                visibility: Visibility::default(),
                distance: match (material.transparency, bounds) {
                    (Some(_), Some(bounds)) => {
                        distance_to_box(scene.camera.position, bounds, transform)
                    }
                    _ => 0.0,
                },
            }
        });
        instances.collect()
    }

    /// Uploads objects, grouped into as few draw calls as possible.
    fn upload_objects(&mut self, scene: &Scene, mut objects: Vec<Object>) -> DrawList {
        objects.sort_by(|a, b| {
            let is_glass = |object: &Object| object.key.transparency.is_some();
            let nearer = b.distance.total_cmp(&a.distance);
            let order = is_glass(a).cmp(&is_glass(b)).then(nearer);
            order.then_with(|| (a.key, a.visibility).cmp(&(b.key, b.visibility)))
        });

        let raw: Vec<_> = objects
            .iter()
            .map(|object| InstanceRaw {
                model: object.transform.to_cols_array_2d(),
                normal: normal_matrix(object.transform),
            })
            .collect();
        let bytes: &[u8] = bytemuck::cast_slice(&raw);
        if bytes.len() as u64 > self.instances.size() {
            // Growing geometrically keeps reallocation rare as a scene fills up.
            self.instances = create_instance_buffer(&self.device, raw.len().next_power_of_two());
        }
        self.queue.write_buffer(&self.instances, 0, bytes);

        self.skinning.start();
        let mut batches = Vec::new();
        let mut transparent = Vec::new();
        let mut end = 0;
        for batch in objects.chunk_by(|a, b| a.key == b.key) {
            let start = end;
            end += batch.len() as u32;
            let key = batch[0].key;
            let mesh = &self.meshes[key.mesh.0 as usize];
            if mesh.index_count == 0 {
                continue;
            }
            let moved_vertices = match key.skin.zip(mesh.skin.as_ref()) {
                Some((bones, skin)) => match self.skinning.add(key.mesh, skin, bones) {
                    Some(first) => Some(first),
                    // There is no room for it.
                    None => continue,
                },
                None => None,
            };
            if key.transparency.is_some() {
                let things = (start..end).zip(batch);
                let seen = things.filter(|(_, thing)| thing.visibility.is_seen_by(CAMERA_VIEW));
                transparent.extend(seen.map(|(instance, thing)| Transparent {
                    batch: batches.len(),
                    instance,
                    bounds: thing.bounds,
                }));
            }
            batches.push(Batch {
                key,
                moved_vertices,
                instances: start..end,
            });
        }
        self.skinning
            .upload(&self.device, &self.queue, &scene.bones);
        let visibility = objects.iter().map(|object| object.visibility).collect();
        DrawList {
            batches,
            visibility,
            transparent,
        }
    }

    /// Draws what is visible in a view.
    fn draw_batches(
        &self,
        pass: &mut wgpu::RenderPass,
        kind: MeshPass,
        view: usize,
        list: &DrawList,
        stats: &mut FrameStats,
    ) {
        pass.set_bind_group(0, &self.frame_bind_group, &[view as u32 * self.view_stride]);
        pass.set_vertex_buffer(1, self.instances.slice(..));
        for batch in &list.batches {
            let Batch { key, instances, .. } = batch;
            let is_visible = |i: &u32| list.visibility[*i as usize].is_seen_by(view);
            if !instances.clone().any(|i| is_visible(&i)) {
                continue;
            }
            let is_transparent = key.transparency.is_some();
            let [cutout, mirrored, double_sided] =
                [key.cutout, key.mirrored, key.double_sided].map(usize::from);
            let pipelines = &self.pipelines;
            let pipeline = match (kind, is_transparent) {
                (MeshPass::SunShadow | MeshPass::LampShadow, false) => &pipelines.shadow[cutout],
                (MeshPass::LampShadow, true) => &pipelines.dark_shadow,
                (MeshPass::Depth, false) => &pipelines.depth[cutout][mirrored][double_sided],
                (MeshPass::TransparentDepth, true) => &pipelines.depth[1][mirrored][double_sided],
                (MeshPass::Color, false) => &pipelines.color[mirrored][double_sided],
                (MeshPass::SunTint, true) => match &self.transparency {
                    Some(renderer) => &renderer.sun_tint,
                    None => continue,
                },
                _ => continue,
            };
            pass.set_pipeline(pipeline);
            self.bind_batch(pass, batch);
            // Neighbors that are visible are still drawn together.
            let mut rest = instances.clone();
            while let Some(start) = rest.find(is_visible) {
                let end = rest.find(|i| !is_visible(i)).unwrap_or(instances.end);
                self.draw_instances(pass, batch, start..end, stats);
            }
        }
    }

    /// Gets the mesh and the material of a batch ready to be drawn.
    fn bind_batch(&self, pass: &mut wgpu::RenderPass, batch: &Batch) {
        let mesh = &self.meshes[batch.key.mesh.0 as usize];
        let material = &self.materials[batch.key.material.0 as usize];
        pass.set_bind_group(1, &material.bind_group, &[]);
        let vertices = match batch.moved_vertices {
            Some(_) => &self.skinning.vertices,
            None => &mesh.vertices,
        };
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
    }

    fn draw_instances(
        &self,
        pass: &mut wgpu::RenderPass,
        batch: &Batch,
        instances: std::ops::Range<u32>,
        stats: &mut FrameStats,
    ) {
        let index_count = self.meshes[batch.key.mesh.0 as usize].index_count;
        let base_vertex = batch.moved_vertices.unwrap_or(0);
        stats.draw_calls += 1;
        stats.triangles += u64::from(index_count / 3) * u64::from(instances.end - instances.start);
        pass.draw_indexed(0..index_count, base_vertex, instances);
    }

    fn create_targets(&self, size: (u32, u32)) -> Targets {
        let device = &self.device;
        let multisampled = |label, format, usage| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: extent(size.0, size.1, 1),
                    mip_level_count: 1,
                    sample_count: SAMPLES,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | usage,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
                .create_view(&Default::default())
        };
        let depth = multisampled(
            "depth",
            crate::pipelines::DEPTH_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let scene = texture(
            device,
            "scene",
            extent(size.0, size.1, 1),
            1,
            HDR_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let scene_view = scene.create_view(&Default::default());
        let details = self
            .details
            .create_targets(device, size, &self.frame, &depth);
        let ambient_occlusion =
            self.ambient_occlusion
                .create_targets(device, size, &self.frame, &depth);

        Targets {
            size,
            multisampled: multisampled(
                "multisampled scene",
                HDR_FORMAT,
                wgpu::TextureUsages::empty(),
            ),
            lighting: self.create_lighting(&ambient_occlusion.result, &details),
            post: self
                .post
                .create_targets(device, size, &self.frame, &scene_view),
            depth,
            scene,
            scene_view,
            details,
            ambient_occlusion,
            transparency: None,
        }
    }

    fn create_lighting(
        &self,
        ambient_occlusion: &wgpu::TextureView,
        details: &DetailTargets,
    ) -> wgpu::BindGroup {
        use wgpu::BindingResource::{Sampler, TextureView};
        let tint_maps = match &self.transparency {
            Some(renderer) => &renderer.tint_maps,
            None => &self.no_tint,
        };
        bind_group(
            &self.device,
            "lighting",
            &self.pipelines.lighting_layout,
            &[
                (0, TextureView(&self.shadow_maps.all)),
                (1, Sampler(&self.shadow_maps.sampler)),
                (2, TextureView(&self.environment.diffuse)),
                (3, TextureView(&self.environment.specular)),
                (4, Sampler(&self.environment.sampler)),
                (5, TextureView(ambient_occlusion)),
                (6, TextureView(&self.cloud_shadow_map)),
                (7, self.lights.as_entire_binding()),
                (8, TextureView(&self.light_shadow_maps.all)),
                (9, Sampler(&self.light_shadow_maps.sampler)),
                (10, TextureView(&details.color)),
                (11, TextureView(&details.finish)),
                (12, TextureView(&tint_maps.all)),
            ],
        )
    }
}

/// The lights follow after their number.
const LIGHTS_OFFSET: u64 = 16;

fn begin_shadow_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("shadow map"),
        depth_stencil_attachment: Some(depth_attachment(
            target,
            wgpu::LoadOp::Clear(1.0),
            wgpu::StoreOp::Store,
        )),
        ..Default::default()
    })
}

fn begin_tint_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("colors of sunlight"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    })
}

/// How much of the light that arrives from the front is reflected by a surface that slows
/// light down by this factor (Schlick 1994).
fn reflectance(refractive_index: f32) -> f32 {
    let index = refractive_index.max(1.0);
    ((index - 1.0) / (index + 1.0)).powi(2)
}

fn bind_material(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform: &wgpu::Buffer,
    textures: &[MaterialTexture; 5],
) -> wgpu::BindGroup {
    let mut resources = vec![(0, uniform.as_entire_binding())];
    for texture in textures {
        let binding = resources.len() as u32;
        resources.push((binding, wgpu::BindingResource::TextureView(&texture.view)));
        resources.push((
            binding + 1,
            wgpu::BindingResource::Sampler(&texture.sampler),
        ));
    }
    bind_group(device, "material", layout, &resources)
}

fn get_texture(textures: &[Option<GpuTexture>], handle: TextureHandle) -> &GpuTexture {
    textures[handle.0 as usize]
        .as_ref()
        .expect("the texture was removed")
}

fn depth_attachment(
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<f32>,
    store: wgpu::StoreOp,
) -> wgpu::RenderPassDepthStencilAttachment<'_> {
    wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations { load, store }),
        stencil_ops: None,
    }
}

fn create_instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("instances"),
        size: (capacity * size_of::<InstanceRaw>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// The matrix that keeps normals perpendicular to surfaces under non-uniform
/// scale. This is the inverse transpose up to a positive factor (the shader
/// normalizes), built from cross products so that flattening an axis to zero
/// does not divide by zero.
fn normal_matrix(transform: Mat4) -> Mat3 {
    let m = Mat3::from_mat4(transform);
    let sign = if m.determinant() < 0.0 { -1.0 } else { 1.0 };
    Mat3::from_cols(
        m.y_axis.cross(m.z_axis) * sign,
        m.z_axis.cross(m.x_axis) * sign,
        m.x_axis.cross(m.y_axis) * sign,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    #[test]
    fn normal_matrix_matches_inverse_transpose_direction() {
        for scale in [Vec3::new(1.0, 4.0, 0.5), Vec3::new(-2.0, 1.0, 3.0)] {
            let transform = Mat4::from_scale_rotation_translation(
                scale,
                Quat::from_rotation_y(0.7),
                Vec3::new(5.0, 6.0, 7.0),
            );
            let n = Vec3::new(1.0, 2.0, 3.0);
            let expected = Mat3::from_mat4(transform).inverse().transpose() * n;
            let actual = normal_matrix(transform) * n;
            assert!(actual.normalize().abs_diff_eq(expected.normalize(), 1e-5));
        }
    }
}
