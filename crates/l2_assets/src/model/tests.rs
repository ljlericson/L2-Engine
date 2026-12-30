use super::*;

/// The JSON of a model with one textured triangle, drawn by two nodes, the
/// second of which is a child of the first.
const TRIANGLE: &str = r#"{
    "asset": {"version": "2.0"},
    "extensionsUsed": ["KHR_materials_emissive_strength"],
    "scene": 0,
    "scenes": [{"nodes": [0]}],
    "nodes": [
        {"mesh": 0, "translation": [1, 0, 0], "scale": [2, 2, 2], "children": [1]},
        {"mesh": 0, "translation": [0, 3, 0]}
    ],
    "meshes": [{"primitives": [{
        "attributes": {"POSITION": 0, "TEXCOORD_0": 1},
        "indices": 2,
        "material": 0
    }]}],
    "materials": [{
        "pbrMetallicRoughness": {
            "baseColorFactor": [1, 0.5, 0.25, 1],
            "baseColorTexture": {"index": 0},
            "metallicRoughnessTexture": {"index": 0},
            "metallicFactor": 0.5
        },
        "normalTexture": {"index": 0, "scale": 2},
        "occlusionTexture": {"index": 0, "strength": 0.25},
        "emissiveFactor": [0, 1, 0.5],
        "extensions": {"KHR_materials_emissive_strength": {"emissiveStrength": 4}},
        "alphaMode": "MASK",
        "alphaCutoff": 0.75,
        "doubleSided": true
    }],
    "textures": [{"source": 0, "sampler": 0}],
    "samplers": [{"magFilter": 9728, "wrapS": 33071}],
    "images": [{"bufferView": 3, "mimeType": "image/png"}],
    "accessors": [
        {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
         "min": [0, 0, 0], "max": [1, 1, 0]},
        {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC2"},
        {"bufferView": 2, "componentType": 5123, "count": 3, "type": "SCALAR"}
    ],
    "bufferViews": [
        {"buffer": 0, "byteOffset": 0, "byteLength": 36},
        {"buffer": 0, "byteOffset": 36, "byteLength": 24},
        {"buffer": 0, "byteOffset": 60, "byteLength": 6},
        {"buffer": 0, "byteOffset": 68, "byteLength": PNG_LENGTH}
    ],
    "buffers": [{"byteLength": BUFFER_LENGTH}]
}"#;

/// The binary data of [`TRIANGLE`].
fn triangle_buffer() -> Vec<u8> {
    let positions = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0_f32]];
    let uvs = [[0.0, 1.0], [1.0, 1.0], [0.0, 0.0_f32]];
    let mut buffer: Vec<u8> = positions
        .iter()
        .flatten()
        .chain(uvs.iter().flatten())
        .flat_map(|value| value.to_le_bytes())
        .collect();
    buffer.extend([0, 1, 2, 0_u16].iter().flat_map(|i| i.to_le_bytes()));
    buffer.extend(png());
    buffer
}

#[test]
fn other_files_of_a_model_are_listed() {
    let json = r#"{
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": 1, "uri": "my%20data.bin"},
                    {"byteLength": 1, "uri": "data:application/octet-stream;base64,AA=="}],
        "images": [{"uri": "textures/wood.png"}, {"uri": "100%.png"}]
    }"#;
    let gltf = Gltf::from_slice(json.as_bytes()).unwrap();
    let files = external_files(&gltf, Path::new("models"));
    let expected = [
        "models/my data.bin",
        "models/textures/wood.png",
        "models/100%.png",
    ];
    assert_eq!(files, expected.map(PathBuf::from));
}

/// A PNG without an alpha channel, one red and one blue pixel.
fn png() -> Vec<u8> {
    let image = image::RgbImage::from_raw(2, 1, vec![255, 0, 0, 0, 0, 255]).unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    png.into_inner()
}

/// Packs a `.glb` file.
fn glb(json: &str) -> Vec<u8> {
    let mut buffer = triangle_buffer();
    let json = json
        .replace("PNG_LENGTH", &png().len().to_string())
        .replace("BUFFER_LENGTH", &buffer.len().to_string());
    let mut json = json.into_bytes();
    json.resize(json.len().next_multiple_of(4), b' ');
    buffer.resize(buffer.len().next_multiple_of(4), 0);

    let mut glb = b"glTF".to_vec();
    glb.extend(2_u32.to_le_bytes());
    glb.extend((28 + json.len() as u32 + buffer.len() as u32).to_le_bytes());
    for (kind, data) in [(b"JSON", json), (b"BIN\0", buffer)] {
        glb.extend((data.len() as u32).to_le_bytes());
        glb.extend(kind);
        glb.extend(data);
    }
    glb
}

fn load(json: &str) -> Result<ModelData> {
    read_model(Gltf::from_slice(&glb(json))?, None)
}

/// Loads [`TRIANGLE`] with a part replaced.
fn load_modified(from: &str, to: &str) -> Result<ModelData> {
    assert_eq!(TRIANGLE.matches(from).count(), 1, "{from}");
    load(&TRIANGLE.replace(from, to))
}

