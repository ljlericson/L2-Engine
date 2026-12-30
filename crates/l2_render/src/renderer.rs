use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Mat4, Vec3};
use wgpu::util::DeviceExt;

use crate::{
    Bounds, GpuContext, Material, MeshData, Scene, TextureData,
    ambient_occlusion::{AmbientOcclusion, AmbientOcclusionTargets},
    clouds::CloudRenderer,
    environment::{Environment, sunlight},
    frame::{FrameInputs, FrameRaw},
    gpu_util::{HDR_FORMAT, bind_group, constant_buffer, extent, render_target, uniform_buffer},
    pipelines::{InstanceRaw, Pipelines, SAMPLES},
    post::{PostProcessing, PostTargets},
    shadows::{CASCADES, Cascades, ShadowMaps, bounding_sphere},
    texture::{GpuTexture, TextureUploader},
};

/// Refers to a mesh uploaded with [`Renderer::add_mesh`]. Only valid for the
/// renderer that returned it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MeshHandle(u32);

/// Refers to a texture uploaded with [`Renderer::add_texture`]. Only valid for
/// the renderer that returned it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TextureHandle(u32);

/// Refers to a material created with [`Renderer::add_material`]. Only valid for
/// the renderer that returned it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MaterialHandle(u32);

struct GpuMaterial {
    bind_group: wgpu::BindGroup,
    cutout: bool,
    double_sided: bool,
}

struct GpuMesh {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
    bounds: Option<Bounds>,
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
}

/// Instances with equal keys are drawn together. The fields are ordered from
/// the most to the least expensive to switch between.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct BatchKey {
    cutout: bool,
    /// The transform mirrors the mesh, which reverses its winding.
    mirrored: bool,
    double_sided: bool,
    material: MaterialHandle,
    mesh: MeshHandle,
}

struct Batch {
    key: BatchKey,
    instances: std::ops::Range<u32>,
}

/// What a pass over the scene's meshes writes.
#[derive(Clone, Copy, PartialEq)]
enum MeshPass {
    Shadow,
    Depth,
    Color,
}

/// Everything whose size depends on the size of the screen.
struct Targets {
    size: (u32, u32),
    depth: wgpu::TextureView,
    multisampled: wgpu::TextureView,
    scene: wgpu::TextureView,
    ambient_occlusion: AmbientOcclusionTargets,
    lighting: wgpu::BindGroup,
    post: PostTargets,
}

