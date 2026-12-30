// Turns the bumpy surface of many ellipsoids into a smooth one, by averaging how far away
// it is (narrow-range filter, Truong and Yuksel 2018).

@group(0) @binding(1) var front_texture: texture_2d<f32>;

// In meters.
const SIZE = 0.014;
const RANGE = 0.016;
const MOST_PIXELS = 30.0;

fn smoothed(position: vec4f, direction: vec2i) -> vec4f {
    let pixel = vec2i(position.xy);
    let center = textureLoad(front_texture, pixel, 0).r;
    if center == 0.0 {
        return vec4f(0.0);
    }
    let size = vec2i(textureDimensions(front_texture));
    let pixels = SIZE * f32(size.y) / (2.0 * frame.camera_up.w * center);
    let radius = i32(ceil(min(pixels, MOST_PIXELS)));
    let falloff = 2.5 / f32(radius * radius);
    var sum = center;
    var total = 1.0;
    for (var i = 1; i <= radius; i++) {
        let near = clamp(pixel + direction * i, vec2i(0), size - 1);
        let far = clamp(pixel - direction * i, vec2i(0), size - 1);
        let a = textureLoad(front_texture, near, 0).r;
        let b = textureLoad(front_texture, far, 0).r;
        // Both or neither, so that a surface that is seen at an angle keeps its slope.
        if a == 0.0 || b == 0.0 || abs(0.5 * (a + b) - center) > RANGE {
            continue;
        }
        let weight = exp(-f32(i * i) * falloff);
        sum += (a + b) * weight;
        total += 2.0 * weight;
    }
    return vec4f(sum / total);
}

@fragment
fn fs_smooth_x(in: FullscreenOutput) -> @location(0) vec4f {
    return smoothed(in.position, vec2i(1, 0));
}

@fragment
fn fs_smooth_y(in: FullscreenOutput) -> @location(0) vec4f {
    return smoothed(in.position, vec2i(0, 1));
}
