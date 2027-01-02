// Shades the surface of liquids.

@group(1) @binding(0) var front_texture: texture_2d<f32>;
@group(1) @binding(1) var blocked_texture: texture_2d<f32>;
@group(1) @binding(2) var color_texture: texture_2d<f32>;
// The scene without the liquid.
@group(1) @binding(3) var behind_texture: texture_2d<f32>;

fn point_at(pixel: vec2i) -> vec4f {
    let size = vec2i(textureDimensions(front_texture));
    let inside = clamp(pixel, vec2i(0), size - 1);
    let distance = textureLoad(front_texture, inside, 0).r;
    let ndc = uv_to_ndc((vec2f(inside) + 0.5) / vec2f(size));
    let ray = frame.camera_forward.xyz + ndc.x * frame.camera_right.xyz + ndc.y * frame.camera_up.xyz;
    return vec4f(ray * distance, distance);
}

// The difference to a neighbor, from the side that belongs to the same surface.
fn slope(center: vec4f, before: vec4f, after: vec4f, usual: vec3f) -> vec3f {
    let a = select(1e9, abs(center.w - before.w), before.w > 0.0);
    let b = select(1e9, abs(after.w - center.w), after.w > 0.0);
    if min(a, b) > 0.05 {
        return usual;
    }
    return select(after.xyz - center.xyz, center.xyz - before.xyz, a < b);
}

@fragment
fn fs_surface(in: FullscreenOutput) -> @location(0) vec4f {
    let pixel = vec2i(in.position.xy);
    let center = point_at(pixel);
    if center.w == 0.0 {
        discard;
    }
    let size = vec2f(textureDimensions(front_texture));
    let step = center.w * 2.0 / size;
    let dx = slope(center, point_at(pixel - vec2i(1, 0)), point_at(pixel + vec2i(1, 0)), frame.camera_right.xyz * step.x);
    let dy = slope(center, point_at(pixel + vec2i(0, 1)), point_at(pixel - vec2i(0, 1)), frame.camera_up.xyz * step.y);
    let to_camera = normalize(-center.xyz);
    var normal = normalize(cross(dx, dy));
    normal = select(-normal, normal, dot(normal, to_camera) > 0.0);

    let blocked = textureLoad(blocked_texture, pixel, 0);
    let thickness = max(blocked.a, 1e-6);
    let color = textureLoad(color_texture, pixel, 0).rgb / thickness;
    let passed = exp(-blocked.rgb);
    // Hardly anything is there at the edges of drops.
    let presence = saturate(blocked.a / 0.0015);

    var surface: Surface;
    surface.normal = normal;
    surface.to_camera = to_camera;
    surface.n_dot_v = clamp(dot(normal, to_camera), 1e-3, 1.0);
    surface.diffuse_color = color * PI * 0.32 * (1.0 - passed);
    surface.specular_color = vec3f(0.025);
    surface.alpha = 0.012;
    surface.multiple_scattering = vec3f(1.0);

    let position = center.xyz + frame.camera_position.xyz;
    var light = direct_light(surface, position, normal, in.position.xy);
    let occlusion = textureLoad(ambient_occlusion, pixel, 0).r;
    let sky = textureSampleLevel(sky_diffuse, linear_sampler, normal, 0.0).rgb;
    light += surface.diffuse_color * sky * occlusion;
    let fresnel = 0.025 + 0.975 * pow(1.0 - surface.n_dot_v, 5.0);
    let mirrored = textureSampleLevel(sky_specular, linear_sampler, reflect(-to_camera, normal), 0.5).rgb;
    light += mirrored * fresnel * mix(occlusion, 1.0, 0.4);

    // What is behind it appears shifted.
    let bend = vec2f(dot(normal, frame.camera_right.xyz), dot(normal, frame.camera_up.xyz))
        / vec2f(frame.camera_right.w, -frame.camera_up.w);
    let shift = bend * 0.25 * min(thickness, 0.1) / center.w * size / vec2f(frame.camera_right.w, frame.camera_up.w) * 0.5;
    let seen = clamp(pixel - vec2i(shift), vec2i(0), vec2i(size) - 1);
    let behind = textureLoad(behind_texture, seen, 0).rgb;
    let through = passed * (1.0 - fresnel);
    let foggy = in_fog_with_hole(light, through, behind, fog_at(position));
    let here = textureLoad(behind_texture, pixel, 0).rgb;
    return vec4f(min(mix(here, foggy, presence), vec3f(1000.0)), 1.0);
}
