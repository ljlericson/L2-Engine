// Draws the particles of a liquid as small ellipsoids: once for where the surface is, and
// once for how much liquid there is behind it.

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

@group(0) @binding(1) var depth_texture: texture_depth_multisampled_2d;
@group(0) @binding(2) var<uniform> settings: Settings;
@group(0) @binding(3) var<storage, read> particles: array<Particle>;

struct SplatOutput {
    @builtin(position) clip_position: vec4f,
    @location(0) ray: vec3f,
    // Relative to the camera. w: radius across the axis.
    @location(1) @interpolate(flat) center: vec4f,
    // w: how much shorter the ellipsoid is along the axis.
    @location(2) @interpolate(flat) axis: vec4f,
    @location(3) @interpolate(flat) liquid: u32,
    // How far behind other surfaces it is still visible, in meters.
    @location(4) @interpolate(flat) slack: f32,
}

@vertex
fn vs_splat(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) index: u32,
) -> SplatOutput {
    let particle = particles[index];
    let liquid = settings.liquids[particle.liquid];
    let center = particle.position - frame.camera_position.xyz;
    let left = 1.0 - smoothstep(0.75, 1.0, particle.age / liquid.times.x);

    var radius = 0.66 * settings.spacing * (0.8 + 0.4 * particle.seed) * sqrt(left);
    var axis = vec3f(0.0, 1.0, 0.0);
    var length_factor = 1.0;
    if particle.contact != 0 {
        // Flat on the surface.
        axis = particle.normal;
        length_factor = 0.4;
        radius *= 1.45;
    } else {
        let speed = length(particle.velocity);
        if speed > 0.1 {
            axis = particle.velocity / speed;
            let stretch = 1.0 + min(speed * 0.16, 1.6);
            radius /= sqrt(stretch);
            length_factor = stretch * sqrt(stretch);
        }
    }
    // Smaller than a pixel, it would flicker.
    let distance = dot(center, frame.camera_forward.xyz);
    let pixel = 2.0 * frame.camera_up.w * distance / f32(textureDimensions(depth_texture).y);
    radius = max(radius, 0.55 * pixel);

    var out: SplatOutput;
    let corner = vec2f(f32(vertex == 1 || vertex == 2 || vertex == 4), f32(vertex == 2 || vertex >= 4)) * 2.0 - 1.0;
    let size = radius * max(length_factor, 1.0) * 1.1;
    let right = frame.camera_right.xyz / frame.camera_right.w;
    let up = frame.camera_up.xyz / frame.camera_up.w;
    out.ray = center + (right * corner.x + up * corner.y) * size;
    out.clip_position = frame.view_projection * vec4f(out.ray + frame.camera_position.xyz, 1.0);
    out.center = vec4f(center, radius);
    out.axis = vec4f(axis, 1.0 / length_factor);
    out.liquid = particle.liquid;
    // Bodies are not exactly where their simpler shapes are.
    out.slack = select(0.004, 0.02, particle.contact != 0);
    return out;
}

// The distances along the view direction at which the ellipsoid begins and ends.
fn intersect(in: SplatOutput) -> vec2f {
    let ray = in.ray / dot(in.ray, frame.camera_forward.xyz);
    // Squeezes the ellipsoid into a sphere.
    let factor = in.axis.w - 1.0;
    let axis = in.axis.xyz;
    let direction = ray + axis * dot(ray, axis) * factor;
    let center = in.center.xyz + axis * dot(in.center.xyz, axis) * factor;
    let a = dot(direction, direction);
    let b = dot(direction, center) / a;
    // Precise even if the camera is far away.
    let closest = center - direction * b;
    let inside = in.center.w * in.center.w - dot(closest, closest);
    if inside <= 0.0 {
        return vec2f(0.0);
    }
    let half = sqrt(inside / a);
    return vec2f(b - half, b + half);
}

fn scene_distance(pixel: vec4f) -> f32 {
    let depth = textureLoad(depth_texture, vec2i(pixel.xy), 0);
    return frame.camera_forward.w / max(depth, 1e-7);
}

struct FrontOutput {
    @location(0) distance: vec4f,
    @builtin(frag_depth) depth: f32,
}

@fragment
fn fs_front(in: SplatOutput) -> FrontOutput {
    let range = intersect(in);
    if range.x <= frame.camera_forward.w || range.x > scene_distance(in.clip_position) + in.slack {
        discard;
    }
    return FrontOutput(vec4f(range.x), frame.camera_forward.w / range.x);
}

struct BodyOutput {
    // How much light is blocked. w: how many meters of liquid there are.
    @location(0) blocked: vec4f,
    // Its color times those meters.
    @location(1) color: vec4f,
}

@fragment
fn fs_body(in: SplatOutput) -> BodyOutput {
    let range = intersect(in);
    if range.x <= frame.camera_forward.w || range.x > scene_distance(in.clip_position) + in.slack {
        discard;
    }
    // Neighbors overlap.
    let thickness = 0.6 * (range.y - range.x) * length(in.ray) / dot(in.ray, frame.camera_forward.xyz);
    let liquid = settings.liquids[in.liquid];
    return BodyOutput(
        vec4f(liquid.density.rgb * thickness, thickness),
        vec4f(liquid.color.rgb * thickness, 0.0),
    );
}
