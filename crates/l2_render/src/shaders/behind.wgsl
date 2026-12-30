// Prepares the picture that is seen through glass.

@group(0) @binding(1) var scene_texture: texture_2d<f32>;
@group(0) @binding(2) var depth_texture: texture_depth_multisampled_2d;
@group(0) @binding(3) var linear_sampler: sampler;
// The scene together with the glass that was already drawn.
@group(0) @binding(4) var samples: texture_multisampled_2d<f32>;

fn average(pixel: vec2i) -> vec3f {
    let count = i32(textureNumSamples(samples));
    var sum = vec3f(0.0);
    for (var i = 0; i < count; i++) {
        sum += textureLoad(samples, pixel, i).rgb;
    }
    return sum / f32(count);
}

// Like `fs_copy`, but with that glass.
@fragment
fn fs_copy_samples(in: FullscreenOutput) -> @location(0) vec4f {
    let pixel = vec2i(in.position.xy);
    let depth = textureLoad(depth_texture, pixel, 0);
    return vec4f(average(pixel), depth / frame.camera_forward.w);
}

@fragment
fn fs_finish(in: FullscreenOutput) -> @location(0) vec4f {
    return vec4f(average(vec2i(in.position.xy)), 1.0);
}

@fragment
fn fs_copy(in: FullscreenOutput) -> @location(0) vec4f {
    let pixel = vec2i(in.position.xy);
    let depth = textureLoad(depth_texture, pixel, 0);
    return vec4f(textureLoad(scene_texture, pixel, 0).rgb, depth / frame.camera_forward.w);
}

// Halves the size. The four samples cover 4x4 pixels, which hides the grid.
@fragment
fn fs_shrink(in: FullscreenOutput) -> @location(0) vec4f {
    let texel = 1.0 / vec2f(textureDimensions(scene_texture));
    var sum = vec4f(0.0);
    for (var i = 0; i < 4; i++) {
        let offset = vec2f(f32(i & 1), f32(i >> 1)) * 2.0 - 1.0;
        sum += textureSampleLevel(scene_texture, linear_sampler, in.uv + offset * texel, 0.0);
    }
    return sum / 4.0;
}

// Fills all samples of each pixel.
@fragment
fn fs_fill(in: FullscreenOutput) -> @location(0) vec4f {
    return vec4f(textureLoad(scene_texture, vec2i(in.position.xy), 0).rgb, 1.0);
}
