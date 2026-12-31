// Turns the samples of the scene into pixels.

@group(0) @binding(1) var samples: texture_multisampled_2d<f32>;

@fragment
fn fs_resolve(in: FullscreenOutput) -> @location(0) vec4f {
    return vec4f(resolved(samples, vec2i(in.position.xy)), 1.0);
}
