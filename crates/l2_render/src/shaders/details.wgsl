// Paints stains and decals into a map of the screen, before anything is lit. The surfaces
// then use it to change their color and roughness.

@group(0) @binding(1) var depth_texture: texture_depth_multisampled_2d;

struct Detail {
    // The color is multiplied by how opaque it is. w: how much it covers.
    @location(0) color: vec4f,
    // x: roughness, y: how opaque it is, both multiplied by how much it covers.
    // w: how much it covers.
    @location(1) finish: vec4f,
}

// Where the surface is that a pixel shows.
fn surface_at(pixel: vec4f) -> vec3f {
    let size = vec2f(textureDimensions(depth_texture));
    let ndc = uv_to_ndc(pixel.xy / size);
    let distance = frame.camera_forward.w / max(textureLoad(depth_texture, vec2i(pixel.xy), 0), 1e-7);
    let direction =
        frame.camera_forward.xyz + ndc.x * frame.camera_right.xyz + ndc.y * frame.camera_up.xyz;
    return frame.camera_position.xyz + direction * distance;
}

// Where many of these overlap, the result is never more opaque than each of them. Without
// that, a puddle of clear water would become black.
fn detail(color: vec3f, opacity: f32, roughness: f32, cover: f32) -> Detail {
    return Detail(
        vec4f(color * opacity * cover, cover),
        vec4f(roughness * cover, opacity * cover, 0.0, cover),
    );
}
