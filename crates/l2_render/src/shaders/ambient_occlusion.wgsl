// Estimates how much of the sky each pixel sees past nearby surfaces, using
// only the depth buffer (ground-truth ambient occlusion, Jimenez 2016).

@group(0) @binding(1) var depth_texture: texture_depth_multisampled_2d;
@group(0) @binding(2) var occlusion_texture: texture_2d<f32>;

// Meters around a point that can occlude it.
const RADIUS = 1.5;

fn load_depth(pixel: vec2i) -> f32 {
    let size = vec2i(textureDimensions(depth_texture));
    return textureLoad(depth_texture, clamp(pixel, vec2i(0), size - 1), 0);
}

// The position relative to the camera, with +X right, +Y up and -Z forward.
fn view_position(pixel: vec2i) -> vec3f {
    let size = vec2f(textureDimensions(depth_texture));
    let ndc = uv_to_ndc((vec2f(pixel) + 0.5) / size);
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
    if load_depth(pixel) == 0.0 {
        return vec4f(1.0);
    }
    let center = view_position(pixel);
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

    let size = vec2f(textureDimensions(depth_texture));
    let radius = min(RADIUS / (2.0 * frame.camera_up.w * -center.z), 0.25) * size.y;
    if radius < 1.5 {
        return vec4f(1.0);
    }
    // This pattern repeats every 4x4 pixels, which the blur averages out.
    let rotation_noise = f32((((pixel.x + pixel.y) & 3) << 2) + (pixel.x & 3)) / 16.0;
    let step_noise = f32((pixel.y - pixel.x) & 3) / 4.0;

    const SLICES = 3;
    const STEPS = 6;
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
    return vec4f(saturate(visibility / f32(SLICES)));
}

// Averages nearby pixels that belong to the same surface. The weights fall off
// linearly, so that the 4x4 pattern cancels out on gradients too.
@fragment
fn fs_blur(in: FullscreenOutput) -> @location(0) vec4f {
    let pixel = vec2i(in.position.xy);
    let size = vec2i(textureDimensions(occlusion_texture));
    let depth = load_depth(pixel);
    var sum = 0.0;
    var total = 0.0;
    for (var y = -3; y <= 3; y++) {
        for (var x = -3; x <= 3; x++) {
            let sample = clamp(pixel + vec2i(x, y), vec2i(0), size - 1);
            // Depth is inversely proportional to distance, so this compares ratios.
            let difference = abs(load_depth(sample) / max(depth, 1e-7) - 1.0);
            let falloff = f32((4 - abs(x)) * (4 - abs(y)));
            let weight = falloff * (saturate(1.0 - difference * 15.0) + 1e-4);
            sum += textureLoad(occlusion_texture, sample, 0).r * weight;
            total += weight;
        }
    }
    return vec4f(sum / total);
}
