// Shared by all shaders that work on a frame. Mirrors `FrameRaw` in `frame.rs`.
struct Frame {
    view_projection: mat4x4f,
    previous_view_projection: mat4x4f,
    // Screen-space axes in world space, scaled so that
    // `forward + x * right + y * up` passes through the point (x, y) in NDC.
    // The w components are: tan(fov_x / 2), tan(fov_y / 2), near plane.
    camera_right: vec4f,
    camera_up: vec4f,
    camera_forward: vec4f,
    // w: frame number.
    camera_position: vec4f,
    // w: tangent of the sun's angular radius.
    to_sun: vec4f,
    // Light arriving at the ground. w: 1 if the sun lights the scene.
    sun_color: vec4f,
    // The axes of the shadow maps in world space.
    sun_right: vec4f,
    sun_up: vec4f,
    // World to shadow map, from the nearest cascade to the farthest.
    cascade_matrices: array<mat4x4f, 4>,
    // x: width, y: depth range, z: texel size, all in meters. w: 1 if some of the light
    // goes through glass.
    cascade_info: array<vec4f, 4>,
    // The map of the clouds' shadows, in kilometers. xy: center, z: width or 0 if
    // there is none, w: height of the bottom of the clouds.
    cloud_shadow: vec4f,
    // xy: how far the sun's rays move sideways per distance upwards.
    cloud_slope: vec4f,
    // x: exposure, y: bloom, z: tone mapping mode, w: 1 if the scene has fewer pixels than
    // the screen.
    post: vec4f,
    // xy: the size of the scene in pixels, z: how often shadow maps are looked at, w: 1 if
    // edges next to bright lights are smooth.
    screen: vec4f,
}

@group(0) @binding(0) var<uniform> frame: Frame;

const PI = 3.14159265;

struct FullscreenOutput {
    // Depth 0 is infinitely far away.
    @invariant @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}

// One triangle that covers the screen.
@vertex
fn fullscreen(@builtin(vertex_index) index: u32) -> FullscreenOutput {
    let uv = vec2f(f32((index << 1) & 2), f32(index & 2));
    var out: FullscreenOutput;
    out.position = vec4f(uv * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
    out.uv = uv;
    return out;
}

fn uv_to_ndc(uv: vec2f) -> vec2f {
    return uv * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0);
}

fn view_direction(uv: vec2f) -> vec3f {
    let ndc = uv_to_ndc(uv);
    return normalize(
        frame.camera_forward.xyz + ndc.x * frame.camera_right.xyz + ndc.y * frame.camera_up.xyz
    );
}

// Interleaved gradient noise (Jimenez 2014): looks random, but neighboring
// pixels cover the range from 0 to 1 evenly.
fn pixel_noise(pixel: vec2f) -> f32 {
    return fract(52.9829189 * fract(dot(pixel, vec2f(0.06711056, 0.00583715))));
}

// Points spread evenly over the unit disk.
fn disk_sample(index: u32, count: u32, rotation: f32) -> vec2f {
    let radius = sqrt((f32(index) + 0.5) / f32(count));
    let angle = f32(index) * 2.39996323 + rotation * 2.0 * PI;
    return radius * vec2f(cos(angle), sin(angle));
}

// The same points one after the other are faster. The first direction is
// `first_direction(rotation)`, and each further one is `next_direction` of the one before.
fn first_direction(rotation: f32) -> vec2f {
    return vec2f(cos(rotation * 2.0 * PI), sin(rotation * 2.0 * PI));
}

fn next_direction(direction: vec2f) -> vec2f {
    return vec2f(
        dot(direction, vec2f(-0.73736888, -0.67549029)),
        dot(direction, vec2f(0.67549029, -0.73736888)),
    );
}

fn disk_radius(index: u32, count: u32) -> f32 {
    return sqrt((f32(index) + 0.5) / f32(count));
}
