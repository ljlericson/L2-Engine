// How materials find their textures if each of them has to bind its own.

@group(1) @binding(1) var base_color_texture: texture_2d<f32>;
@group(1) @binding(2) var base_color_sampler: sampler;
@group(1) @binding(3) var metallic_roughness_texture: texture_2d<f32>;
@group(1) @binding(4) var metallic_roughness_sampler: sampler;
@group(1) @binding(5) var normal_texture: texture_2d<f32>;
@group(1) @binding(6) var normal_sampler: sampler;
@group(1) @binding(7) var occlusion_texture: texture_2d<f32>;
@group(1) @binding(8) var occlusion_sampler: sampler;
@group(1) @binding(9) var emissive_texture: texture_2d<f32>;
@group(1) @binding(10) var emissive_sampler: sampler;

fn sample_base_color(uv: vec2f) -> vec4f {
    return textureSample(base_color_texture, base_color_sampler, uv);
}

fn sample_metallic_roughness(uv: vec2f) -> vec4f {
    return textureSample(metallic_roughness_texture, metallic_roughness_sampler, uv);
}

fn sample_normal(uv: vec2f) -> vec4f {
    return textureSample(normal_texture, normal_sampler, uv);
}

fn sample_occlusion(uv: vec2f) -> vec4f {
    return textureSample(occlusion_texture, occlusion_sampler, uv);
}

fn sample_emissive(uv: vec2f) -> vec4f {
    return textureSample(emissive_texture, emissive_sampler, uv);
}
