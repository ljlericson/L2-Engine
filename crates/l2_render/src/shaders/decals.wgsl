// Pictures that are projected onto surfaces.

@group(1) @binding(0) var decal_texture: texture_2d<f32>;
@group(1) @binding(1) var decal_sampler: sampler;

struct DecalOutput {
    @builtin(position) clip_position: vec4f,
    @location(0) @interpolate(flat) index: u32,
    @location(1) @interpolate(flat) color: vec4f,
    @location(2) @interpolate(flat) roughness: f32,
    // From the world to a cube from -0.5 to 0.5, in rows.
    @location(3) @interpolate(flat) row_0: vec4f,
    @location(4) @interpolate(flat) row_1: vec4f,
    @location(5) @interpolate(flat) row_2: vec4f,
    @location(6) @interpolate(flat) up: vec3f,
}

@vertex
fn vs_decal(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) index: u32,
    @location(0) model_0: vec4f,
    @location(1) model_1: vec4f,
    @location(2) model_2: vec4f,
    @location(3) row_0: vec4f,
    @location(4) row_1: vec4f,
    @location(5) row_2: vec4f,
    @location(6) color: vec4f,
    @location(7) roughness: vec4f,
) -> DecalOutput {
    // The 12 triangles of a cube, whose front is inside.
    const CORNERS = array<u32, 36>(
        0, 1, 3, 0, 3, 2, 4, 6, 7, 4, 7, 5, 0, 4, 5, 0, 5, 1,
        2, 3, 7, 2, 7, 6, 0, 2, 6, 0, 6, 4, 1, 5, 7, 1, 7, 3,
    );
    let bits = CORNERS[vertex];
    let corner = vec4f(f32(bits & 1), f32((bits >> 1) & 1), f32(bits >> 2), 1.0) - vec4f(0.5, 0.5, 0.5, 0.0);
    let position = vec3f(dot(model_0, corner), dot(model_1, corner), dot(model_2, corner));
    var out: DecalOutput;
    out.clip_position = frame.view_projection * vec4f(position, 1.0);
    out.index = index;
    out.color = color;
    out.roughness = roughness.x;
    out.row_0 = row_0;
    out.row_1 = row_1;
    out.row_2 = row_2;
    out.up = normalize(vec3f(model_0.y, model_1.y, model_2.y));
    return out;
}

@fragment
fn fs_decal(in: DecalOutput) -> Detail {
    let surface = surface_at(in.clip_position);
    let position = vec4f(surface, 1.0);
    let local = vec3f(dot(in.row_0, position), dot(in.row_1, position), dot(in.row_2, position));
    let uv = local.xz + 0.5;
    // Neighboring pixels can show something else, far away, so this does not rely on them.
    let distance = dot(surface - frame.camera_position.xyz, frame.camera_forward.xyz);
    let pixel = 2.0 * frame.camera_up.w * distance / f32(textureDimensions(depth_texture).y);
    let scale = max(length(in.row_0.xyz), length(in.row_2.xyz));
    let texels = pixel * scale * f32(textureDimensions(decal_texture).x);
    let color = textureSampleLevel(decal_texture, decal_sampler, uv, log2(max(texels, 1.0))) * in.color;
    let normal = cross(dpdy(surface), dpdx(surface));
    let facing = dot(normal, in.up) / max(length(normal), 1e-20);
    if any(abs(local) > vec3f(0.5)) || abs(facing) < 0.35 {
        discard;
    }
    return detail(color.rgb, 1.0, in.roughness, color.a);
}