#[test]
fn reads_geometry_and_nested_transforms() {
    let model = load(TRIANGLE).unwrap();
    assert_eq!(model.meshes.len(), 1);
    assert_eq!(model.meshes[0].indices, [0, 1, 2]);
    assert_eq!(model.meshes[0].vertices[1].position, Vec3::X);
    assert_eq!(model.meshes[0].vertices[1].uv, Vec2::ONE);

    let origins: Vec<_> = model
        .parts
        .iter()
        .map(|part| (part.mesh, part.transform.transform_point3(Vec3::ZERO)))
        .collect();
    // The child's offset is scaled by its parent.
    assert_eq!(
        origins,
        [(0, Vec3::new(1.0, 0.0, 0.0)), (0, Vec3::new(1.0, 6.0, 0.0))]
    );
    let bounds = model.bounds().unwrap();
    assert_eq!(bounds.min, Vec3::new(1.0, 0.0, 0.0));
    assert_eq!(bounds.max, Vec3::new(3.0, 8.0, 0.0));
}

#[test]
fn reads_materials_and_embedded_images() {
    let model = load(TRIANGLE).unwrap();
    let material = &model.materials[model.parts[0].material];
    assert_eq!(material.base_color, Vec4::new(1.0, 0.5, 0.25, 1.0));
    assert_eq!(material.alpha_cutoff, Some(0.75));
    assert!(material.double_sided);
    assert_eq!((material.metallic, material.roughness), (0.5, 1.0));
    assert_eq!(material.emissive, Vec3::new(0.0, 4.0, 2.0));
    assert_eq!(material.normal_strength, 2.0);
    assert_eq!(material.occlusion_strength, 0.25);

    // The image is loaded once for colors and once for other data.
    assert_eq!(model.textures.len(), 2);
    let data = material.normal_texture.unwrap();
    assert_eq!(material.metallic_roughness_texture, Some(data));
    assert_eq!(material.occlusion_texture, Some(data));
    assert_eq!(model.textures[data].color_space, ColorSpace::Linear);

    let texture = &model.textures[material.base_color_texture.unwrap()];
    assert_eq!(texture.color_space, ColorSpace::Srgb);
    assert_eq!((texture.width, texture.height), (2, 1));
    assert_eq!(texture.pixels, [255, 0, 0, 255, 0, 0, 255, 255]);
    assert_eq!(
        texture.sampling,
        Sampling {
            wrap_u: Wrap::ClampToEdge,
            wrap_v: Wrap::Repeat,
            pixelated: true,
            mipmaps: true,
        }
    );
}

#[test]
fn meshes_without_a_material_get_the_default() {
    let model =
        load_modified("\"indices\": 2,\n        \"material\": 0", "\"indices\": 2").unwrap();
    assert_eq!(
        model.materials[model.parts[0].material],
        Material::default()
    );
}

#[test]
fn missing_normals_are_computed_from_the_triangles() {
    let model = load(TRIANGLE).unwrap();
    assert!(model.meshes[0].vertices.iter().all(|v| v.normal == Vec3::Z));
}

#[test]
fn sixteen_bit_and_gray_images_become_rgba() {
    let convert = |format, pixels: &[u8]| {
        let image = gltf::image::Data {
            pixels: pixels.to_vec(),
            format,
            width: 1,
            height: 1,
        };
        read_image(image, ColorSpace::Srgb, Sampling::default())
            .unwrap()
            .pixels
    };
    use gltf::image::Format;
    assert_eq!(convert(Format::R8, &[7]), [7, 7, 7, 255]);
    assert_eq!(convert(Format::R8G8, &[7, 9]), [7, 7, 7, 9]);
    let wide: Vec<u8> = [0x1234_u16, 0x5678, 0x9abc]
        .iter()
        .flat_map(|c| c.to_ne_bytes())
        .collect();
    assert_eq!(convert(Format::R16G16B16, &wide), [0x12, 0x56, 0x9a, 255]);
}

#[test]
fn malformed_files_give_errors_instead_of_panics() {
    let cases = [
        // Data beyond the end of its view or buffer.
        (
            "\"count\": 3, \"type\": \"VEC2\"",
            "\"count\": 4, \"type\": \"VEC2\"",
        ),
        ("\"byteOffset\": 36", "\"byteOffset\": 99999"),
        (
            "\"byteOffset\": 0, \"byteLength\": 36",
            "\"byteOffset\": 0, \"byteLength\": 9",
        ),
        // An index accessor that reads other bytes, giving missing vertices.
        (
            "\"bufferView\": 2, \"componentType\": 5123",
            "\"bufferView\": 0, \"byteOffset\": 12, \"componentType\": 5123",
        ),
        // Wrong types.
        (
            "\"count\": 3, \"type\": \"SCALAR\"",
            "\"count\": 1, \"type\": \"VEC3\"",
        ),
        ("\"POSITION\": 0", "\"POSITION\": 1"),
        // A node that is its own descendant.
        ("\"translation\": [0, 3, 0]", "\"children\": [0]"),
        // Not an image.
        ("{\"bufferView\": 3,", "{\"bufferView\": 0,"),
        // Nothing to show.
        ("\"scene\": 0,\n    \"scenes\": [{\"nodes\": [0]}],", ""),
    ];
    for (from, to) in cases {
        assert!(load_modified(from, to).is_err(), "accepted {to}");
    }
}
