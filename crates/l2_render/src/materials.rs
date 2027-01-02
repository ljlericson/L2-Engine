//! Keeps the values and textures of all materials where shaders can find them.
//!
//! The values are in one buffer, in which every instance has the number of its material. If
//! the GPU can choose between many textures while it draws, they are in large arrays, and
//! things with different materials can be drawn together. Otherwise, each material binds its
//! own textures.

use std::{collections::HashMap, hash::Hash, num::NonZeroU32, ops::Range};

use bytemuck::{Pod, Zeroable};

use crate::{
    Material, Sampling, TextureHandle, Wrap,
    draws::Needs,
    gpu_util::bind_group,
    texture::{GpuTexture, create_sampler},
    transparency::Transparency,
};

const TEXTURES: usize = 5;

/// The most textures in an array. If there are more, several arrays are used.
const MOST_IN_ARRAY: u32 = 1024;
/// Some GPUs need every place of an array to be filled, which takes longer if it is large.
const MOST_IN_FULL_ARRAY: u32 = 128;

/// How materials find their textures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextureAccess {
    Arrays {
        length: NonZeroU32,
        /// Whether some places may be empty.
        gaps: bool,
    },
    OneByOne,
}

impl TextureAccess {
    pub const ARRAY_FEATURES: wgpu::Features = wgpu::Features::TEXTURE_BINDING_ARRAY
        .union(wgpu::Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING);

    /// The best that a device can do.
    pub fn of(device: &wgpu::Device) -> Self {
        let (features, limits) = (device.features(), device.limits());
        let gaps = features.contains(wgpu::Features::PARTIALLY_BOUND_BINDING_ARRAY);
        let most = if gaps {
            MOST_IN_ARRAY
        } else {
            MOST_IN_FULL_ARRAY
        };
        // wgpu counts samplers here, too.
        let places = limits.max_binding_array_elements_per_shader_stage;
        let length = most.min(places.saturating_sub(SAMPLERS.get()));
        let enough_samplers =
            limits.max_binding_array_sampler_elements_per_shader_stage >= SAMPLERS.get();
        // At least the textures of one material and the placeholder have to fit.
        let enough = length > TEXTURES as u32 && enough_samplers;
        match NonZeroU32::new(length) {
            Some(length) if enough && features.contains(Self::ARRAY_FEATURES) => {
                Self::Arrays { length, gaps }
            }
            _ => Self::OneByOne,
        }
    }

    /// What to ask a device for.
    pub fn limits(supported: &wgpu::Limits) -> wgpu::Limits {
        wgpu::Limits {
            max_binding_array_elements_per_shader_stage: supported
                .max_binding_array_elements_per_shader_stage
                .min(MOST_IN_ARRAY + SAMPLERS.get()),
            max_binding_array_sampler_elements_per_shader_stage: supported
                .max_binding_array_sampler_elements_per_shader_stage
                .min(SAMPLERS.get()),
            ..Default::default()
        }
    }

    /// The start of every shader that looks at materials, and how it does that.
    pub fn shader(self) -> [&'static str; 2] {
        match self {
            Self::Arrays { .. } => [
                "enable wgpu_binding_array;\n",
                include_str!("shaders/textures_in_arrays.wgsl"),
            ],
            Self::OneByOne => ["", include_str!("shaders/textures_one_by_one.wgsl")],
        }
    }

    pub fn create_layout(self, device: &wgpu::Device) -> wgpu::BindGroupLayout {
        let entry = |binding, ty, count| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count,
        };
        let values = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let texture = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let sampler = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
        let mut entries = vec![entry(0, values, None)];
        match self {
            Self::Arrays { length, .. } => {
                entries.push(entry(1, texture, Some(length)));
                entries.push(entry(2, sampler, Some(SAMPLERS)));
            }
            Self::OneByOne => entries.extend((0..TEXTURES as u32).flat_map(|i| {
                [
                    entry(1 + 2 * i, texture, None),
                    entry(2 + 2 * i, sampler, None),
                ]
            })),
        }
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("material"),
            entries: &entries,
        })
    }
}

const WRAPS: [Wrap; 3] = [Wrap::Repeat, Wrap::MirroredRepeat, Wrap::ClampToEdge];
/// One for each way to read textures.
const SAMPLERS: NonZeroU32 = NonZeroU32::new(2 * 3 * 3).unwrap();

