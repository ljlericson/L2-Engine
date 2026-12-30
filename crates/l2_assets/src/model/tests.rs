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
fn glb(json: &str, mut buffer: Vec<u8>) -> Vec<u8> {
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
    read_model(Gltf::from_slice(&glb(json, triangle_buffer()))?, None)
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
fn reads_transparent_materials() {
    let model = load_modified("\"MASK\"", "\"BLEND\"").unwrap();
    let material = &model.materials[model.parts[0].material];
    assert!(material.blend);
    assert_eq!((material.alpha_cutoff, material.transmission), (None, 0.0));

    let glass = r#""KHR_materials_transmission": {"transmissionFactor": 0.9},
        "KHR_materials_ior": {"ior": 1.33},
        "KHR_materials_volume": {
            "thicknessFactor": 0.2, "attenuationDistance": 0.1, "attenuationColor": [1, 0.5, 0]
        },
        "KHR_materials_emissive_strength""#;
    let extension = "\"extensions\": {\"KHR_materials_emissive_strength\"";
    let model = load_modified(extension, &format!("\"extensions\": {{{glass}")).unwrap();
    let material = &model.materials[model.parts[0].material];
    assert!(!material.blend);
    assert_eq!((material.transmission, material.thickness), (0.9, 0.2));
    assert_eq!(material.refractive_index, 1.33);
    // Twice the distance after which half of the green light is left.
    let expected = Vec4::new(1.0, 0.125, 0.0, 1.0);
    assert!(material.base_color.abs_diff_eq(expected, 1e-6));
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

/// A triangle whose tip follows the second of two bones. The bones come before their
/// parents in the file.
const FLAG: &str = r#"{
    "asset": {"version": "2.0"},
    "scenes": [{"nodes": [3, 2]}],
    "nodes": [
        {"name": "top", "translation": [0, 1, 0]},
        {"name": "bottom", "children": [0]},
        {"name": "root", "translation": [5, 0, 0], "children": [1]},
        {"name": "flag", "mesh": 0, "skin": 0, "translation": [0, 0, 99]}
    ],
    "meshes": [{"primitives": [{
        "attributes": {"POSITION": 0, "JOINTS_0": 1, "WEIGHTS_0": 2}
    }]}],
    "skins": [{"joints": [1, 0], "inverseBindMatrices": 3}],
    "animations": [
        {"name": "wave",
         "channels": [
            {"sampler": 0, "target": {"node": 0, "path": "rotation"}},
            {"sampler": 1, "target": {"node": 1, "path": "translation"}}],
         "samplers": [
            {"input": 4, "output": 5},
            {"input": 4, "output": 6, "interpolation": "STEP"}]},
        {"channels": [], "samplers": []}
    ],
    "accessors": [
        {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
         "min": [0, 0, 0], "max": [1, 2, 0]},
        {"bufferView": 1, "componentType": 5121, "count": 3, "type": "VEC4"},
        {"bufferView": 2, "componentType": 5121, "normalized": true, "count": 3, "type": "VEC4"},
        {"bufferView": 3, "componentType": 5126, "count": 2, "type": "MAT4"},
        {"bufferView": 4, "componentType": 5126, "count": 2, "type": "SCALAR",
         "min": [0], "max": [2]},
        {"bufferView": 5, "componentType": 5122, "normalized": true, "count": 2, "type": "VEC4"},
        {"bufferView": 6, "componentType": 5126, "count": 2, "type": "VEC3"}
    ],
    "bufferViews": [
        {"buffer": 0, "byteOffset": 0, "byteLength": 36},
        {"buffer": 0, "byteOffset": 36, "byteLength": 12},
        {"buffer": 0, "byteOffset": 48, "byteLength": 12},
        {"buffer": 0, "byteOffset": 60, "byteLength": 128},
        {"buffer": 0, "byteOffset": 188, "byteLength": 8},
        {"buffer": 0, "byteOffset": 196, "byteLength": 16},
        {"buffer": 0, "byteOffset": 212, "byteLength": 24}
    ],
    "buffers": [{"byteLength": BUFFER_LENGTH}]
}"#;

fn load_flag(from: &str, to: &str) -> Result<ModelData> {
    assert!(FLAG.contains(from), "{from}");
    let floats = |values: &[f32]| -> Vec<u8> {
        let bytes = values.iter().flat_map(|value| value.to_le_bytes());
        bytes.collect()
    };
    let mut buffer = floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 2.0, 0.0]);
    buffer.extend([0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0]);
    // The second vertex does not have any weights, and those of the third do not add up
    // to 1.
    buffer.extend([255, 0, 0, 0, 0, 0, 0, 0, 51, 0, 0, 0]);
    // The mesh was made around the origin, but the bones are somewhere else.
    for bone in [Vec3::ZERO, Vec3::Y] {
        buffer.extend(floats(&Mat4::from_translation(-bone).to_cols_array()));
    }
    buffer.extend(floats(&[0.0, 2.0]));
    // From nothing to half a turn around Z.
    for value in [0, 0, 0, i16::MAX, 0, 0, i16::MAX, 0] {
        buffer.extend(value.to_le_bytes());
    }
    buffer.extend(floats(&[0.0, 0.0, 0.0, 0.0, 0.0, 7.0]));
    let glb = glb(&FLAG.replace(from, to), buffer);
    read_model(Gltf::from_slice(&glb)?, None)
}

