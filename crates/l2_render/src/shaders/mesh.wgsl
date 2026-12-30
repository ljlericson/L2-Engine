// Vertex processing and materials for everything that draws meshes.

struct Material {
    base_color: vec4f,
    // w: strength of the normal map.
    emissive: vec4f,
    metallic: f32,
    roughness: f32,
    occlusion_strength: f32,
    alpha_cutoff: f32,
    transmission: f32,
    refractive_index: f32,
    // What a surface reflects that is seen from the front, unless it is metal.
    reflectance: f32,
    // In the units of the mesh.
    thickness: f32,
    // 1 if alpha is how much of the surface is there.
    blend: f32,
    double_sided: f32,
}

// The camera, or a cascade of the shadow map.
@group(0) @binding(1) var<uniform> view_projection: mat4x4f;

@group(1) @binding(0) var<uniform> material: Material;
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

struct VertexInput {
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) uv: vec2f,
    // Per instance.
    @location(3) model_0: vec4f,
    @location(4) model_1: vec4f,
    @location(5) model_2: vec4f,
    @location(6) model_3: vec4f,
    @location(7) normal_0: vec3f,
    @location(8) normal_1: vec3f,
    @location(9) normal_2: vec3f,
}

struct VertexOutput {
    // Invariant because the depth prepass and the main pass must agree exactly.
    @invariant @builtin(position) clip_position: vec4f,
    @location(0) world_position: vec3f,
    @location(1) normal: vec3f,
    @location(2) uv: vec2f,
}

fn transform_vertex(in: VertexInput) -> VertexOutput {
    let model = mat4x4f(in.model_0, in.model_1, in.model_2, in.model_3);
    let normal_matrix = mat3x3f(in.normal_0, in.normal_1, in.normal_2);
    let world_position = model * vec4f(in.position, 1.0);

    var out: VertexOutput;
    out.clip_position = view_projection * world_position;
    out.world_position = world_position.xyz;
    out.normal = normal_matrix * in.normal;
    out.uv = in.uv;
    return out;
}

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    return transform_vertex(in);
}

fn base_color(uv: vec2f) -> vec4f {
    return material.base_color * textureSample(base_color_texture, base_color_sampler, uv);
}

// For passes that only write depth. Opaque materials need no fragment shader.
@fragment
fn fs_cutout(in: VertexOutput) {
    if base_color(in.uv).a < material.alpha_cutoff {
        discard;
    }
}

// How much light goes through a surface, for light that arrives with this cosine.
fn light_through(color: vec4f, cosine: f32) -> vec3f {
    let reflected = material.reflectance + (1.0 - material.reflectance) * pow(1.0 - cosine, 5.0);
    let through = color.rgb * material.transmission * (1.0 - material.metallic) * (1.0 - reflected);
    return mix(vec3f(1.0), through, select(1.0, color.a, material.blend > 0.0));
}

// For the shadows of lamps, which are either there or not.
@fragment
fn fs_dark(in: VertexOutput) {
    let color = base_color(in.uv);
    let through = dot(light_through(color, 1.0), vec3f(0.2126, 0.7152, 0.0722));
    if color.a < material.alpha_cutoff || through > 0.5 {
        discard;
    }
}