fn all_samplings() -> impl Iterator<Item = Sampling> {
    (0..SAMPLERS.get() as usize).map(|i| Sampling {
        wrap_u: WRAPS[i % 3],
        wrap_v: WRAPS[i / 3 % 3],
        pixelated: i / 9 == 1,
        mipmaps: true,
    })
}

/// Which of [all](all_samplings) it is. Whether there are mipmaps makes no difference.
fn sampler_index(sampling: Sampling) -> u32 {
    let wrap = |wrap| match wrap {
        Wrap::Repeat => 0,
        Wrap::MirroredRepeat => 1,
        Wrap::ClampToEdge => 2,
    };
    wrap(sampling.wrap_u) + 3 * wrap(sampling.wrap_v) + 9 * u32::from(sampling.pixelated)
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
    textures: [u32; TEXTURES],
    padding: u32,
}

/// Keeps a texture alive for as long as a material uses it.
#[derive(Clone, PartialEq)]
struct MaterialTexture {
    /// `None` for the white placeholder.
    handle: Option<TextureHandle>,
    view: wgpu::TextureView,
    sampling: Sampling,
}

impl MaterialTexture {
    fn new(handle: Option<TextureHandle>, texture: &GpuTexture) -> Self {
        Self {
            handle,
            view: texture.view.clone(),
            sampling: texture.sampling,
        }
    }
}

pub(crate) struct GpuMaterial {
    /// In the order of the textures in `mesh.wgsl`.
    textures: [MaterialTexture; TEXTURES],
    pub cutout: bool,
    pub double_sided: bool,
    pub transparency: Option<Transparency>,
}

impl GpuMaterial {
    /// Whether its textures decide where there is something to see.
    pub fn has_holes(&self) -> bool {
        self.cutout || self.transparency.is_some()
    }

    /// Which of its textures are needed for [`Needs::Holes`].
    fn needed_for_holes(&self) -> [bool; TEXTURES] {
        let is_glass = self.transparency.is_some();
        // The first one is that of the base color.
        std::array::from_fn(|i| is_glass || (self.cutout && i == 0))
    }

    pub fn uses(&self, texture: TextureHandle) -> bool {
        self.textures.iter().any(|t| t.handle == Some(texture))
    }
}

pub(crate) struct Materials {
    access: TextureAccess,
    layout: wgpu::BindGroupLayout,
    samplers: Vec<wgpu::Sampler>,
    list: Vec<GpuMaterial>,
    values: Vec<MaterialRaw>,
    buffer: wgpu::Buffer,
    /// Those whose values have changed since they were uploaded.
    changed: Range<usize>,
    /// Which bind group each material needs.
    groups: Vec<u32>,
    /// `None` if it has to be created again.
    bind_groups: Vec<Option<wgpu::BindGroup>>,
    /// The same for [`Needs::Holes`], with only the start of each array. wgpu looks at every
    /// texture that is bound in every pass, so fewer are faster. Empty if it is not worth it.
    hole_bind_groups: Vec<wgpu::BindGroup>,
    /// Whether materials use other textures than those that are in the arrays.
    textures_changed: bool,
}

impl Materials {
    /// `layout` must be that of `access`.
    pub fn new(
        device: &wgpu::Device,
        access: TextureAccess,
        layout: wgpu::BindGroupLayout,
    ) -> Self {
        Self {
            access,
            layout,
            samplers: all_samplings()
                .map(|sampling| create_sampler(device, sampling))
                .collect(),
            list: Vec::new(),
            values: Vec::new(),
            buffer: create_buffer(device, 64),
            changed: 0..0,
            groups: Vec::new(),
            bind_groups: Vec::new(),
            hole_bind_groups: Vec::new(),
            textures_changed: false,
        }
    }

    pub fn get(&self, index: u32) -> &GpuMaterial {
        &self.list[index as usize]
    }

    pub fn iter(&self) -> impl Iterator<Item = &GpuMaterial> {
        self.list.iter()
    }

