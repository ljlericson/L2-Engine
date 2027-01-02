// How materials find their textures if the GPU can choose between many of them. Each one is
// described by a number: the lower bits are its place among the textures, and the others
// among the samplers. Mirrors `SAMPLER_SHIFT` in `materials.rs`.

@group(1) @binding(1) var textures: binding_array<texture_2d<f32>>;
@group(1) @binding(2) var samplers: binding_array<sampler>;

fn sample_texture(texture: u32, uv: vec2f) -> vec4f {
    return textureSample(textures[texture & 0xffff], samplers[texture >> 16], uv);
}

fn sample_base_color(uv: vec2f) -> vec4f {
    return sample_texture(material.base_color_texture, uv);
}

fn sample_metallic_roughness(uv: vec2f) -> vec4f {
    return sample_texture(material.metallic_roughness_texture, uv);
}

fn sample_normal(uv: vec2f) -> vec4f {
    return sample_texture(material.normal_texture, uv);
}

fn sample_occlusion(uv: vec2f) -> vec4f {
    return sample_texture(material.occlusion_texture, uv);
}

fn sample_emissive(uv: vec2f) -> vec4f {
    return sample_texture(material.emissive_texture, uv);
}
