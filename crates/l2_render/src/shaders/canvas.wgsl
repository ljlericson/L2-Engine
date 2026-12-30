// Draws flat, colored and textured triangles in pixel coordinates.

// xy: size in pixels.
@group(0) @binding(0) var<uniform> screen: vec4f;
@group(1) @binding(0) var color_texture: texture_2d<f32>;
@group(1) @binding(1) var color_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    // Multiplied by alpha.
    @location(1) color: vec4f,
}

fn vertex(position: vec2f, uv: vec2f, color: vec4f) -> VertexOutput {
    var out: VertexOutput;
    out.position = vec4f(position / screen.xy * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
    out.uv = uv;
    out.color = color;
    return out;
}

// The GPU has already converted the texture's colors to linear.
fn linear_color(srgb: vec4f) -> vec4f {
    let low = srgb.rgb / 12.92;
    let high = pow((srgb.rgb + 0.055) / 1.055, vec3f(2.4));
    return vec4f(select(high, low, srgb.rgb <= vec3f(0.04045)), srgb.a);
}

// For ordinary images and plain shapes. Colors blend from one vertex to the next in
// linear light, which keeps smooth edges from looking dark.
@vertex
fn vs_straight(
    @location(0) position: vec2f,
    @location(1) uv: vec2f,
    @location(2) color: vec4f,
) -> VertexOutput {
    return vertex(position, uv, linear_color(color));
}

@fragment
fn fs_straight(in: VertexOutput) -> @location(0) vec4f {
    let sample = textureSample(color_texture, color_sampler, in.uv);
    return in.color * vec4f(sample.rgb * sample.a, sample.a);
}

// For textures whose colors are already multiplied by their alpha. Colors blend in
// sRGB, as egui expects.
@vertex
fn vs_premultiplied(
    @location(0) position: vec2f,
    @location(1) uv: vec2f,
    @location(2) color: vec4f,
) -> VertexOutput {
    return vertex(position, uv, color);
}

@fragment
fn fs_premultiplied(in: VertexOutput) -> @location(0) vec4f {
    return linear_color(in.color) * textureSample(color_texture, color_sampler, in.uv);
}