#[test]
fn reads_bones_and_how_the_surface_follows_them() {
    let mut model = load_flag("", "").unwrap();
    let bones = model.rig.skeleton.bones();
    let names: Vec<_> = bones.iter().map(|bone| &*bone.name).collect();
    assert_eq!(names, ["root", "flag", "bottom", "top"]);
    let parents: Vec<_> = bones.iter().map(|bone| bone.parent).collect();
    assert_eq!(parents, [None, None, Some(0), Some(2)]);
    assert_eq!(model.rig.skins[0].bones, [2, 3]);

    let part = model.parts[0];
    assert_eq!((part.bone, part.skin), (1, Some(0)));
    let skin = &model.meshes[part.mesh].skin;
    assert_eq!(skin.len(), 3);
    assert!(skin.iter().all(|v| v.weights == [1.0, 0.0, 0.0, 0.0]));
    assert_eq!(skin[2].bones, [1, 0, 0, 0]);

    // The place of the mesh itself does not matter, only that of its bones.
    let expected = [5.0, 6.0, 5.0].map(|x| x * 2.0);
    model.transform(Mat4::from_scale(Vec3::splat(2.0)));
    let positions = model.positions(&part);
    assert_eq!([0, 1, 2].map(|i| positions[i].x), expected);
    assert_eq!(model.bounds().unwrap().max, Vec3::new(12.0, 4.0, 0.0));
}

#[test]
fn reads_animations() {
    let model = load_flag("", "").unwrap();
    let names: Vec<_> = model.rig.clips.iter().map(|clip| clip.name()).collect();
    assert_eq!(names, ["wave", "1"]);
    let clip = model.rig.clip("wave").unwrap();
    assert_eq!(clip.duration(), 2.0);

    let top = model.rig.skeleton.find("top").unwrap();
    let mut pose = model.rig.skeleton.rest_pose();
    clip.sample(1.0, &mut pose);
    let quarter = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
    assert!(pose.0[top].rotation.abs_diff_eq(quarter, 1e-4));
    let bones = model.rig.place(&pose);
    let tip = model.rig.skins[0].matrices(&bones)[1].transform_point3(Vec3::Y * 2.0);
    assert!(tip.abs_diff_eq(Vec3::new(4.0, 1.0, 0.0), 1e-3), "{tip}");
    clip.sample(2.0, &mut pose);
    let bottom = model.rig.skeleton.find("bottom").unwrap();
    assert_eq!(pose.0[bottom].translation, Vec3::Z * 7.0);
}

#[test]
fn malformed_animations_give_errors_instead_of_panics() {
    let cases = [
        // Two parents.
        (
            "\"name\": \"flag\",",
            "\"name\": \"flag\", \"children\": [0],",
        ),
        // Vertices follow a bone that is not there.
        ("\"joints\": [1, 0]", "\"joints\": [1]"),
        ("\"joints\": [1, 0]", "\"joints\": [1, 0, 2]"),
        // The matrices and keys of something else.
        ("\"inverseBindMatrices\": 3", "\"inverseBindMatrices\": 0"),
        ("\"input\": 4, \"output\": 5", "\"input\": 1, \"output\": 5"),
        ("\"input\": 4, \"output\": 5", "\"input\": 4, \"output\": 6"),
        ("\"input\": 4, \"output\": 6", "\"input\": 4, \"output\": 0"),
        // Three values per key are missing.
        ("STEP", "CUBICSPLINE"),
        ("\"WEIGHTS_0\": 2", "\"WEIGHTS_0\": 0"),
        ("\"JOINTS_0\": 1", "\"JOINTS_0\": 5"),
    ];
    for (from, to) in cases {
        assert!(load_flag(from, to).is_err(), "accepted {to}");
    }
}
