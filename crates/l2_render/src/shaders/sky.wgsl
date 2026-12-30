// Draws the sky, the sun and the clouds behind everything else.

@group(0) @binding(1) var sky_texture: texture_cube<f32>;
@group(0) @binding(2) var linear_sampler: sampler;
@group(0) @binding(3) var cloud_texture: texture_2d<f32>;

@fragment
fn fs_sky(in: FullscreenOutput) -> @location(0) vec4f {
    let direction = view_direction(in.uv);
    var color = textureSampleLevel(sky_texture, linear_sampler, direction, 0.0).rgb;

    if frame.sun_color.w > 0.0 && direction.y > 0.0 {
        let to_sun = frame.to_sun.xyz;
        // For small angles this is more precise than the arc cosine.
        let angle = length(direction - to_sun);
        let radius = frame.to_sun.w;
        let edge = 1.0 - smoothstep(radius * 0.9, radius * 1.1, angle);
        // Its true brightness, limited to what half floats can handle.
        let brightness = min(1.0 / (PI * radius * radius), 1500.0);
        color += frame.sun_color.rgb * brightness * edge;
    }

    let clouds = textureSampleLevel(cloud_texture, linear_sampler, in.uv, 0.0);
    return vec4f(color * clouds.a + clouds.rgb, 1.0);
}
