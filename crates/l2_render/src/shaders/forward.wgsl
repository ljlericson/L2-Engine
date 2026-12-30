// Shades the surfaces of meshes: a physically based material lit by the sun, point lights
// and the sky.

// What stains and decals look like. See `details.wgsl`.
@group(2) @binding(10) var detail_color: texture_2d<f32>;
@group(2) @binding(11) var detail_finish: texture_2d<f32>;

// Applies a normal map without precomputed tangents, by deriving the direction
// of the texture's axes from how position and coordinates change on screen.
fn mapped_normal(normal: vec3f, position: vec3f, uv: vec2f) -> vec3f {
    let sample = textureSample(normal_texture, normal_sampler, uv).xyz * 2.0 - 1.0;
    let dx = dpdx(position);
    let dy = dpdy(position);
    let uv_dx = dpdx(uv);
    let uv_dy = dpdy(uv);
    let a = cross(dy, normal);
    let b = cross(normal, dx);
    let orientation = sign(dot(dx, a));
    let u_axis = (a * uv_dx.x + b * uv_dy.x) * orientation;
    let v_axis = (a * uv_dx.y + b * uv_dy.y) * orientation;
    let scale = inverseSqrt(max(max(dot(u_axis, u_axis), dot(v_axis, v_axis)), 1e-30));
    let xy = sample.xy * material.emissive.w * scale;
    // Green points to the top of the texture, while v grows downwards.
    return normalize(u_axis * xy.x - v_axis * xy.y + normal * max(sample.z, 0.01));
}

// What a surface is like at one point.
struct Look {
    color: vec4f,
    metallic: f32,
    roughness: f32,
    baked_occlusion: f32,
    emissive: vec3f,
    normal: vec3f,
    // That of the geometry, without the normal map.
    surface_normal: vec3f,
    normal_change: f32,
}

// Samples all textures, so this must not depend on any branch.
fn look_at(in: VertexOutput, front_facing: bool) -> Look {
    var look: Look;
    look.color = base_color(in.uv);
    let metallic_roughness =
        textureSample(metallic_roughness_texture, metallic_roughness_sampler, in.uv);
    look.metallic = saturate(material.metallic * metallic_roughness.b);
    look.roughness = material.roughness * metallic_roughness.g;
    let baked_occlusion = textureSample(occlusion_texture, occlusion_sampler, in.uv).r;
    look.baked_occlusion = mix(1.0, baked_occlusion, material.occlusion_strength);
    look.emissive =
        material.emissive.rgb * textureSample(emissive_texture, emissive_sampler, in.uv).rgb;
    // The back of a double-sided surface is lit from its own side.
    look.surface_normal = normalize(select(-in.normal, in.normal, front_facing));
    let normal = mapped_normal(look.surface_normal, in.world_position, in.uv);
    look.normal = normal;
    look.normal_change = dot(dpdx(normal), dpdx(normal)) + dot(dpdy(normal), dpdy(normal));
    return look;
}

struct Shaded {
    // What the surface sends to the camera.
    light: vec3f,
    // How much of what is behind it comes through, for each color.
    through: vec3f,
}

// `occlusion` is how much of the sky reaches the surface.
fn shade(look: Look, position: vec3f, pixel: vec2f, occlusion: f32) -> Shaded {
    let color = look.color.rgb;
    let normal = look.normal;
    let base_roughness = clamp(look.roughness, 0.045, 1.0);
    // Highlights smaller than a pixel would flicker, so widen them where the
    // normal changes quickly (Tokuyoshi and Kaplanyan 2019).
    let alpha2 = pow(base_roughness, 4.0) + min(0.5 * look.normal_change, 0.18);
    let roughness = pow(saturate(alpha2), 0.25);

    let to_camera = normalize(frame.camera_position.xyz - position);
    let n_dot_v = clamp(dot(normal, to_camera), 1e-3, 1.0);
    let not_metal = color * (1.0 - look.metallic);
    let diffuse_color = not_metal * (1.0 - material.transmission);
    let specular_color = mix(vec3f(material.reflectance), color, look.metallic);
    let brdf = environment_brdf(roughness, n_dot_v);
    let single_scattering = brdf.x + brdf.y;

    var surface: Surface;
    surface.normal = normal;
    surface.to_camera = to_camera;
    surface.n_dot_v = n_dot_v;
    surface.diffuse_color = diffuse_color;
    surface.specular_color = specular_color;
    surface.alpha = roughness * roughness;
    surface.multiple_scattering = 1.0 + specular_color * (1.0 / single_scattering - 1.0);
    let reflected = reflect(-to_camera, normal);
    var light = direct_light(surface, position, look.surface_normal, pixel);

    // Skylight and light reflected by the ground (Fdez-Aguera 2019). This loses
    // no energy: a white object under a uniformly white sky is invisible.
    let sky = textureSampleLevel(sky_diffuse, linear_sampler, normal, 0.0).rgb;
    let last_mip = f32(textureNumLevels(sky_specular) - 1);
    let reflection = textureSampleLevel(sky_specular, linear_sampler, reflected, roughness * last_mip).rgb;
    let single = specular_color * brdf.x + brdf.y;
    let average_fresnel = specular_color + (1.0 - specular_color) / 21.0;
    let missing = 1.0 - single_scattering;
    let multiple = single * average_fresnel / (1.0 - average_fresnel * missing) * missing;
    let entering = 1.0 - single - multiple;
    let diffuse = diffuse_color * entering;
    // Light in crevices has bounced off the surface itself (Jimenez 2016).
    let bounced_occlusion = max(vec3f(occlusion), ((occlusion * (2.0404 * color - 0.3324)
        + (0.6417 - 4.7951 * color)) * occlusion + (2.7552 * color + 0.6903)) * occlusion);
    let specular_occlusion =
        saturate(pow(n_dot_v + occlusion, exp2(-16.0 * roughness - 1.0)) - 1.0 + occlusion);
    light += (multiple + diffuse) * sky * bounced_occlusion + single * reflection * specular_occlusion;

    var shaded: Shaded;
    // The limit keeps mirror images of the sun from overflowing.
    shaded.light = min(light + look.emissive, vec3f(1000.0));
    shaded.through = not_metal * material.transmission * entering;
    return shaded;
}

@fragment
fn fs_main(in: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4f {
    var look = look_at(in, front_facing);
    if look.color.a < material.alpha_cutoff {
        discard;
    }

    let pixel = vec2i(in.clip_position.xy);
    let detail = textureLoad(detail_color, pixel, 0);
    let finish = textureLoad(detail_finish, pixel, 0);
    let bare = 1.0 - finish.g;
    look.color = vec4f(look.color.rgb * bare + detail.rgb, look.color.a);
    look.metallic *= bare;
    look.roughness = look.roughness * (1.0 - detail.a) + finish.r;
    let occlusion = textureLoad(ambient_occlusion, pixel, 0).r * look.baked_occlusion;
    return vec4f(shade(look, in.world_position, in.clip_position.xy, occlusion).light, 1.0);
}