    /// Returns the number of the new material. `texture` finds the textures, and returns a
    /// white one for `None`.
    pub fn add<'a>(
        &mut self,
        material: &Material,
        texture: impl Fn(Option<TextureHandle>) -> &'a GpuTexture,
    ) -> u32 {
        let (raw, material) = prepare(material, texture);
        let index = self.list.len();
        self.list.push(material);
        self.values.push(raw);
        self.groups.push(0);
        if self.access == TextureAccess::OneByOne {
            self.groups[index] = index as u32;
            self.bind_groups.push(None);
        }
        self.textures_changed = true;
        self.change(index);
        index as u32
    }

    /// Returns what it was before.
    pub fn replace<'a>(
        &mut self,
        index: u32,
        material: &Material,
        texture: impl Fn(Option<TextureHandle>) -> &'a GpuTexture,
    ) -> GpuMaterial {
        let index = index as usize;
        let (mut raw, material) = prepare(material, texture);
        if material.textures == self.list[index].textures {
            raw.textures = self.values[index].textures;
        } else {
            self.change_textures(index);
        }
        self.values[index] = raw;
        self.change(index);
        std::mem::replace(&mut self.list[index], material)
    }

    /// Lets all materials that use a texture use another one.
    pub fn replace_texture(&mut self, handle: TextureHandle, texture: &GpuTexture) {
        for index in 0..self.list.len() {
            if !self.list[index].uses(handle) {
                continue;
            }
            let textures = self.list[index].textures.iter_mut();
            for used in textures.filter(|used| used.handle == Some(handle)) {
                *used = MaterialTexture::new(Some(handle), texture);
            }
            self.change_textures(index);
        }
    }

    fn change(&mut self, index: usize) {
        self.changed = match self.changed.is_empty() {
            true => index..index + 1,
            false => self.changed.start.min(index)..self.changed.end.max(index + 1),
        };
    }

    fn change_textures(&mut self, index: usize) {
        self.textures_changed = true;
        if self.access == TextureAccess::OneByOne {
            self.bind_groups[index] = None;
        }
    }

    /// Uploads what has changed. This must be called before anything is drawn. Materials
    /// without a texture use `white`.
    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, white: &GpuTexture) {
        self.reserve(device);
        if std::mem::take(&mut self.textures_changed)
            && let TextureAccess::Arrays { length, gaps } = self.access
        {
            self.fill_arrays(device, white, length.get() as usize, gaps);
        }
        if !self.changed.is_empty() {
            let changed = std::mem::take(&mut self.changed);
            let offset = (changed.start * size_of::<MaterialRaw>()) as u64;
            let bytes = bytemuck::cast_slice(&self.values[changed]);
            queue.write_buffer(&self.buffer, offset, bytes);
        }
        if self.access == TextureAccess::OneByOne {
            for (material, bind_group) in self.list.iter().zip(&mut self.bind_groups) {
                bind_group.get_or_insert_with(|| {
                    bind_one_by_one(device, &self.layout, &self.buffer, &self.samplers, material)
                });
            }
        }
    }

    /// Makes sure that the buffer has room for all materials.
    fn reserve(&mut self, device: &wgpu::Device) {
        if size_of_val(&self.values[..]) as u64 > self.buffer.size() {
            self.buffer = create_buffer(device, self.values.len().next_power_of_two());
            self.changed = 0..self.values.len();
            self.bind_groups.fill(None);
            self.textures_changed = true;
        }
    }

    fn fill_arrays(
        &mut self,
        device: &wgpu::Device,
        white: &GpuTexture,
        length: usize,
        gaps: bool,
    ) {
        let used = self.list.iter().map(|material| {
            let textures = material.textures.each_ref();
            textures.map(|texture| texture.handle.map(|_| &texture.view))
        });
        let (mut arrays, mut places) = distribute(used, length);
        let first = self.list.iter().map(GpuMaterial::needed_for_holes);
        let hole_counts = sort_arrays(&mut arrays, &mut places, first);
        for (index, (array, textures)) in places.into_iter().enumerate() {
            self.groups[index] = array;
            let samplings = self.list[index].textures.each_ref().map(|t| t.sampling);
            self.values[index].textures =
                std::array::from_fn(|i| textures[i] | sampler_index(samplings[i]) << SAMPLER_SHIFT);
        }
        self.changed = 0..self.values.len();

        let samplers: Vec<_> = self.samplers.iter().collect();
        let create = |textures: &[&wgpu::TextureView]| {
            let mut views = vec![&white.view];
            views.extend(textures);
            if !gaps {
                views.resize(length, &white.view);
            }
            bind_group(
                device,
                "materials",
                &self.layout,
                &[
                    (0, self.buffer.as_entire_binding()),
                    (1, wgpu::BindingResource::TextureViewArray(&views)),
                    (2, wgpu::BindingResource::SamplerArray(&samplers)),
                ],
            )
        };
        let bind_groups = arrays.iter().map(|array| Some(create(array))).collect();
        let arrays = arrays.iter().zip(hole_counts).filter(|_| gaps);
        self.hole_bind_groups = arrays
            .map(|(array, count)| create(&array[..count]))
            .collect();
        self.bind_groups = bind_groups;
    }

    /// Things in the same group can be drawn together.
    pub fn group(&self, index: u32) -> u32 {
        self.groups[index as usize]
    }

    /// What to bind for a group.
    pub fn bind_group(&self, group: u32, needs: Needs) -> &wgpu::BindGroup {
        if needs == Needs::Holes
            && let Some(bind_group) = self.hole_bind_groups.get(group as usize)
        {
            return bind_group;
        }
        let bind_group = self.bind_groups[group as usize].as_ref();
        bind_group.expect("materials are uploaded before they are drawn")
    }
}

