// What liquids leave on surfaces.

struct Settings {
    gravity: vec4f,
    spacing: f32,
    reach: f32,
    rest_density: f32,
    time: f32,
    capacity: u32,
    spawned: u32,
    max_stains: u32,
    pad: u32,
    liquids: array<Liquid, 16>,
}

@group(0) @binding(2) var<uniform> settings: Settings;
@group(0) @binding(3) var<storage, read> solids: Solids;
@group(0) @binding(4) var<storage, read> stains: array<Stain>;

struct StainOutput {
    @builtin(position) clip_position: vec4f,
    @location(0) @interpolate(flat) center: vec3f,
    @location(1) @interpolate(flat) normal: vec3f,
    // With the factor by which it is elongated as its length.
    @location(2) @interpolate(flat) along: vec3f,
    // x: radius, y: seed, z: how much is left, w: how dry it is.
    @location(3) @interpolate(flat) shape: vec4f,
    @location(4) @interpolate(flat) liquid: u32,
}

@vertex
fn vs_stain(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) index: u32,
) -> StainOutput {
    var out: StainOutput;
    let stain = stains[index];
    let solid = solids.all[stain.solid & 0xffff];
    let liquid = settings.liquids[stain.liquid];
    let age = settings.time - stain.time;
    let left = 1.0 - smoothstep(0.6, 1.0, age / liquid.times.y);
    if solid.kind == NOTHING || (solid.generation & 0xffff) != (stain.solid >> 16) || left <= 0.0 {
        // What it was on is gone.
        out.clip_position = vec4f(0.0, 0.0, 2.0, 1.0);
        return out;
    }
    out.center = rotate(solid.rotation, stain.position) + solid.position;
    out.normal = rotate(solid.rotation, stain.normal);
    out.along = rotate(solid.rotation, stain.along);
    // It takes a moment to soak in.
    let radius = stain.radius * (0.75 + 0.25 * saturate(age * 2.0));
    out.shape = vec4f(radius, stain.seed, left, smoothstep(8.0, 70.0, age));
    out.liquid = stain.liquid;
    let corner = vec2f(f32(vertex == 1 || vertex == 2 || vertex == 4), f32(vertex == 2 || vertex >= 4)) * 2.0 - 1.0;
    let size = 1.35 * radius * max(length(out.along), 1.0) + 0.02;
    let right = frame.camera_right.xyz / frame.camera_right.w;
    let up = frame.camera_up.xyz / frame.camera_up.w;
    let position = out.center + (right * corner.x + up * corner.y) * size;
    out.clip_position = frame.view_projection * vec4f(position, 1.0);
    return out;
}

@fragment
fn fs_stain(in: StainOutput) -> Detail {
    let offset = surface_at(in.clip_position) - in.center;
    let height = dot(offset, in.normal);
    let stretch = length(in.along);
    let along = in.along / stretch;
    let u = dot(offset, along) / stretch;
    // Long ones become thin toward the end, like a tear.
    let taper = 1.0 + 0.55 * saturate((stretch - 1.7) / 1.5) * clamp(u / in.shape.x, -1.0, 1.0);
    let v = dot(offset, cross(in.normal, along)) * taper;
    let radius = in.shape.x;
    let seed = in.shape.y * 40.0;
    // An irregular outline.
    let angle = atan2(v, u);
    let wobble = 0.16 * sin(angle * 3.0 + seed) + 0.10 * sin(angle * 7.0 + seed * 1.7)
        + 0.06 * sin(angle * 13.0 + seed * 2.3);
    let r = length(vec2f(u, v)) / radius * (1.0 + wobble);
    // The surface can be a little away from the shape that the liquid has touched.
    let reach = 0.035 + radius;
    if r > 1.0 || abs(height) > reach {
        discard;
    }
    let liquid = settings.liquids[in.liquid];
    let dry = in.shape.w;
    let edge = smoothstep(1.0, 0.75, r) * smoothstep(1.0, 0.7, abs(height) / reach);
    // While it dries, it becomes darker, most of all at the edge.
    let shade = 1.0 - dry * (0.35 + 0.25 * smoothstep(0.5, 0.9, r));
    let roughness = mix(0.14, liquid.times.z, dry);
    return detail(liquid.stain.rgb * shade, liquid.stain.a, roughness, edge * in.shape.z);
}
