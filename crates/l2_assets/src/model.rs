use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use glam::{Mat4, Vec2, Vec3, Vec4};
use gltf::{
    Accessor, Document, Gltf, Semantic,
    accessor::{DataType, Dimensions, sparse::IndexType},
    buffer,
    material::AlphaMode,
    mesh::Mode,
    texture::{MagFilter, WrappingMode},
};
use l2_render::{Bounds, ColorSpace, Material, MeshData, Sampling, TextureData, Vertex, Wrap};

use crate::{LoadError, LoadErrorKind};

type Result<T, E = LoadErrorKind> = std::result::Result<T, E>;

/// A 3D model on the CPU: meshes, materials and textures, and how they are
/// arranged.
#[derive(Clone, Debug, Default)]
pub struct ModelData {
    pub meshes: Vec<MeshData>,
    pub textures: Vec<TextureData>,
    /// Textures are given as indices into `textures`.
    pub materials: Vec<Material<usize>>,
    pub parts: Vec<ModelPartData>,
    /// The other files that belong to the model, such as separate textures.
    pub files: Vec<PathBuf>,
}

/// One mesh of a model. Several parts can share a mesh.
#[derive(Clone, Copy, Debug)]
pub struct ModelPartData {
    /// An index into [`ModelData::meshes`].
    pub mesh: usize,
    /// An index into [`ModelData::materials`].
    pub material: usize,
    pub transform: Mat4,
}

impl ModelData {
    /// The box around all parts, or `None` for a model without vertices.
    pub fn bounds(&self) -> Option<Bounds> {
        Bounds::around(self.parts.iter().flat_map(|part| {
            let vertices = &self.meshes[part.mesh].vertices;
            vertices
                .iter()
                .map(|vertex| part.transform.transform_point3(vertex.position))
        }))
    }

    /// Moves, turns or scales the model as a whole.
    pub fn transform(&mut self, transform: Mat4) {
        for part in &mut self.parts {
            part.transform = transform * part.transform;
        }
    }
}

/// Loads a glTF 2.0 model from a `.gltf` or `.glb` file.
///
/// Supports static triangle meshes and all core material properties except
/// transparency. Other features are ignored; those that visibly
/// change the result, such as animations, log a warning.
///
/// glTF models face +Z by convention, which is backwards in this engine, where
/// -Z is forward.
pub fn load_model(path: impl AsRef<Path>) -> Result<ModelData, LoadError> {
    let path = path.as_ref();
    let load = || {
        let gltf = Gltf::from_slice(&std::fs::read(path)?)?;
        warn_about_unsupported_features(&gltf, path);
        // Buffers and images in other files are relative to this one.
        read_model(gltf, path.parent())
    };
    load().map_err(|error: LoadErrorKind| error.at(path))
}

fn warn_about_unsupported_features(document: &Document, path: &Path) {
    let warn = |what: &str| log::warn!("{}: {what}", path.display());
    let supported = ["KHR_materials_emissive_strength"];
    for extension in document
        .extensions_used()
        .filter(|e| !supported.contains(e))
    {
        warn(&format!("extension {extension} is not supported"));
    }
    if document.animations().len() > 0 || document.skins().len() > 0 {
        warn("animations and skins are not supported");
    }
    if document
        .materials()
        .any(|material| material.alpha_mode() == AlphaMode::Blend)
    {
        warn("transparency is not supported, using cutouts instead");
    }
    if document.materials().any(|material| {
        let mut sets = uv_sets(&material);
        let first = sets.next();
        sets.any(|set| Some(set) != first)
    }) {
        warn("only one set of texture coordinates per material is supported");
    }
    let mut primitives = document.meshes().flat_map(|mesh| mesh.primitives());
    if primitives.any(|primitive| primitive.get(&Semantic::Colors(0)).is_some()) {
        warn("vertex colors are not supported");
    }
}

fn invalid<T>(message: impl Into<String>) -> Result<T> {
    Err(LoadErrorKind::Invalid(message.into()))
}

