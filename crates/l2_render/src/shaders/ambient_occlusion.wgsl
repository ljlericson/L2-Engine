// Estimates how much of the sky each pixel sees past nearby surfaces, using
// only the depth buffer (ground-truth ambient occlusion, Jimenez 2016).
//
// This works on every second pixel in both directions. Since the result changes slowly
// within a surface, the pixels between can be filled in afterwards.

@group(0) @binding(1) var full_depth: texture_depth_multisampled_2d;
// Of every second pixel.
@group(0) @binding(2) var depth_texture: texture_2d<f32>;
// x: visible part of the sky, y: depth.
@group(0) @binding(3) var occlusion_texture: texture_2d<f32>;

// Meters around a point that can occlude it.
const RADIUS = 1.5;

@fragment
fn fs_depth(in: FullscreenOutput) -> @location(0) vec4f {
    return vec4f(textureLoad(full_depth, vec2i(in.position.xy) * 2, 0));
}

fn load_depth(pixel: vec2i) -> f32 {
    let size = vec2i(textureDimensions(depth_texture));
    return textureLoad(depth_texture, clamp(pixel, vec2i(0), size - 1), 0).r;
}

// The position relative to the camera, with +X right, +Y up and -Z forward.
fn view_position(pixel: vec2i) -> vec3f {
    let ndc = uv_to_ndc((vec2f(pixel) * 2.0 + 0.5) / frame.screen.xy);
    // The sky has depth 0, which becomes very far away.
    let distance = frame.camera_forward.w / max(load_depth(pixel), 1e-7);
    return vec3f(ndc * vec2f(frame.camera_right.w, frame.camera_up.w), -1.0) * distance;
}

fn closer(a: vec3f, b: vec3f) -> vec3f {
    return select(b, a, abs(a.z) < abs(b.z));
}

@fragment
fn fs_occlusion(in: FullscreenOutput) -> @location(0) vec4f {
    let pixel = vec2i(in.position.xy);
    let depth = load_depth(pixel);
    let open = vec4f(1.0, depth, 0.0, 0.0);
    if depth == 0.0 {
        return open;
    }
    let center = view_position(pixel);
    let radius = min(RADIUS / (2.0 * frame.camera_up.w * -center.z), 0.25) * frame.screen.y / 2.0;
    if radius < 1.0 {
        return open;
    }
    // Take each difference from the side that belongs to the same surface.
    let dx = closer(
        view_position(pixel + vec2i(1, 0)) - center,
        center - view_position(pixel - vec2i(1, 0)),
    );
    let dy = closer(
        view_position(pixel - vec2i(0, 1)) - center,
        center - view_position(pixel + vec2i(0, 1)),
    );
    let normal = normalize(cross(dx, dy));
    let view = normalize(-center);

    // This pattern repeats every 4x4 pixels, which the blur averages out.
    let rotation_noise = f32((((pixel.x + pixel.y) & 3) << 2) + (pixel.x & 3)) / 16.0;
    let step_noise = f32((pixel.y - pixel.x) & 3) / 4.0;

    const SLICES = 3;
    const STEPS = 5;
    var visibility = 0.0;
    for (var slice = 0; slice < SLICES; slice++) {
        let angle = (f32(slice) + rotation_noise) * PI / f32(SLICES);
        let direction = vec3f(cos(angle), sin(angle), 0.0);
        let tangent = direction - dot(direction, view) * view;
        let axis = normalize(cross(direction, view));
        let projected = normal - axis * dot(normal, axis);
        let projected_length = max(length(projected), 1e-4);
        let cos_n = saturate(dot(projected, view) / projected_length);
        let n = sign(dot(tangent, projected)) * acos(cos_n);

        for (var side = -1.0; side < 2.0; side += 2.0) {
            var horizon = -1.0;
            for (var i = 0; i < STEPS; i++) {
                let s = (f32(i) + step_noise + 0.25) / f32(STEPS);
                let offset = side * max(s * s * radius, f32(i) + 1.0) * direction.xy;
                let delta = view_position(pixel + vec2i(round(offset * vec2f(1.0, -1.0)))) - center;
                let distance = length(delta);
                // Fade out toward the radius, so that nothing pops in and out.
                let weight = saturate(2.0 - 2.0 * distance / RADIUS);
                horizon = max(horizon, mix(-1.0, dot(delta, view) / max(distance, 1e-6), weight));
            }
            let h = n + clamp(side * acos(clamp(horizon, -1.0, 1.0)) - n, -PI / 2.0, PI / 2.0);
            visibility += projected_length * (cos_n + 2.0 * h * sin(n) - cos(2.0 * h - n)) / 4.0;
        }
    }
    return vec4f(saturate(visibility / f32(SLICES)), depth, 0.0, 0.0);
}

// How much a pixel tells about another one. Depth is inversely proportional to distance, so
// this compares ratios.
fn similarity(depth: f32, other: f32) -> f32 {
    return saturate(1.0 - abs(other / max(depth, 1e-7) - 1.0) * 12.0) + 1e-4;
}

// Averages nearby pixels that belong to the same surface. The weights of any four pixels in
// a row that are four apart add up to the same, so that the pattern cancels out.
@fragment
fn fs_blur(in: FullscreenOutput) -> @location(0) vec4f {
    let pixel = vec2i(in.position.xy);
    let size = vec2i(textureDimensions(occlusion_texture));
    let depth = textureLoad(occlusion_texture, pixel, 0).y;
    var sum = 0.0;
    var total = 0.0;
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            let sample = textureLoad(occlusion_texture, clamp(pixel + vec2i(x, y), vec2i(0), size - 1), 0);
            let falloff = select(1.0, 0.5, abs(x) == 2) * select(1.0, 0.5, abs(y) == 2);
            let weight = falloff * similarity(depth, sample.y);
            sum += sample.x * weight;
            total += weight;
        }
    }
    return vec4f(sum / total, depth, 0.0, 0.0);
}

// Fills in the pixels between, from those around them that belong to the same surface.
@fragment
fn fs_enlarge(in: FullscreenOutput) -> @location(0) vec4f {
    let pixel = vec2i(in.position.xy);
    let last = vec2i(textureDimensions(occlusion_texture)) - 1;
    let depth = textureLoad(full_depth, pixel, 0);
    let first = pixel / 2;
    let odd = pixel & vec2i(1);
    var sum = 0.0;
    var total = 0.0;
    // Even pixels are right on one of the others.
    for (var y = 0; y <= odd.y; y++) {
        for (var x = 0; x <= odd.x; x++) {
            let sample = textureLoad(occlusion_texture, min(first + vec2i(x, y), last), 0);
            let weight = similarity(depth, sample.y);
            sum += sample.x * weight;
            total += weight;
        }
    }
    return vec4f(sum / total);
}