/// Draws scenes.
///
/// Each frame goes through these passes: shadow maps, depth, ambient occlusion,
/// clouds, colors with the sky behind them, bloom and tone mapping.
pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipelines: Pipelines,
    texture_uploader: TextureUploader,
    /// Used by materials without a texture.
    white: GpuTexture,
    textures: Vec<GpuTexture>,
    materials: Vec<GpuMaterial>,
    meshes: Vec<GpuMesh>,

    frame: wgpu::Buffer,
    /// The view-projection matrices of the camera and the shadow cascades.
    views: wgpu::Buffer,
    view_stride: u32,
    frame_bind_group: wgpu::BindGroup,
    instances: wgpu::Buffer,

    environment: Environment,
    shadow_maps: ShadowMaps,
    ambient_occlusion: AmbientOcclusion,
    /// Created when a scene first has clouds, since generating them takes time.
    clouds: Option<CloudRenderer>,
    no_clouds: wgpu::TextureView,
    post: PostProcessing,

    targets: Option<Targets>,
    previous_view_projection: Mat4,
    frame_number: u32,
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
        let views = uniform_buffer(
            &device,
            "views",
            u64::from(view_stride) * (1 + CASCADES as u64),
        );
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
            environment: Environment::new(&device),
            shadow_maps: ShadowMaps::new(&device),
            ambient_occlusion: AmbientOcclusion::new(&device),
            clouds: None,
            no_clouds,
            post: PostProcessing::new(&device, target_format),
            targets: None,
            previous_view_projection: Mat4::IDENTITY,
            frame_number: 0,
            pipelines,
            device,
        }
    }

    pub fn add_mesh(&mut self, mesh: &MeshData) -> MeshHandle {
        let buffer = |label, contents, usage| {
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents,
                    usage,
                })
        };
        let gpu_mesh = GpuMesh {
            vertices: buffer(
                "mesh vertices",
                bytemuck::cast_slice(&mesh.vertices),
                wgpu::BufferUsages::VERTEX,
            ),
            indices: buffer(
                "mesh indices",
                bytemuck::cast_slice(&mesh.indices),
                wgpu::BufferUsages::INDEX,
            ),
            index_count: mesh.indices.len() as u32,
            bounds: mesh.bounds(),
        };
        self.meshes.push(gpu_mesh);
        MeshHandle(self.meshes.len() as u32 - 1)
    }

    /// Uploads a texture and generates its mipmaps.
    ///
    /// # Panics
    ///
    /// If the pixel data does not match the size, or if the texture is empty or
    /// larger than the GPU supports.
    pub fn add_texture(&mut self, texture: &TextureData) -> TextureHandle {
        self.textures.push(
            self.texture_uploader
                .upload(&self.device, &self.queue, texture),
        );
        TextureHandle(self.textures.len() as u32 - 1)
    }

    pub fn add_material(&mut self, material: &Material) -> MaterialHandle {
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
            // No alpha is below zero, so this keeps every pixel.
            alpha_cutoff: material.alpha_cutoff.unwrap_or(0.0),
        };
        let uniform = constant_buffer(&self.device, "material", &raw);

        let mut resources = vec![(0, uniform.as_entire_binding())];
        // In the order of the bindings in `mesh.wgsl`.
        for texture in [
            material.base_color_texture,
            material.metallic_roughness_texture,
            material.normal_texture,
            material.occlusion_texture,
            material.emissive_texture,
        ] {
            let texture = match texture {
                Some(handle) => &self.textures[handle.0 as usize],
                None => &self.white,
            };
            let binding = resources.len() as u32;
            resources.push((binding, wgpu::BindingResource::TextureView(&texture.view)));
            resources.push((
                binding + 1,
                wgpu::BindingResource::Sampler(&texture.sampler),
            ));
        }
        self.materials.push(GpuMaterial {
            bind_group: bind_group(
                &self.device,
                "material",
                &self.pipelines.material_layout,
                &resources,
            ),
            cutout: material.alpha_cutoff.is_some(),
            double_sided: material.double_sided,
        });
        MaterialHandle(self.materials.len() as u32 - 1)
    }

    /// Draws `scene` into `target`, whose size in pixels must be `size`.
    pub fn render(&mut self, target: &wgpu::TextureView, size: (u32, u32), scene: &Scene) {
        let batches = self.upload_instances(scene);
        let targets = match self.targets.take() {
            Some(targets) if targets.size == size => targets,
            _ => self.create_targets(size),
        };

        let to_sun = -scene.sun.direction.normalize_or(Vec3::NEG_Y);
        let blocked = scene.clouds.as_ref().map_or(0.0, |c| c.overcast());
        let sun_color = sunlight(&scene.sky, &scene.sun, to_sun, 0.0) * (1.0 - blocked);
        let shadows = self.write_uniforms(scene, size, to_sun, sun_color);

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        self.environment.update(
            &self.queue,
            &mut encoder,
            &scene.sky,
            &scene.sun,
            to_sun,
            scene.clouds.as_ref(),
        );
        if shadows {
            for (i, layer) in self.shadow_maps.layers.iter().enumerate() {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("shadow map"),
                    depth_stencil_attachment: Some(depth_attachment(
                        layer,
                        wgpu::LoadOp::Clear(1.0),
                        wgpu::StoreOp::Store,
                    )),
                    ..Default::default()
                });
                self.draw_batches(&mut pass, MeshPass::Shadow, 1 + i as u32, &batches);
            }
        }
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
            self.draw_batches(&mut pass, MeshPass::Depth, 0, &batches);
        }
        self.ambient_occlusion
            .draw(&mut encoder, &targets.ambient_occlusion);

        let cloud_view = match &scene.clouds {
            Some(clouds) => self
                .clouds
                .get_or_insert_with(|| CloudRenderer::new(&self.device, &self.queue))
                .draw(
                    &self.device,
                    &self.queue,
                    &mut encoder,
                    size,
                    &self.frame,
                    &self.environment,
                    clouds,
                    sunlight(&scene.sky, &scene.sun, to_sun, clouds.middle()),
                    scene.time,
                ),
            None => {
                if let Some(clouds) = &mut self.clouds {
                    clouds.reset();
                }
                &self.no_clouds
            }
        };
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
                    resolve_target: Some(&targets.scene),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(depth_attachment(
                    &targets.depth,
                    wgpu::LoadOp::Load,
                    wgpu::StoreOp::Discard,
                )),
                ..Default::default()
            });
            pass.set_bind_group(2, &targets.lighting, &[]);
            self.draw_batches(&mut pass, MeshPass::Color, 0, &batches);
            pass.set_pipeline(&self.pipelines.sky);
            pass.set_bind_group(0, &sky_bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.post.draw(&mut encoder, &targets.post, target);
        self.queue.submit([encoder.finish()]);

        self.targets = Some(targets);
        self.frame_number = self.frame_number.wrapping_add(1);
    }

    /// Writes the data for all shaders and returns whether the sun shines.
    fn write_uniforms(
        &mut self,
        scene: &Scene,
        size: (u32, u32),
        to_sun: Vec3,
        sun_color: Vec3,
    ) -> bool {
        let aspect = size.0 as f32 / size.1 as f32;
        let cascades = (sun_color.max_element() > 0.0).then(|| {
            let casters = scene.instances.iter().filter_map(|instance| {
                let bounds = self.meshes[instance.mesh.0 as usize].bounds?;
                Some(bounding_sphere(bounds, instance.transform))
            });
            let distance = scene.shadow_distance.max(1.0);
            Cascades::new(&scene.camera, aspect, to_sun, distance, casters)
        });

        let view_projection = scene.camera.view_projection(aspect);
        let raw = FrameRaw::new(&FrameInputs {
            scene,
            aspect,
            previous_view_projection: self.previous_view_projection,
            to_sun,
            sun_color,
            cascades: cascades.as_ref(),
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
            let offset = i as u64 * u64::from(self.view_stride);
            self.queue
                .write_buffer(&self.views, offset, bytemuck::bytes_of(&view));
        }
        cascades.is_some()
    }

    /// Uploads the scene's instances, grouped into as few draw calls as possible.
    fn upload_instances(&mut self, scene: &Scene) -> Vec<Batch> {
        let mut sorted: Vec<_> = scene
            .instances
            .iter()
            .map(|instance| {
                let material = &self.materials[instance.material.0 as usize];
                let key = BatchKey {
                    cutout: material.cutout,
                    mirrored: instance.transform.determinant() < 0.0,
                    double_sided: material.double_sided,
                    material: instance.material,
                    mesh: instance.mesh,
                };
                (key, instance.transform)
            })
            .collect();
        sorted.sort_by_key(|(key, _)| *key);

        let raw: Vec<_> = sorted
            .iter()
            .map(|&(_, transform)| InstanceRaw {
                model: transform.to_cols_array_2d(),
                normal: normal_matrix(transform),
            })
            .collect();
        let bytes: &[u8] = bytemuck::cast_slice(&raw);
        if bytes.len() as u64 > self.instances.size() {
            // Growing geometrically keeps reallocation rare as a scene fills up.
            self.instances = create_instance_buffer(&self.device, raw.len().next_power_of_two());
        }
        self.queue.write_buffer(&self.instances, 0, bytes);

        let mut end = 0;
        sorted
            .chunk_by(|(a, _), (b, _)| a == b)
            .map(|batch| {
                let start = end;
                end += batch.len() as u32;
                Batch {
                    key: batch[0].0,
                    instances: start..end,
                }
            })
            .collect()
    }

    fn draw_batches(
        &self,
        pass: &mut wgpu::RenderPass,
        kind: MeshPass,
        view: u32,
        batches: &[Batch],
    ) {
        pass.set_bind_group(0, &self.frame_bind_group, &[view * self.view_stride]);
        pass.set_vertex_buffer(1, self.instances.slice(..));
        for Batch { key, instances } in batches {
            let mesh = &self.meshes[key.mesh.0 as usize];
            if mesh.index_count == 0 {
                continue;
            }
            let [cutout, mirrored, double_sided] =
                [key.cutout, key.mirrored, key.double_sided].map(usize::from);
            pass.set_pipeline(match kind {
                MeshPass::Shadow => &self.pipelines.shadow[cutout],
                MeshPass::Depth => &self.pipelines.depth[cutout][mirrored][double_sided],
                MeshPass::Color => &self.pipelines.color[mirrored][double_sided],
            });
            let material = &self.materials[key.material.0 as usize];
            pass.set_bind_group(1, &material.bind_group, &[]);
            pass.set_vertex_buffer(0, mesh.vertices.slice(..));
            pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mesh.index_count, 0, instances.clone());
        }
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
        let scene =
            render_target(device, "scene", size, 1, HDR_FORMAT).create_view(&Default::default());
        let ambient_occlusion =
            self.ambient_occlusion
                .create_targets(device, size, &self.frame, &depth);

        use wgpu::BindingResource::{Sampler, TextureView};
        let lighting = bind_group(
            device,
            "lighting",
            &self.pipelines.lighting_layout,
            &[
                (0, TextureView(&self.shadow_maps.all)),
                (1, Sampler(&self.shadow_maps.sampler)),
                (2, TextureView(&self.environment.diffuse)),
                (3, TextureView(&self.environment.specular)),
                (4, Sampler(&self.environment.sampler)),
                (5, TextureView(&ambient_occlusion.result)),
            ],
        );
        Targets {
            size,
            multisampled: multisampled(
                "multisampled scene",
                HDR_FORMAT,
                wgpu::TextureUsages::empty(),
            ),
            lighting,
            post: self.post.create_targets(device, size, &self.frame, &scene),
            depth,
            scene,
            ambient_occlusion,
        }
    }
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