fn read_model(Gltf { document, blob }: Gltf, base: Option<&Path>) -> Result<ModelData> {
    let buffers = gltf::import_buffers(&document, base, blob)?;
    check_ranges(&document, &buffers)?;

    let mut model = ModelData {
        files: external_files(&document, base.unwrap_or(Path::new(""))),
        ..Default::default()
    };
    let mut textures = Textures {
        base,
        buffers: &buffers,
        loaded: Vec::new(),
        indices: HashMap::new(),
    };
    for material in document.materials() {
        model.materials.push(textures.read_material(&material)?);
    }
    model.textures = textures.loaded;
    // For meshes that do not specify a material.
    let default_material = model.materials.len();
    model.materials.push(Material::default());

    // The (mesh, material) indices of each glTF mesh's primitives.
    let mut primitives: Vec<Vec<(usize, usize)>> = Vec::new();
    for mesh in document.meshes() {
        let mut parts = Vec::new();
        for primitive in mesh.primitives() {
            if primitive.mode() != Mode::Triangles {
                log::warn!("skipping a mesh made of {:?}", primitive.mode());
                continue;
            }
            let material = primitive.material().index().unwrap_or(default_material);
            parts.push((model.meshes.len(), material));
            model.meshes.push(read_mesh(&primitive, &buffers)?);
        }
        primitives.push(parts);
    }

    let Some(scene) = document.default_scene().or(document.scenes().next()) else {
        return invalid("the file contains no scene");
    };
    let mut visited = vec![false; document.nodes().len()];
    let mut pending: Vec<_> = scene.nodes().map(|node| (node, Mat4::IDENTITY)).collect();
    while let Some((node, parent)) = pending.pop() {
        if std::mem::replace(&mut visited[node.index()], true) {
            return invalid("the nodes do not form a tree");
        }
        let transform = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
        if let Some(mesh) = node.mesh() {
            for &(mesh, material) in &primitives[mesh.index()] {
                model.parts.push(ModelPartData {
                    mesh,
                    material,
                    transform,
                });
            }
        }
        pending.extend(node.children().map(|child| (child, transform)));
    }
    Ok(model)
}

fn external_files(document: &Document, base: &Path) -> Vec<PathBuf> {
    let buffers = document
        .buffers()
        .filter_map(|buffer| match buffer.source() {
            buffer::Source::Uri(uri) => Some(uri),
            buffer::Source::Bin => None,
        });
    let images = document.images().filter_map(|image| match image.source() {
        gltf::image::Source::Uri { uri, .. } => Some(uri),
        gltf::image::Source::View { .. } => None,
    });
    buffers
        .chain(images)
        .filter(|uri| !uri.starts_with("data:"))
        .map(|uri| base.join(decode_uri(uri)))
        .collect()
}

/// Replaces escaped characters such as `%20`.
fn decode_uri(uri: &str) -> String {
    let mut decoded = Vec::new();
    let mut rest = uri.as_bytes();
    while let [first, tail @ ..] = rest {
        let escaped = (*first == b'%')
            .then(|| std::str::from_utf8(tail.get(..2)?).ok())
            .flatten()
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        decoded.push(escaped.unwrap_or(*first));
        rest = if escaped.is_some() { &tail[2..] } else { tail };
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// Loads textures when materials first use them. Files often repeat them.
struct Textures<'a> {
    base: Option<&'a Path>,
    buffers: &'a [buffer::Data],
    loaded: Vec<TextureData>,
    /// Indices into `loaded` by image and how it is used.
    indices: HashMap<(usize, ColorSpace, Sampling), usize>,
}

impl Textures<'_> {
    fn read_material(&mut self, material: &gltf::Material) -> Result<Material<usize>> {
        let surface = material.pbr_metallic_roughness();
        let base_color = surface.base_color_texture().map(|info| info.texture());
        let metallic_roughness = surface
            .metallic_roughness_texture()
            .map(|info| info.texture());
        let normal = material.normal_texture();
        let occlusion = material.occlusion_texture();
        let emissive = material.emissive_texture().map(|info| info.texture());
        Ok(Material {
            base_color: Vec4::from(surface.base_color_factor()),
            base_color_texture: self.index(base_color, ColorSpace::Srgb)?,
            metallic: surface.metallic_factor(),
            roughness: surface.roughness_factor(),
            metallic_roughness_texture: self.index(metallic_roughness, ColorSpace::Linear)?,
            normal_strength: normal.as_ref().map_or(1.0, |info| info.scale()),
            normal_texture: self.index(normal.map(|info| info.texture()), ColorSpace::Linear)?,
            occlusion_strength: occlusion.as_ref().map_or(1.0, |info| info.strength()),
            occlusion_texture: self
                .index(occlusion.map(|info| info.texture()), ColorSpace::Linear)?,
            emissive: Vec3::from(material.emissive_factor())
                * material.emissive_strength().unwrap_or(1.0),
            emissive_texture: self.index(emissive, ColorSpace::Srgb)?,
            alpha_cutoff: match material.alpha_mode() {
                AlphaMode::Opaque => None,
                AlphaMode::Mask => Some(material.alpha_cutoff().unwrap_or(0.5)),
                AlphaMode::Blend => Some(0.5),
            },
            double_sided: material.double_sided(),
        })
    }

    fn index(
        &mut self,
        texture: Option<gltf::Texture>,
        color_space: ColorSpace,
    ) -> Result<Option<usize>> {
        let Some(texture) = texture else {
            return Ok(None);
        };
        let sampling = read_sampling(&texture.sampler());
        let image = texture.source();
        let key = (image.index(), color_space, sampling);
        if let Some(&index) = self.indices.get(&key) {
            return Ok(Some(index));
        }
        let data = gltf::image::Data::from_source(image.source(), self.base, self.buffers)?;
        self.loaded.push(read_image(data, color_space, sampling)?);
        let index = self.loaded.len() - 1;
        self.indices.insert(key, index);
        Ok(Some(index))
    }
}