/// The lower bits are the place of a texture in an array. Must match
/// `textures_in_arrays.wgsl`.
const SAMPLER_SHIFT: u32 = 16;
const _: () = assert!(MOST_IN_ARRAY <= 1 << SAMPLER_SHIFT);

/// Which array the textures of a material are in, and their places in it.
type Places = (u32, [u32; TEXTURES]);

/// Distributes textures over as few arrays as possible, so that all those of a material are in
/// the same one. Place 0 of each array is for materials that have no texture, and is not in
/// the result.
fn distribute<T: Copy + Eq + Hash>(
    materials: impl Iterator<Item = [Option<T>; TEXTURES]>,
    length: usize,
) -> (Vec<Vec<T>>, Vec<Places>) {
    let mut arrays = vec![Vec::new()];
    let mut known: HashMap<T, u32> = HashMap::new();
    let places = materials.map(|textures| {
        // This counts a texture twice that is used twice, which hardly matters.
        let new = textures.iter().flatten().filter(|t| !known.contains_key(t));
        if 1 + known.len() + new.count() > length {
            known.clear();
            arrays.push(Vec::new());
        }
        let current = arrays.len() - 1;
        let array = &mut arrays[current];
        let places = textures.map(|texture| {
            texture.map_or(0, |texture| {
                *known.entry(texture).or_insert_with(|| {
                    array.push(texture);
                    array.len() as u32
                })
            })
        });
        (current as u32, places)
    });
    let places = places.collect();
    (arrays, places)
}

/// Moves the textures that are needed for holes to the start of each array. Returns how many
/// of them each array has.
fn sort_arrays<T: Copy>(
    arrays: &mut [Vec<T>],
    places: &mut [Places],
    needed: impl Iterator<Item = [bool; TEXTURES]>,
) -> Vec<usize> {
    let mut is_needed: Vec<_> = arrays
        .iter()
        .map(|array| vec![false; array.len()])
        .collect();
    for ((array, places), needed) in places.iter().zip(needed) {
        for (place, _) in places
            .iter()
            .zip(needed)
            .filter(|(p, needed)| **p > 0 && *needed)
        {
            is_needed[*array as usize][*place as usize - 1] = true;
        }
    }
    let mut counts = Vec::new();
    // Of each array, the new place of each texture.
    let mut moved = Vec::new();
    for (array, is_needed) in arrays.iter_mut().zip(is_needed) {
        let mut order: Vec<usize> = (0..array.len()).collect();
        order.sort_by_key(|i| !is_needed[*i]);
        let mut new_places = vec![0; array.len()];
        for (new, old) in order.iter().enumerate() {
            new_places[*old] = new as u32 + 1;
        }
        *array = order.iter().map(|i| array[*i]).collect();
        counts.push(is_needed.iter().filter(|needed| **needed).count());
        moved.push(new_places);
    }
    for (array, places) in places {
        for place in places.iter_mut().filter(|place| **place > 0) {
            *place = moved[*array as usize][*place as usize - 1];
        }
    }
    counts
}