/// The sets of texture coordinates that a material uses.
fn uv_sets(material: &gltf::Material) -> impl Iterator<Item = u32> {
    let surface = material.pbr_metallic_roughness();
    [
        surface.base_color_texture().map(|info| info.tex_coord()),
        surface
            .metallic_roughness_texture()
            .map(|info| info.tex_coord()),
        material.normal_texture().map(|info| info.tex_coord()),
        material.occlusion_texture().map(|info| info.tex_coord()),
        material.emissive_texture().map(|info| info.tex_coord()),
    ]
    .into_iter()
    .flatten()
}

/// Checks that all data lies within its buffer. The `gltf` crate assumes so and
/// may panic otherwise.
fn check_ranges(document: &Document, buffers: &[buffer::Data]) -> Result<()> {
    for view in document.views() {
        let end = view.offset().checked_add(view.length());
        if end.is_none_or(|end| end > buffers[view.buffer().index()].len()) {
            return invalid(format!("buffer view {} is out of range", view.index()));
        }
    }

    let fits = |view: buffer::View, offset: usize, item_size: usize, count: usize| {
        let stride = view.stride().unwrap_or(item_size);
        let end = count
            .checked_sub(1)
            .map_or(Some(0), |last| {
                last.checked_mul(stride)?.checked_add(item_size)
            })
            .and_then(|size| size.checked_add(offset));
        end.is_some_and(|end| end <= view.length())
    };
    for accessor in document.accessors() {
        let mut valid = accessor
            .view()
            .is_none_or(|view| fits(view, accessor.offset(), accessor.size(), accessor.count()));
        if let Some(sparse) = accessor.sparse() {
            let indices = sparse.indices();
            let index_size = match indices.index_type() {
                IndexType::U8 => 1,
                IndexType::U16 => 2,
                IndexType::U32 => 4,
            };
            let values = sparse.values();
            valid &= fits(indices.view(), indices.offset(), index_size, sparse.count());
            valid &= fits(
                values.view(),
                values.offset(),
                accessor.size(),
                sparse.count(),
            );
        }
        if !valid {
            return invalid(format!("accessor {} is out of range", accessor.index()));
        }
    }
    Ok(())
}

fn read_sampling(sampler: &gltf::texture::Sampler) -> Sampling {
    let wrap = |mode| match mode {
        WrappingMode::Repeat => Wrap::Repeat,
        WrappingMode::MirroredRepeat => Wrap::MirroredRepeat,
        WrappingMode::ClampToEdge => Wrap::ClampToEdge,
    };
    Sampling {
        wrap_u: wrap(sampler.wrap_s()),
        wrap_v: wrap(sampler.wrap_t()),
        pixelated: sampler.mag_filter() == Some(MagFilter::Nearest),
        mipmaps: true,
    }
}

/// Converts any image format to 8-bit RGBA.
fn read_image(
    image: gltf::image::Data,
    color_space: ColorSpace,
    sampling: Sampling,
) -> Result<TextureData> {
    use gltf::image::Format;
    let (channels, bytes_per_channel) = match image.format {
        Format::R8 => (1, 1),
        Format::R8G8 => (2, 1),
        Format::R8G8B8 => (3, 1),
        Format::R8G8B8A8 => (4, 1),
        Format::R16 => (1, 2),
        Format::R16G16 => (2, 2),
        Format::R16G16B16 => (3, 2),
        Format::R16G16B16A16 => (4, 2),
        Format::R32G32B32FLOAT | Format::R32G32B32A32FLOAT => {
            return invalid("floating-point images are not supported");
        }
    };
    let pixels = image
        .pixels
        .chunks_exact(channels * bytes_per_channel)
        .flat_map(|pixel| {
            // The most significant byte of a 16-bit channel comes last on
            // little-endian machines, the only ones this engine targets.
            let channel = |i: usize| pixel[(i + 1) * bytes_per_channel - 1];
            match channels {
                1 => [channel(0), channel(0), channel(0), 255],
                2 => [channel(0), channel(0), channel(0), channel(1)],
                3 => [channel(0), channel(1), channel(2), 255],
                _ => [channel(0), channel(1), channel(2), channel(3)],
            }
        })
        .collect();
    Ok(TextureData {
        width: image.width,
        height: image.height,
        pixels,
        color_space,
        sampling,
    })
}

fn read_mesh(primitive: &gltf::Primitive, buffers: &[buffer::Data]) -> Result<MeshData> {
    // Meshes can have several sets of texture coordinates. Keep the main one.
    let uv_set = uv_sets(&primitive.material()).next().unwrap_or(0);

    let floats = [DataType::F32].as_slice();
    let normalized = [DataType::F32, DataType::U8, DataType::U16].as_slice();
    let integers = [DataType::U8, DataType::U16, DataType::U32].as_slice();
    check_type(
        primitive.get(&Semantic::Positions),
        Dimensions::Vec3,
        floats,
    )?;
    check_type(primitive.get(&Semantic::Normals), Dimensions::Vec3, floats)?;
    let uvs = primitive.get(&Semantic::TexCoords(uv_set));
    check_type(uvs, Dimensions::Vec2, normalized)?;
    check_type(primitive.indices(), Dimensions::Scalar, integers)?;

    let reader = primitive.reader(|buffer| buffers.get(buffer.index()).map(|data| &**data));
    let Some(positions) = reader.read_positions() else {
        return invalid("a mesh has no vertex positions");
    };
    let mut vertices: Vec<Vertex> = positions
        .map(|position| Vertex {
            position: position.into(),
            normal: Vec3::ZERO,
            uv: Vec2::ZERO,
        })
        .collect();
    if let Some(uvs) = reader.read_tex_coords(uv_set) {
        for (vertex, uv) in vertices.iter_mut().zip(uvs.into_f32()) {
            vertex.uv = uv.into();
        }
    }
    let indices: Vec<u32> = match reader.read_indices() {
        Some(indices) => indices.into_u32().collect(),
        None => (0..vertices.len() as u32).collect(),
    };
    if indices.iter().any(|&i| i as usize >= vertices.len()) {
        return invalid("a mesh refers to vertices that do not exist");
    }

    match reader.read_normals() {
        Some(normals) => {
            for (vertex, normal) in vertices.iter_mut().zip(normals) {
                vertex.normal = normal.into();
            }
            Ok(MeshData { vertices, indices })
        }
        None => Ok(flat_shaded(&vertices, &indices)),
    }
}

fn check_type(
    accessor: Option<Accessor>,
    dimensions: Dimensions,
    data_types: &[DataType],
) -> Result<()> {
    match accessor {
        Some(accessor)
            if accessor.dimensions() != dimensions
                || !data_types.contains(&accessor.data_type()) =>
        {
            invalid(format!(
                "accessor {} has an unexpected type",
                accessor.index()
            ))
        }
        _ => Ok(()),
    }
}

/// Gives every triangle its own vertices and the normal of its plane, as glTF
/// prescribes for meshes without normals.
fn flat_shaded(vertices: &[Vertex], indices: &[u32]) -> MeshData {
    let mut mesh = MeshData::default();
    for triangle in indices.chunks_exact(3) {
        let corners = [0, 1, 2].map(|i| vertices[triangle[i] as usize]);
        let [a, b, c] = corners.map(|vertex| vertex.position);
        let normal = (b - a).cross(c - a).normalize_or_zero();
        for vertex in corners {
            mesh.indices.push(mesh.vertices.len() as u32);
            mesh.vertices.push(Vertex { normal, ..vertex });
        }
    }
    mesh
}

#[cfg(test)]
mod tests;