fn bind_one_by_one(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    values: &wgpu::Buffer,
    samplers: &[wgpu::Sampler],
    material: &GpuMaterial,
) -> wgpu::BindGroup {
    use wgpu::BindingResource::{Sampler, TextureView};
    let mut resources = vec![(0, values.as_entire_binding())];
    for texture in &material.textures {
        let binding = resources.len() as u32;
        let sampler = &samplers[sampler_index(texture.sampling) as usize];
        resources.push((binding, TextureView(&texture.view)));
        resources.push((binding + 1, Sampler(sampler)));
    }
    bind_group(device, "material", layout, &resources)
}

fn prepare<'a>(
    material: &Material,
    texture: impl Fn(Option<TextureHandle>) -> &'a GpuTexture,
) -> (MaterialRaw, GpuMaterial) {
    let transparency = Transparency::of(material);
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
        textures: [0; TEXTURES],
        padding: 0,
    };
    let textures = [
        material.base_color_texture,
        material.metallic_roughness_texture,
        material.normal_texture,
        material.occlusion_texture,
        material.emissive_texture,
    ];
    let material = GpuMaterial {
        textures: textures.map(|handle| MaterialTexture::new(handle, texture(handle))),
        cutout: material.alpha_cutoff.is_some(),
        double_sided: material.double_sided,
        transparency,
    };
    (raw, material)
}

/// How much of the light that arrives from the front is reflected by a surface that slows
/// light down by this factor (Schlick 1994).
fn reflectance(refractive_index: f32) -> f32 {
    let index = refractive_index.max(1.0);
    ((index - 1.0) / (index + 1.0)).powi(2)
}

fn create_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("materials"),
        size: (capacity * size_of::<MaterialRaw>()) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_way_to_read_a_texture_has_its_own_sampler() {
        let indices: Vec<_> = all_samplings().map(sampler_index).collect();
        assert_eq!(indices, (0..SAMPLERS.get()).collect::<Vec<_>>());
    }

    #[test]
    fn materials_share_textures_within_an_array() {
        let used = [
            [Some('a'), None, Some('b'), None, None],
            [None; 5],
            [Some('b'), Some('b'), None, None, Some('c')],
        ];
        let (arrays, places) = distribute(used.into_iter(), 10);
        assert_eq!(arrays, [['a', 'b', 'c']]);
        let expected = [[1, 0, 2, 0, 0], [0; 5], [2, 2, 0, 0, 3]];
        assert_eq!(places, expected.map(|places| (0, places)));
    }

    #[test]
    fn textures_that_are_needed_for_holes_come_first() {
        let used = [
            [Some('a'), Some('b'), None, None, None],
            [Some('c'), Some('d'), None, None, None],
            [Some('e'), Some('a'), None, None, None],
        ];
        // The second material has holes, and everything about the third is needed.
        let needed = [[false; 5], [true, false, false, false, false], [true; 5]];
        let (mut arrays, mut places) = distribute(used.into_iter(), 10);
        let counts = sort_arrays(&mut arrays, &mut places, needed.into_iter());
        assert_eq!(counts, [3]);
        assert_eq!(arrays, [['a', 'c', 'e', 'b', 'd']]);
        let expected = [[1, 4, 0, 0, 0], [2, 5, 0, 0, 0], [3, 1, 0, 0, 0]];
        assert_eq!(places, expected.map(|places| (0, places)));
    }

    #[test]
    fn textures_that_do_not_fit_go_into_another_array() {
        // Each material has one texture of its own, and one that all share.
        let used = (0..10).map(|i| [Some(i), Some(100), None, None, None]);
        let (arrays, places) = distribute(used.clone(), 6);
        assert_eq!(arrays.len(), 3);
        for (textures, (array, places)) in used.zip(places) {
            let array = &arrays[array as usize];
            // One place is for the placeholder.
            assert!(array.len() < 6);
            for (texture, place) in textures.into_iter().zip(places) {
                let found = (place > 0).then(|| array[place as usize - 1]);
                assert_eq!(found, texture);
            }
        }
        let (arrays, _) = distribute(std::iter::empty::<[Option<u8>; 5]>(), 6);
        assert_eq!(arrays.len(), 1);
    }
}
